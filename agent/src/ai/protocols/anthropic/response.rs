//! Messages API stream events → `StreamEvent`s. Pure.
//!
//! The mapper only translates. It does not emit `Start` first and does not close plain text blocks;
//! the normalizer does. It sends `BlockDone` itself only where the wire carries a value the deltas
//! cannot: a thinking signature, citations, an encrypted block, or a block this version does not know.

use std::collections::{BTreeMap, BTreeSet};

use super::Quirks;
use super::error::stream_error;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Meta, Reasoning, StopReason,
    StreamEvent, Text, ToolCallId, Unknown, Usage,
};

/// What the block at one wire index holds.
#[derive(Clone, Debug)]
enum Block {
    Text {
        text: String,
        annotations: Vec<Annotation>,
    },
    Thinking {
        text: String,
        signature: String,
    },
    /// `tool_use`: the client runs the tool.
    ToolUse,
    /// `server_tool_use` and `mcp_tool_use`: the provider already ran the tool. The events show the
    /// call; the block is kept whole, because sending it back needs fields the call cannot carry.
    /// Its input is streamed like any other tool's, so the argument text is collected here too.
    ServerToolUse {
        raw: Json,
        json: String,
    },
    /// A block type this version does not know, kept whole so it can be sent back unchanged.
    Unknown {
        raw: Json,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    started: bool,
    done: bool,
    stop: Option<StopReason>,
    usage: Usage,
    blocks: BTreeMap<u32, Block>,
    /// Blocks that received `content_block_stop`; a late delta or a repeated stop changes nothing.
    stopped: BTreeSet<u32>,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            started: false,
            done: false,
            stop: None,
            usage: Usage::default(),
            blocks: BTreeMap::new(),
            stopped: BTreeSet::new(),
        }
    }

    fn message_start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let message = &data["message"];
        if !self.started {
            self.started = true;
            let mut meta = Meta::default().with_provider(self.provider.clone());
            if let Some(model) = message["model"].as_str() {
                meta = meta.with_model(model);
            }
            if let Some(id) = message["id"].as_str() {
                meta = meta.with_response_id(id);
            }
            out.push(StreamEvent::Start { meta });
        }
        self.track_usage(&message["usage"], out);
    }

    fn message_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        if let Some(reason) = data["delta"]["stop_reason"].as_str() {
            self.stop = Some(stop_reason(reason));
        }
        self.track_usage(&data["usage"], out);
    }

    /// Merges a usage frame into the running total and reports it when something changed.
    fn track_usage(&mut self, usage: &Json, out: &mut Vec<StreamEvent>) {
        if let Some(next) = self.merge_usage(usage) {
            self.usage = next.clone();
            out.push(StreamEvent::Usage(next));
        }
    }

    /// Usage is cumulative across `message_start` and `message_delta`. A count that arrives replaces
    /// the earlier one; a count that is missing or null keeps it, because gateways send nulls and a
    /// frame may carry fields another lacked. Nothing ever decreases.
    fn merge_usage(&self, usage: &Json) -> Option<Usage> {
        if !usage.is_object() {
            return None;
        }
        let count = |key: &str| usage[key].as_u64();
        let later = |new: Option<u64>, previous: u64| new.map_or(previous, |n| n.max(previous));
        let next = Usage::new(
            later(count("input_tokens"), self.usage.input),
            later(count("output_tokens"), self.usage.output),
        )
        .with_cache(
            later(count("cache_read_input_tokens"), self.usage.cache_read),
            later(count("cache_creation_input_tokens"), self.usage.cache_write),
        )
        // Thinking tokens are part of the output, reported separately; never billed twice.
        .with_reasoning(later(
            usage["output_tokens_details"]["thinking_tokens"].as_u64(),
            self.usage.reasoning,
        ));
        (next != self.usage).then_some(next)
    }

    fn block_start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data, &self.provider)?;
        let block = &data["content_block"];
        self.stopped.remove(&index);
        match block["type"].as_str().unwrap_or_default() {
            "text" => {
                let text = block["text"].as_str().unwrap_or_default().to_owned();
                out.extend(
                    non_empty(text.clone()).map(|text| StreamEvent::TextDelta { index, text }),
                );
                self.blocks.insert(
                    index,
                    Block::Text {
                        text,
                        annotations: Vec::new(),
                    },
                );
            }
            "thinking" => {
                let text = block["thinking"].as_str().unwrap_or_default().to_owned();
                out.extend(
                    non_empty(text.clone()).map(|text| StreamEvent::ReasoningDelta { index, text }),
                );
                let signature = block["signature"].as_str().unwrap_or_default().to_owned();
                self.blocks
                    .insert(index, Block::Thinking { text, signature });
            }
            "tool_use" => {
                Self::tool_call(index, block, Executor::Client, out);
                self.blocks.insert(index, Block::ToolUse);
            }
            "server_tool_use" | "mcp_tool_use" => {
                let json = whole_input(block).map_or_else(String::new, ToString::to_string);
                Self::tool_call(index, block, Executor::Provider, out);
                self.blocks.insert(
                    index,
                    Block::ServerToolUse {
                        raw: block.clone(),
                        json,
                    },
                );
            }
            // Complete on arrival: an encrypted block has no text and no deltas.
            "redacted_thinking" => {
                if let Some(encrypted) = block["data"].as_str().filter(|d| !d.is_empty()) {
                    out.push(StreamEvent::BlockDone {
                        index,
                        content: Content::Reasoning(Reasoning {
                            text: String::new(),
                            signature: None,
                            encrypted: Some(encrypted.to_owned()),
                        }),
                    });
                }
            }
            _ => {
                self.blocks
                    .insert(index, Block::Unknown { raw: block.clone() });
            }
        }
        Ok(())
    }

    /// The input is usually streamed as fragments. A deferred tool's input arrives whole instead and
    /// is then the start of the argument text; an empty object means "fragments follow".
    fn tool_call(index: u32, block: &Json, executor: Executor, out: &mut Vec<StreamEvent>) {
        // Some gateways omit the ID; a deterministic one keeps results matchable.
        let id = block["id"].as_str().map_or_else(
            || ToolCallId::new(format!("toolu_{index}")),
            ToolCallId::new,
        );
        out.push(StreamEvent::ToolCallStart {
            index,
            id,
            name: block["name"].as_str().unwrap_or_default().to_owned(),
            executor,
        });
        if let Some(input) = whole_input(block) {
            out.push(StreamEvent::ToolCallDelta {
                index,
                json: input.to_string(),
            });
        }
    }

    fn delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data, &self.provider)?;
        if self.stopped.contains(&index) {
            return Ok(());
        }
        let delta = &data["delta"];
        let kind = delta["type"].as_str().unwrap_or("delta");
        let piece = |key: &str| {
            delta[key]
                .as_str()
                .filter(|piece| !piece.is_empty())
                .map(str::to_owned)
        };
        match (self.blocks.get_mut(&index), kind) {
            (Some(Block::Text { text, .. }), "text_delta") => {
                if let Some(piece) = piece("text") {
                    text.push_str(&piece);
                    out.push(StreamEvent::TextDelta { index, text: piece });
                }
            }
            (Some(Block::Text { annotations, .. }), "citations_delta") => {
                annotations.push(citation(&delta["citation"], &self.provider));
            }
            (Some(Block::Thinking { text, .. }), "thinking_delta") => {
                if let Some(piece) = piece("thinking") {
                    text.push_str(&piece);
                    out.push(StreamEvent::ReasoningDelta { index, text: piece });
                }
            }
            // A signature may arrive in pieces and is only complete at the end of the block.
            (Some(Block::Thinking { signature, .. }), "signature_delta") => {
                if let Some(piece) = piece("signature") {
                    signature.push_str(&piece);
                }
            }
            // The wire sends an empty fragment before the real ones; it carries nothing.
            (Some(Block::ToolUse), "input_json_delta") => {
                if let Some(json) = piece("partial_json") {
                    out.push(StreamEvent::ToolCallDelta { index, json });
                }
            }
            (Some(Block::ServerToolUse { json, .. }), "input_json_delta") => {
                if let Some(piece) = piece("partial_json") {
                    json.push_str(&piece);
                    out.push(StreamEvent::ToolCallDelta { index, json: piece });
                }
            }
            // A delta this version does not know, or one for a block it never saw start, is kept.
            _ => out.push(StreamEvent::Unknown(unknown(kind, data, &self.provider))),
        }
        Ok(())
    }

    fn block_stop(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data, &self.provider)?;
        if !self.stopped.insert(index) {
            return Ok(());
        }
        match self.blocks.get(&index) {
            // Citations exist only on the complete block, so it is the complete block that is sent.
            Some(Block::Text { text, annotations }) if !annotations.is_empty() => {
                out.push(StreamEvent::BlockDone {
                    index,
                    content: Content::Text(Text {
                        text: text.clone(),
                        annotations: annotations.clone(),
                    }),
                });
            }
            // The signature arrives after the last delta; without it the thinking cannot be replayed.
            Some(Block::Thinking { text, signature }) if !signature.is_empty() => {
                out.push(StreamEvent::BlockDone {
                    index,
                    content: Content::Reasoning(Reasoning {
                        text: text.clone(),
                        signature: Some(signature.clone()),
                        encrypted: None,
                    }),
                });
            }
            Some(Block::ToolUse) => out.push(StreamEvent::ToolCallEnd { index }),
            // The block as it started held only a preview of the input; the streamed fragments are
            // the input, so the block that goes back carries them.
            Some(Block::ServerToolUse { raw, json }) => {
                let mut complete = raw.clone();
                if !json.is_empty() {
                    complete["input"] =
                        serde_json::from_str(json).unwrap_or_else(|_| Json::String(json.clone()));
                }
                out.push(StreamEvent::BlockDone {
                    index,
                    content: Content::Unknown(unknown(
                        kind_or(raw["type"].as_str(), "unknown"),
                        &complete,
                        &self.provider,
                    )),
                });
            }
            Some(Block::Unknown { raw }) => out.push(StreamEvent::BlockDone {
                index,
                content: Content::Unknown(unknown(
                    kind_or(raw["type"].as_str(), "unknown"),
                    raw,
                    &self.provider,
                )),
            }),
            _ => {}
        }
        Ok(())
    }

    fn stop_event(&self) -> StreamEvent {
        StreamEvent::Stop {
            reason: self.stop.clone().unwrap_or(StopReason::EndTurn),
            state: None,
        }
    }
}

