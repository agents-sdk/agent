//! Response body bytes → spec-conformant events, for any SSE-based protocol. Pure.
//!
//! One value chains the three steps every protocol shares — SSE decoding, the protocol's own event
//! mapping, normalization — so the HTTP shell only feeds network chunks and forwards what comes out,
//! and a protocol implementation is nothing but its [`Mapper`]. `openai_chat` still has its own
//! decoder; it moves here together with its HTTP shell.

#![allow(
    dead_code,
    reason = "its only user, the Messages protocol, has no HTTP shell yet"
)]

use crate::ai::normalize::Normalizer;
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, ErrorKind, StreamEvent};

/// Why a body that ended early failed, for every protocol: the response was still on its way.
pub(crate) const INCOMPLETE: &str = "the stream ended before the response finished";

/// The error for a body that ended before the response was complete.
pub(crate) fn incomplete(provider: Option<&str>) -> Error {
    let err = Error::new(ErrorKind::Network, INCOMPLETE);
    match provider {
        Some(provider) => err.with_provider(provider),
        None => err,
    }
}

/// How a protocol translates its wire events.
///
/// Implementations only translate. They do not have to emit `Start` first, close blocks or send
/// `BlockDone`; the normalizer does. They send `BlockDone` themselves only for values the deltas
/// cannot carry (a signature, a citation, an encrypted block).
pub(crate) trait Mapper: Sized {
    /// Maps one SSE event. An error event becomes `Err`; nothing after it is translated.
    fn map(self, event: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>);

    /// The body ended: returns the trailing events, or the error that explains why the response is
    /// incomplete.
    fn finish(self) -> Result<Vec<StreamEvent>, Error>;
}

/// Response body bytes → spec-conformant events.
#[derive(Clone, Debug)]
pub(crate) struct StreamDecoder<M> {
    sse: SseDecoder,
    mapper: M,
    sink: Sink,
}

/// What becomes of the events a mapper produces.
#[derive(Clone, Debug)]
struct Sink {
    normalizer: Normalizer,
    failed: bool,
}

impl Sink {
    fn new() -> Self {
        Self {
            normalizer: Normalizer::new(),
            failed: false,
        }
    }

    /// Whether more events can still come out: nothing follows an error or the final `Stop`.
    fn alive(&self) -> bool {
        !self.failed && !self.normalizer.is_stopped()
    }

    /// Normalizes what the mapper produced and appends it. An error ends the stream.
    fn absorb(
        &mut self,
        out: &mut Vec<Result<StreamEvent, Error>>,
        result: Result<Vec<StreamEvent>, Error>,
    ) {
        match result {
            Ok(events) => {
                for event in events {
                    let (normalizer, emitted) = std::mem::take(&mut self.normalizer).apply(event);
                    self.normalizer = normalizer;
                    out.extend(emitted.into_iter().map(Ok));
                }
            }
            Err(err) => {
                self.failed = true;
                out.push(Err(err));
            }
        }
    }
}

impl<M: Mapper> StreamDecoder<M> {
    pub(crate) fn new(mapper: M) -> Self {
        Self {
            sse: SseDecoder::new(),
            mapper,
            sink: Sink::new(),
        }
    }

    /// Consumes one network chunk. After an error nothing more is produced.
    pub(crate) fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let Self {
            sse,
            mapper,
            mut sink,
        } = self;
        let (sse, events) = sse.feed(chunk);
        let mut out = Vec::new();
        // The mapper is threaded through the events, one at a time.
        let mapper = events.iter().fold(mapper, |mapper, event| {
            if !sink.alive() {
                return mapper;
            }
            let (mapper, result) = mapper.map(event);
            sink.absorb(&mut out, result);
            mapper
        });
        (Self { sse, mapper, sink }, out)
    }

    /// The body ended.
    pub(crate) fn finish(self) -> Vec<Result<StreamEvent, Error>> {
        let Self {
            sse,
            mapper,
            mut sink,
        } = self;
        let mut out = Vec::new();
        // An event dispatched only because the body ended may be cut short; if it does not parse,
        // the connection was cut, which is a network failure, not a malformed response.
        let cut_off = |err: Error| match err.kind() {
            ErrorKind::Decode => incomplete(err.provider()),
            _ => err,
        };
        let mapper = sse.finish().into_iter().fold(mapper, |mapper, event| {
            if !sink.alive() {
                return mapper;
            }
            let (mapper, result) = mapper.map(&event);
            sink.absorb(&mut out, result.map_err(cut_off));
            mapper
        });
        if sink.alive() {
            sink.absorb(&mut out, mapper.finish());
        }
        out
    }
}
