//! How Vertex AI is reached, and how its bodies differ from the Gemini and the Messages APIs' own.
//! Pure.
//!
//! The bodies are Google's and Anthropic's: a request is built by the two cores with the quirks
//! below, and a reply is decoded by them. What the hosted service does differently is where the
//! request goes — the host follows the location, and a model is a resource of a project — and, for
//! Claude, that the URL names the model and the body carries the version. The URL is built here, as
//! a value; sending it is the transport's.

use crate::ai::protocols::anthropic::Quirks as MessagesQuirks;
use crate::ai::protocols::google::Quirks as GeminiQuirks;
use crate::provider::{Error, ErrorKind, Json, Request};

use super::PROVIDER;

/// The header that carries a Google OAuth token. The token is Google Cloud's to give; obtaining
/// it is the transport's, and [`authorization`] is the value of the header for one.
pub(crate) const AUTH_HEADER: &str = "authorization";

/// The scope a token needs to call Vertex AI.
pub(crate) const TOKEN_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

/// The header that carries the key in Express Mode, where there is no project to authorize.
pub(crate) const API_KEY_HEADER: &str = "x-goog-api-key";

/// The version of the Messages API that Vertex AI serves. It travels in the body; Anthropic's own
/// API takes it in a header.
pub(crate) const ANTHROPIC_VERSION: &str = "vertex-2023-10-16";

/// The value of [`AUTH_HEADER`] for a Google OAuth token.
pub(crate) fn authorization(token: &str) -> String {
    format!("Bearer {token}")
}

/// Gemini on Vertex AI. Today only its name differs from the Gemini Developer API's: the namespace
/// of the provider options and the provider in message metadata.
pub(crate) fn gemini_quirks() -> GeminiQuirks {
    GeminiQuirks {
        provider: PROVIDER.into(),
    }
}

/// Claude on Vertex AI. Today only its name differs from the Messages API's.
pub(crate) fn claude_quirks() -> MessagesQuirks {
    MessagesQuirks {
        provider: PROVIDER.into(),
    }
}

/// The body of a request to Claude on Vertex AI: the Messages API's, without the model — the URL
/// names it — and with the version the service speaks.
pub(crate) fn claude_body(req: &Request) -> Result<Json, Error> {
    let mut body = crate::ai::protocols::anthropic::request_body(req, &claude_quirks())?;
    if let Some(fields) = body.as_object_mut() {
        fields.remove("model");
        fields.insert("anthropic_version".into(), ANTHROPIC_VERSION.into());
    }
    Ok(body)
}

/// Where Vertex AI is reached: the models of a project in a location, or Express Mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    /// `https://` and the host that serves the location, unless a proxy stands in front.
    base_url: String,
    scope: Scope,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    Project {
        project: String,
        location: String,
    },
    /// Express Mode: a key stands in for a project, on the one host, and Gemini is what it serves.
    Express,
}

impl Endpoint {
    /// The models of `project` in `location`, on the host that serves it.
    pub(crate) fn project(project: &str, location: &str) -> Result<Self, Error> {
        if !is_segment(project) {
            return Err(cannot_go("a project", project));
        }
        if !is_label(location) {
            return Err(cannot_go("a location", location));
        }
        Ok(Self {
            base_url: format!("https://{}", host_of(location)),
            scope: Scope::Project {
                project: project.into(),
                location: location.into(),
            },
        })
    }

    /// Express Mode: a key instead of a project.
    pub(crate) fn express() -> Self {
        Self {
            base_url: format!("https://{}", host_of("global")),
            scope: Scope::Express,
        }
    }

    /// The service as another origin reaches it, a proxy's. Nothing else changes.
    pub(crate) fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Where a Gemini model is streamed from: `:streamGenerateContent`, as an event stream. A
    /// model id with a `/` in it is a resource name, a tuned model's endpoint; those run in a
    /// project.
    pub(crate) fn gemini_url(&self, model: &str) -> Result<String, Error> {
        let target = match (&self.scope, model_of(model)?) {
            (Scope::Project { project, location }, Model::Publisher(id)) => {
                format!("projects/{project}/locations/{location}/publishers/google/models/{id}")
            }
            (Scope::Project { project, location }, Model::Resource(name)) => {
                format!("projects/{project}/locations/{location}/{name}")
            }
            (Scope::Express, Model::Publisher(id)) => {
                format!("publishers/google/models/{id}")
            }
            (Scope::Express, Model::Resource(_)) => {
                return Err(Error::new(
                    ErrorKind::InvalidRequest,
                    "a tuned model runs in a project on Vertex AI; Express Mode serves Gemini's own",
                )
                .with_provider(PROVIDER));
            }
        };
        Ok(format!(
            "{}/v1/{target}:streamGenerateContent?alt=sse",
            self.origin()
        ))
    }