impl ResponseMapper {
    /// Maps one SSE event. An error event becomes `Err`; nothing after it is translated.
    pub(super) fn map(mut self, event: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.done {
            return (self, Ok(Vec::new()));
        }
        let data: Json = match serde_json::from_str(&event.data) {
            Ok(data) => data,
            Err(e) => {
                let err = Error::new(ErrorKind::Decode, format!("invalid stream event: {e}"))
                    .with_provider(self.provider.clone());
                return (self, Err(err));
            }
        };
        // Every implementation dispatches on the JSON `type`; the `event:` line only mirrors it.
        let kind = data["type"].as_str().or(event.event.as_deref());
        let mut out = Vec::new();
        let result = match kind {
            Some("message_start") => {
                self.message_start(&data, &mut out);
                Ok(())
            }
            Some("content_block_start") => self.block_start(&data, &mut out),
            Some("content_block_delta") => self.delta(&data, &mut out),
            Some("content_block_stop") => self.block_stop(&data, &mut out),
            Some("message_delta") => {
                self.message_delta(&data, &mut out);
                Ok(())
            }
            Some("message_stop") => {
                self.done = true;
                out.push(self.stop_event());
                Ok(())
            }
            Some("ping") => Ok(()),
            Some("error") => {
                // An error ends the response; nothing after it is translated.
                self.done = true;
                Err(stream_error(&data["error"], &self.provider))
            }
            // An event this version does not know is kept, not dropped: a consumer may understand it.
            _ => {
                out.push(StreamEvent::Unknown(unknown(
                    kind_or(kind, "event"),
                    &data,
                    &self.provider,
                )));
                Ok(())
            }
        };
        (self, result.map(|()| out))
    }

