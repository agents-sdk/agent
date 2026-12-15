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

use crate::ai::normalize::Normalizer;
use crate::ai::sse::SseDecoder;
use std::sync::Arc;
use std::time::Duration;

use super::{Decoder, Endpoint};
use crate::provider::{Error, ErrorKind, Json, Request, StreamEvent};
use response::ResponseMapper;

/// Response body bytes → spec-conformant events: SSE decoding, chunk mapping and normalization in
/// one pure value. The HTTP shell feeds it network chunks and forwards what comes out.
#[derive(Clone, Debug)]
pub(crate) struct StreamDecoder {
    sse: SseDecoder,
    mapper: ResponseMapper,
    normalizer: Normalizer,
    failed: bool,
}

impl StreamDecoder {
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
        let this = Self { sse, ..self };
        events
            .iter()
            .fold((this, Vec::new()), |(this, out), event| {
                this.map(out, |mapper| mapper.map(event))
            })
    }

    /// The body ended.
    pub(crate) fn finish(self) -> Vec<Result<StreamEvent, Error>> {
        // An event dispatched only because the body ended may be cut short; if it does not parse,
        // the connection was cut, which is a network failure, not a malformed response.
        let tail = self.sse.clone().finish();
        let (this, out) = tail.iter().fold((self, Vec::new()), |(this, out), event| {
            this.map(out, |m| {
                let (m, result) = m.map(event);
                let result = result.map_err(|e| match e.kind() {
                    ErrorKind::Decode => Error::new(
                        ErrorKind::Network,
                        "the stream ended before the response finished",
                    )
                    .with_provider(e.provider().unwrap_or_default()),
                    _ => e,
                });
                (m, result)
            })
        });
        // The tool calls that waited for the one being streamed are part of what arrived, whether
        // or not the body says that the reply finished.
        let (this, out) = this.map(out, |mut mapper| {
            let held = mapper.release();
            (mapper, Ok(held))
        });
        this.map(out, |mapper| {
            let result = mapper.clone().finish();
            (mapper, result)
        })
        .1
    }

    fn map(
        mut self,
        mut out: Vec<Result<StreamEvent, Error>>,
        step: impl FnOnce(ResponseMapper) -> (ResponseMapper, Result<Vec<StreamEvent>, Error>),
    ) -> (Self, Vec<Result<StreamEvent, Error>>) {
        if self.failed || self.normalizer.is_stopped() {
            return (self, out);
        }
        let (mapper, result) = step(self.mapper);
        self.mapper = mapper;
        let (events, failure) = match result {
            Ok(events) => (events, None),
            Err(err) => (self.mapper.release(), Some(err)),
        };
        for event in events {
            let (normalizer, emitted) = self.normalizer.apply(event);
            self.normalizer = normalizer;
            out.extend(emitted.into_iter().map(Ok));
        }
        if let Some(err) = failure {
            self.failed = true;
            out.push(Err(err));
        }
        (self, out)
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
    fn request_body(&self, req: &Request) -> Result<Json, Error> {
        request_body(req, &self.0)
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

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        status_error(status, body, retry_after, &self.0)
    }
}

/// The pure decoder behind the object-safe interface; `None` only while a chunk is being fed.
impl Decoder for Option<StreamDecoder> {
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<StreamEvent, Error>> {
        match self.take() {
            Some(decoder) => {
                let (decoder, out) = decoder.feed(chunk);
                *self = Some(decoder);
                out
            }
            None => Vec::new(),
        }
    }

    fn finish(self: Box<Self>) -> Vec<Result<StreamEvent, Error>> {
        (*self).map(StreamDecoder::finish).unwrap_or_default()
    }
}

#[cfg(test)]
mod replay_tests;

#[cfg(all(test, feature = "reqwest"))]
mod http_tests;
