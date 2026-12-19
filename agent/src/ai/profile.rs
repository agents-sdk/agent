//! [`Profile`]: a provider the application describes at runtime, in the same format as the built-in
//! ones.
//!
//! Hides from users: the profile format's parsing, the protocol it names and that protocol's quirks,
//! and the HTTP shell a model of the profile runs on.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use super::Model;
use super::http::reqwest_transport::ReqwestTransport;
use super::key::{ApiKey, Credential};
use super::protocols::shell;
use super::providers::{self, Overrides};
use crate::provider::{Error, ErrorKind, ModelId};

/// A provider described by the application: an in-house gateway, a self-hosted server, a vendor
/// this version has no directory for. Written in the format of the built-in profiles (`schema = 1`,
/// see `agent/providers/` in the repository), loaded from wherever the application keeps its
/// configuration — the library reads no files.
///
/// Models of a profile are named `<profile id>/<model>`. The key and base URL come from code if
/// set with [`key`](Self::key) / [`key_from`](Self::key_from) and [`base_url`](Self::base_url),
/// otherwise from the variables the profile names, otherwise from the profile itself. The built-in
/// providers are profiles too: [`built_in`](Self::built_in).
///
/// ```
/// use agent::Profile;
///
/// let profile = Profile::from_toml(r#"
///     schema   = 1
///     id       = "gateway"
///     protocol = "openai-chat"
///     base_url = "https://llm.internal.example/v1"
///     auth     = { scheme = "bearer", env = "GATEWAY_KEY" }
///
///     [quirks]
///     max_tokens_field = "max_tokens"
/// "#)?
/// .key("sk-from-a-vault");
///
/// assert!(profile.warnings().is_empty());
/// let model = profile.model("qwen3-coder")?;
/// assert_eq!(model.id().as_str(), "gateway/qwen3-coder");
/// # Ok::<(), agent::Error>(())
/// ```
#[derive(Clone)]
pub struct Profile {
    id: Arc<str>,
    described: providers::Profile,
    warnings: Arc<[String]>,
    overrides: Overrides,
    /// A built-in provider: its models are looked up in its catalog.
    built_in: bool,
}

impl Profile {
    /// Reads a profile from its TOML text.
    ///
    /// A key this version does not know is left out and reported in [`warnings`](Self::warnings).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest) when the text cannot be a
    /// profile of this version: not TOML, another `schema`, a missing `id` or `protocol`, a
    /// protocol this version does not speak, a value of the wrong shape, or an unknown quirk marked
    /// `required`.
    ///
    /// ```
    /// let profile = agent::Profile::from_toml(r#"
    ///     schema   = 1
    ///     id       = "local"
    ///     protocol = "openai-chat"
    ///     base_url = "http://localhost:11434/v1"
    ///     auth     = { scheme = "none" }
    /// "#)?;
    /// assert_eq!(profile.id(), "local");
    /// assert!(agent::Profile::from_toml("schema = 1").is_err()); // no id, no protocol
    /// # Ok::<(), agent::Error>(())
    /// ```
    pub fn from_toml(text: &str) -> Result<Self, Error> {
        let parsed = providers::parse_profile(text)?;
        Ok(Self {
            id: parsed.profile.endpoint.provider().into(),
            described: parsed.profile,
            warnings: parsed.warnings.into(),
            overrides: Overrides::default(),
            built_in: false,
        })
    }

