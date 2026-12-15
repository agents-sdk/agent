//! Google Gemini `generateContent`.
//!
//! Hides from users: the generateContent wire format — `contents` and their parts, thought
//! signatures, arguments that stream as JSON paths, usage counts and google.rpc error codes — behind
//! the same [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation
//! happens here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP
//! shell only feeds body bytes to [`GeminiDecoder`] and forwards what comes out.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod error;
mod request;
mod response;

pub(crate) use error::status_error;
pub(crate) use request::request_body;

use super::pipeline::{Mapper, Pipeline};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, ErrorKind, StreamEvent, ToolCallId};
use response::ResponseMapper;

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "google";

/// How a generateContent-compatible endpoint differs from Google's own. Today only its name: the
/// `provider_options` namespace and the provider in message metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    pub(crate) provider: String,
}

impl Quirks {
    /// Google's own endpoint, the Gemini Developer API.
    pub(crate) fn google() -> Self {
        Self {
            provider: PROVIDER.into(),
        }
    }
}

/// How the id of a tool call the model sent none with begins. The API takes ids only from models
/// that issue them, so an id made here is known at request time and is not sent back. A colon is not
/// a character a Gemini id is made of.
const OWN_ID: &str = "call:";

/// A deterministic id for the call at `index`, which keeps its result matchable.
fn own_id(index: u32) -> ToolCallId {
    ToolCallId::new(format!("{OWN_ID}{index}"))
}

/// Whether `id` was made by this module rather than issued by the model.
fn is_own_id(id: &ToolCallId) -> bool {
    id.as_str().starts_with(OWN_ID)
}

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type GeminiDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl GeminiDecoder {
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
