//! Anthropic Messages API.
//!
//! Hides from users: the Messages wire format — block types, stream events, thinking signatures,
//! cache accounting and error types — behind the same
//! [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation happens
//! here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP shell
//! only feeds body bytes to [`MessagesDecoder`] and forwards what comes out.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod error;
mod request;
mod response;

pub(crate) use error::{status_error, stream_error};
pub(crate) use request::request_body;

use super::pipeline::{Mapper, Pipeline};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, ErrorKind, StreamEvent};
use response::{ResponseMapper, incomplete};

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "anthropic";

/// How a Messages-compatible endpoint differs from Anthropic's own. Today only its name: the
/// `provider_options` namespace and the provider in message metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    pub(crate) provider: String,
}

impl Quirks {
    /// Anthropic's own endpoint.
    pub(crate) fn anthropic() -> Self {
        Self {
            provider: PROVIDER.into(),
        }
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