    /// A built-in provider's profile, by its directory name (`"anthropic"`, `"openai"`, …): what
    /// [`agent::model`](crate::model) uses, here to set the key or base URL in code.
    ///
    /// ```
    /// let model = agent::Profile::built_in("openai")?.key("sk-from-a-vault").model("gpt-5")?;
    /// assert_eq!(model.id().as_str(), "openai/gpt-5");
    /// # Ok::<(), agent::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest) when this version has no
    /// built-in provider of that name, or was built without its protocol.
    pub fn built_in(id: &str) -> Result<Self, Error> {
        let found = providers::find(id).ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidRequest,
                format!("no built-in provider `{id}`"),
            )
        })?;
        Ok(Self {
            built_in: true,
            ..Self::from_toml(found.profile)?
        })
    }

    /// The profile's `id`: the provider segment of its model IDs.
    ///
    /// ```
    /// let profile = agent::Profile::from_toml(
    ///     r#"schema = 1
    /// id = "gateway"
    /// protocol = "openai-chat"
    /// base_url = "https://llm.example/v1"
    /// auth = { scheme = "none" }"#,
    /// )?;
    /// assert_eq!(profile.id(), "gateway");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// One line for each key of the text this version does not know. Each was left out.
    ///
    /// ```
    /// // A key from a newer version of the format is reported, not fatal.
    /// let profile = agent::Profile::from_toml(
    ///     r#"schema = 1
    /// id = "gateway"
    /// protocol = "openai-chat"
    /// base_url = "https://llm.example/v1"
    /// auth = { scheme = "none" }
    /// from_the_future = true"#,
    /// )?;
    /// assert_eq!(profile.warnings().len(), 1);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Sends `key` instead of reading the variable the profile names.
    ///
    /// ```
    /// let profile = agent::Profile::from_toml(
    ///     r#"schema = 1
    /// id = "gateway"
    /// protocol = "openai-chat"
    /// base_url = "https://llm.example/v1"
    /// auth = { scheme = "bearer", env = "GATEWAY_KEY" }"#,
    /// )?
    /// .key("sk-from-a-vault"); // instead of reading GATEWAY_KEY
    /// let model = profile.model("qwen3")?;
    /// # let _ = model;
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.overrides.key = Some(Credential::Fixed(ApiKey::new(key)));
        self
    }

    /// Fetches the key with `fetch` for every request, retries included, instead of reading the
    /// variable the profile names: for tokens that expire (OAuth), rotate, or come from a vault.
    /// The framework keeps no copy between requests; caching and refreshing are the function's.
    /// An error it returns fails the request with that error (an
    /// [`ErrorKind::Auth`](crate::ErrorKind::Auth) one, typically), before anything is sent.
    ///
    /// ```
    /// use agent::{ApiKey, Profile};
    ///
    /// /// A token cache the application owns (refreshed elsewhere).
    /// static TOKEN: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());
    ///
    /// let model = Profile::built_in("anthropic")?
    ///     .key_from(|| async {
    ///         let token = TOKEN.read().map_err(|_| agent::Error::new(agent::ErrorKind::Auth, "no token"))?;
    ///         Ok(ApiKey::new(token.clone()))
    ///     })
    ///     .model("claude-opus-5-5")?;
    /// # let _ = model;
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn key_from<F, Fut>(mut self, fetch: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ApiKey, Error>> + Send + 'static,
    {
        self.overrides.key = Some(Credential::fetched(fetch));
        self
    }

    /// Sends requests to `url` instead of the profile's base URL or its variable.
    ///
    /// ```
    /// let profile = agent::Profile::from_toml(
    ///     r#"schema = 1
    /// id = "gateway"
    /// protocol = "openai-chat"
    /// base_url = "https://llm.example/v1"
    /// auth = { scheme = "none" }"#,
    /// )?
    /// .base_url("https://llm.staging.example/v1");
    /// assert_eq!(profile.model("qwen3")?.id().as_str(), "gateway/qwen3");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.overrides.base_url = Some(url.into());
        self
    }

    /// A model of this profile, `<id>/<name>`, checked as [`agent::model`](crate::model) checks
    /// one. Calls made with it need a Tokio runtime.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest): `name` is empty, or no
    ///   base URL is set;
    /// - [`ErrorKind::Auth`](crate::ErrorKind::Auth): the profile needs a key and none is set;
    /// - [`ErrorKind::Network`](crate::ErrorKind::Network): the HTTP client could not be created.
    ///
    /// ```
    /// let profile = agent::Profile::from_toml(
    ///     r#"schema = 1
    /// id = "gateway"
    /// protocol = "openai-chat"
    /// base_url = "https://llm.example/v1"
    /// auth = { scheme = "none" }"#,
    /// )?;
    /// let model = profile.model("qwen3-coder")?;
    /// assert_eq!(model.id().model(), "qwen3-coder");
    /// # Ok::<(), agent::Error>(())
    /// ```
    pub fn model(&self, name: &str) -> Result<Model, Error> {
        let id = ModelId::parse(&format!("{}/{name}", self.id))?;
        let env = |name: &str| std::env::var(name).ok();
        let resolved = if self.built_in {
            providers::resolve_with(&id, &env, self.overrides.clone())?
        } else {
            providers::reach(&self.described, &self.id, &env, self.overrides.clone())?
        };
        let info = resolved.info.clone();
        let transport = ReqwestTransport::shared()?;
        let provider = shell::connect(resolved, Arc::new(transport));
        Ok(Model::catalogued(provider, id, info))
    }
}