    /// The body ended: the trailing events, or the error that explains why the response is incomplete.
    pub(super) fn finish(mut self) -> Result<Vec<StreamEvent>, Error> {
        if self.done {
            return Ok(Vec::new());
        }
        // Nothing follows the stop reason but `message_stop`, so a connection dropped in between
        // still delivered the whole response.
        if self.stop.is_some() {
            self.done = true;
            return Ok(vec![self.stop_event()]);
        }
        Err(incomplete(&self.provider))
    }
}

/// The error for a body that ended before the response was complete.
pub(super) fn incomplete(provider: &str) -> Error {
    Error::new(
        ErrorKind::Network,
        "the stream ended before the response finished",
    )
    .with_provider(provider)
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The input of a `tool_use` block, unless it is the empty object that announces fragments.
fn whole_input(block: &Json) -> Option<&Json> {
    let Json::Object(fields) = &block["input"] else {
        return None;
    };
    (!fields.is_empty()).then_some(&block["input"])
}

fn kind_or<'a>(kind: Option<&'a str>, fallback: &'a str) -> &'a str {
    kind.unwrap_or(fallback)
}

fn unknown(kind: &str, raw: &Json, provider: &str) -> Unknown {
    Unknown::new(kind, raw.clone()).with_provider(provider)
}

fn index_of(data: &Json, provider: &str) -> Result<u32, Error> {
    data["index"]
        .as_u64()
        .and_then(|index| u32::try_from(index).ok())
        .ok_or_else(|| {
            Error::new(ErrorKind::Decode, "stream event has no content block index")
                .with_provider(provider)
        })
}

/// Thinking tokens are part of the output; `refusal` is the model's content filter stopping it.
/// Reasons this version does not know are kept as written, so a consumer can still act on them.
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::ContentFilter,
        other => StopReason::Unknown(other.to_owned()),
    }
}

