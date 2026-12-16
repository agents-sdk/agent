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

use super::pipeline::{Mapper, Pipeline};
use super::{Decoder, Endpoint, quirk};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, Json, ModelInfo, Request, StreamEvent};
use response::ResponseMapper;

/// The API version every request names (`anthropic-version`). A protocol constant: the wire format
/// this module maps is the one this version defines.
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

/// How a Messages-compatible endpoint differs from Anthropic's own. Today only its name: the
/// `provider_options` namespace and the provider in message metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    pub(crate) provider: String,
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
        }
    }
}

/// This protocol as a provider's profile configures it (`super::PROTOCOLS`). It has no quirks yet:
/// every key of `[quirks]` is unknown, left out with a warning or, marked `required`, refused.
pub(crate) fn configure(
    id: &str,
    quirks: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Arc<dyn Endpoint>, Error> {
    for (key, value) in quirks.unwrap_or_default() {
        quirk::unknown(id, &key, &value, warnings)?;
    }
    Ok(Arc::new(MessagesEndpoint(Arc::new(Quirks::neutral(id)))))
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

    fn headers(&self) -> Vec<(&'static str, &'static str)> {
        vec![("anthropic-version", API_VERSION)]
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(Some(MessagesDecoder::new(&self.0)))
    }

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        // The `request-id` response header is not read by the shell yet; the body's ID is.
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
mod replay_tests;
