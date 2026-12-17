//! The built-in providers, and resolving a model ID against them.
//!
//! The list is not written anywhere in the source: `build.rs` finds every directory under
//! `agent/providers/` that holds a `provider.toml` and compiles its files in. Resolving is pure: the
//! environment is passed in as a lookup function.

use std::sync::Arc;

use super::catalog;
use super::profile::{self, Auth, KeyHeader, Profile};
use crate::ai::key::{ApiKey, Credential};
use crate::ai::protocols::Endpoint;
use crate::provider::{Error, ErrorKind, ModelId, ModelInfo};

/// One directory of `agent/providers/`, as compiled in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BuiltIn {
    /// The directory's name: the provider segment of the model IDs it serves.
    pub(crate) id: &'static str,
    /// `provider.toml`.
    pub(crate) profile: &'static str,
    /// `models.toml`; empty when the directory has none.
    pub(crate) models: &'static str,
}

/// Every built-in provider, by directory name.
pub(crate) const BUILT_IN: &[BuiltIn] = include!(concat!(env!("OUT_DIR"), "/providers.rs"));

/// The built-in provider of that name.
pub(crate) fn find(id: &str) -> Option<&'static BuiltIn> {
    BUILT_IN.iter().find(|built_in| built_in.id == id)
}

/// Everything needed to construct the provider for a model ID.
#[derive(Debug)]
pub(crate) struct Resolved {
    pub(crate) base_url: String,
    pub(crate) key: Option<Credential>,
    /// The header the key travels in.
    pub(crate) key_header: KeyHeader,
    pub(crate) endpoint: Arc<dyn Endpoint>,
    /// The catalog's entry for the model; `None` when the catalog does not know it.
    pub(crate) info: Option<ModelInfo>,
}

/// What the application set in code. It wins over the environment, which wins over the profile.
#[derive(Clone, Debug, Default)]
pub(crate) struct Overrides {
    pub(crate) base_url: Option<String>,
    pub(crate) key: Option<Credential>,
}

