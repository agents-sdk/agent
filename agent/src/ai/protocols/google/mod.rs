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

use crate::ai::normalize::Normalizer;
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

/// Response body bytes → spec-conformant events: SSE decoding, event mapping and normalization in
/// one pure value. The HTTP shell feeds it network chunks and forwards what comes out.
#[derive(Clone, Debug)]
pub(crate) struct GeminiDecoder {
    sse: SseDecoder,
    mapper: ResponseMapper,
    normalizer: Normalizer,
    failed: bool,
}

impl GeminiDecoder {
    /// A decoder for a new stream.
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            sse: SseDecoder::new(),
            mapper: ResponseMapper::new(quirks),
            normalizer: Normalizer::new(),
            failed: false,
        }
    }

    /// Consumes one network chunk. After an error nothing more is produced.
    pub(crate) fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let (sse, events) = self.sse.feed(chunk);
        events.iter().fold(
            (Self { sse, ..self }, Vec::new()),
            |(this, mut out), event| {
                let (this, items) = this.step(event, false);
                out.extend(items);
                (this, out)
            },
        )
    }

    /// The body ended.
    pub(crate) fn finish(self) -> Vec<Result<StreamEvent, Error>> {
        // An event dispatched only because the body ended may be cut short; if it does not parse,
        // the connection was cut, which is a network failure, not a malformed response.
        let tail = self.sse.clone().finish();
        let (this, mut out) = tail
            .iter()
            .fold((self, Vec::new()), |(this, mut out), event| {
                let (this, items) = this.step(event, true);
                out.extend(items);
                (this, out)
            });
        if !this.alive() {
            return out;
        }
        let result = this.mapper.clone().finish();
        let (_, items) = this.absorb(result);
        out.extend(items);
        out
    }

    /// Whether more events can still come out: nothing follows an error or the final `Stop`.
    fn alive(&self) -> bool {
        !self.failed && !self.normalizer.is_stopped()
    }

    /// Maps and normalizes one SSE event, unless the stream already ended. A `tail` event was
    /// dispatched only because the body ended.
    fn step(self, event: &SseEvent, tail: bool) -> (Self, Vec<Result<StreamEvent, Error>>) {
        if !self.alive() {
            return (self, Vec::new());
        }
        let (mapper, result) = self.mapper.map(event);
        let result = if tail {
            result.map_err(cut_off)
        } else {
            result
        };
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

/// A tail event that does not parse was cut by the connection: a network failure, not a malformed
/// response.
fn cut_off(err: Error) -> Error {
    if err.kind() == ErrorKind::Decode {
        return response::incomplete(err.provider().unwrap_or_default());
    }
    err
}

#[cfg(test)]
mod replay_tests;
