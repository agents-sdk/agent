//! OpenAI Responses API.
//!
//! Hides from users: the Responses wire format — input and output items, stream events, reasoning
//! items and their encrypted content, usage details — behind the same
//! [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation happens
//! here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP shell
//! only feeds body bytes to [`ResponsesDecoder`] and forwards what comes out.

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
use crate::provider::{Error, ErrorKind, StreamEvent};
use response::ResponseMapper;

/// How a Responses-compatible endpoint differs from OpenAI's own. Today only its name: the
/// `provider_options` namespace and the provider in message metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    pub(crate) provider: String,
}

impl Quirks {
    /// OpenAI's own endpoint.
    pub(crate) fn openai() -> Self {
        Self {
            provider: "openai".into(),
        }
    }
}

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type ResponsesDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl ResponsesDecoder {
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
