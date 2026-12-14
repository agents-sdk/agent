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
#[cfg(feature = "reqwest")]
mod provider;
mod request;
mod response;

#[cfg(feature = "reqwest")]
pub(crate) use provider::OpenAiChat;

pub(crate) use error::{error_object, status_error};
pub(crate) use request::request_body;

use std::collections::BTreeMap;

use crate::ai::normalize::Normalizer;
use crate::ai::sse::SseDecoder;
use crate::provider::{Error, ErrorKind, StopReason, StreamEvent};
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

/// How a compatible endpoint differs from OpenAI's own. Loaded from a profile's `[quirks]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    /// The profile ID: names the `provider_options` namespace and the provider in message metadata.
    pub(crate) provider: String,
    /// The request field for the output-token limit.
    pub(crate) max_tokens_field: MaxTokensField,
    /// Send the system prompt with the `developer` role instead of `system`.
    pub(crate) developer_role: bool,
    /// The delta field carrying reasoning text (`reasoning_content`, `reasoning`), if any.
    pub(crate) reasoning_field: Option<String>,
    /// Whether the reasoning of an assistant message goes back with the next request.
    pub(crate) send_reasoning: SendReasoning,
    /// Whether the endpoint reports usage in the stream when asked to.
    pub(crate) usage_in_stream: UsageInStream,
    /// Which structured-output mode the endpoint supports.
    pub(crate) structured_output: StructuredOutput,
    /// The finish reasons the endpoint sends beyond the protocol's own (`stop`, `tool_calls`,
    /// `length`, `content_filter`), and what each one means here.
    pub(crate) finish_reasons: BTreeMap<String, StopReason>,
    /// The codes the endpoint's errors carry beyond the protocol's own, and what each one means
    /// here.
    pub(crate) error_codes: BTreeMap<String, ErrorKind>,
}

impl Quirks {
    /// The protocol as its reference implementation speaks it, under a profile's name: what a
    /// profile that declares no quirks gets.
    pub(crate) fn neutral(provider: &str) -> Self {
        Self {
            provider: provider.into(),
            ..Self::openai()
        }
    }

    /// OpenAI's own endpoint.
    pub(crate) fn openai() -> Self {
        Self {
            provider: "openai".into(),
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            developer_role: false,
            reasoning_field: None,
            send_reasoning: SendReasoning::Never,
            usage_in_stream: UsageInStream::End,
            structured_output: StructuredOutput::JsonSchema,
            finish_reasons: BTreeMap::new(),
            error_codes: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaxTokensField {
    MaxCompletionTokens,
    MaxTokens,
}

/// Whether an assistant message's reasoning goes back to the endpoint with the next request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendReasoning {
    /// Never: Chat Completions has no field for it, and OpenAI's own endpoint drops it.
    Never,
    /// The reasoning of the current turn — the assistant messages after the last user
    /// message — goes back in the reasoning field. A thinking model that calls tools needs
    /// it there to go on where it left off.
    CurrentTurn,
    /// The reasoning of every assistant message goes back in the reasoning field, closed turns
    /// included: the endpoint reads what it sent, under the field it sent it in.
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsageInStream {
    /// Usage arrives in a final chunk when `stream_options.include_usage` is set.
    End,
    /// The endpoint never reports usage while streaming.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StructuredOutput {
    JsonSchema,
    JsonObject,
    None,
}

#[cfg(test)]
mod replay_tests;

#[cfg(all(test, feature = "reqwest"))]
mod http_tests;
