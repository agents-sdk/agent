//! Anthropic Messages API.
//!
//! Hides from users: the Messages wire format — block types, stream events, thinking signatures,
//! cache accounting and error types — behind the same
//! [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation happens
//! here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP shell
//! only feeds body bytes to [`MessagesDecoder`] and forwards what comes out.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        unused_imports,
        reason = "the pure core is driven by the HTTP shell, which needs `reqwest` until the transport is public"
    )
)]

mod error;
mod request;
mod response;

pub(crate) use error::status_error;
#[cfg(any(test, feature = "google"))]
pub(crate) use request::request_body;
pub(crate) use request::request_body_for;

use std::sync::Arc;
use std::time::Duration;

use super::endpoint::Envelope;
use super::pipeline::{Mapper, Pipeline};
use super::{Decoder, Endpoint, quirk};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, Json, ModelInfo, Request, StreamEvent, Warning};
use response::ResponseMapper;

/// The API version Anthropic's own endpoint is sent (`anthropic-version`): the version whose wire
/// format this module maps. A compatible endpoint that expects another sets the `api_version` quirk.
const API_VERSION: &str = "2023-06-01";

/// The `provider_options` namespace, and the provider in message metadata.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "the tests name Anthropic's own endpoint; profiles name theirs"
    )
)]
pub(crate) const PROVIDER: &str = "anthropic";

/// How a Messages-compatible endpoint differs from Anthropic's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    /// The `provider_options` namespace, and the provider in message metadata.
    pub(crate) provider: String,
    /// The `anthropic-version` header every request carries.
    pub(crate) api_version: String,
    /// The headers the profile asks for: with every request, by who initiated it, with an image.
    pub(crate) envelope: Envelope,
}

impl Quirks {
    /// Anthropic's own endpoint.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "the tests name Anthropic's own endpoint; profiles name theirs"
        )
    )]
    pub(crate) fn anthropic() -> Self {
        Self::neutral(PROVIDER)
    }

    /// A Messages endpoint that differs from Anthropic's in nothing but its name.
    pub(crate) fn neutral(provider: &str) -> Self {
        Self {
            provider: provider.into(),
            api_version: API_VERSION.into(),
            envelope: Envelope::default(),
        }
    }
}

/// This protocol as a provider's profile configures it (`super::PROTOCOLS`): reads its `[quirks]`.
/// A key this version does not know is left out with a warning or, marked `required`, refused. The
/// three quirks of the request's headers are every protocol's to read the same way
/// ([`Envelope::read`]).
pub(crate) fn configure(
    id: &str,
    table: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Arc<dyn Endpoint>, Error> {
    let mut quirks = Quirks::neutral(id);
    let mut table = table.unwrap_or_default();
    quirks.envelope = Envelope::read(id, &mut table)?;
    for (key, value) in table {
        match key.as_str() {
            "api_version" => {
                let version = quirk::text(&quirk::value_of(value, &key, id)?, &key, id)?;
                if version.trim().is_empty() || version.contains(['\r', '\n']) {
                    return Err(quirk::invalid(
                        id,
                        format!("quirk `api_version` `{version}` is not a header value"),
                    ));
                }
                quirks.api_version = version;
            }
            _ => quirk::unknown(id, &key, &value, warnings)?,
        }
    }
    Ok(Arc::new(MessagesEndpoint(Arc::new(quirks))))
}

/// The Messages API with one provider's quirks.
#[derive(Debug)]
struct MessagesEndpoint(Arc<Quirks>);

impl Endpoint for MessagesEndpoint {
    fn provider(&self) -> &str {
        &self.0.provider
    }

    fn path(&self) -> &'static str {
        "/messages"
    }

    fn request_body(&self, req: &Request, model: Option<&ModelInfo>) -> Result<Json, Error> {
        request_body_for(req, &self.0, model)
    }

    fn warnings(&self, req: &Request, body: &Json) -> Vec<Warning> {
        request::warnings(req, body)
    }

    fn headers(&self, req: &Request) -> Vec<(String, String)> {
        // The API version first, then what the profile asks for.
        let mut headers = vec![("anthropic-version".to_owned(), self.0.api_version.clone())];
        headers.extend(self.0.envelope.headers(req));
        headers
    }

    fn request_id_header(&self) -> Option<&'static str> {
        Some("request-id")
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(Some(MessagesDecoder::new(&self.0)))
    }

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        // The body's request ID; the shell adds the `request-id` header's when the body has none.
        status_error(status, body, retry_after, None, &self.0.provider)
    }
}

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type MessagesDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl MessagesDecoder {
    /// A decoder for a new stream.
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self::of(SseDecoder::new(), ResponseMapper::new(quirks))
    }
}

impl Mapper for ResponseMapper {
    type Frame = SseEvent;

    fn map(self, frame: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        ResponseMapper::map(self, frame)
    }

    fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        ResponseMapper::finish(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Message, ModelId};

    fn configured(quirks: &str) -> Result<(Arc<dyn Endpoint>, Vec<String>), Error> {
        let table: toml::Table = quirks.parse().map_err(|e| quirk::invalid("x", e))?;
        let mut warnings = Vec::new();
        let endpoint = configure("x", Some(table), &mut warnings)?;
        Ok((endpoint, warnings))
    }

    /// A request whose last message is the user's.
    fn user_request() -> Request {
        Request::new(ModelId::parse("x/m").unwrap()).with_message(Message::user("hi"))
    }

    fn version(endpoint: &Arc<dyn Endpoint>) -> String {
        endpoint
            .headers(&user_request())
            .into_iter()
            .find(|(name, _)| name == "anthropic-version")
            .map(|(_, value)| value)
            .unwrap_or_default()
    }

    #[test]
    fn the_api_version_is_anthropics_unless_the_profile_names_another() {
        let (endpoint, warnings) = configured("").unwrap();
        assert_eq!(version(&endpoint), API_VERSION);
        assert!(warnings.is_empty());
        let (endpoint, _) = configured("api_version = \"2025-01-01\"").unwrap();
        assert_eq!(version(&endpoint), "2025-01-01");
        let (endpoint, _) =
            configured("api_version = { value = \"2025-01-01\", required = true }").unwrap();
        assert_eq!(version(&endpoint), "2025-01-01");
        assert!(configured("api_version = 2025").is_err());
        assert!(configured("api_version = \"a\\nb\"").is_err());
    }

    #[test]
    fn the_headers_a_profile_asks_for_come_after_the_api_version() {
        let (endpoint, warnings) = configured(
            r#"
api_version = "2025-01-01"
initiator_header = "X-Initiator"

[request_headers]
"X-Title" = "agent"
"#,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let headers = endpoint.headers(&user_request());
        let headers: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            headers,
            [
                ("anthropic-version", "2025-01-01"),
                ("X-Title", "agent"),
                ("X-Initiator", "user"),
            ]
        );
    }

    #[test]
    fn a_quirk_this_version_does_not_know_is_reported_or_refused() {
        let (_, warnings) = configured("beta = \"x\"").unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(configured("beta = { value = \"x\", required = true }").is_err());
    }
}

#[cfg(test)]
mod replay_tests;
