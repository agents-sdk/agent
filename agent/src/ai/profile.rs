//! [`Profile`]: a provider the application describes at runtime, in the same format as the built-in
//! ones.
//!
//! Hides from users: the profile format's parsing, the protocol it names and that protocol's quirks,
//! and the HTTP shell a model of the profile runs on.

use std::fmt;
use std::sync::Arc;

use super::Model;
use super::http::{ApiKey, reqwest_transport::ReqwestTransport};
use super::protocols::shell;
use super::providers::{self, Overrides};
use crate::provider::{Error, ModelId};

/// A provider described by the application: an in-house gateway, a self-hosted server, a vendor
/// this version has no directory for. Written in the format of the built-in profiles (`schema = 1`,
/// see `agent/providers/` in the repository), loaded from wherever the application keeps its
/// configuration — the library reads no files.
///
/// Models of a profile are named `<profile id>/<model>`. The key and base URL come from code if
/// set with [`key`](Self::key) and [`base_url`](Self::base_url), otherwise from the variables the
/// profile names, otherwise from the profile itself.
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
    pub fn from_toml(text: &str) -> Result<Self, Error> {
        let parsed = providers::parse_profile(text)?;
        Ok(Self {
            id: parsed.profile.endpoint.provider().into(),
            described: parsed.profile,
            warnings: parsed.warnings.into(),
            overrides: Overrides::default(),
        })
    }

    /// The profile's `id`: the provider segment of its model IDs.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// One line for each key of the text this version does not know. Each was left out.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Sends `key` instead of reading the variable the profile names.
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.overrides.key = Some(key.into());
        self
    }

    /// Sends requests to `url` instead of the profile's base URL or its variable.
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
    pub fn model(&self, name: &str) -> Result<Model, Error> {
        let id = ModelId::parse(&format!("{}/{name}", self.id))?;
        let resolved = providers::reach(
            &self.described,
            &self.id,
            &|name| std::env::var(name).ok(),
            self.overrides.clone(),
        )?;
        let transport = ReqwestTransport::shared()?;
        let provider = shell::connect(
            resolved.endpoint,
            Arc::new(transport),
            &resolved.base_url,
            resolved.key.map(ApiKey::new),
        );
        Ok(Model::from_arc(provider, id))
    }
}

impl fmt::Debug for Profile {
    // The key is a secret: whether one is set is all that is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("id", &self.id)
            .field("base_url", &self.overrides.base_url)
            .field("key", &self.overrides.key.as_ref().map(|_| "<redacted>"))
            .field("warnings", &self.warnings.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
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