impl fmt::Debug for Profile {
    // The key is a secret: whether one is set is all that is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("id", &self.id)
            .field("base_url", &self.overrides.base_url)
            .field("key", &self.overrides.key)
            .field("warnings", &self.warnings.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
// The examples are an `openai-chat` profile and the built-in anthropic one.
#[cfg(all(feature = "openai", feature = "anthropic"))]
mod tests {

    use super::*;
    use crate::ErrorKind;

    const GATEWAY: &str = r#"
        schema   = 1
        id       = "gateway"
        protocol = "openai-chat"
        base_url = "https://llm.internal.example/v1"
        auth     = { scheme = "bearer", env = "AGENT_TEST_GATEWAY_KEY_NEVER_SET" }
    "#;

    #[test]
    fn a_profile_names_its_models() {
        let model = Profile::from_toml(GATEWAY)
            .unwrap()
            .key("k")
            .model("m")
            .unwrap();
        assert_eq!(model.id().as_str(), "gateway/m");
        assert_eq!(model.info(), None);
    }

    #[test]
    fn a_key_function_stands_in_for_the_variable_and_is_never_printed() {
        let profile = Profile::from_toml(GATEWAY)
            .unwrap()
            .key_from(|| async { Ok(ApiKey::new("sk-secret")) });
        assert!(profile.model("m").is_ok(), "no variable needed");
        let shown = format!(
            "{profile:?} {:?}",
            Profile::from_toml(GATEWAY).unwrap().key("sk-secret")
        );
        assert!(!shown.contains("sk-secret"), "{shown}");
        assert!(shown.contains("Fetched(<fn>)") && shown.contains("ApiKey(<redacted>)"));
    }

    #[test]
    fn a_built_in_profile_keeps_its_catalog() {
        let model = Profile::built_in("anthropic")
            .unwrap()
            .key("k")
            .model("claude-opus-5-5")
            .unwrap();
        assert_eq!(model.id().as_str(), "anthropic/claude-opus-5-5");
        assert!(model.info().is_some(), "looked up in the anthropic catalog");
        assert_eq!(
            Profile::built_in("nope").unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn a_missing_key_fails_at_startup_naming_the_variable() {
        let err = Profile::from_toml(GATEWAY).unwrap().model("m").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Auth);
        assert!(
            err.to_string().contains("AGENT_TEST_GATEWAY_KEY_NEVER_SET"),
            "{err}"
        );
    }

    #[test]
    fn unknown_keys_are_warned_about_and_the_profile_still_runs() {
        let profile = Profile::from_toml(&format!("{GATEWAY}\nfuture_key = 1\n")).unwrap();
        assert_eq!(profile.warnings().len(), 1, "{:?}", profile.warnings());
        assert!(profile.key("k").model("m").is_ok());
    }

    #[test]
    fn the_key_is_never_shown() {
        let profile = Profile::from_toml(GATEWAY).unwrap().key("sk-secret");
        assert!(!format!("{profile:?}").contains("sk-secret"));
    }
}