/// Resolves a model ID against the built-in profiles, their catalogs and the environment.
pub(crate) fn resolve(
    id: &ModelId,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Resolved, Error> {
    resolve_with(id, env, Overrides::default())
}

/// [`resolve`], with what the caller sets in code winning over the environment and the profile.
pub(crate) fn resolve_with(
    id: &ModelId,
    env: &dyn Fn(&str) -> Option<String>,
    overrides: Overrides,
) -> Result<Resolved, Error> {
    let profile = built_in(id.provider(), id)?;
    let mut resolved = reach(&profile, id.provider(), env, overrides)?;
    resolved.info = catalog::lookup(id)?.map(|entry| entry.info());
    Ok(resolved)
}

/// Where and with which key a profile is reached: `overrides`, else the variables the profile
/// names, else the profile's own values.
pub(crate) fn reach(
    profile: &Profile,
    provider: &str,
    env: &dyn Fn(&str) -> Option<String>,
    overrides: Overrides,
) -> Result<Resolved, Error> {
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let base_url = overrides
        .base_url
        .or_else(|| profile.base_url_env.as_deref().and_then(&set))
        .or_else(|| profile.base_url.clone());
    let Some(base_url) = base_url else {
        return Err(
            Error::new(
                ErrorKind::InvalidRequest,
                match &profile.base_url_env {
                    Some(name) => format!("`{provider}` needs a base url: set {name}"),
                    None => format!(
                        "`{provider}` needs a base url, and its profile gives neither one nor a variable for it"
                    ),
                },
            )
            .with_provider(provider),
        );
    };
    let (key, key_header) = match &profile.auth {
        Auth::None => (None, KeyHeader::Bearer),
        Auth::Key {
            env,
            required,
            sent_as,
        } => {
            let key = overrides
                .key
                .or_else(|| set(env).map(|key| Credential::Fixed(ApiKey::new(key))));
            if key.is_none() && *required {
                return Err(
                    Error::new(ErrorKind::Auth, format!("missing api key: set {env}"))
                        .with_provider(provider),
                );
            }
            (key, sent_as.clone())
        }
    };
    Ok(Resolved {
        base_url,
        key,
        key_header,
        endpoint: Arc::clone(&profile.endpoint),
        info: None,
    })
}

/// The built-in profile a model ID's provider names. Its file is read here, on every resolution:
/// each is a few lines.
fn built_in(provider: &str, id: &ModelId) -> Result<Profile, Error> {
    let built_in = find(provider).ok_or_else(|| {
        let known: Vec<_> = BUILT_IN.iter().map(|built_in| built_in.id).collect();
        Error::new(
            ErrorKind::InvalidRequest,
            format!(
                "unknown provider `{provider}` in model id `{id}`; built-in providers: {}",
                known.join(", ")
            ),
        )
    })?;
    let parsed = profile::parse(built_in.profile)?;
    debug_assert!(
        parsed.warnings.is_empty(),
        "a built-in profile carries a key this version does not know"
    );
    Ok(parsed.profile)
}

#[cfg(test)]
// The examples resolve `openai-chat` providers.
#[cfg(feature = "openai")]
mod tests {

    use super::*;

    fn env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    fn id(s: &str) -> ModelId {
        ModelId::parse(s).unwrap()
    }

    #[test]
    fn the_directories_are_the_providers() {
        let ids: Vec<&str> = BUILT_IN.iter().map(|built_in| built_in.id).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted, "build.rs lists the directories in order");
        for expected in ["openai", "openai-chat", "deepseek", "openrouter"] {
            assert!(ids.contains(&expected), "{expected}: {ids:?}");
        }
    }

    #[test]
    fn resolves_with_key_and_default_url() {
        let r = resolve(
            &id("deepseek/deepseek-chat"),
            &env(&[("DEEPSEEK_API_KEY", "sk")]),
        )
        .unwrap();
        assert_eq!(r.base_url, "https://api.deepseek.com/v1");
        assert_eq!(r.key.as_ref().and_then(Credential::fixed), Some("sk"));
    }

    #[test]
    fn base_url_can_be_overridden() {
        let r = resolve(
            &id("openai/gpt-5"),
            &env(&[
                ("OPENAI_API_KEY", "sk"),
                ("OPENAI_BASE_URL", "https://gateway.internal/v1"),
            ]),
        )
        .unwrap();
        assert_eq!(r.base_url, "https://gateway.internal/v1");
    }

    #[test]
    fn missing_key_is_an_auth_error_naming_the_variable() {
        let err = resolve(&id("openai/gpt-5"), &env(&[("OPENAI_API_KEY", "  ")])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Auth);
        assert_eq!(err.provider(), Some("openai"));
        assert!(err.to_string().contains("OPENAI_API_KEY"), "{err}");
    }

    #[test]
    fn unknown_provider_lists_the_known_ones() {
        let err = resolve(&id("nope/x"), &env(&[])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        let known: Vec<&str> = BUILT_IN.iter().map(|built_in| built_in.id).collect();
        assert!(err.to_string().ends_with(&known.join(", ")), "{err}");
    }

    #[test]
    fn generic_endpoint_needs_a_url_but_no_key() {
        let err = resolve(&id("openai-chat/llama3"), &env(&[])).unwrap_err();
        assert!(err.to_string().contains("OPENAI_CHAT_BASE_URL"), "{err}");
        let r = resolve(
            &id("openai-chat/llama3"),
            &env(&[("OPENAI_CHAT_BASE_URL", "http://localhost:11434/v1")]),
        )
        .unwrap();
        assert!(r.key.is_none());
    }

    #[test]
    fn code_wins_over_the_environment_which_wins_over_the_file() {
        let profile = built_in("openai", &id("openai/gpt-5")).unwrap();
        let vars = env(&[
            ("OPENAI_API_KEY", "from-env"),
            ("OPENAI_BASE_URL", "https://env.example/v1"),
        ]);
        let r = reach(&profile, "openai", &vars, Overrides::default()).unwrap();
        assert_eq!(r.base_url, "https://env.example/v1");
        assert_eq!(r.key.as_ref().and_then(Credential::fixed), Some("from-env"));
        let set = Overrides {
            base_url: Some("https://code.example/v1".into()),
            key: Some(Credential::Fixed(ApiKey::new("from-code"))),
        };
        let r = reach(&profile, "openai", &vars, set).unwrap();
        assert_eq!(r.base_url, "https://code.example/v1");
        assert_eq!(
            r.key.as_ref().and_then(Credential::fixed),
            Some("from-code")
        );
        let r = reach(
            &profile,
            "openai",
            &env(&[("OPENAI_API_KEY", "k")]),
            Overrides::default(),
        );
        assert_eq!(r.unwrap().base_url, "https://api.openai.com/v1");
    }

    #[test]
    fn the_catalog_entry_comes_with_the_resolution() {
        let r = resolve(
            &id("deepseek/deepseek-v4-flash"),
            &env(&[("DEEPSEEK_API_KEY", "sk")]),
        )
        .unwrap();
        let info = r.info.expect("deepseek-v4-flash is in the catalog");
        assert_eq!(info.id.as_str(), "deepseek/deepseek-v4-flash");
        let r = resolve(
            &id("deepseek/not-in-the-catalog"),
            &env(&[("DEEPSEEK_API_KEY", "sk")]),
        )
        .unwrap();
        assert_eq!(r.info, None);
    }
}