    /// Where a Claude model is streamed from: `:streamRawPredict`. Claude runs in a project.
    pub(crate) fn claude_url(&self, model: &str) -> Result<String, Error> {
        let Scope::Project { project, location } = &self.scope else {
            return Err(Error::new(
                ErrorKind::InvalidRequest,
                "a request for Claude needs a project on Vertex AI; Express Mode has none",
            )
            .with_provider(PROVIDER));
        };
        if !is_segment(model) {
            return Err(cannot_go("a model", model));
        }
        Ok(format!(
            "{}/v1/projects/{project}/locations/{location}/publishers/anthropic/models/{model}:streamRawPredict",
            self.origin()
        ))
    }

    fn origin(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }
}

/// A Gemini model: one of Google's publisher models by its id, or a resource name, a tuned model's
/// endpoint, as it is.
enum Model<'a> {
    Publisher(&'a str),
    Resource(&'a str),
}

fn model_of(model: &str) -> Result<Model<'_>, Error> {
    let is_name = model.split('/').all(is_segment);
    match (model.contains('/'), is_name) {
        (false, true) => Ok(Model::Publisher(model)),
        (true, true) => Ok(Model::Resource(model)),
        _ => Err(cannot_go("a model", model)),
    }
}

/// The host that serves `location`: `global` and the two multi-regions have one each.
fn host_of(location: &str) -> String {
    match location {
        "global" => "aiplatform.googleapis.com".to_owned(),
        "us" | "eu" => format!("aiplatform.{location}.rep.googleapis.com"),
        other => format!("{other}-aiplatform.googleapis.com"),
    }
}

