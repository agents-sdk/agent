//! Perplexity's Agent API (`POST /v1/agent`).
//!
//! Hides from users: the Agent API's wire — input items, the `response.*` events of a reply, the
//! traces of the tools the API runs itself (web search above all), the sources an answer cites,
//! its usage and cost — behind the same [`StreamEvent`](crate::provider::StreamEvent)s as every
//! other protocol. The API looks like OpenAI's Responses API and is not it: structured output goes
//! in `response_format`, a call arrives whole in its item, reasoning is told by
//! `response.reasoning.*` events, and a reply's sources are search results. Only translation
//! happens here; ordering is guaranteed by the normalizer and accumulation by the library. The
//! HTTP shell only feeds body bytes to [`AgentDecoder`] and forwards what comes out.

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
pub(crate) use request::request_body;

use std::sync::Arc;
use std::time::Duration;

use super::pipeline::{Mapper, Pipeline};
use super::{Decoder, Endpoint};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, Json, ModelInfo, Request, StreamEvent, Warning};
use response::ResponseMapper;

/// How an endpoint that speaks the Agent API differs from Perplexity's own. Today only its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    pub(crate) provider: String,
}

impl Quirks {
    /// The endpoint of the provider `provider`.
    pub(crate) fn new(provider: &str) -> Self {
        Self {
            provider: provider.to_owned(),
        }
    }
}

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type AgentDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl AgentDecoder {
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

/// This protocol as a provider's profile configures it (`super::PROTOCOLS`). It reads no quirk
/// today: one in the profile is left out and said, or refuses the profile when marked `required`.
pub(crate) fn configure(
    id: &str,
    quirks: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Arc<dyn Endpoint>, Error> {
    for (key, value) in quirks.into_iter().flatten() {
        super::quirk::unknown(id, &key, &value, warnings)?;
    }
    Ok(Arc::new(AgentEndpoint(Arc::new(Quirks::new(id)))))
}

/// The Agent API as one provider speaks it.
#[derive(Debug)]
struct AgentEndpoint(Arc<Quirks>);

impl Endpoint for AgentEndpoint {
    fn provider(&self) -> &str {
        &self.0.provider
    }

    fn path(&self) -> &'static str {
        "/v1/agent"
    }

    fn request_body(&self, req: &Request, _model: Option<&ModelInfo>) -> Result<Json, Error> {
        request_body(req, &self.0)
    }

    fn warnings(&self, req: &Request, body: &Json) -> Vec<Warning> {
        request::warnings(req, body, &self.0)
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(Some(AgentDecoder::new(&self.0)))
    }

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        status_error(status, body, retry_after, &self.0.provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ErrorKind;

    #[test]
    fn a_quirk_this_version_does_not_know_is_left_out_or_refuses_the_profile() {
        let table = |text: &str| toml::from_str(text).unwrap();
        let mut warnings = Vec::new();
        let endpoint = configure("x", None, &mut warnings).unwrap();
        assert_eq!(endpoint.provider(), "x");
        assert_eq!(endpoint.path(), "/v1/agent");
        assert_eq!(warnings.len(), 0, "{warnings:?}");

        let mut warnings = Vec::new();
        configure(
            "x",
            Some(table("search_context_size = \"low\"")),
            &mut warnings,
        )
        .unwrap();
        assert_eq!(
            warnings,
            ["profile `x`: unknown quirk `search_context_size` left out"]
        );

        let mut warnings = Vec::new();
        let err = configure(
            "x",
            Some(table(
                "search_context_size = { value = \"low\", required = true }",
            )),
            &mut warnings,
        )
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "invalid profile `x`: quirk `search_context_size` is marked required, and this version \
             does not know it (provider: x)"
        );
        assert_eq!(warnings.len(), 0, "{warnings:?}");
    }
}

#[cfg(test)]
mod replay_tests;

#[cfg(all(test, feature = "reqwest"))]
mod http_tests;