/// A citation reduced to the fields every kind shares. Document citations point at a passage of a
/// titled document; search citations add a URL.
fn citation(raw: &Json, provider: &str) -> Annotation {
    let field = |key: &str| raw[key].as_str().map(str::to_owned);
    match raw["type"].as_str() {
        Some("char_location" | "page_location" | "content_block_location") => {
            Annotation::Citation {
                url: None,
                title: field("document_title"),
                quote: field("cited_text"),
            }
        }
        Some("web_search_result_location" | "search_result_location") => Annotation::Citation {
            url: field("url"),
            title: field("title"),
            quote: field("cited_text"),
        },
        _ => Annotation::Unknown(unknown(
            kind_or(raw["type"].as_str(), "citation"),
            raw,
            provider,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::anthropic::PROVIDER;
    use serde_json::json;

    fn sse(event: &str, data: &Json) -> SseEvent {
        SseEvent {
            event: Some(event.to_owned()),
            data: data.to_string(),
        }
    }

    fn run(mapper: ResponseMapper, events: &[SseEvent]) -> (ResponseMapper, Vec<StreamEvent>) {
        events
            .iter()
            .fold((mapper, Vec::new()), |(m, mut out), event| {
                let (m, result) = m.map(event);
                out.extend(result.expect("the events are valid"));
                (m, out)
            })
    }

    #[test]
    fn usage_is_cumulative_and_never_decreases() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::anthropic()),
            &[
                sse(
                    "message_start",
                    &json!({ "type": "message_start", "message": { "id": "msg_1", "model": "claude", "usage": { "input_tokens": 4, "cache_creation_input_tokens": 96, "cache_read_input_tokens": 15948, "output_tokens": 8 } } }),
                ),
                // A gateway zeroes the input and sends nulls for the cache; neither may count.
                sse(
                    "message_delta",
                    &json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "input_tokens": 0, "cache_read_input_tokens": null, "output_tokens": 69, "output_tokens_details": { "thinking_tokens": 7 } } }),
                ),
            ],
        );
        let usage: Vec<_> = out
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Usage(u) => Some(u.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(usage.len(), 2);
        assert_eq!(
            (
                usage[0].input,
                usage[0].cache_read,
                usage[0].cache_write,
                usage[0].output
            ),
            (4, 15948, 96, 8)
        );
        assert_eq!(
            (
                usage[1].input,
                usage[1].cache_read,
                usage[1].cache_write,
                usage[1].output,
                usage[1].reasoning
            ),
            (4, 15948, 96, 69, 7)
        );
        assert_eq!(usage[1].total_input(), 16048);
        assert_eq!(
            usage[1].cost, None,
            "the framework holds no prices; cost stays unset"
        );
        assert_eq!(m.usage, usage[1]);
    }

    #[test]
    fn usage_without_new_counts_emits_nothing() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::anthropic()),
            &[
                sse(
                    "message_start",
                    &json!({ "type": "message_start", "message": { "usage": { "input_tokens": 3, "output_tokens": 1 } } }),
                ),
                sse(
                    "message_delta",
                    &json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" } }),
                ),
            ],
        );
        assert_eq!(
            out.iter()
                .filter(|e| matches!(e, StreamEvent::Usage(_)))
                .count(),
            1
        );
        assert_eq!(m.usage.output, 1);
    }

    #[test]
    fn stop_reasons() {
        for (wire, expected) in [
            ("end_turn", StopReason::EndTurn),
            ("tool_use", StopReason::ToolUse),
            ("max_tokens", StopReason::MaxTokens),
            ("model_context_window_exceeded", StopReason::MaxTokens),
            ("stop_sequence", StopReason::StopSequence),
            ("refusal", StopReason::ContentFilter),
            ("pause_turn", StopReason::Unknown("pause_turn".into())),
            ("compaction", StopReason::Unknown("compaction".into())),
        ] {
            assert_eq!(stop_reason(wire), expected, "{wire}");
        }
    }

    #[test]
    fn an_error_event_stops_the_stream() {
        let (m, result) = ResponseMapper::new(&Quirks::anthropic()).map(&sse(
            "error",
            &json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } }),
        ));
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Overloaded);
        // Nothing is translated after an error, not even a stop.
        let (_, result) = m.map(&sse("message_stop", &json!({ "type": "message_stop" })));
        assert_eq!(result.unwrap(), Vec::<StreamEvent>::new());
    }

    #[test]
    fn events_without_their_block_are_kept_not_guessed() {
        let (_, out) = run(
            ResponseMapper::new(&Quirks::anthropic()),
            &[sse(
                "content_block_delta",
                &json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "orphan" } }),
            )],
        );
        assert!(
            matches!(&out[..], [StreamEvent::Unknown(u)] if u.kind == "text_delta" && u.provider.as_deref() == Some(PROVIDER))
        );
    }

    #[test]
    fn an_event_without_an_index_is_a_decode_error() {
        let (_, result) = ResponseMapper::new(&Quirks::anthropic()).map(&sse(
            "content_block_start",
            &json!({ "type": "content_block_start", "content_block": { "type": "text" } }),
        ));
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Decode);
    }

    #[test]
    fn citations_become_annotations() {
        let document = citation(
            &json!({ "type": "char_location", "cited_text": "passage", "document_index": 0, "document_title": "Policy", "start_char_index": 1, "end_char_index": 8 }),
            PROVIDER,
        );
        assert_eq!(
            document,
            Annotation::Citation {
                url: None,
                title: Some("Policy".into()),
                quote: Some("passage".into())
            }
        );
        let web = citation(
            &json!({ "type": "web_search_result_location", "cited_text": "passage", "url": "https://example.com", "title": "Example", "encrypted_index": "Enc" }),
            PROVIDER,
        );
        assert_eq!(
            web,
            Annotation::Citation {
                url: Some("https://example.com".into()),
                title: Some("Example".into()),
                quote: Some("passage".into())
            }
        );
        assert!(
            matches!(citation(&json!({ "type": "new_kind", "x": 1 }), PROVIDER), Annotation::Unknown(u) if u.kind == "new_kind")
        );
    }
}