/// A location names its host, so it is one DNS label.
fn is_label(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A project, a model or a step of a resource name: what may go in a URL as it is, without
/// escaping. `@` dates a model and `:` is in a project's id when its domain is spelled out. It
/// starts with a letter or a digit, so `.` and `..` are not segments.
fn is_segment(value: &str) -> bool {
    value
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:@".contains(c))
}

fn cannot_go(what: &str, value: &str) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("`{value}` is not {what} that a Vertex AI URL can carry"),
    )
    .with_provider(PROVIDER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Content, Media, Message, ModelId};

    #[test]
    fn the_host_follows_the_location() {
        for (location, host) in [
            ("global", "aiplatform.googleapis.com"),
            ("us", "aiplatform.us.rep.googleapis.com"),
            ("eu", "aiplatform.eu.rep.googleapis.com"),
            ("us-central1", "us-central1-aiplatform.googleapis.com"),
            ("europe-west4", "europe-west4-aiplatform.googleapis.com"),
        ] {
            let endpoint = Endpoint::project("my-project", location).unwrap();
            assert_eq!(
                endpoint.gemini_url("gemini-2.5-flash").unwrap(),
                format!(
                    "https://{host}/v1/projects/my-project/locations/{location}/publishers/google/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
                ),
                "{location}"
            );
            assert_eq!(
                endpoint.claude_url("claude-sonnet-4-6").unwrap(),
                format!(
                    "https://{host}/v1/projects/my-project/locations/{location}/publishers/anthropic/models/claude-sonnet-4-6:streamRawPredict"
                ),
                "{location}"
            );
        }
    }

    #[test]
    fn a_dated_claude_and_a_project_with_its_domain_go_in_as_they_are() {
        let endpoint = Endpoint::project("example.com:my-project", "us-east5").unwrap();
        assert_eq!(
            endpoint.claude_url("claude-opus-4-1@20250805").unwrap(),
            "https://us-east5-aiplatform.googleapis.com/v1/projects/example.com:my-project/locations/us-east5/publishers/anthropic/models/claude-opus-4-1@20250805:streamRawPredict"
        );
    }

    #[test]
    fn a_tuned_model_is_a_resource_of_the_project() {
        let endpoint = Endpoint::project("my-project", "us-central1").unwrap();
        assert_eq!(
            endpoint
                .gemini_url("projects/my-project/locations/us-central1/endpoints/1234567890")
                .unwrap(),
            "https://us-central1-aiplatform.googleapis.com/v1/projects/my-project/locations/us-central1/projects/my-project/locations/us-central1/endpoints/1234567890:streamGenerateContent?alt=sse"
        );
    }

    #[test]
    fn express_mode_serves_gemini_on_the_one_host() {
        let endpoint = Endpoint::express();
        assert_eq!(
            endpoint.gemini_url("gemini-2.5-flash").unwrap(),
            "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
        );
        let err = endpoint.claude_url("claude-sonnet-4-6").unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some(PROVIDER));
        // A tuned model is a resource of a project.
        let err = endpoint
            .gemini_url("projects/my-project/locations/us-central1/endpoints/1234567890")
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some(PROVIDER));
    }

    #[test]
    fn a_proxy_replaces_the_origin_and_nothing_else() {
        let endpoint = Endpoint::project("my-project", "us-central1")
            .unwrap()
            .with_base_url("https://proxy.internal:8443/vertex/");
        assert_eq!(
            endpoint.claude_url("claude-sonnet-4-6").unwrap(),
            "https://proxy.internal:8443/vertex/v1/projects/my-project/locations/us-central1/publishers/anthropic/models/claude-sonnet-4-6:streamRawPredict"
        );
    }

    #[test]
    fn nothing_else_goes_in_the_url() {
        // A location becomes part of the host, so only one label will do.
        for location in [
            "",
            "US-CENTRAL1",
            "us.central1",
            "us-central1/../..",
            "user@internal:8080/#",
            "us central1",
            "us-central1\n",
        ] {
            let err = Endpoint::project("my-project", location)
                .err()
                .unwrap_or_else(|| panic!("location {location:?} was accepted"));
            assert_eq!(err.kind(), ErrorKind::InvalidRequest, "{location:?}");
            assert_eq!(err.provider(), Some(PROVIDER));
        }
        let endpoint = Endpoint::project("my-project", "us-central1").unwrap();
        for (project, location) in [
            ("", "us-central1"),
            ("my project", "us-central1"),
            ("a/b", "us-central1"),
            ("../x", "us-central1"),
        ] {
            assert!(
                Endpoint::project(project, location).is_err(),
                "project {project:?} was accepted"
            );
        }
        for model in [
            "",
            "gemini 2.5",
            "models/../..",
            "a//b",
            "gemini?alt=sse",
            "x/y?z",
        ] {
            assert!(
                endpoint.gemini_url(model).is_err(),
                "gemini model {model:?} was accepted"
            );
            assert!(
                endpoint.claude_url(model).is_err(),
                "claude model {model:?} was accepted"
            );
        }
        // A Claude model is one segment: there is no resource of another shape to call.
        assert!(
            endpoint
                .claude_url("publishers/anthropic/models/claude-sonnet-4-6")
                .is_err()
        );
    }

    #[test]
    fn the_headers_and_the_version() {
        assert_eq!(AUTH_HEADER, "authorization");
        assert_eq!(API_KEY_HEADER, "x-goog-api-key");
        assert_eq!(
            TOKEN_SCOPE,
            "https://www.googleapis.com/auth/cloud-platform"
        );
        assert_eq!(ANTHROPIC_VERSION, "vertex-2023-10-16");
        assert_eq!(authorization("ya29.token"), "Bearer ya29.token");
    }

    #[test]
    fn the_claude_body_carries_the_version_and_not_the_model() {
        let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
            .with_max_output_tokens(64)
            .with_message(Message::user("hi"));
        let body = claude_body(&req).unwrap();
        assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
        assert_eq!(body.get("model"), None);
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_tokens"], 64);
        assert_eq!(body["messages"][0]["content"], "hi");
        // The core's own body still names the model and says no version.
        let own = crate::ai::protocols::anthropic::request_body(
            &req,
            &crate::ai::protocols::anthropic::Quirks::anthropic(),
        )
        .unwrap();
        assert_eq!(own["model"], "claude-sonnet-4-6");
        assert_eq!(own.get("anthropic_version"), None);
    }

    #[test]
    fn the_claude_body_keeps_the_media_by_url_as_it_was_asked() {
        let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
            .with_max_output_tokens(64)
            .with_message(
                Message::user("What is in this?").with(Content::Image(Media::url(
                    "image/png",
                    "https://example.com/a.png",
                ))),
            );
        let body = claude_body(&req).unwrap();
        assert!(body.to_string().contains("https://example.com/a.png"));
    }

    #[test]
    fn the_quirks_differ_from_the_makers_own_by_their_name_only() {
        assert_eq!(
            gemini_quirks(),
            GeminiQuirks {
                provider: PROVIDER.into(),
            }
        );
        assert_eq!(
            claude_quirks(),
            MessagesQuirks {
                provider: PROVIDER.into(),
            }
        );
    }

    #[test]
    fn an_invalid_request_names_vertex() {
        let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
            .with_message(
                Message::user("hi").with(Content::Audio(Media::base64("audio/wav", "UklG"))),
            );
        let err = claude_body(&req).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some(PROVIDER));
        assert_eq!(err.model(), Some("claude-sonnet-4-6"));
        assert_eq!(
            err.to_string(),
            "anthropic does not accept audio (provider: google-vertex, model: claude-sonnet-4-6)"
        );
    }
}
