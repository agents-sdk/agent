//! Amazon Bedrock: the Converse API.
//!
//! Hides from users: the Converse wire format — the AWS event stream that carries a reply, the
//! content blocks, the tool results, the reasoning signatures, the usage and the exceptions —
//! behind the same [`StreamEvent`](crate::provider::StreamEvent)s and errors as every other
//! protocol. Only translation happens here; ordering is guaranteed by the normalizer and
//! accumulation by the library. The HTTP shell only feeds body bytes to [`ConverseDecoder`] and
//! forwards what comes out.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod error;
mod request;
mod response;

pub(crate) use error::{exception, status_error};
pub(crate) use request::{request_body, stream_path};
pub(crate) use response::{EventStream, Frame};

use super::pipeline::{Framing, Mapper, Pipeline};
use crate::provider::{Error, StreamEvent};
use response::ConverseMapper;

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "bedrock";

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type ConverseDecoder = Pipeline<EventStream, ConverseMapper>;

impl ConverseDecoder {
    /// A decoder for a new stream.
    pub(crate) fn new() -> Self {
        Self::of(EventStream::new(), ConverseMapper::new())
    }
}

impl Mapper for ConverseMapper {
    type Frame = Frame;

    fn map(self, frame: &Frame) -> (Self, Result<Vec<StreamEvent>, Error>) {
        ConverseMapper::map(self, frame)
    }

    fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        ConverseMapper::finish(&self)
    }
}

/// AWS's binary event stream: one frame per event, checked by its CRCs.
impl Framing for EventStream {
    type Frame = Frame;

    fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<Frame, Error>>) {
        EventStream::feed(self, chunk)
    }

    fn finish(self) -> Result<Vec<Frame>, Error> {
        EventStream::finish(&self).map(|()| Vec::new())
    }
}

#[cfg(test)]
mod replay_tests;
