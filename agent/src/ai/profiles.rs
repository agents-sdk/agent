//! Built-in profiles and model-ID resolution.
//!
//! A profile says how to reach a provider: which protocol it speaks, where, with which key, and how it
//! differs from the protocol's reference implementation (its quirks). Built-in profiles are data;
//! loading user profiles from TOML comes next.
//!
//! Resolution is pure: the environment is passed in as a lookup function, so it is testable without
//! touching process state.

use super::protocols::openai_chat::{MaxTokensField, Quirks, StructuredOutput, UsageInStream};
use crate::provider::{Error, ErrorKind, ModelId};

/// How to reach one provider over the Chat Completions protocol.
#[derive(Clone, Debug)]
pub(crate) struct Profile {
    pub(crate) id: &'static str,
    pub(crate) base_url: Option<&'static str>,
    /// Overrides `base_url` when set; required when there is no default.
    pub(crate) base_url_env: &'static str,
    pub(crate) key_env: &'static str,
    pub(crate) key_required: bool,
    pub(crate) quirks: fn() -> Quirks,
}

const PROFILES: &[Profile] = &[
    Profile {
        id: "openai",
        base_url: Some("https://api.openai.com/v1"),
        base_url_env: "OPENAI_BASE_URL",
        key_env: "OPENAI_API_KEY",
        key_required: true,
        quirks: Quirks::openai,
    },
    Profile {
        id: "deepseek",
        base_url: Some("https://api.deepseek.com/v1"),
        base_url_env: "DEEPSEEK_BASE_URL",
        key_env: "DEEPSEEK_API_KEY",
        key_required: true,
        quirks: || Quirks {
            provider: "deepseek".into(),
            max_tokens_field: MaxTokensField::MaxTokens,
            developer_role: false,
            reasoning_field: Some("reasoning_content".into()),
            usage_in_stream: UsageInStream::End,
            structured_output: StructuredOutput::JsonObject,
        },
    },
    Profile {
        id: "openrouter",
        base_url: Some("https://openrouter.ai/api/v1"),
        base_url_env: "OPENROUTER_BASE_URL",
        key_env: "OPENROUTER_API_KEY",
        key_required: true,
        quirks: || Quirks {
            provider: "openrouter".into(),
            max_tokens_field: MaxTokensField::MaxTokens,
            developer_role: false,
            reasoning_field: Some("reasoning".into()),
            usage_in_stream: UsageInStream::End,
            structured_output: StructuredOutput::JsonSchema,
        },
    },
    // Any other Chat Completions endpoint (self-hosted servers, in-house gateways) at protocol
    // defaults. The base URL must be given; the key is optional.
    Profile {
        id: "openai-chat",
        base_url: None,
        base_url_env: "OPENAI_CHAT_BASE_URL",
        key_env: "OPENAI_CHAT_API_KEY",
        key_required: false,
        quirks: || Quirks {
            provider: "openai-chat".into(),
            max_tokens_field: MaxTokensField::MaxTokens,
            developer_role: false,
            reasoning_field: None,
            usage_in_stream: UsageInStream::None,
            structured_output: StructuredOutput::None,
        },
    },
];

/// Everything needed to construct the provider for a model ID.
#[derive(Debug)]
pub(crate) struct Resolved {
    pub(crate) base_url: String,
    pub(crate) key: Option<String>,
    pub(crate) quirks: Quirks,
}

/// Resolves a model ID against the built-in profiles and the environment.
pub(crate) fn resolve(
    id: &ModelId,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Resolved, Error> {
    let provider = id.provider();
    let profile = PROFILES.iter().find(|p| p.id == provider).ok_or_else(|| {
        let known: Vec<_> = PROFILES.iter().map(|p| p.id).collect();
        Error::new(
            ErrorKind::InvalidRequest,
            format!(
                "unknown provider `{provider}` in model id `{id}`; built-in providers: {}",
                known.join(", ")
            ),
        )
    })?;
    let set = |name: &str| env(name).filter(|v| !v.trim().is_empty());
    let base_url = set(profile.base_url_env)
        .or_else(|| profile.base_url.map(str::to_owned))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidRequest,
                format!(
                    "`{provider}` needs a base url: set {}",
                    profile.base_url_env
                ),
            )
            .with_provider(provider)
        })?;
    let key = set(profile.key_env);
    if key.is_none() && profile.key_required {
        return Err(Error::new(
            ErrorKind::Auth,
            format!("missing api key: set {}", profile.key_env),
        )
        .with_provider(provider));
    }
    Ok(Resolved {
        base_url,
        key,
        quirks: (profile.quirks)(),
    })
}

#[cfg(test)]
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
    fn resolves_with_key_and_default_url() {
        let r = resolve(
            &id("deepseek/deepseek-chat"),
            &env(&[("DEEPSEEK_API_KEY", "sk")]),
        )
        .unwrap();
        assert_eq!(r.base_url, "https://api.deepseek.com/v1");
        assert_eq!(r.key.as_deref(), Some("sk"));
        assert_eq!(r.quirks.provider, "deepseek");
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
        assert!(err.to_string().contains("OPENAI_API_KEY"), "{err}");
    }

    #[test]
    fn unknown_provider_lists_the_known_ones() {
        let err = resolve(&id("nope/x"), &env(&[])).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert!(err.to_string().contains("openai, deepseek"), "{err}");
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
        assert_eq!(r.key, None);
    }
}
