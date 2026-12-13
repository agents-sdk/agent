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

use crate::ai::normalize::Normalizer;
use crate::provider::{Error, StreamEvent};
use response::ConverseMapper;

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "bedrock";

/// Response body bytes → spec-conformant events: event stream decoding, event mapping and
/// normalization in one pure value. The HTTP shell feeds it network chunks and forwards what comes
/// out.
#[derive(Clone, Debug)]
pub(crate) struct ConverseDecoder {
    stream: EventStream,
    mapper: ConverseMapper,
    normalizer: Normalizer,
    failed: bool,
}

impl ConverseDecoder {
    /// A decoder for a new stream.
    pub(crate) fn new() -> Self {
        Self {
            stream: EventStream::new(),
            mapper: ConverseMapper::new(),
            normalizer: Normalizer::new(),
            failed: false,
        }
    }

    /// Consumes one network chunk. After an error nothing more is produced.
    pub(crate) fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let (stream, frames) = self.stream.feed(chunk);
        frames.into_iter().fold(
            (Self { stream, ..self }, Vec::new()),
            |(this, mut out), frame| match frame {
                Ok(frame) => {
                    let (this, items) = this.step(&frame);
                    out.extend(items);
                    (this, out)
                }
                // A frame that does not parse ends the stream.
                Err(err) => {
                    out.push(Err(err));
                    (
                        Self {
                            failed: true,
                            ..this
                        },
                        out,
                    )
                }
            },
        )
    }

    /// The body ended.
    pub(crate) fn finish(self) -> Vec<Result<StreamEvent, Error>> {
        if !self.alive() {
            return Vec::new();
        }
        let result = match self.stream.finish() {
            Err(err) => Err(err),
            Ok(()) => self.mapper.finish(),
        };
        self.absorb(result).1
    }

    /// Whether more events can still come out: nothing follows an error or the final `Stop`.
    fn alive(&self) -> bool {
        !self.failed && !self.normalizer.is_stopped()
    }

    /// Maps and normalizes one frame, unless the stream already ended.
    fn step(self, frame: &Frame) -> (Self, Vec<Result<StreamEvent, Error>>) {
        if !self.alive() {
            return (self, Vec::new());
        }
        let (mapper, result) = self.mapper.map(frame);
        Self { mapper, ..self }.absorb(result)
    }

    /// Normalizes what the mapper produced. An error ends the stream.
    fn absorb(
        self,
        result: Result<Vec<StreamEvent>, Error>,
    ) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let mut out = Vec::new();
        let mut normalizer = self.normalizer;
        let failed = match result {
            Ok(events) => {
                for event in events {
                    let (next, emitted) = normalizer.apply(event);
                    normalizer = next;
                    out.extend(emitted.into_iter().map(Ok));
                }
                self.failed
            }
            Err(err) => {
                out.push(Err(err));
                true
            }
        };
        (
            Self {
                normalizer,
                failed,
                ..self
            },
            out,
        )
    }
}

#[cfg(test)]
mod replay_tests;
