//! Built-in profiles, profile files and model-ID resolution.
//!
//! Hides from users: where each built-in provider is reached and how it differs from the protocol's
//! reference implementation (its profile is a TOML file compiled into the crate), how a profile
//! file becomes quirks, and what becomes of a key this version does not know.
//!
//! Reading a profile and resolving an ID are pure: the environment is passed in as a lookup function,
//! so both are testable without touching process state.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        unused_imports,
        reason = "profiles are resolved by `agent::model`, which needs `reqwest` until the transport is public"
    )
)]

use std::collections::BTreeMap;
use std::fmt::Display;

use super::protocols::openai_chat::{
    MaxTokensField, Quirks, SendReasoning, StructuredOutput, UsageInStream,
};
use crate::provider::{Error, ErrorKind, ModelId, StopReason};

/// The profile format this version reads. A file written for another version is refused whole.
const SCHEMA: i64 = 1;

/// The profiles compiled in, in the order an unknown provider lists them.
const BUILT_IN: &[(&str, &str)] = &[
    ("openai", include_str!("../../providers/openai.toml")),
    ("mistral", include_str!("../../providers/mistral.toml")),
    ("hunyuan", include_str!("../../providers/hunyuan.toml")),
    ("deepseek", include_str!("../../providers/deepseek.toml")),
    ("doubao", include_str!("../../providers/doubao.toml")),
    (
        "openrouter",
        include_str!("../../providers/openrouter.toml"),
    ),
    ("qianfan", include_str!("../../providers/qianfan.toml")),
    ("qwen", include_str!("../../providers/qwen.toml")),
    ("moonshot", include_str!("../../providers/moonshot.toml")),
    ("zhipu", include_str!("../../providers/zhipu.toml")),
    (
        "openai-chat",
        include_str!("../../providers/openai-chat.toml"),
    ),
    ("minimax", include_str!("../../providers/minimax.toml")),
    ("xai", include_str!("../../providers/xai.toml")),
];

/// A profile as its file describes it: how to reach a provider, and how it differs from the protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Profile {
    pub(crate) base_url: Option<String>,
    /// The variable that overrides `base_url`, and that stands in for it when there is none.
    pub(crate) base_url_env: Option<String>,
    pub(crate) auth: Auth,
    /// The protocol's quirks. Their `provider` is the profile's `id`: the provider segment of the
    /// model IDs it serves, the `provider_options` namespace it reads and the name on its events.
    pub(crate) quirks: Quirks,
}

/// How a request to the provider proves who sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Auth {
    /// No credential: a local server, or a gateway that is open.
    None,
    /// `Authorization: Bearer <the variable's value>`, when the variable is set.
    Bearer { env: String, required: bool },
}

/// A profile read from its file, and what was left out while reading it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub(crate) profile: Profile,
    /// One line for each key this version does not know. It was left out.
    pub(crate) warnings: Vec<String>,
}

/// Reads a profile from its TOML text.
///
/// What the format cannot carry is an error: a file for another schema version, a key that must be
/// there and is not, a value of the wrong shape. A key this version does not know is left out and
/// reported in [`Parsed::warnings`] — unless it is a quirk marked `required`, which refuses the file,
/// because what it asks for would not be done.
pub(crate) fn parse(text: &str) -> Result<Parsed, Error> {
    let mut root: toml::Table = toml::from_str(text)
        .map_err(|e| malformed(format!("not valid toml: {}", e.to_string().trim_end())))?;
    let mut warnings = Vec::new();

    let schema = match root.remove("schema") {
        Some(toml::Value::Integer(schema)) => schema,
        Some(_) => return Err(malformed("`schema` must be an integer")),
        None => return Err(malformed("`schema` is missing")),
    };
    if schema != SCHEMA {
        return Err(malformed(format!(
            "schema version {schema}: this version reads {SCHEMA}"
        )));
    }
    let id = match root.remove("id") {
        Some(toml::Value::String(id)) => id,
        Some(_) => return Err(malformed("`id` must be a string")),
        None => return Err(malformed("`id` is missing")),
    };
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(malformed(
            "`id` may only contain `a-z`, `0-9` and `-`, as the provider of a model id does",
        ));
    }

    let protocol =
        take_text(&mut root, "protocol")?.ok_or_else(|| bad(&id, "`protocol` is missing"))?;
    if protocol != "openai-chat" {
        return Err(bad(
            &id,
            format!("protocol `{protocol}`: this version reads `openai-chat`"),
        ));
    }
    let base_url = take_text(&mut root, "base_url")?;
    let base_url_env = take_text(&mut root, "base_url_env")?;
    // Read for its shape only: who maintains a profile is for the people reading the file.
    let _ = take_text(&mut root, "maintainer")?;
    let auth = read_auth(&mut root, &id, &mut warnings)?;
    let quirks = match root.remove("quirks") {
        None => Quirks::neutral(&id),
        Some(toml::Value::Table(table)) => read_quirks(table, &id, &mut warnings)?,
        Some(_) => return Err(bad(&id, "`quirks` must be a table")),
    };
    for key in root.keys() {
        warnings.push(format!("profile `{id}`: unknown key `{key}` left out"));
    }
    Ok(Parsed {
        profile: Profile {
            base_url,
            base_url_env,
            auth,
            quirks,
        },
        warnings,
    })
}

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
    let profile = built_in(provider, id)?;
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let base_url = profile
        .base_url_env
        .as_deref()
        .and_then(&set)
        .or(profile.base_url);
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
    let key = match profile.auth {
        Auth::None => None,
        Auth::Bearer { env, required } => {
            let key = set(&env);
            if key.is_none() && required {
                return Err(
                    Error::new(ErrorKind::Auth, format!("missing api key: set {env}"))
                        .with_provider(provider),
                );
            }
            key
        }
    };
    Ok(Resolved {
        base_url,
        key,
        quirks: profile.quirks,
    })
}

/// The built-in profile a model ID's provider names. Its file is read here, on every resolution:
/// each is a few lines.
fn built_in(provider: &str, id: &ModelId) -> Result<Profile, Error> {
    let (_, text) = BUILT_IN
        .iter()
        .find(|(known, _)| *known == provider)
        .ok_or_else(|| {
            let known: Vec<_> = BUILT_IN.iter().map(|(id, _)| *id).collect();
            Error::new(
                ErrorKind::InvalidRequest,
                format!(
                    "unknown provider `{provider}` in model id `{id}`; built-in providers: {}",
                    known.join(", ")
                ),
            )
        })?;
    let parsed = parse(text)?;
    debug_assert!(
        parsed.warnings.is_empty(),
        "a built-in profile carries a key this version does not know"
    );
    Ok(parsed.profile)
}

fn read_auth(root: &mut toml::Table, id: &str, warnings: &mut Vec<String>) -> Result<Auth, Error> {
    let mut table = match root.remove("auth") {
        None => return Ok(Auth::None),
        Some(toml::Value::Table(table)) => table,
        Some(_) => return Err(bad(id, "`auth` must be a table")),
    };
    let scheme = take_text(&mut table, "scheme")
        .map_err(|_| bad(id, "`auth.scheme` must be a string"))?
        .ok_or_else(|| bad(id, "`auth.scheme` is missing"))?;
    let env = take_text(&mut table, "env").map_err(|_| bad(id, "`auth.env` must be a string"))?;
    let required = match table.remove("required") {
        None => true,
        Some(toml::Value::Boolean(required)) => required,
        Some(_) => return Err(bad(id, "`auth.required` must be a boolean")),
    };
    for key in table.keys() {
        warnings.push(format!("profile `{id}`: unknown key `auth.{key}` left out"));
    }
    match (scheme.as_str(), env) {
        ("none", None) => Ok(Auth::None),
        ("none", Some(_)) => Err(bad(
            id,
            "`auth` with scheme `none` sends no key, so it takes no `env`",
        )),
        ("bearer", Some(env)) => Ok(Auth::Bearer { env, required }),
        ("bearer", None) => Err(bad(
            id,
            "`auth` with scheme `bearer` needs `env`, the variable that holds the key",
        )),
        (scheme, _) => Err(bad(
            id,
            format!("`auth.scheme` is `{scheme}`; one of `bearer`, `none`"),
        )),
    }
}

/// The `[quirks]` table, over the protocol's own values.
fn read_quirks(table: toml::Table, id: &str, warnings: &mut Vec<String>) -> Result<Quirks, Error> {
    let mut quirks = Quirks::neutral(id);
    for (key, value) in table {
        let required = marked_required(&value, &key, id)?;
        match key.as_str() {
            "max_tokens_field" => {
                quirks.max_tokens_field = one_of(
                    &value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("max_completion_tokens", MaxTokensField::MaxCompletionTokens),
                        ("max_tokens", MaxTokensField::MaxTokens),
                    ],
                )?;
            }
            "developer_role" => {
                quirks.developer_role = flag(&value_of(value, &key, id)?, &key, id)?;
            }
            "reasoning_field" => {
                quirks.reasoning_field =
                    Some(text(&value_of(value, &key, id)?, &key, id)?.to_owned());
            }
            "usage_in_stream" => {
                quirks.usage_in_stream = one_of(
                    &value_of(value, &key, id)?,
                    &key,
                    id,
                    &[("end", UsageInStream::End), ("none", UsageInStream::None)],
                )?;
            }
            "structured_output" => {
                quirks.structured_output = one_of(
                    &value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("json_schema", StructuredOutput::JsonSchema),
                        ("json_object", StructuredOutput::JsonObject),
                        ("none", StructuredOutput::None),
                    ],
                )?;
            }
            "send_reasoning" => {
                quirks.send_reasoning = one_of(
                    &value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("never", SendReasoning::Never),
                        ("current_turn", SendReasoning::CurrentTurn),
                        ("always", SendReasoning::Always),
                    ],
                )?;
            }
            "finish_reasons" | "error_codes" => {
                read_vocabulary(&mut quirks, &key, value, id)?;
            }
            _ if required => {
                return Err(bad(
                    id,
                    format!("quirk `{key}` is marked required, and this version does not know it"),
                ));
            }
            _ => warnings.push(format!("profile `{id}`: unknown quirk `{key}` left out")),
        }
    }
    // Reasoning can go back only where a field is named for it.
    let sends = match quirks.send_reasoning {
        SendReasoning::Never => None,
        SendReasoning::CurrentTurn => Some("current_turn"),
        SendReasoning::Always => Some("always"),
    };
    if let Some(written) = sends.filter(|_| quirks.reasoning_field.is_none()) {
        return Err(bad(
            id,
            format!(
                "quirk `send_reasoning` is `{written}`, which needs `reasoning_field`, the field the reasoning goes back in"
            ),
        ));
    }
    Ok(quirks)
}

/// The two quirks that are tables of the endpoint's own words: what a finish reason or an error
/// code means here when the protocol has no word for it.
fn read_vocabulary(
    quirks: &mut Quirks,
    key: &str,
    value: toml::Value,
    id: &str,
) -> Result<(), Error> {
    match key {
        "finish_reasons" => {
            quirks.finish_reasons = vocabulary(
                value,
                key,
                id,
                &[
                    ("end_turn", StopReason::EndTurn),
                    ("tool_use", StopReason::ToolUse),
                    ("max_tokens", StopReason::MaxTokens),
                    ("stop_sequence", StopReason::StopSequence),
                    ("content_filter", StopReason::ContentFilter),
                ],
                &[
                    "stop",
                    "tool_calls",
                    "function_call",
                    "length",
                    "content_filter",
                ],
            )?;
        }
        _ => {
            quirks.error_codes = vocabulary(
                value,
                key,
                id,
                &[
                    ("rate_limited", ErrorKind::RateLimited),
                    ("overloaded", ErrorKind::Overloaded),
                    ("auth", ErrorKind::Auth),
                    ("invalid_request", ErrorKind::InvalidRequest),
                    ("context_overflow", ErrorKind::ContextOverflow),
                    ("content_filter", ErrorKind::ContentFilter),
                    ("timeout", ErrorKind::Timeout),
                ],
                SHARED_ERROR_CODES,
            )?;
        }
    }
    Ok(())
}

/// The codes every Chat Completions endpoint's errors are read by; a profile's `error_codes` is
/// for the others.
const SHARED_ERROR_CODES: &[&str] = &[
    "context_length_exceeded",
    "rate_limit_exceeded",
    "insufficient_quota",
    "content_filter",
    "content_policy_violation",
    "server_overloaded",
    "invalid_api_key",
];

/// A quirk that is a table of what the endpoint writes to what it means here: `{ sensitive =
/// "content_filter" }`, in the plain form or as the `value` of a quirk marked `required`. A word
/// the protocol already reads is refused: it would be written for nothing.
fn vocabulary<T: Clone>(
    value: toml::Value,
    key: &str,
    id: &str,
    choices: &[(&str, T)],
    shared: &[&str],
) -> Result<BTreeMap<String, T>, Error> {
    let table = match value {
        toml::Value::Table(table)
            if table.contains_key("value") || table.contains_key("required") =>
        {
            value_of(toml::Value::Table(table), key, id)?
        }
        table @ toml::Value::Table(_) => table,
        _ => return Err(bad(id, format!("quirk `{key}` must be a table"))),
    };
    let Some(table) = table.as_table() else {
        return Err(bad(id, format!("quirk `{key}` must be a table")));
    };
    table
        .iter()
        .map(|(written, meaning)| {
            if shared.contains(&written.as_str()) {
                return Err(bad(
                    id,
                    format!("quirk `{key}.{written}`: the protocol already reads `{written}`"),
                ));
            }
            let meaning = one_of(meaning, &format!("{key}.{written}"), id, choices)?;
            Ok((written.clone(), meaning))
        })
        .collect()
}

/// Whether a quirk's entry is marked `required`: a version that does not know the quirk must then
/// refuse the profile instead of going without it.
fn marked_required(value: &toml::Value, key: &str, id: &str) -> Result<bool, Error> {
    match value.get("required") {
        None => Ok(false),
        Some(toml::Value::Boolean(required)) => Ok(*required),
        Some(_) => Err(bad(
            id,
            format!("quirk `{key}`: `required` must be a boolean"),
        )),
    }
}

/// The value of a quirk's entry: itself, or the `value` of its table.
fn value_of(value: toml::Value, key: &str, id: &str) -> Result<toml::Value, Error> {
    let table = match value {
        toml::Value::Table(table) => table,
        plain => return Ok(plain),
    };
    let other: Vec<String> = table
        .keys()
        .filter(|name| name.as_str() != "value" && name.as_str() != "required")
        .cloned()
        .collect();
    if !other.is_empty() {
        return Err(bad(
            id,
            format!(
                "quirk `{key}`: unknown keys in its table: {}",
                other.join(", ")
            ),
        ));
    }
    table
        .get("value")
        .cloned()
        .ok_or_else(|| bad(id, format!("quirk `{key}` is a table without `value`")))
}

fn text<'a>(value: &'a toml::Value, key: &str, id: &str) -> Result<&'a str, Error> {
    value
        .as_str()
        .ok_or_else(|| bad(id, format!("quirk `{key}` must be a string")))
}

fn flag(value: &toml::Value, key: &str, id: &str) -> Result<bool, Error> {
    value
        .as_bool()
        .ok_or_else(|| bad(id, format!("quirk `{key}` must be a boolean")))
}

fn one_of<T: Clone>(
    value: &toml::Value,
    key: &str,
    id: &str,
    choices: &[(&str, T)],
) -> Result<T, Error> {
    let written = text(value, key, id)?;
    choices
        .iter()
        .find(|(name, _)| *name == written)
        .map(|(_, choice)| choice.clone())
        .ok_or_else(|| {
            let names: Vec<&str> = choices.iter().map(|(name, _)| *name).collect();
            bad(
                id,
                format!("quirk `{key}` is `{written}`; one of {}", names.join(", ")),
            )
        })
}

/// Takes a string key out of a table; `None` when the key is not there.
fn take_text(table: &mut toml::Table, key: &str) -> Result<Option<String>, Error> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(malformed(format!("`{key}` must be a string"))),
    }
}

fn malformed(what: impl Display) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("invalid profile: {what}"),
    )
}

fn bad(id: &str, what: impl Display) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("invalid profile `{id}`: {what}"),
    )
    .with_provider(id)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ai::accumulate::Accumulator;
    use crate::ai::normalize::check_order;
    use crate::ai::protocols::openai_chat::{StreamDecoder, request_body, status_error};
    use crate::provider::{
        Content, JsonSchema, Media, Message, ModelId, Reasoning, Request, Role, StopReason,
        StreamEvent, ToolCall, ToolResult, ToolSpec,
    };
    use proptest::prelude::*;

    /// The example profile of `docs/design/providers.md`, as it stands there.
    const OF_THE_DESIGN: &str = r#"
schema     = 1
id         = "deepseek"
protocol   = "openai-chat"
base_url   = "https://api.deepseek.com/v1"
auth       = { env = "DEEPSEEK_API_KEY", scheme = "bearer" }
maintainer = "@someone"

