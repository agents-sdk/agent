//! A profile: how to reach a provider, and which protocol it speaks with which quirks.
//!
//! Hides from users: the profile format, and what becomes of a key this version does not know.
//! This module reads what every profile has; the `[quirks]` table goes to the protocol the profile
//! names, which alone knows its vocabulary. Pure.

use std::fmt::Display;
use std::sync::Arc;

use crate::ai::protocols::{self, Endpoint, quirk::invalid};
use crate::provider::{Error, ErrorKind};

/// The profile format this version reads. A file written for another version is refused whole.
const SCHEMA: i64 = 1;

/// A profile as its file describes it.
#[derive(Clone, Debug)]
pub(crate) struct Profile {
    pub(crate) base_url: Option<String>,
    /// The variable that overrides `base_url`, and that stands in for it when there is none.
    pub(crate) base_url_env: Option<String>,
    pub(crate) auth: Auth,
    /// The protocol configured with the profile's quirks. Its `provider()` is the profile's `id`:
    /// the provider segment of the model IDs it serves, the `provider_options` namespace and the
    /// name on events and errors.
    pub(crate) endpoint: Arc<dyn Endpoint>,
}

/// How a request to the provider proves who sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Auth {
    /// No credential: a local server, or a gateway that is open.
    None,
    /// The key in the variable `env`, sent as `sent_as` says, when the variable is set.
    Key {
        env: String,
        required: bool,
        sent_as: KeyHeader,
    },
}

/// The header a key travels in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyHeader {
    /// `Authorization: Bearer <key>` (`scheme = "bearer"`).
    Bearer,
    /// `<name>: <key>` (`scheme = "header"`, `header = "<name>"`): `x-api-key`.
    Named(String),
}

/// A profile read from its file, and what was left out while reading it.
#[derive(Clone, Debug)]
pub(crate) struct Parsed {
    pub(crate) profile: Profile,
    /// One line for each key this version does not know. It was left out.
    pub(crate) warnings: Vec<String>,
}

