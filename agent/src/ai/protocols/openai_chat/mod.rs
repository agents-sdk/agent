//! OpenAI Chat Completions, and every compatible endpoint described by a profile.
//!
//! Vendor differences are expressed only as [`Quirks`]; there is no vendor-specific code here. A new
//! difference becomes a new quirk with a neutral default.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        unused_imports,
        reason = "the pure core is driven by the HTTP shell, which needs `reqwest` until the transport is public"
    )
)]

mod error;
mod quirks;
mod request;
mod response;

pub(crate) use error::{error_object, status_error};
pub(crate) use quirks::{MaxTokensField, Quirks, SendReasoning, StructuredOutput, UsageInStream};
pub(crate) use request::request_body;

use super::pipeline::{Mapper, Pipeline};
use crate::ai::sse::{SseDecoder, SseEvent};
use std::sync::Arc;
use std::time::Duration;

use super::{Decoder, Endpoint};
use crate::provider::{Error, Json, ModelInfo, Request, StreamEvent, Warning};
use response::ResponseMapper;

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type StreamDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl StreamDecoder {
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

    fn release(&mut self) -> Vec<StreamEvent> {
        ResponseMapper::release(self)
    }

    fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        ResponseMapper::finish(self)
    }
}

/// This protocol as a provider's profile configures it (`super::PROTOCOLS`).
pub(crate) fn configure(
    id: &str,
    quirks: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Arc<dyn Endpoint>, Error> {
    Ok(Arc::new(ChatEndpoint(Arc::new(quirks::read(
        id, quirks, warnings,
    )?))))
}

/// Chat Completions with one provider's quirks.
#[derive(Debug)]
struct ChatEndpoint(Arc<Quirks>);

impl Endpoint for ChatEndpoint {
    fn request_body(&self, req: &Request, _model: Option<&ModelInfo>) -> Result<Json, Error> {
        request_body(req, &self.0)
    }

    fn warnings(&self, req: &Request, body: &Json) -> Vec<Warning> {
        request::warnings(req, body, &self.0)
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        Box::new(Some(StreamDecoder::new(&self.0)))
    }

    fn provider(&self) -> &str {
        &self.0.provider
    }

    fn path(&self) -> &'static str {
        "/chat/completions"
    }

    fn request_id_header(&self) -> Option<&'static str> {
        Some("x-request-id")
    }

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        status_error(status, body, retry_after, &self.0)
    }
}

#[cfg(test)]
mod replay_tests;

#[cfg(all(test, feature = "reqwest"))]
mod http_tests;