[quirks]
max_tokens_field    = "max_tokens"        # instead of max_completion_tokens
developer_role      = false               # no developer role; downgrade to system
reasoning_field     = "reasoning_content"
tool_args_streaming = true
parallel_tool_calls = true
usage_in_stream     = "end"               # start | end | none
structured_output   = "json_object"       # json_schema | json_object | none
"#;

    /// A profile that differs in nothing, with `quirks` added to it.
    fn profile(id: &str, quirks: &str) -> String {
        format!(
            "schema = 1\nid = \"{id}\"\nprotocol = \"openai-chat\"\nbase_url = \"https://example.invalid/v1\"\n[quirks]\n{quirks}"
        )
    }

    fn read(text: &str) -> Parsed {
        parse(text).unwrap()
    }

    fn refusal(text: &str) -> Error {
        parse(text).unwrap_err()
    }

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
    fn the_example_of_the_design_document_reads_with_two_warnings() {
        let parsed = read(OF_THE_DESIGN);
        assert_eq!(
            parsed.warnings,
            [
                "profile `deepseek`: unknown quirk `parallel_tool_calls` left out",
                "profile `deepseek`: unknown quirk `tool_args_streaming` left out",
            ]
        );
        let quirks = &parsed.profile.quirks;
        assert_eq!(quirks.provider, "deepseek");
        assert_eq!(quirks.max_tokens_field, MaxTokensField::MaxTokens);
        assert!(!quirks.developer_role);
        assert_eq!(quirks.reasoning_field.as_deref(), Some("reasoning_content"));
        assert_eq!(quirks.usage_in_stream, UsageInStream::End);
        assert_eq!(quirks.structured_output, StructuredOutput::JsonObject);
        assert_eq!(
            parsed.profile.base_url.as_deref(),
            Some("https://api.deepseek.com/v1")
        );
        assert_eq!(parsed.profile.base_url_env, None);
        assert_eq!(
            parsed.profile.auth,
            Auth::Bearer {
                env: "DEEPSEEK_API_KEY".into(),
                required: true
            }
        );
    }

    #[test]
    fn a_profile_that_differs_in_nothing_speaks_the_protocol() {
        let parsed = read(
            "schema = 1\nid = \"gateway\"\nprotocol = \"openai-chat\"\nauth = { scheme = \"none\" }",
        );
        let mut expected = Quirks::openai();
        expected.provider = "gateway".into();
        assert_eq!(parsed.profile.quirks, expected);
        assert_eq!(parsed.profile.auth, Auth::None);
        assert_eq!(parsed.profile.base_url, None);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    }

    #[test]
    fn a_file_for_another_version_is_refused_whole() {
        let err = refusal(&OF_THE_DESIGN.replacen("schema     = 1", "schema     = 2", 1));
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "invalid profile: schema version 2: this version reads 1"
        );
        for (text, message) in [
            ("", "invalid profile: `schema` is missing"),
            (
                "schema = \n",
                "invalid profile: not valid toml: TOML parse error at line 1",
            ),
            ("id = \"x\"\n", "invalid profile: `schema` is missing"),
            ("schema = 1\n", "invalid profile: `id` is missing"),
            (
                "schema = 1\nid = \"x\"\n",
                "invalid profile `x`: `protocol` is missing (provider: x)",
            ),
            (
                "schema = 1\nid = \"x\"\nprotocol = \"anthropic-messages\"\n",
                "invalid profile `x`: protocol `anthropic-messages`: this version reads `openai-chat` (provider: x)",
            ),
            (
                "schema = \"1\"\nid = \"x\"\n",
                "invalid profile: `schema` must be an integer",
            ),
            (
                "schema = 1\nid = 7\n",
                "invalid profile: `id` must be a string",
            ),
            (
                "schema = 1\nid = \"DeepSeek\"\nprotocol = \"openai-chat\"\n",
                "invalid profile: `id` may only contain `a-z`, `0-9` and `-`, as the provider of a model id does",
            ),
            (
                "schema = 1\nid = \"\"\nprotocol = \"openai-chat\"\n",
                "invalid profile: `id` may only contain `a-z`, `0-9` and `-`, as the provider of a model id does",
            ),
            (
                "schema = 1\nid = \"x\"\nprotocol = \"openai-chat\"\nbase_url = 7\n",
                "invalid profile: `base_url` must be a string",
            ),
            (
                "schema = 1\nid = \"x\"\nprotocol = \"openai-chat\"\nquirks = []\n",
                "invalid profile `x`: `quirks` must be a table (provider: x)",
            ),
        ] {
            let err = refusal(text);
            assert_eq!(err.kind(), ErrorKind::InvalidRequest, "{text:?}");
            assert!(
                err.to_string().starts_with(message),
                "{text:?}: {err} != {message}"
            );
        }
    }

    #[test]
    fn an_error_names_the_profile_it_is_about() {
        let err = refusal("schema = 1\nid = \"deepseek\"\nprotocol = \"sprocket\"\n");
        assert_eq!(err.provider(), Some("deepseek"));
        // From the moment the id is read, an error names it.
        let err = refusal("schema = 1\nid = \"no-such-protocol\"\n");
        assert_eq!(err.provider(), Some("no-such-protocol"));
        assert_eq!(refusal("schema = 1\n").provider(), None);
    }

    #[test]
    fn an_unknown_key_is_left_out_and_reported() {
        let parsed = read(&profile(
            "x",
            "max_tokens_field = \"max_tokens\"\nprice_per_token = 0.5\n",
        ));
        assert_eq!(
            parsed.warnings,
            ["profile `x`: unknown quirk `price_per_token` left out"]
        );
        assert_eq!(
            parsed.profile.quirks.max_tokens_field,
            MaxTokensField::MaxTokens
        );

        let parsed = read("schema = 1\nid = \"x\"\nprotocol = \"openai-chat\"\nmodels = [\"a\"]\n");
        assert_eq!(
            parsed.warnings,
            ["profile `x`: unknown key `models` left out"]
        );
    }

    #[test]
    fn an_unknown_quirk_marked_required_refuses_the_profile() {
        for text in [
            profile(
                "x",
                "tool_args_streaming = { value = true, required = true }\n",
            ),
            profile("x", "tool_args_streaming = { required = true }\n"),
        ] {
            let err = refusal(&text);
            assert_eq!(err.kind(), ErrorKind::InvalidRequest);
            assert_eq!(
                err.to_string(),
                "invalid profile `x`: quirk `tool_args_streaming` is marked required, and this version does not know it (provider: x)"
            );
            assert_eq!(err.provider(), Some("x"));
        }
        let parsed = read(&profile(
            "x",
            "tool_args_streaming = { value = true, required = false }\n",
        ));
        assert_eq!(
            parsed.warnings,
            ["profile `x`: unknown quirk `tool_args_streaming` left out"]
        );
    }

    #[test]
    fn a_known_quirk_with_a_value_this_version_does_not_read_is_refused() {
        let marked = read(&profile(
            "x",
            "max_tokens_field = { value = \"max_tokens\", required = true }\n",
        ));
        assert_eq!(
            marked.profile.quirks.max_tokens_field,
            MaxTokensField::MaxTokens
        );
        assert_eq!(marked.warnings, [] as [String; 0]);
        for (quirks, message) in [
            (
                "max_tokens_field = \"max_output_tokens\"\n",
                "quirk `max_tokens_field` is `max_output_tokens`; one of max_completion_tokens, max_tokens",
            ),
            (
                "usage_in_stream = \"start\"\n",
                "quirk `usage_in_stream` is `start`; one of end, none",
            ),
            (
                "structured_output = \"json_mode\"\n",
                "quirk `structured_output` is `json_mode`; one of json_schema, json_object, none",
            ),
            (
                "developer_role = \"yes\"\n",
                "quirk `developer_role` must be a boolean",
            ),
            (
                "reasoning_field = 7\n",
                "quirk `reasoning_field` must be a string",
            ),
            (
                "max_tokens_field = { required = true }\n",
                "quirk `max_tokens_field` is a table without `value`",
            ),
            (
                "max_tokens_field = { value = \"max_tokens\", required = \"yes\" }\n",
                "quirk `max_tokens_field`: `required` must be a boolean",
            ),
            (
                "max_tokens_field = { value = \"max_tokens\", default = true }\n",
                "quirk `max_tokens_field`: unknown keys in its table: default",
            ),
        ] {
            let err = refusal(&profile("x", quirks));
            assert_eq!(
                err.to_string(),
                format!("invalid profile `x`: {message} (provider: x)"),
                "{quirks}"
            );
        }
    }

    #[test]
    fn the_way_a_request_proves_itself() {
        let with =
            |auth: &str| format!("schema = 1\nid = \"x\"\nprotocol = \"openai-chat\"\n{auth}");
        assert_eq!(read(&with("")).profile.auth, Auth::None);
        assert_eq!(
            read(&with("auth = { env = \"X_KEY\", scheme = \"bearer\" }\n"))
                .profile
                .auth,
            Auth::Bearer {
                env: "X_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            read(&with(
                "auth = { env = \"X_KEY\", scheme = \"bearer\", required = false }\n"
            ))
            .profile
            .auth,
            Auth::Bearer {
                env: "X_KEY".into(),
                required: false
            }
        );
        assert_eq!(
            refusal(&with("auth = { scheme = \"none\", env = \"X_KEY\" }\n")).to_string(),
            "invalid profile `x`: `auth` with scheme `none` sends no key, so it takes no `env` (provider: x)"
        );
        for (auth, message) in [
            ("auth = \"bearer\"\n", "`auth` must be a table"),
            ("auth = { env = \"X_KEY\" }\n", "`auth.scheme` is missing"),
            (
                "auth = { scheme = \"bearer\" }\n",
                "`auth` with scheme `bearer` needs `env`, the variable that holds the key",
            ),
            (
                "auth = { env = \"X_KEY\", scheme = \"x-api-key\" }\n",
                "`auth.scheme` is `x-api-key`; one of `bearer`, `none`",
            ),
            (
                "auth = { env = 7, scheme = \"bearer\" }\n",
                "`auth.env` must be a string",
            ),
            (
                "auth = { env = \"X_KEY\", scheme = \"bearer\", required = \"no\" }\n",
                "`auth.required` must be a boolean",
            ),
        ] {
            let err = refusal(&with(auth));
            assert_eq!(
                err.to_string(),
                format!("invalid profile `x`: {message} (provider: x)"),
                "{auth}"
            );
        }
    }

    #[test]
    fn every_built_in_profile_reads_clean() {
        for (id, text) in BUILT_IN {
            let parsed = read(text);
            assert_eq!(parsed.profile.quirks.provider, *id, "{id}");
            assert!(parsed.warnings.is_empty(), "{id}: {:?}", parsed.warnings);
            assert!(
                parsed.profile.base_url.is_some() || parsed.profile.base_url_env.is_some(),
                "{id}"
            );
        }
        let profile_of =
            |id: &str| read(BUILT_IN.iter().find(|(known, _)| *known == id).unwrap().1).profile;
        assert_eq!(profile_of("openai").quirks, Quirks::openai());
        assert_eq!(
            profile_of("openai").base_url.as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            profile_of("openrouter").quirks,
            Quirks {
                provider: "openrouter".into(),
                max_tokens_field: MaxTokensField::MaxTokens,
                developer_role: false,
                reasoning_field: Some("reasoning".into()),
                send_reasoning: SendReasoning::Never,
                usage_in_stream: UsageInStream::End,
                structured_output: StructuredOutput::JsonSchema,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
        assert_eq!(
            profile_of("openai-chat").quirks,
            Quirks {
                provider: "openai-chat".into(),
                max_tokens_field: MaxTokensField::MaxTokens,
                developer_role: false,
                reasoning_field: None,
                send_reasoning: SendReasoning::Never,
                usage_in_stream: UsageInStream::None,
                structured_output: StructuredOutput::None,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
        assert_eq!(
            profile_of("openai-chat").auth,
            Auth::Bearer {
                env: "OPENAI_CHAT_API_KEY".into(),
                required: false
            }
        );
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
        assert!(
            err.to_string()
                .contains("openai, mistral, hunyuan, deepseek"),
            "{err}"
        );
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

    #[test]
    fn every_built_in_provider_needs_its_own_key() {
        for (provider, model, vars) in [
            ("openai", "openai/gpt-5", &[("OPENAI_API_KEY", "sk")][..]),
            (
                "deepseek",
                "deepseek/deepseek-chat",
                &[("DEEPSEEK_API_KEY", "sk")][..],
            ),
            (
                "openrouter",
                "openrouter/meta-llama/llama-4",
                &[("OPENROUTER_API_KEY", "sk")][..],
            ),
        ] {
            let r = resolve(&id(model), &env(vars)).unwrap();
            assert_eq!(r.key.as_deref(), Some("sk"), "{provider}");
            assert_eq!(r.quirks.provider, provider);
            let err = resolve(&id(model), &env(&[])).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::Auth, "{provider}");
            assert_eq!(err.provider(), Some(provider), "{provider}");
        }
    }

    /// A request on which every quirk that reaches a request leaves a trace.
    fn request() -> Request {
        Request::new(id("deepseek/deepseek-chat"))
            .with_system("be brief")
            .with_message(Message::user("hi"))
            .with_max_output_tokens(256)
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })))
    }

    fn body_of(quirks: &str) -> serde_json::Value {
        let parsed = read(&profile("deepseek", quirks));
        request_body(&request(), &parsed.profile.quirks).unwrap()
    }

    fn pretty(value: &serde_json::Value) -> String {
        serde_json::to_string_pretty(value).unwrap()
    }

    #[test]
    fn the_quirk_for_the_output_limit_names_the_field() {
        insta::assert_snapshot!(pretty(&body_of("max_tokens_field = \"max_tokens\"\n")));
        insta::assert_snapshot!(pretty(&body_of(
            "max_tokens_field = \"max_completion_tokens\"\n"
        )));
        insta::assert_snapshot!(pretty(&body_of(
            "max_tokens_field = { value = \"max_tokens\", required = true }\n"
        )));
    }

    #[test]
    fn the_quirk_for_the_system_role_names_the_role() {
        insta::assert_snapshot!(pretty(&body_of("developer_role = true\n")));
        insta::assert_snapshot!(pretty(&body_of("developer_role = false\n")));
    }

    #[test]
    fn the_quirk_for_usage_in_the_stream_asks_or_does_not() {
        insta::assert_snapshot!(pretty(&body_of("usage_in_stream = \"end\"\n")));
        insta::assert_snapshot!(pretty(&body_of("usage_in_stream = \"none\"\n")));
    }

    #[test]
    fn the_quirk_for_structured_output_names_the_format() {
        insta::assert_snapshot!(pretty(&body_of("structured_output = \"json_schema\"\n")));
        insta::assert_snapshot!(pretty(&body_of("structured_output = \"json_object\"\n")));
        let err = request_body(
            &request(),
            &read(&profile("deepseek", "structured_output = \"none\"\n"))
                .profile
                .quirks,
        )
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some("deepseek"));
        assert_eq!(err.model(), Some("deepseek-chat"));
        assert_eq!(
            err.to_string(),
            "`deepseek` does not support structured output (provider: deepseek, model: deepseek-chat)"
        );
    }

    /// The one real recording of a compatible endpoint the references carry: the reasoning of
    /// The profile of ERNIE on Baidu Qianfan `ModelBuilder`, and the bodies written for it. No
    /// reference project carries a recording of Qianfan's, and none states the shape of its
    /// OpenAI-compatible chat stream: the bodies follow the reference of the platform's own API of
    /// version 2, and the test data's README says so.
    const QIANFAN_PROFILE: &str = include_str!("../../providers/qianfan.toml");
    const QIANFAN_TEXT: &str = include_str!("../../testdata/openai_chat/qianfan_text.sse");
    const QIANFAN_REASONING: &str =
        include_str!("../../testdata/openai_chat/qianfan_reasoning.sse");
    const QIANFAN_CACHE: &str = include_str!("../../testdata/openai_chat/qianfan_cache.sse");
    const QIANFAN_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/qianfan_tool_call.sse");
    const QIANFAN_TOOL_CALL_STREAM: &str =
        include_str!("../../testdata/openai_chat/qianfan_tool_call_stream.sse");
    const QIANFAN_PARALLEL: &str =
        include_str!("../../testdata/openai_chat/qianfan_parallel_tool_calls.sse");
    const QIANFAN_LENGTH: &str =
        include_str!("../../testdata/openai_chat/qianfan_finish_length.sse");
    const QIANFAN_FILTER: &str =
        include_str!("../../testdata/openai_chat/qianfan_finish_content_filter.sse");
    const QIANFAN_ERROR_CHUNK: &str =
        include_str!("../../testdata/openai_chat/qianfan_error_chunk.sse");
    const QIANFAN_CUT: &str = include_str!("../../testdata/openai_chat/qianfan_cut.sse");
    const QIANFAN_EMPTY: &str = include_str!("../../testdata/openai_chat/qianfan_empty.sse");

    fn qianfan() -> Quirks {
        read(QIANFAN_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn qianfan_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_qianfan_profile_is_what_the_references_and_the_platform_agree_on() {
        let profile = read(QIANFAN_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://qianfan.baidubce.com/v2")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("QIANFAN_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "QIANFAN_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "qianfan".into(),
                // The reference names `max_tokens` and `max_completion_tokens`, and the latter
                // wins; adk-rust's client speaks the reference implementation's own.
                max_tokens_field: MaxTokensField::MaxCompletionTokens,
                // The roles of a message are `user`, `assistant`, `system` and `tool`.
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                // The request has no field for an assistant message's reasoning.
                send_reasoning: SendReasoning::Never,
                // Usage comes in the last chunk; the others say null.
                usage_in_stream: UsageInStream::End,
                // `response_format` is `json_object`, `json_schema` or `text`.
                structured_output: StructuredOutput::JsonSchema,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_qianfan() {
        // Two turns of tool calls: the reasoning of neither goes back, and the output limit is
        // `max_completion_tokens`. Options of the platform's own go as they are written.
        let req = Request::new(id("qianfan/ernie-5.1"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "qianfan",
                serde_json::json!({ "thinking": { "type": "disabled" }, "reasoning_effort": "high" }),
            );
        let body = request_body(&req, &qianfan()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["max_completion_tokens"], 1024);
        assert_eq!(body["messages"][0]["role"], "system");
        let assistants: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .collect();
        assert_eq!(assistants.len(), 3);
        for message in assistants {
            assert!(
                message.get("reasoning_content").is_none(),
                "the request has no field for it: {message}"
            );
        }
    }

    #[test]
    fn a_plain_request_to_qianfan() {
        let req = Request::new(id("qianfan/ernie-light-dt-1.0"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options(
                "qianfan",
                serde_json::json!({ "thinking": { "type": "enabled" } }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &qianfan()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_qianfan_as_a_url_part() {
        let req = Request::new(id("qianfan/deepseek-v4.1-flash")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        insta::assert_snapshot!(pretty(&request_body(&req, &qianfan()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_go_back_to_qianfan_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("qianfan/ernie-5.1"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                    call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "15°C")),
                    Content::ToolResult(ToolResult::error("call_2", "no clock")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &qianfan()).unwrap()));
    }

    #[test]
    fn structured_output_of_qianfan_is_json_schema() {
        let req = Request::new(id("qianfan/ernie-5.1"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let body = request_body(&req, &qianfan()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["response_format"]["type"], "json_schema");
    }

    #[test]
    fn the_qianfan_text_reply_reads_through_the_profile() {
        let (events, failure) = run(QIANFAN_TEXT, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "9.9 is the larger.");
        assert_eq!(message.meta.provider.as_deref(), Some("qianfan"));
        assert_eq!(message.meta.model.as_deref(), Some("ernie-5.1"));
        // Every chunk says `"usage": null`; only the last chunk has a usage.
        assert_eq!(usages_of(&events), [(23, 0, 0, 9, 0)]);
        assert_eq!(qianfan_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_qianfan_reasoning_reads_through_the_profile() {
        let (events, failure) = run(QIANFAN_REASONING, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "Compare 9.9 and 9.11 by decimals.");
        assert_eq!(text_of(&events, false), "9.9 is larger than 9.11.");
        assert_eq!(
            fold(&events).message().meta.model.as_deref(),
            Some("deepseek-v4-pro")
        );
        // The reasoning tokens are part of the output, as the doc on deep thinking counts them.
        assert_eq!(usages_of(&events), [(31, 0, 0, 544, 446)]);
        assert_eq!(qianfan_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn the_cache_reads_of_qianfan_are_not_input() {
        // `prompt_tokens_details.cached_tokens` is reported for one model of the reference.
        let (events, failure) = run(QIANFAN_CACHE, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "9.9 is the larger.");
        assert_eq!(usages_of(&events), [(13, 159, 0, 5, 0)]);
        assert_eq!(qianfan_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn a_qianfan_tool_call_comes_whole_or_in_pieces() {
        for text in [QIANFAN_TOOL_CALL, QIANFAN_TOOL_CALL_STREAM] {
            let (events, failure) = run(text, &qianfan());
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(
                calls_of(&events),
                [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
            );
            let ids: Vec<String> = fold(&events)
                .message()
                .tool_calls()
                .map(|call| call.id.as_str().to_owned())
                .collect();
            assert_eq!(ids, ["call_1"]);
            assert_eq!(qianfan_stop(&events), Some(StopReason::ToolUse));
            assert_eq!(usages_of(&events), [(61, 0, 0, 14, 0)]);
        }
    }

    #[test]
    fn parallel_tool_calls_of_qianfan_read_apart() {
        let (events, failure) = run(QIANFAN_PARALLEL, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                ("get_weather".into(), serde_json::json!({ "city": "Paris" })),
                ("get_time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        assert_eq!(qianfan_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(74, 0, 0, 26, 0)]);
    }

    #[test]
    fn the_qianfan_stop_reasons_read_as_the_protocols_own() {
        // `length` is the output limit, the thinking included.
        let (events, failure) = run(QIANFAN_LENGTH, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(qianfan_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1024, 0)]);

        // The reference says a reply the filter stops is truncated or replaced with `**`.
        let (events, failure) = run(QIANFAN_FILTER, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "**");
        assert_eq!(qianfan_stop(&events), Some(StopReason::ContentFilter));
    }

    #[test]
    fn an_error_chunk_ends_a_qianfan_stream_with_what_arrived() {
        let (events, failure) = run(QIANFAN_ERROR_CHUNK, &qianfan());
        let err = failure.unwrap();
        // The type of the failure is OpenAI's own, so the core reads it by name.
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.to_string(), "invalid Argument (provider: qianfan)");
        assert_eq!(text_of(&events, false), "Partial an");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    #[test]
    fn a_cut_qianfan_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(QIANFAN_CUT, &qianfan());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "This answer never");
    }

    #[test]
    fn an_empty_qianfan_reply_is_a_reply() {
        let (events, failure) = run(QIANFAN_EMPTY, &qianfan());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(qianfan_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1, 0)]);
    }

    /// What a failure says, one by one.
    fn assert_qianfan_failure(status: u16, body: &str, expected: ErrorKind, message: &str) {
        let err = crate::ai::protocols::openai_chat::status_error(status, body, None, &qianfan());
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.to_string(), message, "{status} {body}");
        assert_eq!(err.provider(), Some("qianfan"));
    }

    /// The status and the body of a failed request, in the shapes of the platform's table of
    /// error codes: the body's `error` carries `code`, `message` and `type`. The core reads
    /// OpenAI's names, so a 400 that says the prompt is too long is an invalid request and an
    /// unsafe field on a 403 is an auth failure; a table of codes on the profile is where that
    /// goes.
    #[test]
    fn qianfan_failures_of_the_request_by_status_and_body() {
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"error":{"code":"malformed_json","message":"Invalid Argument","type":"invalid_request_error"},"id":"as-****xi6mm8"}"#,
                ErrorKind::InvalidRequest,
                "invalid Argument (provider: qianfan)",
            ),
            (
                400,
                r#"{"error":{"code":"tokens_too_long","message":"Prompt tokens too long","type":"invalid_request_error"}}"#,
                ErrorKind::InvalidRequest,
                "prompt tokens too long (provider: qianfan)",
            ),
            (
                400,
                r#"{"error":{"code":"characters_too_long","message":"the max input characters is 114688","type":"invalid_request_error"}}"#,
                ErrorKind::InvalidRequest,
                "the max input characters is 114688 (provider: qianfan)",
            ),
            (
                400,
                r#"{"error":{"code":"image_url_unsafe","message":"the content of image_url.url field is unsafe","type":"unsafe_request"}}"#,
                ErrorKind::InvalidRequest,
                "the content of image_url.url field is unsafe (provider: qianfan)",
            ),
            (
                401,
                r#"{"error":{"code":"invalid_iam_token","message":"IAM Certification failed","type":"invalid_request_error"}}"#,
                ErrorKind::Auth,
                "iAM Certification failed (provider: qianfan)",
            ),
            (
                401,
                r#"{"error":{"code":"invalid_model","message":"The model does not exist or you do not have access to it.","type":"invalid_request_error"}}"#,
                ErrorKind::Auth,
                "the model does not exist or you do not have access to it (provider: qianfan)",
            ),
            (
                403,
                r#"{"error":{"code":"system_unsafe","message":"the content of system field is unsafe","type":"unsafe_request"}}"#,
                ErrorKind::Auth,
                "the content of system field is unsafe (provider: qianfan)",
            ),
            (
                403,
                r#"{"error":{"code":"account_overdue","message":"Access denied due to overdue account","type":"access_denied"}}"#,
                ErrorKind::Auth,
                "access denied due to overdue account (provider: qianfan)",
            ),
            (
                403,
                r#"{"error":{"code":"model_offline","message":"The model is offline","type":"access_denied"}}"#,
                ErrorKind::Auth,
                "the model is offline (provider: qianfan)",
            ),
            (
                405,
                r#"{"error":{"code":"method_not_supported","message":"Only POST requests are accepted","type":"invalid_request_error"}}"#,
                ErrorKind::InvalidRequest,
                "only POST requests are accepted (provider: qianfan)",
            ),
        ] {
            assert_qianfan_failure(status, body, expected, message);
        }
    }

    /// The status and the body of a failure of the service: the limits are a 429, as the
    /// platform's table says.
    #[test]
    fn qianfan_failures_of_the_service_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        for (status, body, expected, message) in [
            (
                429,
                r#"{"error":{"code":"rpm_rate_limit_exceeded","message":"Rate limit reached for RPM","type":"rate_limit_exceeded"}}"#,
                ErrorKind::RateLimited,
                "rate limit reached for RPM (provider: qianfan)",
            ),
            (
                429,
                r#"{"error":{"code":"tpm_rate_limit_exceeded","message":"Rate limit reached for TPM","type":"rate_limit_exceeded"}}"#,
                ErrorKind::RateLimited,
                "rate limit reached for TPM (provider: qianfan)",
            ),
            (
                429,
                r#"{"error":{"code":"coding_plan_hour_quota_exceeded","message":"Coding Plan hour quota has been exceeded","type":"quota_exceeded"}}"#,
                ErrorKind::RateLimited,
                "coding Plan hour quota has been exceeded (provider: qianfan)",
            ),
            (
                500,
                r#"{"error":{"code":"internal_error","message":"Internal error","type":"Internal_error"}}"#,
                ErrorKind::Overloaded,
                "internal error (provider: qianfan)",
            ),
            (
                500,
                r#"{"error":{"code":"dispatch_internal_error","message":"Internal error","type":"Internal_error"}}"#,
                ErrorKind::Overloaded,
                "internal error (provider: qianfan)",
            ),
            (
                503,
                "service unavailable",
                ErrorKind::Overloaded,
                "http status 503 (provider: qianfan)",
            ),
            (
                400,
                "{not json",
                ErrorKind::InvalidRequest,
                "http status 400 (provider: qianfan)",
            ),
        ] {
            assert_qianfan_failure(status, body, expected, message);
        }
        let err = status_error(
            429,
            r#"{"error":{"code":"rpm_rate_limit_exceeded","message":"Rate limit reached for RPM","type":"rate_limit_exceeded"}}"#,
            Some(Duration::from_secs(3)),
            &qianfan(),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_qianfan_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            QIANFAN_TEXT,
            QIANFAN_REASONING,
            QIANFAN_TOOL_CALL,
            QIANFAN_TOOL_CALL_STREAM,
            QIANFAN_PARALLEL,
            QIANFAN_LENGTH,
            QIANFAN_FILTER,
            QIANFAN_CACHE,
            QIANFAN_EMPTY,
        ] {
            let quirks = &qianfan();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let len = text.len();
                for at in [0, 1, 61, len / 2, len - 1] {
                    let mut cut = at;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        qianfan_part_starts_whole(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn qianfan_part_starts_whole(
        whole: &[StreamEvent],
        part: &[StreamEvent],
        reasoning: bool,
    ) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_qianfan_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                QIANFAN_TEXT,
                QIANFAN_REASONING,
                QIANFAN_TOOL_CALL,
                QIANFAN_TOOL_CALL_STREAM,
                QIANFAN_PARALLEL,
                QIANFAN_LENGTH,
                QIANFAN_FILTER,
                QIANFAN_CACHE,
                QIANFAN_ERROR_CHUNK,
                QIANFAN_CUT,
                QIANFAN_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = qianfan();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    /// `deepseek-v4-pro`, as Azure served it. Its provenance is in the test data's README.
    const DEEPSEEK: &str =
        include_str!("../../testdata/openai_chat/deepseek_reasoning.recorded.sse");
    const DEEPSEEK_PROFILE: &str = include_str!("../../providers/deepseek.toml");

    /// Decodes a body as the HTTP shell would, in network chunks of the given sizes.
    fn decode(
        sizes: impl IntoIterator<Item = usize>,
        text: &str,
        quirks: &Quirks,
    ) -> (Vec<StreamEvent>, Option<Error>) {
        let mut decoder = StreamDecoder::new(quirks);
        let mut events = Vec::new();
        let mut failure = None;
        let bytes = text.as_bytes();
        let mut at = 0;
        for size in sizes {
            let end = (at + size).min(bytes.len());
            let (next, items) = decoder.feed(&bytes[at..end]);
            decoder = next;
            at = end;
            keep(items, &mut events, &mut failure);
        }
        keep(decoder.finish(), &mut events, &mut failure);
        (events, failure)
    }

    /// The events of a decoded body, and the error it ended with, if it ended with one.
    fn keep(
        items: Vec<Result<StreamEvent, Error>>,
        events: &mut Vec<StreamEvent>,
        failure: &mut Option<Error>,
    ) {
        for item in items {
            match item {
                Ok(event) => events.push(event),
                Err(err) => {
                    failure.get_or_insert(err);
                }
            }
        }
    }

    fn text_of(events: &[StreamEvent], reasoning: bool) -> String {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::TextDelta { text, .. } if !reasoning => Some(text.as_str()),
                StreamEvent::ReasoningDelta { text, .. } if reasoning => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn count_of(events: &[StreamEvent], reasoning: bool) -> usize {
        events
            .iter()
            .filter(|event| match event {
                StreamEvent::TextDelta { .. } => !reasoning,
                StreamEvent::ReasoningDelta { .. } => reasoning,
                _ => false,
            })
            .count()
    }

    #[test]
    fn the_recorded_deepseek_stream_reads_through_its_profile() {
        let quirks = &read(DEEPSEEK_PROFILE).profile.quirks;
        let (events, failure) = decode([DEEPSEEK.len()], DEEPSEEK, quirks);
        assert!(failure.is_none(), "{failure:?}");
        check_order(&events).unwrap();
        let text = text_of(&events, false);
        assert!(text.starts_with("Exciting news, Knicks fans"), "{text}");
        assert_eq!(count_of(&events, false), 337);
        let reasoning = text_of(&events, true);
        assert!(
            reasoning.starts_with("We need to invent a new holiday"),
            "{reasoning}"
        );
        assert_eq!(count_of(&events, true), 445);
        let usage: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Usage(usage) => Some(usage.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(usage.len(), 1, "{usage:?}");
        assert_eq!((usage[0].input, usage[0].output), (19, 1720));
        assert_eq!(usage[0].reasoning, 0);
        assert_eq!(usage[0].cost, None);
        assert!(
            matches!(
                events.last(),
                Some(StreamEvent::Stop {
                    reason: StopReason::EndTurn,
                    ..
                })
            ),
            "{:?}",
            events.last()
        );
        let StreamEvent::Start { meta } = &events[0] else {
            panic!("the first event is not a start: {:?}", events[0]);
        };
        assert_eq!(meta.provider.as_deref(), Some("deepseek"));
        assert_eq!(meta.model.as_deref(), Some("deepseek-v4-pro"));

        // However the network splits the body, the events are the same.
        let (bytewise, failure) = decode(std::iter::repeat_n(1, DEEPSEEK.len()), DEEPSEEK, quirks);
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(bytewise, events);
    }

    #[test]
    fn the_reasoning_field_is_the_profiles() {
        // Under OpenAI's own quirks the same stream has no reasoning: nothing there says otherwise.
        let (plain, _) = decode([DEEPSEEK.len()], DEEPSEEK, &Quirks::openai());
        assert_eq!(text_of(&plain, true), "");
        let quirks = &read(DEEPSEEK_PROFILE).profile.quirks;
        let (events, _) = decode([DEEPSEEK.len()], DEEPSEEK, quirks);
        assert_eq!(text_of(&plain, false), text_of(&events, false));
    }

    #[test]
    fn stopping_the_recorded_stream_anywhere_leaves_a_prefix() {
        let quirks = &read(DEEPSEEK_PROFILE).profile.quirks;
        let (whole, _) = decode([DEEPSEEK.len()], DEEPSEEK, quirks);
        let text = text_of(&whole, false);
        let len = DEEPSEEK.len();
        for cut in [0, 1, 512, len / 2, len - 2, len - 1] {
            let (events, failure) = decode([cut], &DEEPSEEK[..cut], quirks);
            // A stream cut short ends in a network failure, or nowhere: the cut may fall
            // after the last whole event, which is still handed over when the body ends.
            assert!(
                failure
                    .as_ref()
                    .is_none_or(|e| e.kind() == ErrorKind::Network),
                "cut at {cut}: {failure:?}"
            );
            let part = text_of(&events, false);
            assert!(text.starts_with(&part), "cut at {cut}");
        }
    }

    #[test]
    fn a_request_made_for_another_provider_is_not_touched_by_a_profile() {
        let parsed = read(&profile("deepseek", ""));
        let req = Request::new(id("deepseek/deepseek-chat"))
            .with_message(Message::user("hi"))
            .with_provider_options("deepseek", serde_json::json!({ "top_p": 0.9 }))
            .with_provider_options("openai", serde_json::json!({ "store": true }));
        let body = request_body(&req, &parsed.profile.quirks).unwrap();
        assert_eq!(body["top_p"], serde_json::json!(0.9));
        assert_eq!(body.get("store"), None);
    }
    /// The profile of Doubao on Volcano Ark, and the bodies written for it. No reference project
    /// carries a recording of Doubao's, and none states the shape of Ark's OpenAI-compatible
    /// chat stream: the bodies follow the example of Ark's own doc on streaming and the types of
    /// its official SDK, and the test data's README says so.
    const DOUBAO_PROFILE: &str = include_str!("../../providers/doubao.toml");
    const DOUBAO_TEXT: &str = include_str!("../../testdata/openai_chat/doubao_text.sse");
    const DOUBAO_REASONING: &str = include_str!("../../testdata/openai_chat/doubao_reasoning.sse");
    const DOUBAO_TOOL_CALL: &str = include_str!("../../testdata/openai_chat/doubao_tool_call.sse");
    const DOUBAO_TOOL_CALL_STREAM: &str =
        include_str!("../../testdata/openai_chat/doubao_tool_call_stream.sse");
    const DOUBAO_PARALLEL: &str =
        include_str!("../../testdata/openai_chat/doubao_parallel_tool_calls.sse");
    const DOUBAO_LENGTH: &str = include_str!("../../testdata/openai_chat/doubao_finish_length.sse");
    const DOUBAO_FILTER: &str =
        include_str!("../../testdata/openai_chat/doubao_finish_content_filter.sse");
    const DOUBAO_USAGE_ON_FINISH: &str =
        include_str!("../../testdata/openai_chat/doubao_usage_on_finish.sse");
    const DOUBAO_ERROR_CHUNK: &str =
        include_str!("../../testdata/openai_chat/doubao_error_chunk.sse");
    const DOUBAO_CUT: &str = include_str!("../../testdata/openai_chat/doubao_cut.sse");
    const DOUBAO_EMPTY: &str = include_str!("../../testdata/openai_chat/doubao_empty.sse");

    fn doubao() -> Quirks {
        read(DOUBAO_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn doubao_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_doubao_profile_is_what_the_references_and_ark_agree_on() {
        let profile = read(DOUBAO_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://ark.cn-beijing.volces.com/api/v3")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("ARK_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "ARK_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "doubao".into(),
                // The API's SDK names `max_tokens` alone; adk-rust's client sends it too.
                max_tokens_field: MaxTokensField::MaxTokens,
                // The roles of a message are `system`, `user`, `assistant` and `tool`.
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                // The request has no field for an assistant message's reasoning.
                send_reasoning: SendReasoning::Never,
                // Usage comes in a chunk of its own before `[DONE]`.
                usage_in_stream: UsageInStream::End,
                // The model list recommends `json_schema` for some models only.
                structured_output: StructuredOutput::JsonObject,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_doubao() {
        // Two turns of tool calls: the reasoning of neither goes back, and the output limit is
        // `max_tokens`. Options of Ark's own go as they are written.
        let req = Request::new(id("doubao/doubao-seed-2-1-pro-260915"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "doubao",
                serde_json::json!({ "thinking": { "type": "disabled" }, "reasoning_effort": "low" }),
            );
        let body = request_body(&req, &doubao()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["max_tokens"], 1024);
        let assistants: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .collect();
        assert_eq!(assistants.len(), 3);
        for message in assistants {
            assert!(
                message.get("reasoning_content").is_none(),
                "the request has no field for it: {message}"
            );
        }
    }

    #[test]
    fn a_plain_request_to_doubao() {
        let req = Request::new(id("doubao/doubao-seed-2-0-lite-260428"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options(
                "doubao",
                serde_json::json!({ "thinking": { "type": "disabled" } }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &doubao()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_doubao_as_a_url_part() {
        let req = Request::new(id("doubao/doubao-seed-2-1-lite-260915")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        insta::assert_snapshot!(pretty(&request_body(&req, &doubao()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_go_back_to_doubao_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("doubao/doubao-seed-2-1-pro-260915"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                    call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "15°C")),
                    Content::ToolResult(ToolResult::error("call_2", "no clock")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &doubao()).unwrap()));
    }

    #[test]
    fn structured_output_of_doubao_is_json_object() {
        let req = Request::new(id("doubao/doubao-seed-2-1-pro-260915"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let body = request_body(&req, &doubao()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(
            body["response_format"],
            serde_json::json!({ "type": "json_object" })
        );
    }

    #[test]
    fn the_doubao_text_reply_reads_through_the_profile() {
        let (events, failure) = run(DOUBAO_TEXT, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "常见的十字花科植物包括白菜、甘蓝和油菜。");
        assert_eq!(message.meta.provider.as_deref(), Some("doubao"));
        assert_eq!(
            message.meta.model.as_deref(),
            Some("doubao-seed-2-1-pro-260915")
        );
        // Every chunk says `"usage": null`; only the chunk of `choices: []` has a usage.
        assert_eq!(usages_of(&events), [(23, 0, 0, 9, 0)]);
        assert_eq!(doubao_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_doubao_reasoning_reads_through_the_profile() {
        // The doc's example: chunks of `choices` and `usage` alone, with neither an id nor a
        // model on them.
        let (events, failure) = run(DOUBAO_REASONING, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            text_of(&events, true),
            "正在整理常见植物。先列出常见的，再按科归类。"
        );
        assert_eq!(
            text_of(&events, false),
            "常见的十字花科植物包括白菜、甘蓝和油菜。"
        );
        // Cache reads are `prompt_tokens_details.cached_tokens`: not input. The reasoning tokens
        // are part of the output.
        assert_eq!(usages_of(&events), [(14, 17, 0, 58, 40)]);
        assert_eq!(doubao_stop(&events), Some(StopReason::EndTurn));
        let message = fold(&events).message();
        assert_eq!(message.meta.provider.as_deref(), Some("doubao"));
        assert_eq!(message.meta.model, None);
    }

    #[test]
    fn a_doubao_tool_call_comes_whole_or_in_pieces() {
        for text in [DOUBAO_TOOL_CALL, DOUBAO_TOOL_CALL_STREAM] {
            let (events, failure) = run(text, &doubao());
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(
                calls_of(&events),
                [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
            );
            let ids: Vec<String> = fold(&events)
                .message()
                .tool_calls()
                .map(|call| call.id.as_str().to_owned())
                .collect();
            assert_eq!(ids, ["call_1"]);
            assert_eq!(doubao_stop(&events), Some(StopReason::ToolUse));
            assert_eq!(usages_of(&events), [(61, 0, 0, 14, 0)]);
        }
    }

    #[test]
    fn parallel_tool_calls_of_doubao_read_apart() {
        let (events, failure) = run(DOUBAO_PARALLEL, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                ("get_weather".into(), serde_json::json!({ "city": "Paris" })),
                ("get_time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        assert_eq!(doubao_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(74, 0, 0, 26, 0)]);
    }

    #[test]
    fn the_doubao_stop_reasons_read_as_the_protocols_own() {
        // `length` is the output limit of `max_tokens`, the thinking included.
        let (events, failure) = run(DOUBAO_LENGTH, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(doubao_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1024, 512)]);

        let (events, failure) = run(DOUBAO_FILTER, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(doubao_stop(&events), Some(StopReason::ContentFilter));
    }

    #[test]
    fn the_usage_on_the_chunk_of_the_finish_reason_is_read() {
        // One model of the platform reports usage there, whatever `stream_options` says.
        let (events, failure) = run(DOUBAO_USAGE_ON_FINISH, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "9.9 is the larger.");
        assert_eq!(usages_of(&events), [(12, 0, 0, 5, 0)]);
        assert_eq!(doubao_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn an_error_chunk_ends_a_doubao_stream_with_what_arrived() {
        let (events, failure) = run(DOUBAO_ERROR_CHUNK, &doubao());
        let err = failure.unwrap();
        // Ark's own codes are not among the ones the core reads by name: the error is the
        // provider's, with its message.
        assert_eq!(err.kind(), ErrorKind::Provider);
        assert_eq!(
            err.to_string(),
            "the service is currently unable to handle additional requests due to server overload (provider: doubao)"
        );
        assert_eq!(text_of(&events, false), "Partial an");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    #[test]
    fn a_cut_doubao_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(DOUBAO_CUT, &doubao());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "This answer never");
    }

    #[test]
    fn an_empty_doubao_reply_is_a_reply() {
        let (events, failure) = run(DOUBAO_EMPTY, &doubao());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(doubao_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1, 0)]);
    }

    /// What a failure says, one by one.
    fn assert_doubao_failure(status: u16, body: &str, expected: ErrorKind, message: &str) {
        let err = crate::ai::protocols::openai_chat::status_error(status, body, None, &doubao());
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.to_string(), message, "{status} {body}");
        assert_eq!(err.provider(), Some("doubao"));
    }

    /// The status and the body of a failed request, in the shapes of Ark's table of error codes:
    /// the body's `error` carries `code`, `message` and `type`, as the SDK's own type does. Ark's
    /// codes are not among the ones the core reads by name, so a 400 stays an invalid request
    /// whether it says the context or a filter stopped it; a table of codes on the profile is
    /// where that goes.
    #[test]
    fn doubao_failures_of_the_request_by_status_and_body() {
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"error":{"code":"InvalidParameter","message":"One or more parameters specified in the request are not valid. Request ID: 021740123456789abcdef0123456789","type":"BadRequest","param":null,"request_id":"021740123456789abcdef0123456789"}}"#,
                ErrorKind::InvalidRequest,
                "one or more parameters specified in the request are not valid. Request ID: 021740123456789abcdef0123456789 (provider: doubao)",
            ),
            (
                400,
                r#"{"error":{"code":"InvalidArgumentError.UnknownRole","message":"Unknown the role of message: developer.","type":"BadRequest"}}"#,
                ErrorKind::InvalidRequest,
                "unknown the role of message: developer (provider: doubao)",
            ),
            (
                400,
                r#"{"error":{"code":"OutofContextError","message":"Total tokens of image and text exceed max message tokens.","type":"BadRequest"}}"#,
                ErrorKind::InvalidRequest,
                "total tokens of image and text exceed max message tokens (provider: doubao)",
            ),
            (
                400,
                r#"{"error":{"code":"OutputTextSensitiveContentDetected","message":"The request failed because the output may contain sensitive information.","type":"BadRequest"}}"#,
                ErrorKind::InvalidRequest,
                "the request failed because the output may contain sensitive information (provider: doubao)",
            ),
            (
                401,
                r#"{"error":{"code":"AuthenticationError","message":"The API key or AK/SK in the request is missing or invalid. Request ID: 021740123456789abcdef0123456789","type":"Unauthorized"}}"#,
                ErrorKind::Auth,
                "the API key or AK/SK in the request is missing or invalid. Request ID: 021740123456789abcdef0123456789 (provider: doubao)",
            ),
            (
                403,
                r#"{"error":{"code":"AccountOverdueError","message":"The request failed because your account has an overdue balance.","type":"Forbidden"}}"#,
                ErrorKind::Auth,
                "the request failed because your account has an overdue balance (provider: doubao)",
            ),
            (
                404,
                r#"{"error":{"code":"InvalidEndpointOrModel.NotFound","message":"The model or endpoint ep-2024 does not exist or you do not have access to it.","type":"NotFound"}}"#,
                ErrorKind::InvalidRequest,
                "the model or endpoint ep-2024 does not exist or you do not have access to it (provider: doubao)",
            ),
            (
                408,
                r#"{"error":{"code":"RequestTimeout","message":"Request to service is timeout.","type":"RequestTimeout"}}"#,
                ErrorKind::Timeout,
                "request to service is timeout (provider: doubao)",
            ),
        ] {
            assert_doubao_failure(status, body, expected, message);
        }
    }

    /// The status and the body of a failure of the service. Ark reports an overload as a 429.
    #[test]
    fn doubao_failures_of_the_service_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        for (status, body, expected, message) in [
            // Ark reports an overload as a 429.
            (
                429,
                r#"{"error":{"code":"ServerOverloaded","message":"The service is currently unable to handle additional requests due to server overload.","type":"TooManyRequests"}}"#,
                ErrorKind::RateLimited,
                "the service is currently unable to handle additional requests due to server overload (provider: doubao)",
            ),
            (
                429,
                r#"{"error":{"code":"RateLimitExceeded.EndpointTPMExceeded","message":"The Tokens Per Minute (TPM) limit of the associated endpoint for your account has been exceeded.","type":"TooManyRequests"}}"#,
                ErrorKind::RateLimited,
                "the Tokens Per Minute (TPM) limit of the associated endpoint for your account has been exceeded (provider: doubao)",
            ),
            (
                500,
                r#"{"error":{"code":"InternalServiceError","message":"The service encountered an unexpected internal error. Please retry later.","type":"InternalServerError"}}"#,
                ErrorKind::Overloaded,
                "the service encountered an unexpected internal error. Please retry later (provider: doubao)",
            ),
            (
                500,
                r#"{"error":{"code":"ModelLoading","message":"The request cannot be processed at this time because the model is currently being loaded.","type":"InternalServerError"}}"#,
                ErrorKind::Overloaded,
                "the request cannot be processed at this time because the model is currently being loaded (provider: doubao)",
            ),
            (
                503,
                r#"{"error":{"code":"ServiceConnectionRefused","message":"Service connection refused.","type":"ServiceUnavailable"}}"#,
                ErrorKind::Overloaded,
                "service connection refused (provider: doubao)",
            ),
            (
                502,
                "bad gateway",
                ErrorKind::Overloaded,
                "http status 502 (provider: doubao)",
            ),
            (
                400,
                "{not json",
                ErrorKind::InvalidRequest,
                "http status 400 (provider: doubao)",
            ),
        ] {
            assert_doubao_failure(status, body, expected, message);
        }
        let err = status_error(
            429,
            r#"{"error":{"code":"ServerOverloaded","message":"The service is currently unable to handle additional requests due to server overload.","type":"TooManyRequests"}}"#,
            Some(Duration::from_secs(3)),
            &doubao(),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_doubao_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            DOUBAO_TEXT,
            DOUBAO_REASONING,
            DOUBAO_TOOL_CALL,
            DOUBAO_TOOL_CALL_STREAM,
            DOUBAO_PARALLEL,
            DOUBAO_LENGTH,
            DOUBAO_FILTER,
            DOUBAO_USAGE_ON_FINISH,
            DOUBAO_EMPTY,
        ] {
            let quirks = &doubao();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply. A cut lands on a boundary of a
            // character: the bodies are not all ASCII.
            for reasoning in [false, true] {
                let len = text.len();
                for at in [0, 1, 61, len / 2, len - 1] {
                    let mut cut = at;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        doubao_part_starts_whole(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn doubao_part_starts_whole(
        whole: &[StreamEvent],
        part: &[StreamEvent],
        reasoning: bool,
    ) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_doubao_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                DOUBAO_TEXT,
                DOUBAO_REASONING,
                DOUBAO_TOOL_CALL,
                DOUBAO_TOOL_CALL_STREAM,
                DOUBAO_PARALLEL,
                DOUBAO_LENGTH,
                DOUBAO_FILTER,
                DOUBAO_USAGE_ON_FINISH,
                DOUBAO_ERROR_CHUNK,
                DOUBAO_CUT,
                DOUBAO_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = doubao();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    /// The profile of Qwen on `DashScope`, and the three replies the AI SDK recorded from it.
    const QWEN_PROFILE: &str = include_str!("../../providers/qwen.toml");
    const QWEN_TEXT: &str = include_str!("../../testdata/openai_chat/qwen_text.recorded.sse");
    const QWEN_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/qwen_tool_call.recorded.sse");
    const QWEN_REASONING: &str =
        include_str!("../../testdata/openai_chat/qwen_reasoning.recorded.sse");

    fn qwen() -> Quirks {
        read(QWEN_PROFILE).profile.quirks
    }

    /// Decodes a whole body through the chat core and folds what comes out.
    fn whole(text: &str, quirks: &Quirks) -> Accumulator {
        let (events, failure) = decode([text.len()], text, quirks);
        assert!(failure.is_none(), "{failure:?}");
        check_order(&events).unwrap();
        events.iter().fold(Accumulator::new(), Accumulator::apply)
    }

    #[test]
    fn the_qwen_profile_is_what_the_references_agree_on() {
        let profile = read(QWEN_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("DASHSCOPE_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "DASHSCOPE_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "qwen".into(),
                max_tokens_field: MaxTokensField::MaxTokens,
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                send_reasoning: SendReasoning::CurrentTurn,
                usage_in_stream: UsageInStream::End,
                structured_output: StructuredOutput::JsonObject,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn reasoning_goes_back_only_where_a_field_is_named_for_it() {
        let err = refusal(&profile("x", "send_reasoning = \"current_turn\"\n"));
        assert_eq!(
            err.to_string(),
            "invalid profile `x`: quirk `send_reasoning` is `current_turn`, which needs `reasoning_field`, the field the reasoning goes back in (provider: x)"
        );
        let both = read(&profile(
            "x",
            "send_reasoning = \"current_turn\"\nreasoning_field = \"reasoning\"\n",
        ));
        assert_eq!(
            both.profile.quirks.send_reasoning,
            SendReasoning::CurrentTurn
        );
        // Every turn's reasoning goes back on the same condition.
        let always = refusal(&profile("x", "send_reasoning = \"always\"\n"));
        assert_eq!(
            always.to_string(),
            "invalid profile `x`: quirk `send_reasoning` is `always`, which needs `reasoning_field`, the field the reasoning goes back in (provider: x)"
        );
        let always = read(&profile(
            "x",
            "send_reasoning = \"always\"\nreasoning_field = \"reasoning\"\n",
        ));
        assert_eq!(always.profile.quirks.send_reasoning, SendReasoning::Always);
        assert_eq!(
            refusal(&profile("x", "send_reasoning = \"sometimes\"\n")).to_string(),
            "invalid profile `x`: quirk `send_reasoning` is `sometimes`; one of never, current_turn, always (provider: x)"
        );
    }

    /// Two turns of tool calls. The first is over: a user message follows it. The second is the
    /// current turn: its tool results are in, and the request goes out again.
    fn two_turns_of_tools() -> Request {
        let weather = |city: &str| {
            ToolCall::new(
                format!("call_{city}"),
                "weather",
                serde_json::json!({ "city": city }),
            )
        };
        Request::new(id("qwen/qwen3-max"))
            .with_system("You are a weather assistant")
            .with_message(Message::user("Weather in Paris?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("Paris first")),
                    Content::ToolCall(weather("Paris")),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("call_Paris", "15°C"))],
            ))
            .with_message(Message::user("And in Shanghai?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("look up Shanghai")),
                    Content::ToolCall(weather("Shanghai")),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text(
                    "call_Shanghai",
                    "22°C",
                ))],
            ))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("the answer is in hand")),
                    Content::text("Shanghai is at 22°C."),
                ],
            ))
    }

    #[test]
    fn the_reasoning_of_the_current_turn_goes_back_to_qwen() {
        let body = request_body(&two_turns_of_tools(), &qwen()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        let messages = body["messages"].as_array().unwrap();
        // Each message with a tool call becomes the assistant's message and a `tool` message.
        // The turn a user message closed does not send its reasoning back; the current one does.
        assert_eq!(messages[2].get("reasoning_content"), None);
        assert_eq!(messages[5]["reasoning_content"], "look up Shanghai");
        assert_eq!(messages[7]["reasoning_content"], "the answer is in hand");
    }

    #[test]
    fn where_nothing_goes_back_no_reasoning_is_on_the_wire() {
        let never = Quirks {
            send_reasoning: SendReasoning::Never,
            ..qwen()
        };
        let body = request_body(&two_turns_of_tools(), &never).unwrap();
        insta::assert_snapshot!(pretty(&body));
        let text = body.to_string();
        assert!(!text.contains("reasoning"), "{text}");
    }

    #[test]
    fn reasoning_can_go_back_nowhere_without_a_field() {
        let quirks = Quirks {
            send_reasoning: SendReasoning::CurrentTurn,
            reasoning_field: None,
            ..qwen()
        };
        let err = request_body(&two_turns_of_tools(), &quirks).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "the endpoint takes reasoning back, but no field is named to send it in (provider: qwen, model: qwen3-max)"
        );
    }

    #[test]
    fn the_recorded_qwen_text_reply_reads_through_the_profile() {
        let acc = whole(QWEN_TEXT, &qwen());
        let text = acc.message().text();
        assert!(
            text.starts_with("## The Festival of Shared Stories"),
            "{text}"
        );
        assert!(
            text.ends_with("story matters. We are woven together.\"*"),
            "{}",
            &text[..60]
        );
        assert_eq!((acc.usage().input, acc.usage().output), (18, 779));
        assert_eq!((acc.usage().cache_read, acc.usage().reasoning), (0, 0));
        assert_eq!(acc.usage().cost, None);
        assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
        assert_eq!(acc.message().meta.provider.as_deref(), Some("qwen"));
        assert_eq!(acc.message().meta.model.as_deref(), Some("qwen3-max"));
    }

    #[test]
    fn the_recorded_qwen_tool_call_reads_through_the_profile() {
        let acc = whole(QWEN_TOOL_CALL, &qwen());
        let message = acc.message();
        let calls: Vec<_> = message.tool_calls().collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "weather");
        assert_eq!(calls[0].id.as_str(), "call_eee11723464a4b9eb8cee71d");
        assert_eq!(
            calls[0].args,
            serde_json::json!({ "location": "San Francisco" })
        );
        assert_eq!(message.text(), "");
        assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
        assert_eq!((acc.usage().input, acc.usage().output), (295, 22));

        // However the network splits the body, the events are the same.
        let (events, _) = decode([QWEN_TOOL_CALL.len()], QWEN_TOOL_CALL, &qwen());
        let (bytewise, failure) = decode(
            std::iter::repeat_n(1, QWEN_TOOL_CALL.len()),
            QWEN_TOOL_CALL,
            &qwen(),
        );
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(bytewise, events);
    }

    #[test]
    fn the_recorded_qwen_reasoning_reads_through_the_profile() {
        let acc = whole(QWEN_REASONING, &qwen());
        let message = acc.message();
        let reasoning: String = message
            .content
            .iter()
            .filter_map(|c| match c {
                Content::Reasoning(r) => Some(r.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            reasoning.starts_with("We are asked: \"How many 'r'"),
            "{reasoning}"
        );
        assert!(
            message
                .text()
                .starts_with("The word **\"strawberry\"** contains **3**"),
            "{}",
            message.text()
        );
        assert!(
            message.text().ends_with("**Answer: 3**"),
            "{}",
            message.text()
        );
        assert_eq!((acc.usage().input, acc.usage().output), (24, 1355));
        // Reasoning is inside the output tokens on the wire; the spec counts it in both places.
        assert_eq!(acc.usage().reasoning, 1084);
        assert_eq!(acc.usage().cache_read, 0);
        assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));

        // What goes back to Qwen with the next request is the reasoning it sent.
        let next = Request::new(id("qwen/qwen3-max"))
            .with_message(Message::user("How many r's are in strawberry?"))
            .with_message(message.clone());
        let body = request_body(&next, &qwen()).unwrap();
        let sent = body["messages"][1]["reasoning_content"].as_str().unwrap();
        assert_eq!(sent, reasoning);
    }

    #[test]
    fn stopping_the_recorded_qwen_reasoning_anywhere_leaves_a_prefix() {
        let text = whole(QWEN_REASONING, &qwen()).message().text();
        let len = QWEN_REASONING.len();
        for cut in [0, 1, 1024, len / 2, len - 1] {
            let (events, failure) = decode([cut], &QWEN_REASONING[..cut], &qwen());
            let part = events.iter().fold(Accumulator::new(), Accumulator::apply);
            assert!(text.starts_with(&part.message().text()), "cut at {cut}");
            assert!(
                failure
                    .as_ref()
                    .is_none_or(|e| e.kind() == ErrorKind::Network),
                "cut at {cut}"
            );
        }
    }
    /// The profile of `MiniMax`, and the bodies written for it. No reference project carries a
    /// recording of `MiniMax`, and none states the shape of its OpenAI-compatible chat stream: the
    /// bodies follow the examples of `MiniMax`'s own reference for that API, and the test data's
    /// README says so.
    const MINIMAX_PROFILE: &str = include_str!("../../providers/minimax.toml");
    const MINIMAX_TEXT: &str = include_str!("../../testdata/openai_chat/minimax_text.sse");
    const MINIMAX_REASONING: &str =
        include_str!("../../testdata/openai_chat/minimax_reasoning.sse");
    const MINIMAX_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/minimax_tool_call.sse");
    const MINIMAX_TOOL_CALL_STREAM: &str =
        include_str!("../../testdata/openai_chat/minimax_tool_call_stream.sse");
    const MINIMAX_PARALLEL: &str =
        include_str!("../../testdata/openai_chat/minimax_parallel_tool_calls.sse");
    const MINIMAX_LENGTH: &str =
        include_str!("../../testdata/openai_chat/minimax_finish_length.sse");
    const MINIMAX_FILTER: &str =
        include_str!("../../testdata/openai_chat/minimax_finish_content_filter.sse");
    const MINIMAX_ERROR_CHUNK: &str =
        include_str!("../../testdata/openai_chat/minimax_error_chunk.sse");
    const MINIMAX_CUT: &str = include_str!("../../testdata/openai_chat/minimax_cut.sse");
    const MINIMAX_EMPTY: &str = include_str!("../../testdata/openai_chat/minimax_empty.sse");

    fn minimax() -> Quirks {
        read(MINIMAX_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn minimax_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_minimax_profile_is_what_the_references_and_the_api_agree_on() {
        let profile = read(MINIMAX_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://api.minimax.io/v1")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("MINIMAX_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "MINIMAX_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "minimax".into(),
                // The API's reference names `max_completion_tokens` and calls `max_tokens` legacy;
                // rig sends `max_tokens`, as to every compatible endpoint.
                max_tokens_field: MaxTokensField::MaxCompletionTokens,
                // A `developer` role is not among the API's roles.
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                // The request schema lists no field for an assistant message's reasoning.
                send_reasoning: SendReasoning::Never,
                // Usage comes in the last chunk when `stream_options.include_usage` is set.
                usage_in_stream: UsageInStream::End,
                // `response_format` is not among the request's fields.
                structured_output: StructuredOutput::None,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_minimax() {
        // Two turns of tool calls: the reasoning of neither goes back, and the output limit is
        // `max_completion_tokens`. Options of MiniMax's own go as they are written.
        let req = Request::new(id("minimax/MiniMax-M4"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "minimax",
                serde_json::json!({ "thinking": { "type": "adaptive" }, "reasoning_effort": "high" }),
            );
        let body = request_body(&req, &minimax()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        let assistants: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .collect();
        assert_eq!(assistants.len(), 3);
        for message in assistants {
            assert!(
                message.get("reasoning_content").is_none(),
                "the request schema lists no field for it: {message}"
            );
        }
    }

    #[test]
    fn a_plain_request_to_minimax() {
        let req = Request::new(id("minimax/MiniMax-M3"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options(
                "minimax",
                serde_json::json!({ "thinking": { "type": "disabled" } }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &minimax()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_minimax_as_a_url_part() {
        let req = Request::new(id("minimax/MiniMax-M3.1-Flash")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        insta::assert_snapshot!(pretty(&request_body(&req, &minimax()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_go_back_to_minimax_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("minimax/MiniMax-M4"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                    call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "15°C")),
                    Content::ToolResult(ToolResult::error("call_2", "no clock")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &minimax()).unwrap()));
    }

    #[test]
    fn structured_output_is_refused_for_minimax() {
        let req = Request::new(id("minimax/MiniMax-M4"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let err = request_body(&req, &minimax()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "`minimax` does not support structured output (provider: minimax, model: MiniMax-M4)"
        );
    }

    #[test]
    fn the_minimax_text_reply_reads_through_the_profile() {
        let (events, failure) = run(MINIMAX_TEXT, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "9.9 is the larger.");
        assert_eq!(message.meta.provider.as_deref(), Some("minimax"));
        assert_eq!(message.meta.model.as_deref(), Some("MiniMax-M4"));
        // Every chunk says `"usage": null`; only the last chunk's is read.
        assert_eq!(usages_of(&events), [(12, 0, 0, 5, 0)]);
        assert_eq!(minimax_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_minimax_reasoning_reads_through_the_profile() {
        let (events, failure) = run(MINIMAX_REASONING, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "Compare 9.9 and 9.11 by decimals.");
        assert_eq!(text_of(&events, false), "9.9 is larger than 9.11.");
        // The API reports cache reads in a top-level `cached_tokens`: not input.
        assert_eq!(usages_of(&events), [(13, 159, 0, 312, 0)]);
        assert_eq!(minimax_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn a_minimax_tool_call_comes_whole_or_in_pieces() {
        for text in [MINIMAX_TOOL_CALL, MINIMAX_TOOL_CALL_STREAM] {
            let (events, failure) = run(text, &minimax());
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(
                calls_of(&events),
                [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
            );
            let ids: Vec<String> = fold(&events)
                .message()
                .tool_calls()
                .map(|call| call.id.as_str().to_owned())
                .collect();
            assert_eq!(ids, ["call_1"]);
            assert_eq!(minimax_stop(&events), Some(StopReason::ToolUse));
            assert_eq!(usages_of(&events), [(61, 0, 0, 14, 0)]);
        }
    }

    #[test]
    fn parallel_tool_calls_of_minimax_read_apart() {
        let (events, failure) = run(MINIMAX_PARALLEL, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                ("get_weather".into(), serde_json::json!({ "city": "Paris" })),
                ("get_time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        assert_eq!(minimax_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(74, 0, 0, 26, 0)]);
    }

    #[test]
    fn the_minimax_stop_reasons_read_as_the_protocols_own() {
        // `length` is the output limit of `max_completion_tokens`.
        let (events, failure) = run(MINIMAX_LENGTH, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(minimax_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1024, 0)]);

        let (events, failure) = run(MINIMAX_FILTER, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(minimax_stop(&events), Some(StopReason::ContentFilter));
    }

    #[test]
    fn an_error_chunk_ends_a_minimax_stream_with_what_arrived() {
        let (events, failure) = run(MINIMAX_ERROR_CHUNK, &minimax());
        let err = failure.unwrap();
        assert_eq!(err.kind(), ErrorKind::Overloaded);
        assert_eq!(err.to_string(), "internal server error (provider: minimax)");
        assert_eq!(text_of(&events, false), "Partial an");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    #[test]
    fn a_cut_minimax_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(MINIMAX_CUT, &minimax());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "This answer never");
    }

    #[test]
    fn an_empty_minimax_reply_is_a_reply() {
        let (events, failure) = run(MINIMAX_EMPTY, &minimax());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(minimax_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1, 0)]);
    }

    /// The status and the body of a failure. How `MiniMax` answers a failed chat request over HTTP
    /// is not documented in what the references state; these are the shapes of the compatible
    /// wire, read as they are for every profile.
    #[test]
    fn minimax_failures_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"error":{"message":"`max_completion_tokens` must be positive"}}"#,
                ErrorKind::InvalidRequest,
                "`max_completion_tokens` must be positive (provider: minimax)",
            ),
            (
                400,
                r#"{"error":{"message":"Prompt exceeds the context window","code":"context_length_exceeded"}}"#,
                ErrorKind::ContextOverflow,
                "prompt exceeds the context window (provider: minimax)",
            ),
            (
                401,
                r#"{"error":{"message":"Authentication failed"}}"#,
                ErrorKind::Auth,
                "authentication failed (provider: minimax)",
            ),
            (
                403,
                "not json",
                ErrorKind::Auth,
                "http status 403 (provider: minimax)",
            ),
            (
                429,
                r#"{"error":{"message":"Rate limit triggered"}}"#,
                ErrorKind::RateLimited,
                "rate limit triggered (provider: minimax)",
            ),
            (
                500,
                r#"{"error":{"message":"Internal server error"}}"#,
                ErrorKind::Overloaded,
                "internal server error (provider: minimax)",
            ),
            (
                503,
                "",
                ErrorKind::Overloaded,
                "http status 503 (provider: minimax)",
            ),
            (
                408,
                "",
                ErrorKind::Timeout,
                "http status 408 (provider: minimax)",
            ),
            (
                400,
                "{not json",
                ErrorKind::InvalidRequest,
                "http status 400 (provider: minimax)",
            ),
        ] {
            let err = status_error(status, body, None, &minimax());
            assert_eq!(err.kind(), expected, "{status} {body}");
            assert_eq!(err.to_string(), message, "{status} {body}");
            assert_eq!(err.provider(), Some("minimax"));
        }
        let err = status_error(
            429,
            r#"{"error":{"message":"Rate limit triggered"}}"#,
            Some(Duration::from_secs(3)),
            &minimax(),
        );
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_minimax_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            MINIMAX_TEXT,
            MINIMAX_REASONING,
            MINIMAX_TOOL_CALL,
            MINIMAX_TOOL_CALL_STREAM,
            MINIMAX_PARALLEL,
            MINIMAX_LENGTH,
            MINIMAX_FILTER,
            MINIMAX_EMPTY,
        ] {
            let quirks = &minimax();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let len = text.len();
                for cut in [0, 1, 61, len / 2, len - 1] {
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        whole_text_startswith(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn whole_text_startswith(whole: &[StreamEvent], part: &[StreamEvent], reasoning: bool) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_minimax_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                MINIMAX_TEXT,
                MINIMAX_REASONING,
                MINIMAX_TOOL_CALL,
                MINIMAX_TOOL_CALL_STREAM,
                MINIMAX_PARALLEL,
                MINIMAX_LENGTH,
                MINIMAX_FILTER,
                MINIMAX_ERROR_CHUNK,
                MINIMAX_CUT,
                MINIMAX_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = minimax();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    /// The profile of Kimi on Moonshot, and the bodies the AI SDK wrote for it. No reference
    /// project carries a recording of Moonshot: these are the AI SDK's own fixtures, shaped like
    /// its replies and made to show what is particular about them.
    const MOONSHOT_PROFILE: &str = include_str!("../../providers/moonshot.toml");
    const MOONSHOT_STREAM: &str = include_str!("../../testdata/openai_chat/moonshot_stream.sse");
    const MOONSHOT_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/moonshot_tool_call.sse");
    const MOONSHOT_INDEXLESS: &str =
        include_str!("../../testdata/openai_chat/moonshot_indexless_tool_calls.sse");
    const MOONSHOT_CHOICE_USAGE: &str =
        include_str!("../../testdata/openai_chat/moonshot_choice_usage.sse");
    const MOONSHOT_PRECEDENCE: &str =
        include_str!("../../testdata/openai_chat/moonshot_usage_precedence.sse");
    const MOONSHOT_MALFORMED: &str =
        include_str!("../../testdata/openai_chat/moonshot_malformed_tool_call_index.sse");
    const MOONSHOT_ERROR: &str = include_str!("../../testdata/openai_chat/moonshot_error.sse");

    fn moonshot() -> Quirks {
        read(MOONSHOT_PROFILE).profile.quirks
    }

    #[test]
    fn the_moonshot_profile_is_what_the_references_agree_on() {
        let profile = read(MOONSHOT_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://api.moonshot.ai/v1")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("MOONSHOT_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "MOONSHOT_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "moonshot".into(),
                max_tokens_field: MaxTokensField::MaxTokens,
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                send_reasoning: SendReasoning::CurrentTurn,
                usage_in_stream: UsageInStream::End,
                structured_output: StructuredOutput::JsonObject,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_moonshot() {
        // One turn of tool calls: the reasoning of the call goes back with it, and usage is asked for.
        let req = Request::new(id("moonshot/kimi-k2.5"))
            .with_system("You are a weather assistant")
            .with_message(Message::user("Weather in Paris?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("look up Paris")),
                    Content::ToolCall(ToolCall::new(
                        "call_paris",
                        "weather",
                        serde_json::json!({ "city": "Paris" }),
                    )),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("call_paris", "15°C"))],
            ))
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options("moonshot", serde_json::json!({ "temperature": 0.3 }));
        insta::assert_snapshot!(pretty(&request_body(&req, &moonshot()).unwrap()));
    }

    /// Decodes a whole body through the chat core and hands back what came out, error included.
    /// A body that reads through comes out in the order the spec asks for.
    fn run(text: &str, quirks: &Quirks) -> (Vec<StreamEvent>, Option<Error>) {
        let (events, failure) = decode([text.len()], text, quirks);
        if failure.is_none() {
            check_order(&events).unwrap();
        }
        (events, failure)
    }

    fn fold(events: &[StreamEvent]) -> Accumulator {
        events.iter().fold(Accumulator::new(), Accumulator::apply)
    }

    /// The calls of a reply: their names and their arguments, in order.
    fn calls_of(events: &[StreamEvent]) -> Vec<(String, serde_json::Value)> {
        let message = fold(events).message();
        message
            .tool_calls()
            .map(|call| (call.name.clone(), call.args.clone()))
            .collect()
    }

    fn usages_of(events: &[StreamEvent]) -> Vec<(u64, u64, u64, u64, u64)> {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Usage(usage) => Some((
                    usage.input,
                    usage.cache_read,
                    usage.cache_write,
                    usage.output,
                    usage.reasoning,
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_moonshot_stream_with_reasoning_reads_through_the_profile() {
        let (events, failure) = run(MOONSHOT_STREAM, &moonshot());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        let reasoning: String = message
            .content
            .iter()
            .filter_map(|c| match c {
                Content::Reasoning(r) => Some(r.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(reasoning, "Thinking aloud. ");
        assert_eq!(message.text(), "Hello!");
        assert_eq!(message.meta.provider.as_deref(), Some("moonshot"));
        assert_eq!(message.meta.model.as_deref(), Some("kimi-k3"));
        assert_eq!(
            usages_of(&events),
            [(9, 0, 0, 12, 7)],
            "reasoning is inside the output tokens"
        );
        assert_eq!(fold(&events).stop_reason(), Some(&StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_moonshot_tool_call_reads_through_the_profile() {
        let (events, failure) = run(MOONSHOT_TOOL_CALL, &moonshot());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
        );
        assert_eq!(fold(&events).stop_reason(), Some(&StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(30, 0, 0, 12, 0)]);
    }

    #[test]
    fn tool_calls_without_an_index_are_told_apart_by_their_place() {
        let (events, failure) = run(MOONSHOT_INDEXLESS, &moonshot());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                (
                    "weather".into(),
                    serde_json::json!({ "location": "San Francisco" })
                ),
                ("time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        let ids: Vec<String> = fold(&events)
            .message()
            .tool_calls()
            .map(|call| call.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["weather_0", "time_1"]);
        assert_eq!(fold(&events).stop_reason(), Some(&StopReason::ToolUse));
        // The usage comes on the choice and then again on the chunk, the same both times. Both
        // are reported; the last one is the final one.
        assert_eq!(usages_of(&events), [(61, 0, 0, 25, 0), (61, 0, 0, 25, 0)]);
    }

    #[test]
    fn usage_that_comes_on_the_choice_is_read() {
        let (events, failure) = run(MOONSHOT_CHOICE_USAGE, &moonshot());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(usages_of(&events), [(12, 0, 0, 5, 1)]);
        assert_eq!(fold(&events).stop_reason(), Some(&StopReason::EndTurn));
    }

    #[test]
    fn the_usage_of_the_chunk_wins_over_the_usage_of_the_choice() {
        let (events, failure) = run(MOONSHOT_PRECEDENCE, &moonshot());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            usages_of(&events),
            [(12, 0, 0, 5, 0), (99, 0, 0, 33, 0)],
            "usage never decreases; the last one is the final one"
        );
        let acc = fold(&events);
        assert_eq!((acc.usage().input, acc.usage().output), (99, 33));
    }

    #[test]
    fn a_tool_call_index_that_is_not_a_number_fails_the_stream() {
        let (events, failure) = run(MOONSHOT_MALFORMED, &moonshot());
        let err = failure.unwrap();
        assert_eq!(err.kind(), ErrorKind::Decode);
        assert_eq!(err.provider(), Some("moonshot"));
        assert_eq!(
            err.to_string(),
            "invalid tool call index `not-a-number` (provider: moonshot)"
        );
        assert_eq!(calls_of(&events), [] as [(String, serde_json::Value); 0]);
    }

    #[test]
    fn an_error_object_as_the_whole_stream_is_an_error_of_moonshot() {
        let (events, failure) = run(MOONSHOT_ERROR, &moonshot());
        let err = failure.unwrap();
        assert_eq!(err.kind(), ErrorKind::Overloaded);
        assert_eq!(err.provider(), Some("moonshot"));
        assert_eq!(
            err.to_string(),
            "internal server error (provider: moonshot)"
        );
        assert!(events.is_empty(), "{events:?}");
    }

    #[test]
    fn the_moonshot_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            MOONSHOT_STREAM,
            MOONSHOT_TOOL_CALL,
            MOONSHOT_INDEXLESS,
            MOONSHOT_CHOICE_USAGE,
            MOONSHOT_PRECEDENCE,
        ] {
            let quirks = &moonshot();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            let text_of_whole = text_of(&whole, false);
            let len = text.len();
            for cut in [0, 1, 61, len / 2, len - 1] {
                let (part, failure) = decode([cut], &text[..cut], quirks);
                assert!(
                    text_of_whole.starts_with(&text_of(&part, false)),
                    "{} bytes, cut at {cut}",
                    text.len()
                );
                assert!(
                    failure
                        .as_ref()
                        .is_none_or(|e| e.kind() == ErrorKind::Network),
                    "{} bytes, cut at {cut}: {failure:?}",
                    text.len()
                );
            }
        }
    }

    /// What a body reads to, in network chunks of the given sizes: the events, and the kind of the
    /// error it ended with if it ended with one.
    fn read_at(
        sizes: impl IntoIterator<Item = usize>,
        text: &str,
        quirks: &Quirks,
    ) -> (Vec<StreamEvent>, Option<ErrorKind>) {
        let (events, failure) = decode(sizes, text, quirks);
        (events, failure.map(|err| err.kind()))
    }

    /// The profile of Hunyuan on `TokenHub`, and the bodies written for it. The AI SDK's Tencent
    /// provider speaks to the endpoint as to any OpenAI-compatible one and tests it with a stub of
    /// a reply alone; no reference carries a recording of it. The bodies follow the reference of
    /// the platform's own API, and the test data's README says so.
    const HUNYUAN_PROFILE: &str = include_str!("../../providers/hunyuan.toml");
    const HUNYUAN_TEXT: &str = include_str!("../../testdata/openai_chat/hunyuan_text.sse");
    const HUNYUAN_REASONING: &str =
        include_str!("../../testdata/openai_chat/hunyuan_reasoning.sse");
    const HUNYUAN_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/hunyuan_tool_call.sse");
    const HUNYUAN_TOOL_CALL_STREAM: &str =
        include_str!("../../testdata/openai_chat/hunyuan_tool_call_stream.sse");
    const HUNYUAN_PARALLEL: &str =
        include_str!("../../testdata/openai_chat/hunyuan_parallel_tool_calls.sse");
    const HUNYUAN_LENGTH: &str =
        include_str!("../../testdata/openai_chat/hunyuan_finish_length.sse");
    const HUNYUAN_FILTER: &str =
        include_str!("../../testdata/openai_chat/hunyuan_finish_content_filter.sse");
    const HUNYUAN_ERROR_CHUNK: &str =
        include_str!("../../testdata/openai_chat/hunyuan_error_frame.sse");
    const HUNYUAN_CUT: &str = include_str!("../../testdata/openai_chat/hunyuan_cut.sse");
    const HUNYUAN_EMPTY: &str = include_str!("../../testdata/openai_chat/hunyuan_empty.sse");

    fn hunyuan() -> Quirks {
        read(HUNYUAN_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn hunyuan_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_hunyuan_profile_is_what_the_references_and_the_platform_agree_on() {
        let profile = read(HUNYUAN_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://tokenhub-intl.tencentcloudmaas.com/v1")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("HUNYUAN_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "TENCENT_TOKENHUB_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "hunyuan".into(),
                // The reference names `max_tokens` and `max_completion_tokens`, and gives the
                // latter priority.
                max_tokens_field: MaxTokensField::MaxCompletionTokens,
                // The roles of a message are `system`, `user`, `assistant` and `tool`.
                developer_role: false,
                reasoning_field: Some("reasoning_content".into()),
                // The reference asks that an assistant message's reasoning go back as it came.
                send_reasoning: SendReasoning::CurrentTurn,
                // Usage comes in the last chunk; the others say null.
                usage_in_stream: UsageInStream::End,
                // `response_format` is `text`, `json_object` or `json_schema`.
                structured_output: StructuredOutput::JsonSchema,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_hunyuan() {
        // Two turns of tool calls: the reasoning of the current turn goes back, as the reference
        // asks, and the output limit is `max_completion_tokens`. The options are the ones the AI
        // SDK's test sends: `reasoning_effort`, and a `thinking` it forwards as it is written.
        let req = Request::new(id("hunyuan/hy4"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "hunyuan",
                serde_json::json!({ "reasoning_effort": "high", "thinking": { "type": "enabled" } }),
            );
        let body = request_body(&req, &hunyuan()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["max_completion_tokens"], 1024);
        assert_eq!(body["messages"][0]["role"], "system");
        // Each message with a tool call becomes the assistant's message and a `tool` message.
        // The turn a user message closed does not send its reasoning back; the current one does.
        assert_eq!(body["messages"][2].get("reasoning_content"), None);
        assert_eq!(body["messages"][5]["reasoning_content"], "look up Shanghai");
        assert_eq!(
            body["messages"][7]["reasoning_content"],
            "the answer is in hand"
        );
    }

    #[test]
    fn a_plain_request_to_hunyuan() {
        let req = Request::new(id("hunyuan/hy3"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options(
                "hunyuan",
                serde_json::json!({ "thinking": { "type": "disabled" } }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &hunyuan()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_hunyuan_as_a_url_part() {
        let req = Request::new(id("hunyuan/hy4-flash")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        insta::assert_snapshot!(pretty(&request_body(&req, &hunyuan()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_go_back_to_hunyuan_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("hunyuan/hy4"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                    call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "15°C")),
                    Content::ToolResult(ToolResult::error("call_2", "no clock")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &hunyuan()).unwrap()));
    }

    #[test]
    fn structured_output_of_hunyuan_is_json_schema() {
        let req = Request::new(id("hunyuan/hy4"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let body = request_body(&req, &hunyuan()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["response_format"]["type"], "json_schema");
    }

    #[test]
    fn the_hunyuan_text_reply_reads_through_the_profile() {
        let (events, failure) = run(HUNYUAN_TEXT, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "9.9 is the larger.");
        assert_eq!(message.meta.provider.as_deref(), Some("hunyuan"));
        assert_eq!(message.meta.model.as_deref(), Some("hy4"));
        // Every chunk says `"usage": null`; only the last chunk has a usage.
        assert_eq!(usages_of(&events), [(23, 0, 0, 9, 0)]);
        assert_eq!(hunyuan_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_hunyuan_reasoning_reads_through_the_profile() {
        let (events, failure) = run(HUNYUAN_REASONING, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "Compare 9.9 and 9.11 by decimals.");
        assert_eq!(text_of(&events, false), "9.9 is larger than 9.11.");
        // The usage of the guide's example: 221 of output with 175 reasoning tokens, and 32 of
        // the 48 prompt tokens read from the cache, which the platform reports in a field of
        // OpenAI's and in one of its own.
        assert_eq!(usages_of(&events), [(16, 32, 0, 221, 175)]);
        assert_eq!(hunyuan_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn a_hunyuan_tool_call_comes_whole_or_in_pieces() {
        for text in [HUNYUAN_TOOL_CALL, HUNYUAN_TOOL_CALL_STREAM] {
            let (events, failure) = run(text, &hunyuan());
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(
                calls_of(&events),
                [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
            );
            let ids: Vec<String> = fold(&events)
                .message()
                .tool_calls()
                .map(|call| call.id.as_str().to_owned())
                .collect();
            assert_eq!(ids, ["call_0123456789abcdef"]);
            assert_eq!(hunyuan_stop(&events), Some(StopReason::ToolUse));
            assert_eq!(usages_of(&events), [(61, 0, 0, 14, 0)]);
        }
    }

    #[test]
    fn parallel_tool_calls_of_hunyuan_read_apart() {
        let (events, failure) = run(HUNYUAN_PARALLEL, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                ("get_weather".into(), serde_json::json!({ "city": "Paris" })),
                ("get_time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        assert_eq!(hunyuan_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(74, 0, 0, 26, 0)]);
    }

    #[test]
    fn the_hunyuan_stop_reasons_read_as_the_protocols_own() {
        let (events, failure) = run(HUNYUAN_LENGTH, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(hunyuan_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1024, 0)]);

        let (events, failure) = run(HUNYUAN_FILTER, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer begins and");
        assert_eq!(hunyuan_stop(&events), Some(StopReason::ContentFilter));
    }

    #[test]
    fn an_error_frame_ends_a_hunyuan_stream_with_what_arrived() {
        let (events, failure) = run(HUNYUAN_ERROR_CHUNK, &hunyuan());
        let err = failure.unwrap();
        // The platform's types of failure are its own, so the core knows the error by its
        // status alone — and a frame of a stream has none.
        assert_eq!(err.kind(), ErrorKind::Provider);
        assert_eq!(
            err.to_string(),
            "the model is at capacity. Please retry later (provider: hunyuan)"
        );
        assert_eq!(text_of(&events, false), "Partial an");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    #[test]
    fn a_cut_hunyuan_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(HUNYUAN_CUT, &hunyuan());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "This answer never");
    }

    #[test]
    fn an_empty_hunyuan_reply_is_a_reply() {
        let (events, failure) = run(HUNYUAN_EMPTY, &hunyuan());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(hunyuan_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1, 0)]);
    }

    /// What a failure says, one by one.
    fn assert_hunyuan_failure(status: u16, body: &str, expected: ErrorKind, message: &str) {
        let err = crate::ai::protocols::openai_chat::status_error(status, body, None, &hunyuan());
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.to_string(), message, "{status} {body}");
        assert_eq!(err.provider(), Some("hunyuan"));
    }

    /// The status and the body of a failed request, in the shape of the platform's error: `code`
    /// is six digits whose first three are the status, and `type` is `gateway_error` for what the
    /// gateway stops and `invalid_request_error` for what the handler refuses. The core reads
    /// OpenAI's names alone, so an input too long is an invalid request, a content filtered is the
    /// provider's error and a quota spent on a 402 is too; a table of codes on the profile is
    /// where that goes.
    #[test]
    fn hunyuan_failures_of_the_request_by_status_and_body() {
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"error":{"message":"Parameter `messages` must be a non-empty array.","message_zh":"参数 messages 必须是非空数组","code":"400002","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "parameter `messages` must be a non-empty array (provider: hunyuan)",
            ),
            (
                400,
                r#"{"error":{"message":"temperature must be [0.0, 2.0]","message_zh":"temperature 必须在 [0.0, 2.0] 之间","code":"400001","type":"invalid_request_error","source":"client","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "temperature must be [0.0, 2.0] (provider: hunyuan)",
            ),
            (
                400,
                r#"{"error":{"message":"The input tokens exceed the model context limit.","message_zh":"输入 token 超出模型上下文长度","code":"400003","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "the input tokens exceed the model context limit (provider: hunyuan)",
            ),
            (
                400,
                r#"{"error":{"message":"The model `gpt-9-turbo` does not exist.","message_zh":"模型 gpt-9-turbo 不存在","code":"400004","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "the model `gpt-9-turbo` does not exist (provider: hunyuan)",
            ),
            (
                400,
                r#"{"error":{"message":"The model does not support the response_format json_schema.","message_zh":"模型不支持 response_format json_schema","code":"400006","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "the model does not support the response_format json_schema (provider: hunyuan)",
            ),
            (
                401,
                r#"{"error":{"message":"The API key is invalid.","message_zh":"API Key 无效","code":"401002","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Auth,
                "the API key is invalid (provider: hunyuan)",
            ),
            (
                401,
                r#"{"error":{"message":"The API key has expired.","message_zh":"API Key 已过期","code":"401003","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Auth,
                "the API key has expired (provider: hunyuan)",
            ),
            (
                402,
                r#"{"error":{"message":"No free trial quota left; enable postpaid in the console.","message_zh":"免费额度已用完","code":"401007","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Provider,
                "no free trial quota left; enable postpaid in the console (provider: hunyuan)",
            ),
            (
                402,
                r#"{"error":{"message":"The account is overdue.","message_zh":"账户已欠费","code":"403004","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Provider,
                "the account is overdue (provider: hunyuan)",
            ),
            (
                403,
                r#"{"error":{"message":"The API key cannot access the model hy4.","message_zh":"API Key 无权访问该模型","code":"403002","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Auth,
                "the API key cannot access the model hy4 (provider: hunyuan)",
            ),
            (
                413,
                r#"{"error":{"message":"The request body is too large.","message_zh":"请求体过大","code":"413001","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::InvalidRequest,
                "the request body is too large (provider: hunyuan)",
            ),
            (
                451,
                r#"{"error":{"message":"The content triggered a security policy.","message_zh":"内容触发安全策略","code":"451001","type":"gateway_error","request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Provider,
                "the content triggered a security policy (provider: hunyuan)",
            ),
        ] {
            assert_hunyuan_failure(status, body, expected, message);
        }
    }

    /// The status and the body of a failure of the service: the limits and an upstream at
    /// capacity are a 429, as the platform's table says, and the `code` may come as a number.
    #[test]
    fn hunyuan_failures_of_the_service_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        for (status, body, expected, message) in [
            (
                429,
                r#"{"error":{"message":"Rate limit reached for the model hy4: 60 RPM.","message_zh":"达到模型限流","code":429001,"request_id":"req-16c2ae01"}}"#,
                ErrorKind::RateLimited,
                "rate limit reached for the model hy4: 60 RPM (provider: hunyuan)",
            ),
            (
                429,
                r#"{"error":{"message":"Rate limit reached for TPM.","message_zh":"达到 TPM 限流","code":"429003","type":"gateway_error","request_id":"req-16c2ae01"}}"#,
                ErrorKind::RateLimited,
                "rate limit reached for TPM (provider: hunyuan)",
            ),
            (
                429,
                r#"{"error":{"message":"The model is at capacity. Please retry later.","message_zh":"模型繁忙","code":"429006","type":"upstream_error","source":"upstream","request_id":"req-16c2ae01"}}"#,
                ErrorKind::RateLimited,
                "the model is at capacity. Please retry later (provider: hunyuan)",
            ),
            (
                500,
                r#"{"error":{"message":"Internal error.","message_zh":"内部错误","code":"500001","type":"gateway_error","request_id":"req-16c2ae01"}}"#,
                ErrorKind::Overloaded,
                "internal error (provider: hunyuan)",
            ),
            (
                502,
                r#"{"error":{"message":"The upstream service is unreachable.","message_zh":"上游服务不可达","code":"502001","type":"upstream_error","source":"upstream","upstream_status":502,"request_id":"req-7d2c4a11"}}"#,
                ErrorKind::Overloaded,
                "the upstream service is unreachable (provider: hunyuan)",
            ),
            (
                504,
                r#"{"error":{"message":"The upstream timed out.","message_zh":"上游超时","code":"504001","type":"upstream_error","source":"upstream","request_id":"req-16c2ae01"}}"#,
                ErrorKind::Overloaded,
                "the upstream timed out (provider: hunyuan)",
            ),
            (
                503,
                "service unavailable",
                ErrorKind::Overloaded,
                "http status 503 (provider: hunyuan)",
            ),
        ] {
            assert_hunyuan_failure(status, body, expected, message);
        }
        let err = status_error(
            429,
            r#"{"error":{"message":"Rate limit reached for the model hy4: 60 RPM.","message_zh":"达到模型限流","code":429001,"request_id":"req-16c2ae01"}}"#,
            Some(Duration::from_secs(3)),
            &hunyuan(),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_hunyuan_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            HUNYUAN_TEXT,
            HUNYUAN_REASONING,
            HUNYUAN_TOOL_CALL,
            HUNYUAN_TOOL_CALL_STREAM,
            HUNYUAN_PARALLEL,
            HUNYUAN_LENGTH,
            HUNYUAN_FILTER,
            HUNYUAN_EMPTY,
        ] {
            let quirks = &hunyuan();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let len = text.len();
                for at in [0, 1, 61, len / 2, len - 1] {
                    let mut cut = at;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        hunyuan_part_starts_whole(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn hunyuan_part_starts_whole(
        whole: &[StreamEvent],
        part: &[StreamEvent],
        reasoning: bool,
    ) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_hunyuan_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                HUNYUAN_TEXT,
                HUNYUAN_REASONING,
                HUNYUAN_TOOL_CALL,
                HUNYUAN_TOOL_CALL_STREAM,
                HUNYUAN_PARALLEL,
                HUNYUAN_LENGTH,
                HUNYUAN_FILTER,
                HUNYUAN_ERROR_CHUNK,
                HUNYUAN_CUT,
                HUNYUAN_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = hunyuan();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    /// The profile of Mistral, and the bodies recorded of it. rig carries recordings of the real
    /// endpoint (32 cassettes, MIT) and the AI SDK of recorded chunks; the official client's types
    /// say what the request and the finish reasons are. The test data's README says which is which.
    const MISTRAL_PROFILE: &str = include_str!("../../providers/mistral.toml");
    const MISTRAL_TEXT: &str = include_str!("../../testdata/openai_chat/mistral_text.recorded.sse");
    const MISTRAL_CACHE: &str =
        include_str!("../../testdata/openai_chat/mistral_cache.recorded.sse");
    const MISTRAL_TOOL_CALLS: &str =
        include_str!("../../testdata/openai_chat/mistral_tool_calls.recorded.sse");
    const MISTRAL_TOOL_CALL_UNICODE: &str =
        include_str!("../../testdata/openai_chat/mistral_tool_call_unicode.recorded.sse");
    const MISTRAL_TOOL_CALL_PIECES: &str =
        include_str!("../../testdata/openai_chat/mistral_incremental_tool_call.recorded.sse");
    const MISTRAL_REASONING: &str =
        include_str!("../../testdata/openai_chat/mistral_reasoning.recorded.sse");
    const MISTRAL_LENGTH: &str =
        include_str!("../../testdata/openai_chat/mistral_length.recorded.sse");
    const MISTRAL_TRUNCATED_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/mistral_truncated_tool_call.recorded.sse");
    const MISTRAL_JSON_THEN_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/mistral_json_then_tool_call.recorded.sse");
    const MISTRAL_AUDIO_USAGE: &str =
        include_str!("../../testdata/openai_chat/mistral_audio_usage.recorded.sse");
    const MISTRAL_USAGE_DETAILS: &str =
        include_str!("../../testdata/openai_chat/mistral_usage_details.sse");
    const MISTRAL_MODEL_LENGTH: &str =
        include_str!("../../testdata/openai_chat/mistral_finish_model_length.sse");
    const MISTRAL_ERROR_FINISH: &str =
        include_str!("../../testdata/openai_chat/mistral_finish_error.sse");
    const MISTRAL_CUT: &str = include_str!("../../testdata/openai_chat/mistral_cut.sse");
    const MISTRAL_EMPTY: &str = include_str!("../../testdata/openai_chat/mistral_empty.sse");

    fn mistral() -> Quirks {
        read(MISTRAL_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn mistral_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_mistral_profile_is_what_the_references_agree_on() {
        let profile = read(MISTRAL_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://api.mistral.ai/v1")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("MISTRAL_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "MISTRAL_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "mistral".into(),
                // The official client's request type knows `max_tokens` alone.
                max_tokens_field: MaxTokensField::MaxTokens,
                // The roles of a message are `system`, `user`, `assistant` and `tool`.
                developer_role: false,
                // The reasoning of its reasoning models comes as `thinking` parts of `content`,
                // which the core reads by shape: no field is named.
                reasoning_field: None,
                // Nothing of a reasoning goes back in a field; the AI SDK sends it back as parts
                // (the first open question of the pull request).
                send_reasoning: SendReasoning::Never,
                // rig's recordings, the AI SDK and the official client's types agree: the last
                // chunk carries the usage unasked, and the request has no `stream_options`.
                usage_in_stream: UsageInStream::None,
                // `response_format` is `text`, `json_object` or `json_schema`.
                structured_output: StructuredOutput::JsonSchema,
                // `model_length` is Mistral's own; its `error` stays as written.
                finish_reasons: BTreeMap::from([(
                    "model_length".to_owned(),
                    StopReason::MaxTokens
                )]),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_mistral() {
        // Two turns of tool calls. The output limit is `max_tokens`, and the stream asks for no
        // usage: the last chunk carries it. The options are the ones the references record and
        // document: `reasoning_effort`, `safe_prompt`, `random_seed` and `prompt_cache_key`.
        let req = Request::new(id("mistral/mistral-small-latest"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "mistral",
                serde_json::json!({
                    "reasoning_effort": "high",
                    "safe_prompt": true,
                    "random_seed": 7,
                    "prompt_cache_key": "weather-1"
                }),
            );
        let body = request_body(&req, &mistral()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["max_tokens"], 1024);
        assert_eq!(body.get("max_completion_tokens"), None);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body.get("stream_options"), None);
        // A tool is OpenAI's shape, as rig's recordings send it.
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "weather");
        // The reasoning of the turns goes back in no field.
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m.get("reasoning_content").is_none())
        );
    }

    #[test]
    fn a_plain_request_to_mistral() {
        let req = Request::new(id("mistral/mistral-large-latest"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options("mistral", serde_json::json!({ "reasoning_effort": "none" }));
        insta::assert_snapshot!(pretty(&request_body(&req, &mistral()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_mistral_as_a_url_part() {
        // rig's recordings send an image as `image_url` and the URL inside it, as here.
        let req = Request::new(id("mistral/mistral-small-latest")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        let body = request_body(&req, &mistral()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        // The text of the message comes first, the image after it.
        assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
    }

    #[test]
    fn parallel_tool_calls_go_back_to_mistral_in_order() {
        // Each message with tool calls becomes the assistant's message, with `tool_calls` and no
        // content, and a `tool` message per result: the shape of rig's recordings.
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("mistral/mistral-small-latest"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call(
                        "25I0btFeP",
                        "weather",
                        serde_json::json!({ "city": "Paris" }),
                    ),
                    call(
                        "F3E2DhcYk",
                        "get_time",
                        serde_json::json!({ "zone": "UTC" }),
                    ),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("25I0btFeP", "15°C")),
                    Content::ToolResult(ToolResult::error("F3E2DhcYk", "no clock")),
                ],
            ));
        let body = request_body(&req, &mistral()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "25I0btFeP");
        assert_eq!(body["messages"][2]["tool_call_id"], "25I0btFeP");
        assert_eq!(body["messages"][3]["tool_call_id"], "F3E2DhcYk");
    }

    #[test]
    fn structured_output_of_mistral_is_json_schema() {
        let req = Request::new(id("mistral/mistral-small-latest"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let body = request_body(&req, &mistral()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["response_format"]["type"], "json_schema");
    }

    #[test]
    fn the_mistral_text_reply_reads_through_the_profile() {
        // rig's recording: two deltas of text, then the chunk that says `stop` and carries the
        // usage. Mistral's own `p` field is left alone.
        let (events, failure) = run(MISTRAL_TEXT, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "cache probe ready");
        assert_eq!(message.meta.provider.as_deref(), Some("mistral"));
        assert_eq!(message.meta.model.as_deref(), Some("mistral-large-latest"));
        assert_eq!(
            message.meta.response_id.as_deref(),
            Some("86fdadeb7da147cfa4650139ff2d0faf")
        );
        assert_eq!(usages_of(&events), [(1783, 0, 0, 4, 0)]);
        assert_eq!(mistral_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_mistral_prompt_cache_reads_out_of_the_input() {
        // The second request of rig's probe: 1,664 of the 1,783 prompt tokens came from the cache.
        let (events, failure) = run(MISTRAL_CACHE, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "cache probe ready");
        assert_eq!(usages_of(&events), [(119, 1664, 0, 4, 0)]);
    }

    #[test]
    fn the_mistral_tool_calls_come_whole_and_told_apart_by_their_index() {
        // rig's recording: two calls of one function arrive whole in the same delta, told apart by
        // their index and their id, and the usage is in the chunk that ends the reply.
        let (events, failure) = run(MISTRAL_TOOL_CALLS, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                (
                    "lookup_record".into(),
                    serde_json::json!({ "record": "alpha" })
                ),
                (
                    "lookup_record".into(),
                    serde_json::json!({ "record": "beta" })
                )
            ]
        );
        let ids: Vec<String> = fold(&events)
            .message()
            .tool_calls()
            .map(|call| call.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["25I0btFeP", "F3E2DhcYk"]);
        assert_eq!(text_of(&events, false), "");
        assert_eq!(mistral_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(224, 0, 0, 21, 0)]);

        let (events, failure) = run(MISTRAL_TOOL_CALL_UNICODE, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [(
                "record_payload".into(),
                serde_json::json!({ "label": "café 東京", "values": [3, 5, 8], "meta": { "active": true } })
            )]
        );
        assert_eq!(mistral_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(27, 144, 0, 35, 0)]);
    }

    #[test]
    fn a_mistral_tool_call_in_pieces() {
        // The AI SDK's recording of a model Mistral serves: the call opens with its id, its name
        // and no arguments, and the arguments come in the next chunk by the call's index.
        let (events, failure) = run(MISTRAL_TOOL_CALL_PIECES, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [(
                "webSearchTool".into(),
                serde_json::json!({ "query": "current Berlin weather" })
            )]
        );
        let ids: Vec<String> = fold(&events)
            .message()
            .tool_calls()
            .map(|call| call.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["chatcmpl-tool-9f149c74c42f265b"]);
        assert_eq!(message_model(&events).as_deref(), Some("zai-glm-5-2"));
        assert_eq!(mistral_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(43, 128, 0, 14, 0)]);
    }

    #[test]
    fn the_mistral_reasoning_reads_through_the_profile() {
        // The AI SDK's recording of a Magistral model: the reasoning in `thinking` parts of
        // `content`, then the text in a `text` part. The usage counts both in the output.
        let (events, failure) = run(MISTRAL_REASONING, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            text_of(&events, true),
            "The user is asking for 2+2. This is basic arithmetic. 2+2=4."
        );
        assert_eq!(text_of(&events, false), "2 + 2 = 4");
        assert_eq!(
            message_model(&events).as_deref(),
            Some("magistral-medium-2507")
        );
        // Reasoning first, text after: two blocks, in that order.
        let kinds: Vec<(u32, bool)> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ReasoningDelta { index, .. } => Some((*index, true)),
                StreamEvent::TextDelta { index, .. } => Some((*index, false)),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, [(0, true), (0, true), (1, false)]);
        assert_eq!(usages_of(&events), [(10, 0, 0, 46, 0)]);
        assert_eq!(mistral_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn the_mistral_stop_reasons_read() {
        // `length` and `model_length` are a stop at a limit; `error` has no word here and stays
        // as written.
        let (events, failure) = run(MISTRAL_LENGTH, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "Here");
        assert_eq!(mistral_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(18, 0, 0, 1, 0)]);

        let (events, failure) = run(MISTRAL_MODEL_LENGTH, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer goes on and");
        assert_eq!(mistral_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(4096, 0, 0, 32, 0)]);

        let (events, failure) = run(MISTRAL_ERROR_FINISH, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer be");
        assert_eq!(
            mistral_stop(&events),
            Some(StopReason::Unknown("error".into()))
        );
        assert_eq!(usages_of(&events), [(9, 0, 0, 3, 0)]);
    }

    #[test]
    fn a_truncated_mistral_tool_call_stops_at_the_limit() {
        // rig's recording: the output limit cut the call after its name, before any argument.
        let (events, failure) = run(MISTRAL_TRUNCATED_TOOL_CALL, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        // No argument arrived, so the call has none.
        let calls: Vec<(String, String, String)> = {
            let message = fold(&events).message();
            message
                .tool_calls()
                .map(|call| {
                    (
                        call.name.clone(),
                        call.id.as_str().to_owned(),
                        call.args.to_string(),
                    )
                })
                .collect()
        };
        assert_eq!(
            calls,
            [(
                "file_report".to_owned(),
                "28MDcpEFf".to_owned(),
                "{}".to_owned()
            )]
        );
        assert_eq!(mistral_stop(&events), Some(StopReason::MaxTokens));
        assert_eq!(usages_of(&events), [(125, 0, 0, 4, 0)]);
    }

    #[test]
    fn a_mistral_reply_with_json_and_a_tool_call_reads_both() {
        // rig's recording of JSON mode: the object in three pieces of text, then a call in the
        // chunk that says `tool_calls` and carries the usage.
        let (events, failure) = run(MISTRAL_JSON_THEN_TOOL_CALL, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "{\"total\": 42}");
        assert_eq!(
            calls_of(&events),
            [("add".into(), serde_json::json!({ "x": 20, "y": 22 }))]
        );
        assert_eq!(mistral_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(88, 0, 0, 25, 0)]);
    }

    #[test]
    fn the_mistral_usage_reads_its_details() {
        // rig's recording of an audio prompt: the cache reads are in `prompt_tokens_details`, and
        // the seconds of audio are Mistral's own, left alone.
        let (events, failure) = run(MISTRAL_AUDIO_USAGE, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            text_of(&events, false),
            "The sun was setting slowly, casting long shadows across the empty field."
        );
        assert_eq!(usages_of(&events), [(2, 9, 0, 15, 0)]);
        assert_eq!(mistral_stop(&events), Some(StopReason::EndTurn));

        // The AI SDK's usage fixture: an intermediate usage on the first chunk, and a last one
        // with the reasoning tokens in `completion_tokens_details`.
        let (events, failure) = run(MISTRAL_USAGE_DETAILS, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "OK");
        assert_eq!(usages_of(&events), [(1, 0, 0, 1, 0), (20, 0, 0, 2, 1)]);
        let folded = fold(&events);
        let usage = folded.usage();
        assert_eq!(
            (usage.input, usage.cache_read, usage.output, usage.reasoning),
            (20, 0, 2, 1)
        );
    }

    #[test]
    fn an_empty_mistral_reply_is_a_reply() {
        let (events, failure) = run(MISTRAL_EMPTY, &mistral());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(mistral_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(12, 0, 0, 0, 0)]);
    }

    #[test]
    fn a_cut_mistral_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(MISTRAL_CUT, &mistral());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "cache probe ready");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    /// The model of a reply, as its first chunk names it.
    fn message_model(events: &[StreamEvent]) -> Option<String> {
        fold(events).message().meta.model.clone()
    }

    /// What a failure says, one by one.
    fn assert_mistral_failure(status: u16, body: &str, expected: ErrorKind, message: &str) {
        let err = crate::ai::protocols::openai_chat::status_error(status, body, None, &mistral());
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.to_string(), message, "{status} {body}");
        assert_eq!(err.provider(), Some("mistral"));
    }

    /// The status and the body of a failed request, in the shape rig recorded: the error object
    /// is the body itself, with `object: "error"`, a `type` of Mistral's own and a numeric `code`
    /// as a string. The core reads OpenAI's names, so the status says what a failure is, and the
    /// body what it says.
    #[test]
    fn mistral_failures_of_the_request_by_status_and_body() {
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"code":"1500","message":"Invalid model: definitely-not-a-model","object":"error","param":null,"raw_status_code":400,"type":"invalid_model"}"#,
                ErrorKind::InvalidRequest,
                "invalid model: definitely-not-a-model (provider: mistral)",
            ),
            (
                400,
                r#"{"code":"3210","message":"Too many inputs in request, split into more batches.","object":"error","param":null,"raw_status_code":400,"type":"invalid_request_prompt"}"#,
                ErrorKind::InvalidRequest,
                "too many inputs in request, split into more batches (provider: mistral)",
            ),
            (
                400,
                r#"{"code":"3051","message":"Logprobs are not enabled for this model","object":"error","param":null,"raw_status_code":400,"type":"invalid_request_invalid_args"}"#,
                ErrorKind::InvalidRequest,
                "logprobs are not enabled for this model (provider: mistral)",
            ),
            // A key that is not one: Mistral answers `detail`, and the status alone says it.
            (
                401,
                r#"{"detail":"Invalid API Key"}"#,
                ErrorKind::Auth,
                "http status 401 (provider: mistral)",
            ),
        ] {
            assert_mistral_failure(status, body, expected, message);
        }
    }

    /// The status and the body of a failure of the service. None was recorded, so the bodies are
    /// written in the shape of the recorded ones, with a type the core does not read: the status
    /// alone says what they are.
    #[test]
    fn mistral_failures_of_the_service_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        let shape = |code: &str, message: &str, kind: &str| {
            format!(
                r#"{{"code":"{code}","message":"{message}","object":"error","param":null,"raw_status_code":{code},"type":"{kind}"}}"#
            )
        };
        for (status, body, expected, message) in [
            (
                429u16,
                shape(
                    "4290",
                    "The service is busy. Please try again later.",
                    "service_busy",
                ),
                ErrorKind::RateLimited,
                "the service is busy. Please try again later (provider: mistral)",
            ),
            (
                500,
                shape("5000", "Internal server error.", "internal_error"),
                ErrorKind::Overloaded,
                "internal server error (provider: mistral)",
            ),
            (
                503,
                shape("5030", "Service unavailable.", "service_unavailable"),
                ErrorKind::Overloaded,
                "service unavailable (provider: mistral)",
            ),
            (
                404,
                String::from(r#"{"object":"list","message":"not an error"}"#),
                ErrorKind::InvalidRequest,
                "http status 404 (provider: mistral)",
            ),
        ] {
            assert_mistral_failure(status, &body, expected, message);
        }
        let err = status_error(
            429,
            &shape(
                "4290",
                "The service is busy. Please try again later.",
                "service_busy",
            ),
            Some(Duration::from_secs(3)),
            &mistral(),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_mistral_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            MISTRAL_TEXT,
            MISTRAL_CACHE,
            MISTRAL_TOOL_CALLS,
            MISTRAL_TOOL_CALL_UNICODE,
            MISTRAL_TOOL_CALL_PIECES,
            MISTRAL_REASONING,
            MISTRAL_LENGTH,
            MISTRAL_TRUNCATED_TOOL_CALL,
            MISTRAL_JSON_THEN_TOOL_CALL,
            MISTRAL_AUDIO_USAGE,
            MISTRAL_USAGE_DETAILS,
            MISTRAL_MODEL_LENGTH,
            MISTRAL_ERROR_FINISH,
            MISTRAL_EMPTY,
        ] {
            let quirks = &mistral();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let len = text.len();
                for at in [0, 1, 61, len / 2, len - 1] {
                    let mut cut = at;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        mistral_part_starts_whole(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn mistral_part_starts_whole(
        whole: &[StreamEvent],
        part: &[StreamEvent],
        reasoning: bool,
    ) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_mistral_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                MISTRAL_TEXT,
                MISTRAL_CACHE,
                MISTRAL_TOOL_CALLS,
                MISTRAL_TOOL_CALL_UNICODE,
                MISTRAL_TOOL_CALL_PIECES,
                MISTRAL_REASONING,
                MISTRAL_LENGTH,
                MISTRAL_TRUNCATED_TOOL_CALL,
                MISTRAL_JSON_THEN_TOOL_CALL,
                MISTRAL_AUDIO_USAGE,
                MISTRAL_USAGE_DETAILS,
                MISTRAL_MODEL_LENGTH,
                MISTRAL_ERROR_FINISH,
                MISTRAL_CUT,
                MISTRAL_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = mistral();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_moonshot_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                MOONSHOT_STREAM,
                MOONSHOT_TOOL_CALL,
                MOONSHOT_INDEXLESS,
                MOONSHOT_CHOICE_USAGE,
                MOONSHOT_PRECEDENCE,
                MOONSHOT_MALFORMED,
                MOONSHOT_ERROR,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = moonshot();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }

    /// The profile of Zhipu, and the bodies written for it. No reference project carries a
    /// recording of Zhipu's replies: the bodies were written from what pi, rig and aisdk say of
    /// its wire, and the test data's README says which says what.
    const ZHIPU_PROFILE: &str = include_str!("../../providers/zhipu.toml");
    const ZHIPU_TEXT: &str = include_str!("../../testdata/openai_chat/zhipu_text.sse");
    const ZHIPU_REASONING: &str = include_str!("../../testdata/openai_chat/zhipu_reasoning.sse");
    const ZHIPU_TOOL_CALL: &str = include_str!("../../testdata/openai_chat/zhipu_tool_call.sse");
    const ZHIPU_TOOL_CALL_STREAM: &str =
        include_str!("../../testdata/openai_chat/zhipu_tool_call_stream.sse");
    const ZHIPU_PARALLEL: &str =
        include_str!("../../testdata/openai_chat/zhipu_parallel_tool_calls.sse");
    const ZHIPU_SENSITIVE: &str =
        include_str!("../../testdata/openai_chat/zhipu_finish_sensitive.sse");
    const ZHIPU_CONTEXT_WINDOW: &str =
        include_str!("../../testdata/openai_chat/zhipu_finish_context_window.sse");
    const ZHIPU_NETWORK_ERROR: &str =
        include_str!("../../testdata/openai_chat/zhipu_finish_network_error.sse");
    const ZHIPU_ERROR_CHUNK: &str =
        include_str!("../../testdata/openai_chat/zhipu_error_chunk.sse");
    const ZHIPU_CUT: &str = include_str!("../../testdata/openai_chat/zhipu_cut.sse");
    const ZHIPU_EMPTY: &str = include_str!("../../testdata/openai_chat/zhipu_empty.sse");
    const ZHIPU_ERROR_BODY: &str = include_str!("../../testdata/openai_chat/zhipu_error_1261.json");

    fn zhipu() -> Quirks {
        read(ZHIPU_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn stop_of(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_zhipu_profile_is_what_the_references_agree_on() {
        let profile = read(ZHIPU_PROFILE).profile;
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://open.bigmodel.cn/api/paas/v4")
        );
        assert_eq!(profile.base_url_env.as_deref(), Some("ZHIPU_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "ZHIPU_API_KEY".into(),
                required: true
            }
        );
        let quirks = profile.quirks;
        assert_eq!(quirks.provider, "zhipu");
        assert_eq!(quirks.max_tokens_field, MaxTokensField::MaxTokens);
        assert!(!quirks.developer_role);
        assert_eq!(quirks.reasoning_field.as_deref(), Some("reasoning_content"));
        assert_eq!(quirks.send_reasoning, SendReasoning::Always);
        assert_eq!(quirks.usage_in_stream, UsageInStream::End);
        assert_eq!(quirks.structured_output, StructuredOutput::JsonObject);
        assert_eq!(
            quirks.finish_reasons,
            BTreeMap::from([
                (
                    "model_context_window_exceeded".to_owned(),
                    StopReason::MaxTokens
                ),
                ("sensitive".to_owned(), StopReason::ContentFilter),
            ])
        );
        assert_eq!(
            quirks.error_codes,
            BTreeMap::from([("1261".to_owned(), ErrorKind::ContextOverflow)])
        );
    }

    /// The two vocabulary quirks are tables of the endpoint's word to one of ours, plain or as
    /// the `value` of a quirk marked required. A word the protocol already reads is refused, and
    /// so is a meaning this version does not have.
    #[test]
    fn a_vocabulary_says_what_the_endpoints_own_words_mean() {
        let both = read(&profile(
            "x",
            "finish_reasons = { eos = \"end_turn\" }\nerror_codes = { value = { 1261 = \"context_overflow\" }, required = true }\n",
        ));
        assert_eq!(both.warnings, [] as [String; 0]);
        assert_eq!(
            both.profile.quirks.finish_reasons["eos"],
            StopReason::EndTurn
        );
        assert_eq!(
            both.profile.quirks.error_codes["1261"],
            ErrorKind::ContextOverflow
        );
        for (written, message) in [
            (
                "finish_reasons = \"sensitive\"\n",
                "quirk `finish_reasons` must be a table",
            ),
            (
                "finish_reasons = { sensitive = \"filtered\" }\n",
                "quirk `finish_reasons.sensitive` is `filtered`; one of end_turn, tool_use, max_tokens, stop_sequence, content_filter",
            ),
            (
                "finish_reasons = { sensitive = 1 }\n",
                "quirk `finish_reasons.sensitive` must be a string",
            ),
            (
                "finish_reasons = { stop = \"end_turn\" }\n",
                "quirk `finish_reasons.stop`: the protocol already reads `stop`",
            ),
            (
                "error_codes = { \"1261\" = \"quota\" }\n",
                "quirk `error_codes.1261` is `quota`; one of rate_limited, overloaded, auth, invalid_request, context_overflow, content_filter, timeout",
            ),
            (
                "error_codes = { context_length_exceeded = \"context_overflow\" }\n",
                "quirk `error_codes.context_length_exceeded`: the protocol already reads `context_length_exceeded`",
            ),
            (
                "finish_reasons = { required = true }\n",
                "quirk `finish_reasons` is a table without `value`",
            ),
        ] {
            let err = refusal(&profile("x", written));
            assert_eq!(
                err.to_string(),
                format!("invalid profile `x`: {message} (provider: x)"),
                "{written}"
            );
        }
    }

    #[test]
    fn a_request_to_zhipu() {
        // Two turns of tool calls. The reasoning of both goes back: Zhipu reads what it sent.
        let req = Request::new(id("zhipu/glm-5.4"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            // Options of Zhipu's own go as they are written.
            .with_provider_options(
                "zhipu",
                serde_json::json!({
                    "thinking": { "type": "enabled", "clear_thinking": false },
                    "tool_stream": true
                }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &zhipu()).unwrap()));
    }

    #[test]
    fn a_plain_request_to_zhipu() {
        let req = Request::new(id("zhipu/glm-5.4"))
            .with_message(Message::user("Weather in Paris?"))
            .with_max_output_tokens(256)
            .with_provider_options(
                "zhipu",
                serde_json::json!({ "thinking": { "type": "disabled" }, "top_p": 0.9 }),
            );
        insta::assert_snapshot!(pretty(&request_body(&req, &zhipu()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_zhipu_as_a_url_part() {
        let req = Request::new(id("zhipu/glm-5.3-flash")).with_message(
            Message::user("What is in this picture?").with(Content::Image(Media::url(
                "image/png",
                "https://example.com/a.png",
            ))),
        );
        insta::assert_snapshot!(pretty(&request_body(&req, &zhipu()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_go_back_to_zhipu_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("zhipu/glm-5.4"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                    call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "15°C")),
                    Content::ToolResult(ToolResult::error("call_2", "no clock")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &zhipu()).unwrap()));
    }

    /// What the assistant messages carry as reasoning, in order.
    fn reasoning_of(req: &Request, quirks: &Quirks) -> Vec<String> {
        let body = request_body(req, quirks).unwrap();
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .map(|message| {
                message["reasoning_content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn the_reasoning_of_a_closed_turn_goes_back_too() {
        let turns = Request::new(id("zhipu/glm-5.4")).with_messages(two_turns_of_tools().messages);
        // pi and rig send the reasoning of every assistant message that has some.
        assert_eq!(
            reasoning_of(&turns, &zhipu()),
            ["Paris first", "look up Shanghai", "the answer is in hand"]
        );
        // The other value of the quirk keeps the closed turn's out, as it does for Qwen.
        let current = Quirks {
            send_reasoning: SendReasoning::CurrentTurn,
            ..zhipu()
        };
        assert_eq!(
            reasoning_of(&turns, &current),
            ["", "look up Shanghai", "the answer is in hand"]
        );
    }

    #[test]
    fn the_zhipu_text_reply_reads_through_the_profile() {
        let (events, failure) = run(ZHIPU_TEXT, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "Hello from GLM");
        assert_eq!(message.meta.provider.as_deref(), Some("zhipu"));
        assert_eq!(message.meta.model.as_deref(), Some("glm-5.4"));
        assert_eq!(usages_of(&events), [(12, 0, 0, 5, 0)]);
        assert_eq!(stop_of(&events), Some(StopReason::EndTurn));
        assert_eq!(fold(&events).usage().cost, None);
    }

    #[test]
    fn the_zhipu_reasoning_reads_through_the_profile() {
        let (events, failure) = run(ZHIPU_REASONING, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "The user greets me. Reply briefly.");
        assert_eq!(text_of(&events, false), "Hi!");
        // Cache reads are not input; reasoning is inside the output.
        assert_eq!(usages_of(&events), [(12, 8, 0, 15, 12)]);
        assert_eq!(stop_of(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn a_tool_call_comes_whole_or_in_pieces() {
        // Without `tool_stream` the call is whole, with its finish reason; with it, in pieces.
        for text in [ZHIPU_TOOL_CALL, ZHIPU_TOOL_CALL_STREAM] {
            let (events, failure) = run(text, &zhipu());
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(
                calls_of(&events),
                [("get_weather".into(), serde_json::json!({ "city": "Paris" }))]
            );
            let ids: Vec<String> = fold(&events)
                .message()
                .tool_calls()
                .map(|call| call.id.as_str().to_owned())
                .collect();
            assert_eq!(ids, ["call_1"]);
            assert_eq!(stop_of(&events), Some(StopReason::ToolUse));
            assert_eq!(usages_of(&events), [(30, 0, 0, 12, 0)]);
        }
    }

    #[test]
    fn parallel_tool_calls_of_zhipu_read_apart() {
        let (events, failure) = run(ZHIPU_PARALLEL, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            calls_of(&events),
            [
                ("get_weather".into(), serde_json::json!({ "city": "Paris" })),
                ("get_time".into(), serde_json::json!({ "zone": "UTC" }))
            ]
        );
        assert_eq!(stop_of(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(61, 0, 0, 25, 0)]);
    }

    #[test]
    fn zhipus_own_finish_reasons_read_as_the_profile_says() {
        let (events, failure) = run(ZHIPU_SENSITIVE, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(stop_of(&events), Some(StopReason::ContentFilter));
        assert_eq!(usages_of(&events), [(9, 0, 0, 2, 0)]);

        let (events, failure) = run(ZHIPU_CONTEXT_WINDOW, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "Partial an");
        assert_eq!(stop_of(&events), Some(StopReason::MaxTokens));

        // A reason neither the protocol nor the profile has a word for is kept as written.
        let (events, failure) = run(ZHIPU_NETWORK_ERROR, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(
            stop_of(&events),
            Some(StopReason::Unknown("network_error".into()))
        );
        assert_eq!(text_of(&events, false), "partial");

        // Without the profile's word the two are kept as written too.
        let plain = Quirks::neutral("zhipu");
        let (events, _) = run(ZHIPU_SENSITIVE, &plain);
        assert_eq!(
            stop_of(&events),
            Some(StopReason::Unknown("sensitive".into()))
        );
        let (events, _) = run(ZHIPU_CONTEXT_WINDOW, &plain);
        assert_eq!(
            stop_of(&events),
            Some(StopReason::Unknown("model_context_window_exceeded".into()))
        );
    }

    #[test]
    fn an_error_chunk_names_zhipus_code() {
        let (events, failure) = run(ZHIPU_ERROR_CHUNK, &zhipu());
        let err = failure.unwrap();
        assert_eq!(err.kind(), ErrorKind::ContextOverflow);
        assert_eq!(err.to_string(), "prompt too long (provider: zhipu)");
        // What came before the error is kept.
        assert_eq!(text_of(&events, false), "Partial an");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    #[test]
    fn a_cut_zhipu_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(ZHIPU_CUT, &zhipu());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, false), "This answer never");
    }

    #[test]
    fn an_empty_zhipu_reply_is_a_reply() {
        let (events, failure) = run(ZHIPU_EMPTY, &zhipu());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(stop_of(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(9, 0, 0, 1, 0)]);
    }

    /// The status and the body of a failure, for what Zhipu is known to answer.
    #[test]
    fn zhipus_failures_by_status_and_body() {
        let quirks = zhipu();
        for (status, body, expected, message) in [
            (
                400u16,
                ZHIPU_ERROR_BODY,
                ErrorKind::ContextOverflow,
                "prompt too long (provider: zhipu)",
            ),
            (
                400,
                r#"{"error":{"message":"`max_tokens` must be positive"}}"#,
                ErrorKind::InvalidRequest,
                "`max_tokens` must be positive (provider: zhipu)",
            ),
            (
                401,
                r#"{"error":{"message":"Authentication failed"}}"#,
                ErrorKind::Auth,
                "authentication failed (provider: zhipu)",
            ),
            (
                403,
                "not json",
                ErrorKind::Auth,
                "http status 403 (provider: zhipu)",
            ),
            // The plan's usage limit: a 429 like any other here.
            (
                429,
                r#"{"error":{"code":"1308","message":"The plan's usage limit is reached"}}"#,
                ErrorKind::RateLimited,
                "the plan's usage limit is reached (provider: zhipu)",
            ),
            (
                500,
                r#"{"error":{"message":"Internal server error"}}"#,
                ErrorKind::Overloaded,
                "internal server error (provider: zhipu)",
            ),
            (
                503,
                "",
                ErrorKind::Overloaded,
                "http status 503 (provider: zhipu)",
            ),
            (
                408,
                "",
                ErrorKind::Timeout,
                "http status 408 (provider: zhipu)",
            ),
            (
                413,
                "",
                ErrorKind::InvalidRequest,
                "http status 413 (provider: zhipu)",
            ),
            // A body that is not JSON says nothing more than the status.
            (
                400,
                "{not json",
                ErrorKind::InvalidRequest,
                "http status 400 (provider: zhipu)",
            ),
        ] {
            let err = status_error(status, body, None, &quirks);
            assert_eq!(err.kind(), expected, "{status} {body}");
            assert_eq!(err.to_string(), message, "{status} {body}");
            assert_eq!(err.provider(), Some("zhipu"));
        }
        let err = status_error(
            429,
            r#"{"error":{"code":"1308","message":"The plan's usage limit is reached"}}"#,
            Some(Duration::from_secs(3)),
            &quirks,
        );
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_zhipu_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            ZHIPU_TEXT,
            ZHIPU_REASONING,
            ZHIPU_TOOL_CALL,
            ZHIPU_TOOL_CALL_STREAM,
            ZHIPU_PARALLEL,
            ZHIPU_SENSITIVE,
            ZHIPU_CONTEXT_WINDOW,
            ZHIPU_NETWORK_ERROR,
            ZHIPU_EMPTY,
        ] {
            let quirks = &zhipu();
            let whole = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole.0, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let whole_text = text_of(&whole.0, reasoning);
                let len = text.len();
                for cut in [0, 1, 61, len / 2, len - 1] {
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        whole_text.starts_with(&text_of(&part, reasoning)),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_zhipu_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                ZHIPU_TEXT,
                ZHIPU_REASONING,
                ZHIPU_TOOL_CALL,
                ZHIPU_TOOL_CALL_STREAM,
                ZHIPU_PARALLEL,
                ZHIPU_SENSITIVE,
                ZHIPU_CONTEXT_WINDOW,
                ZHIPU_NETWORK_ERROR,
                ZHIPU_ERROR_CHUNK,
                ZHIPU_CUT,
                ZHIPU_EMPTY,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = zhipu();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }
    /// The profile of xAI's Chat Completions, and the bodies of it. The AI SDK carries two
    /// recordings of the chat endpoint (grok-3-mini, with its reasoning); the official client's
    /// `OpenAPI` description says what a request, a chunk and a usage are. rig's 61 recordings of xAI
    /// and the AI SDK's model of today speak to the Responses API, which no profile can say here.
    const XAI_PROFILE: &str = include_str!("../../providers/xai.toml");
    const XAI_TEXT: &str = include_str!("../../testdata/openai_chat/xai_text.recorded.sse");
    const XAI_TOOL_CALL: &str =
        include_str!("../../testdata/openai_chat/xai_tool_call.recorded.sse");
    const XAI_TOOL_CALL_PIECES: &str =
        include_str!("../../testdata/openai_chat/xai_tool_call_pieces.sse");
    const XAI_LENGTH: &str = include_str!("../../testdata/openai_chat/xai_length.sse");
    const XAI_EMPTY: &str = include_str!("../../testdata/openai_chat/xai_empty.sse");
    const XAI_CUT: &str = include_str!("../../testdata/openai_chat/xai_cut.sse");

    fn xai() -> Quirks {
        read(XAI_PROFILE).profile.quirks
    }

    /// Why a body ended.
    fn xai_stop(events: &[StreamEvent]) -> Option<StopReason> {
        fold(events).stop_reason().cloned()
    }

    #[test]
    fn the_xai_profile_is_what_the_references_and_the_official_types_agree_on() {
        let profile = read(XAI_PROFILE).profile;
        assert_eq!(profile.base_url.as_deref(), Some("https://api.x.ai/v1"));
        assert_eq!(profile.base_url_env.as_deref(), Some("XAI_BASE_URL"));
        assert_eq!(
            profile.auth,
            Auth::Bearer {
                env: "XAI_API_KEY".into(),
                required: true
            }
        );
        assert_eq!(
            profile.quirks,
            Quirks {
                provider: "xai".into(),
                // `max_tokens` is deprecated on xAI's request; `max_completion_tokens` is not.
                max_tokens_field: MaxTokensField::MaxCompletionTokens,
                // The endpoint reads a `developer` message and a `system` one.
                developer_role: false,
                // The reasoning models answer in `reasoning_content`.
                reasoning_field: Some("reasoning_content".into()),
                // The endpoint reads a reasoning back; no reference that speaks Chat Completions
                // sends one (the first open question of the pull request).
                send_reasoning: SendReasoning::Never,
                // `stream_options.include_usage` adds a last chunk with the usage and no choice,
                // as the AI SDK's recordings end.
                usage_in_stream: UsageInStream::End,
                // `response_format` is `text`, `json_object` or `json_schema`.
                structured_output: StructuredOutput::JsonSchema,
                finish_reasons: BTreeMap::new(),
                error_codes: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn a_request_to_xai() {
        // Two turns of tool calls: the output limit in `max_completion_tokens`, the usage asked
        // for, and the options xAI documents passed as written.
        let req = Request::new(id("xai/grok-4.7"))
            .with_system("You are a weather assistant")
            .with_messages(two_turns_of_tools().messages)
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(serde_json::json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_provider_options(
                "xai",
                serde_json::json!({
                    "reasoning_effort": "low",
                    "search_parameters": { "mode": "auto", "return_citations": true },
                    "prompt_cache_key": "weather-1"
                }),
            );
        let body = request_body(&req, &xai()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["max_completion_tokens"], 1024);
        assert_eq!(body.get("max_tokens"), None);
        assert_eq!(
            body["stream_options"],
            serde_json::json!({ "include_usage": true })
        );
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["tools"][0]["type"], "function");
        // No reasoning goes back with a message.
        assert!(
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m.get("reasoning_content").is_none())
        );
    }

    #[test]
    fn a_plain_request_to_xai() {
        let req = Request::new(id("xai/grok-4.7"))
            .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
            .with_max_output_tokens(256)
            .with_provider_options("xai", serde_json::json!({ "reasoning_effort": "none" }));
        insta::assert_snapshot!(pretty(&request_body(&req, &xai()).unwrap()));
    }

    #[test]
    fn an_image_goes_to_xai_as_a_url_part() {
        // The official types: `image_url` is an object with the URL in it.
        let req = Request::new(id("xai/grok-4.7")).with_message(
            Message::user("What is in this picture?").with(Content::Image(
                crate::provider::Media::url("image/png", "https://example.com/a.png"),
            )),
        );
        let body = request_body(&req, &xai()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
    }

    #[test]
    fn parallel_tool_calls_go_back_to_xai_in_order() {
        let call = |id: &str, name: &str, args: serde_json::Value| {
            Content::ToolCall(ToolCall::new(id, name, args))
        };
        let req = Request::new(id("xai/grok-4.7"))
            .with_message(Message::user("Paris and UTC"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    call(
                        "call_55117580",
                        "weather",
                        serde_json::json!({ "location": "Paris" }),
                    ),
                    call(
                        "call_55117581",
                        "get_time",
                        serde_json::json!({ "zone": "UTC" }),
                    ),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_55117580", "15°C")),
                    Content::ToolResult(ToolResult::error("call_55117581", "no clock")),
                ],
            ));
        let body = request_body(&req, &xai()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call_55117580");
        assert_eq!(body["messages"][2]["tool_call_id"], "call_55117580");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_55117581");
    }

    #[test]
    fn structured_output_of_xai_is_json_schema() {
        let req = Request::new(id("xai/grok-4.7"))
            .with_message(Message::user("hi"))
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));
        let body = request_body(&req, &xai()).unwrap();
        insta::assert_snapshot!(pretty(&body));
        assert_eq!(body["response_format"]["type"], "json_schema");
    }

    #[test]
    fn the_xai_reasoning_reply_reads_through_the_profile() {
        // The AI SDK's recording: the reasoning in five deltas of `reasoning_content`, the text
        // in one, then a chunk that says `stop` and a last one with no choice and the usage.
        let (events, failure) = run(XAI_TEXT, &xai());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "First, the user said");
        assert_eq!(text_of(&events, false), "Hello");
        let message = fold(&events).message();
        assert_eq!(message.meta.provider.as_deref(), Some("xai"));
        assert_eq!(message.meta.model.as_deref(), Some("grok-3-mini"));
        assert_eq!(
            message.meta.response_id.as_deref(),
            Some("7327b9f5-1c2f-0a15-3fef-c14a71c460d3")
        );
        // 12 prompt tokens of which 11 came from the cache; the completion of one token and the
        // reasoning of 290 beside it — the total of 303 is the sum of the three — so the output
        // counts both, as the spec does; and the cost is in ticks of 10⁻¹⁰ dollars.
        assert_eq!(usages_of(&events), [(1, 11, 0, 291, 290)]);
        let cost = fold(&events).usage().cost;
        assert!((cost.unwrap() - 0.000_146_625).abs() < 1e-15);
        assert_eq!(xai_stop(&events), Some(StopReason::EndTurn));
    }

    #[test]
    fn the_xai_tool_call_reads_whole_or_in_pieces() {
        // The AI SDK's recording: a call whole in one delta; 290 of the 291 prompt tokens cached.
        let (events, failure) = run(XAI_TOOL_CALL, &xai());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "First, the user is");
        assert_eq!(text_of(&events, false), "");
        assert_eq!(
            calls_of(&events),
            [(
                "weather".into(),
                serde_json::json!({ "location": "San Francisco" })
            )]
        );
        let ids: Vec<String> = fold(&events)
            .message()
            .tool_calls()
            .map(|call| call.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["call_55117580"]);
        assert_eq!(xai_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(1, 290, 0, 222, 196)]);

        // In pieces, by the call's index: the id and the name first, then the arguments.
        let (events, failure) = run(XAI_TOOL_CALL_PIECES, &xai());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, true), "Two cities.");
        assert_eq!(
            calls_of(&events),
            [("weather".into(), serde_json::json!({ "city": "Paris" }))]
        );
        assert_eq!(xai_stop(&events), Some(StopReason::ToolUse));
        assert_eq!(usages_of(&events), [(58, 0, 0, 53, 44)]);
    }

    #[test]
    fn the_xai_stop_reasons_read() {
        let (events, failure) = run(XAI_LENGTH, &xai());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(text_of(&events, false), "The answer goes on and on");
        assert_eq!(xai_stop(&events), Some(StopReason::MaxTokens));
        // A reasoning of none leaves the completion as the output, and the total says nothing.
        assert_eq!(usages_of(&events), [(4096, 0, 0, 32, 0)]);
    }

    #[test]
    fn an_empty_xai_reply_is_a_reply() {
        let (events, failure) = run(XAI_EMPTY, &xai());
        assert!(failure.is_none(), "{failure:?}");
        let message = fold(&events).message();
        assert_eq!(message.text(), "");
        assert_eq!(message.tool_calls().count(), 0);
        assert_eq!(xai_stop(&events), Some(StopReason::EndTurn));
        assert_eq!(usages_of(&events), [(12, 0, 0, 0, 0)]);
    }

    #[test]
    fn a_cut_xai_body_is_a_network_error_with_what_arrived() {
        let (events, failure) = run(XAI_CUT, &xai());
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(text_of(&events, true), "First, the user said");
        assert_eq!(text_of(&events, false), "Hello");
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
    }

    /// What a failure says, one by one.
    fn assert_xai_failure(status: u16, body: &str, expected: ErrorKind, message: &str) {
        let err = crate::ai::protocols::openai_chat::status_error(status, body, None, &xai());
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.to_string(), message, "{status} {body}");
        assert_eq!(err.provider(), Some("xai"));
    }

    /// The status and the body of a failed request. None of the chat endpoint was recorded: the
    /// two bodies are what xAI answered rig's requests to its Responses endpoint, `error` a string
    /// beside a `code`, and a key that is not one answered with a 400. The core reads no shape of
    /// them, so the status alone says what a failure is, and the message is lost.
    #[test]
    fn xai_failures_of_the_request_by_status_and_body() {
        for (status, body, expected, message) in [
            (
                400u16,
                r#"{"code":"invalid-argument","error":"Incorrect API key provided. You can obtain an API key from https://console.x.ai."}"#,
                ErrorKind::InvalidRequest,
                "http status 400 (provider: xai)",
            ),
            (
                400,
                r#"{"code":"invalid-argument","error":"Temperature must be less than 2 but temperature = 7"}"#,
                ErrorKind::InvalidRequest,
                "http status 400 (provider: xai)",
            ),
            // A key that is not one, and a request with a missing field: read by the status.
            (401, "", ErrorKind::Auth, "http status 401 (provider: xai)"),
            (
                422,
                "",
                ErrorKind::InvalidRequest,
                "http status 422 (provider: xai)",
            ),
        ] {
            assert_xai_failure(status, body, expected, message);
        }
    }

    /// The status and the body of a failure of the service, which no reference recorded either.
    #[test]
    fn xai_failures_of_the_service_by_status_and_body() {
        use crate::ai::protocols::openai_chat::status_error;
        use std::time::Duration;
        for (status, expected) in [
            (429u16, ErrorKind::RateLimited),
            (500, ErrorKind::Overloaded),
            (503, ErrorKind::Overloaded),
        ] {
            assert_xai_failure(
                status,
                "",
                expected,
                &format!("http status {status} (provider: xai)"),
            );
        }
        let err = status_error(429, "", Some(Duration::from_secs(2)), &xai());
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
    }

    #[test]
    fn the_xai_bodies_read_the_same_however_the_network_splits_them() {
        for text in [
            XAI_TEXT,
            XAI_TOOL_CALL,
            XAI_TOOL_CALL_PIECES,
            XAI_LENGTH,
            XAI_EMPTY,
        ] {
            let quirks = &xai();
            let (whole, _) = decode([text.len()], text, quirks);
            let (bytewise, failure) = decode(std::iter::repeat_n(1, text.len()), text, quirks);
            assert!(failure.is_none(), "{} bytes: {failure:?}", text.len());
            assert_eq!(bytewise, whole, "{} bytes", text.len());
            // Stopping anywhere leaves a prefix of the reply.
            for reasoning in [false, true] {
                let len = text.len();
                for at in [0, 1, 61, len / 2, len - 1] {
                    let mut cut = at;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let (part, failure) = decode([cut], &text[..cut], quirks);
                    assert!(
                        xai_part_starts_whole(&whole, &part, reasoning),
                        "{} bytes, cut at {cut}",
                        text.len()
                    );
                    assert!(
                        failure
                            .as_ref()
                            .is_none_or(|e| e.kind() == ErrorKind::Network),
                        "{} bytes, cut at {cut}: {failure:?}",
                        text.len()
                    );
                }
            }
        }
    }

    /// Whether what a part of a reply says starts what the whole reply says.
    fn xai_part_starts_whole(whole: &[StreamEvent], part: &[StreamEvent], reasoning: bool) -> bool {
        text_of(whole, reasoning).starts_with(&text_of(part, reasoning))
    }

    proptest! {
        /// Every body reads the same however the network splits it, the ones that fail included.
        #[test]
        fn the_xai_bodies_read_the_same_at_any_split(
            body in prop::sample::select(vec![
                XAI_TEXT,
                XAI_TOOL_CALL,
                XAI_TOOL_CALL_PIECES,
                XAI_LENGTH,
                XAI_EMPTY,
                XAI_CUT,
            ]),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
        ) {
            let quirks = xai();
            let whole = read_at([body.len()], body, &quirks);
            let len = body.len();
            let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(len + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let sizes = points
                .into_iter()
                .chain([len])
                .scan(0, |last, point| {
                    let size = point - *last;
                    *last = point;
                    Some(size)
                });
            prop_assert_eq!(read_at(sizes, body, &quirks), whole);
        }
    }
}