/// Reads a profile from its TOML text.
///
/// What the format cannot carry is an error: a file for another schema version, a key that must be
/// there and is not, a value of the wrong shape, a protocol this version does not speak. A key this
/// version does not know is left out and reported in [`Parsed::warnings`] — unless it is a quirk
/// marked `required`, which refuses the file, because what it asks for would not be done.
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
    if !is_provider(&id) {
        return Err(malformed(
            "`id` may only contain `a-z`, `0-9` and `-`, as the provider of a model id does",
        ));
    }

    let written =
        take_text(&mut root, "protocol")?.ok_or_else(|| invalid(&id, "`protocol` is missing"))?;
    let protocol = protocols::find(&written).ok_or_else(|| {
        if let Some((_, feature)) = protocols::FEATURES.iter().find(|(p, _)| *p == written) {
            return invalid(
                &id,
                format!("protocol `{written}` is not compiled in: enable the `{feature}` feature"),
            );
        }
        let known: Vec<&str> = protocols::PROTOCOLS.iter().map(|p| p.id).collect();
        invalid(
            &id,
            format!(
                "protocol `{written}`: this version reads {}",
                known
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    })?;
    let base_url = take_text(&mut root, "base_url")?;
    let base_url_env = take_text(&mut root, "base_url_env")?;
    // Read for its shape only: who maintains a profile is for the people reading the file.
    let _ = take_text(&mut root, "maintainer")?;
    let auth = read_auth(&mut root, &id, &mut warnings)?;
    let quirks = match root.remove("quirks") {
        None => None,
        Some(toml::Value::Table(table)) => Some(table),
        Some(_) => return Err(invalid(&id, "`quirks` must be a table")),
    };
    let endpoint = (protocol.configure)(&id, quirks, &mut warnings)?;
    for key in root.keys() {
        warnings.push(format!("profile `{id}`: unknown key `{key}` left out"));
    }
    Ok(Parsed {
        profile: Profile {
            base_url,
            base_url_env,
            auth,
            endpoint,
        },
        warnings,
    })
}

fn read_auth(root: &mut toml::Table, id: &str, warnings: &mut Vec<String>) -> Result<Auth, Error> {
    let mut table = match root.remove("auth") {
        None => return Ok(Auth::None),
        Some(toml::Value::Table(table)) => table,
        Some(_) => return Err(invalid(id, "`auth` must be a table")),
    };
    let scheme = take_text(&mut table, "scheme")
        .map_err(|_| invalid(id, "`auth.scheme` must be a string"))?
        .ok_or_else(|| invalid(id, "`auth.scheme` is missing"))?;
    let env =
        take_text(&mut table, "env").map_err(|_| invalid(id, "`auth.env` must be a string"))?;
    let header = take_text(&mut table, "header")
        .map_err(|_| invalid(id, "`auth.header` must be a string"))?;
    let required = match table.remove("required") {
        None => true,
        Some(toml::Value::Boolean(required)) => required,
        Some(_) => return Err(invalid(id, "`auth.required` must be a boolean")),
    };
    for key in table.keys() {
        warnings.push(format!("profile `{id}`: unknown key `auth.{key}` left out"));
    }
    let sent_as = match (scheme.as_str(), header) {
        ("none", None) => {
            return match env {
                None => Ok(Auth::None),
                Some(_) => Err(invalid(
                    id,
                    "`auth` with scheme `none` sends no key, so it takes no `env`",
                )),
            };
        }
        ("bearer", None) => KeyHeader::Bearer,
        ("header", Some(name)) if is_header_name(&name) => {
            KeyHeader::Named(name.to_ascii_lowercase())
        }
        ("header", Some(name)) => {
            return Err(invalid(
                id,
                format!("`auth.header` `{name}` is not a header name"),
            ));
        }
        ("header", None) => {
            return Err(invalid(
                id,
                "`auth` with scheme `header` needs `header`, the header's name",
            ));
        }
        ("none" | "bearer", Some(_)) => {
            return Err(invalid(
                id,
                format!("`auth` with scheme `{scheme}` takes no `header`"),
            ));
        }
        (scheme, _) => {
            return Err(invalid(
                id,
                format!("`auth.scheme` is `{scheme}`; one of `bearer`, `header`, `none`"),
            ));
        }
    };
    let env = env.ok_or_else(|| {
        invalid(
            id,
            format!("`auth` with scheme `{scheme}` needs `env`, the variable that holds the key"),
        )
    })?;
    Ok(Auth::Key {
        env,
        required,
        sent_as,
    })
}

/// An HTTP header name (RFC 9110 token), and not one the shell sets itself.
fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && !name.eq_ignore_ascii_case("content-type")
}

/// The provider segment of a model ID: lowercase ASCII letters, digits and `-`.
pub(crate) fn is_provider(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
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

#[cfg(test)]
// The examples are `openai-chat` and `anthropic-messages` profiles.
#[cfg(all(feature = "openai", feature = "anthropic"))]
mod tests {

    use super::*;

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

    fn read(text: &str) -> Parsed {
        parse(text).unwrap()
    }

    fn refusal(text: &str) -> Error {
        parse(text).unwrap_err()
    }

    #[test]
    fn the_example_of_the_design_document_reads_with_two_warnings() {
        let parsed = read(OF_THE_DESIGN);
        // The two quirks the protocol does not know are the protocol's to report.
        assert_eq!(
            parsed.warnings,
            [
                "profile `deepseek`: unknown quirk `parallel_tool_calls` left out",
                "profile `deepseek`: unknown quirk `tool_args_streaming` left out",
            ]
        );
        let profile = parsed.profile;
        assert_eq!(profile.endpoint.provider(), "deepseek");
        assert_eq!(profile.endpoint.path(), "/chat/completions");
        assert_eq!(
            profile.base_url.as_deref(),
            Some("https://api.deepseek.com/v1")
        );
        assert_eq!(profile.base_url_env, None);
        assert_eq!(
            profile.auth,
            Auth::Key {
                env: "DEEPSEEK_API_KEY".into(),
                required: true,
                sent_as: KeyHeader::Bearer,
            }
        );
    }

    #[test]
    fn a_profile_without_quirks_speaks_the_protocol() {
        let parsed = read(
            "schema = 1\nid = \"gateway\"\nprotocol = \"openai-chat\"\nauth = { scheme = \"none\" }",
        );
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
            // The protocols it lists are those of the table, feature by feature.
            (
                "schema = 1\nid = \"x\"\nprotocol = \"carrier-pigeon\"\n",
                "invalid profile `x`: protocol `carrier-pigeon`: this version reads `",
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
        let read: Vec<String> = protocols::FEATURES
            .iter()
            .map(|(id, _)| format!("`{id}`"))
            .collect();
        assert_eq!(
            refusal("schema = 1\nid = \"x\"\nprotocol = \"carrier-pigeon\"\n").to_string(),
            format!(
                "invalid profile `x`: protocol `carrier-pigeon`: this version reads {} (provider: x)",
                read.join(", ")
            )
        );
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
        let parsed = read("schema = 1\nid = \"x\"\nprotocol = \"openai-chat\"\nmodels = [\"a\"]\n");
        assert_eq!(
            parsed.warnings,
            ["profile `x`: unknown key `models` left out"]
        );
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
            Auth::Key {
                env: "X_KEY".into(),
                required: true,
                sent_as: KeyHeader::Bearer,
            }
        );
        assert_eq!(
            read(&with(
                "auth = { env = \"X_KEY\", scheme = \"bearer\", required = false }\n"
            ))
            .profile
            .auth,
            Auth::Key {
                env: "X_KEY".into(),
                required: false,
                sent_as: KeyHeader::Bearer,
            }
        );
        assert_eq!(
            read(&with(
                "auth = { scheme = \"header\", header = \"X-Api-Key\", env = \"X_KEY\" }\n"
            ))
            .profile
            .auth,
            Auth::Key {
                env: "X_KEY".into(),
                required: true,
                sent_as: KeyHeader::Named("x-api-key".into()),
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
                "`auth.scheme` is `x-api-key`; one of `bearer`, `header`, `none`",
            ),
            (
                "auth = { env = \"X_KEY\", scheme = \"header\" }\n",
                "`auth` with scheme `header` needs `header`, the header's name",
            ),
            (
                "auth = { env = \"X_KEY\", scheme = \"header\", header = \"x api key\" }\n",
                "`auth.header` `x api key` is not a header name",
            ),
            (
                "auth = { env = \"X_KEY\", scheme = \"bearer\", header = \"x-api-key\" }\n",
                "`auth` with scheme `bearer` takes no `header`",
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

    /// Every schema v1 sample in `agent/testdata/profile/v1/` reads the way its directory says.
    #[test]
    fn schema_v1_samples() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/profile/v1");
        let mut seen = 0;
        for outcome in ["valid", "warns", "invalid"] {
            let mut files: Vec<_> = std::fs::read_dir(root.join(outcome))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            files.sort();
            for file in files {
                let text = std::fs::read_to_string(&file).unwrap();
                let read = parse(&text).map(|parsed| parsed.warnings);
                let shown = file.display();
                match (outcome, read) {
                    ("valid", Ok(warnings)) => {
                        assert!(warnings.is_empty(), "{shown}: {warnings:?}");
                    }
                    ("warns", Ok(warnings)) => assert!(!warnings.is_empty(), "{shown}: no warning"),
                    ("invalid", Err(_)) => {}
                    (_, read) => panic!("{shown} should be {outcome}: {read:?}"),
                }
                seen += 1;
            }
        }
        assert!(seen >= 5, "the samples are missing from {}", root.display());
    }
}
