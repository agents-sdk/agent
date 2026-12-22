//! Chat Completions stream chunks → `StreamEvent`s. Pure.
//!
//! The mapper only translates. It does not close blocks or emit `BlockDone`; the normalizer does,
//! and it closes a block when the next one starts. The wire has no end for a tool call, so a call
//! that starts while another is being streamed waits for the finish reason; it is let out by
//! `release` when the body ends or fails first.

use std::collections::{BTreeMap, BTreeSet};

use super::Quirks;
use super::error::error_object;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Error, ErrorKind, Executor, Json, Meta, StopReason, StreamEvent, ToolCallId, Usage,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Reasoning,
    Tool,
}

/// A tool call the wire started.
#[derive(Clone, Debug)]
struct Tool {
    /// Our block index.
    index: u32,
    /// The id the wire gave the call, if any.
    id: Option<String>,
    /// The name the wire gave the call; empty when it gave none.
    name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    reasoning_field: Option<String>,
    /// What the endpoint's finish reasons mean beyond the protocol's own.
    finish_reasons: BTreeMap<String, StopReason>,
    /// What the endpoint's error codes mean beyond the protocol's own.
    error_codes: BTreeMap<String, ErrorKind>,
    started: bool,
    done: bool,
    next_index: u32,
    /// The block receiving deltas, if it is a text, reasoning or tool call block.
    current: Option<(Kind, u32)>,
    /// The tool calls by the index the wire gives them, or by their place in the delta when it
    /// gives none. An endpoint that leaves the index out may start several calls at one place.
    tools: BTreeMap<u64, Vec<Tool>>,
    /// The tool calls whose events wait for the one whose block is open, and their events, in
    /// the order they arrived.
    waiting: BTreeSet<u32>,
    held: Vec<StreamEvent>,
    finish: Option<StopReason>,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            reasoning_field: quirks.reasoning_field.clone(),
            finish_reasons: quirks.finish_reasons.clone(),
            error_codes: quirks.error_codes.clone(),
            started: false,
            done: false,
            next_index: 0,
            current: None,
            tools: BTreeMap::new(),
            held: Vec::new(),
            waiting: BTreeSet::new(),
            finish: None,
        }
    }

    /// Maps one SSE event. An error chunk becomes `Err`; the stream should stop there.
    pub(crate) fn map(mut self, sse: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.done {
            return (self, Ok(Vec::new()));
        }
        if sse.data.trim() == "[DONE]" {
            self.done = true;
            let stop = self.stop();
            return (self, Ok(stop));
        }
        let chunk: Json = match serde_json::from_str(&sse.data) {
            Ok(chunk) => chunk,
            Err(e) => {
                let err = Error::new(ErrorKind::Decode, format!("invalid stream chunk: {e}"))
                    .with_provider(self.provider.clone());
                return (self, Err(err));
            }
        };
        if let Some(err) = chunk.get("error").filter(|e| e.is_object()) {
            let err = error_object(err, &self.provider, &self.error_codes);
            return (self, Err(err));
        }
        let mut out = Vec::new();
        let choice = chunk["choices"].get(0);
        // Usage comes on the chunk. Some endpoints (Moonshot's among them) put it on the
        // choice instead; the chunk's own is read when both carry one.
        let reported = chunk
            .get("usage")
            .filter(|usage| usage.is_object())
            .or_else(|| {
                choice
                    .and_then(|choice| choice.get("usage"))
                    .filter(|usage| usage.is_object())
            });
        let has_usage = reported.is_some();
        // A frame with neither a choice nor usage says nothing of the reply: Azure opens a stream
        // with one that holds the prompt's filter results and an empty id and model. The stream
        // starts with the first frame that has either, so `Start` carries what the API states.
        if !self.started && (choice.is_some() || has_usage) {
            self.started = true;
            let mut meta = Meta::default().with_provider(self.provider.clone());
            if let Some(model) = chunk["model"].as_str().filter(|model| !model.is_empty()) {
                meta = meta.with_model(model);
            }
            if let Some(id) = chunk["id"].as_str().filter(|id| !id.is_empty()) {
                meta = meta.with_response_id(id);
            }
            out.push(StreamEvent::Start { meta });
        }
        if let Some(choice) = choice {
            if let Err(err) = self.delta(&choice["delta"], &mut out) {
                return (self, Err(err));
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.finish = Some(self.stop_reason(reason));
                // No delta of a choice follows its finish reason: the tool calls that waited
                // for the one being streamed can go out.
                out.extend(self.release());
            }
        }
        if let Some(reported) = reported {
            out.push(StreamEvent::Usage(usage(reported, &chunk)));
        }
        (self, Ok(out))
    }

    /// The tool calls that waited for the one being streamed, for a body that will not say
    /// whether the reply finished: they are part of what arrived all the same.
    pub(crate) fn release(&mut self) -> Vec<StreamEvent> {
        self.current = None;
        self.waiting.clear();
        std::mem::take(&mut self.held)
    }

    /// The body ended. Without `[DONE]` the response is complete only if a finish reason arrived;
    /// otherwise the connection was cut and the caller gets the partial content with this error.
    pub(crate) fn finish(mut self) -> Result<Vec<StreamEvent>, Error> {
        if self.done {
            return Ok(Vec::new());
        }
        if self.finish.is_some() {
            self.done = true;
            return Ok(self.stop());
        }
        Err(Error::new(
            ErrorKind::Network,
            "the stream ended before the response finished",
        )
        .with_provider(self.provider))
    }

    fn stop(&mut self) -> Vec<StreamEvent> {
        let mut out = self.release();
        // A reply that said nothing is still one, and it names its provider.
        if !self.started {
            self.started = true;
            out.push(StreamEvent::Start {
                meta: Meta::default().with_provider(self.provider.clone()),
            });
        }
        out.push(StreamEvent::Stop {
            reason: self.finish.clone().unwrap_or(StopReason::EndTurn),
            state: None,
        });
        out
    }

    fn delta(&mut self, delta: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        if let Some(field) = &self.reasoning_field {
            if let Some(text) = delta[field.as_str()].as_str() {
                self.text(Kind::Reasoning, text, out);
            }
        }
        match delta.get("content") {
            Some(Json::String(text)) => self.text(Kind::Text, text, out),
            // Mistral's reasoning models answer in parts where OpenAI's own reply is a string:
            // `thinking` parts carry the reasoning and `text` parts the text, each told by its
            // shape rather than by a field a profile would name. The other kinds are left alone.
            Some(Json::Array(parts)) => {
                for part in parts {
                    match part["type"].as_str() {
                        Some("text") => {
                            self.text(Kind::Text, part["text"].as_str().unwrap_or_default(), out);
                        }
                        Some("thinking") => {
                            let thought = part["thinking"]
                                .as_array()
                                .map(|chunks| {
                                    chunks
                                        .iter()
                                        .filter_map(|chunk| {
                                            (chunk["type"] == "text")
                                                .then_some(chunk["text"].as_str())
                                                .flatten()
                                        })
                                        .collect::<Vec<_>>()
                                        .join("")
                                })
                                .unwrap_or_default();
                            self.text(Kind::Reasoning, &thought, out);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for (place, call) in calls.iter().enumerate() {
                self.tool_call(call, place as u64, out)?;
            }
        }
        Ok(())
    }

    /// A delta of text or of reasoning: nothing is said for a piece that is empty. The current
    /// block is kept while the kind stays the same.
    fn text(&mut self, kind: Kind, text: &str, out: &mut Vec<StreamEvent>) {
        if text.is_empty() {
            return;
        }
        let index = self.block(kind);
        let text = text.to_owned();
        out.push(if kind == Kind::Reasoning {
            StreamEvent::ReasoningDelta { index, text }
        } else {
            StreamEvent::TextDelta { index, text }
        });
    }

    /// The block index for a text or reasoning delta: the current block if it is the same kind,
    /// otherwise a new one, which ends the tool call block that was open, if any.
    fn block(&mut self, kind: Kind) -> u32 {
        match self.current {
            Some((k, index)) if k == kind => index,
            _ => {
                let index = self.take_index();
                self.current = Some((kind, index));
                index
            }
        }
    }

    fn take_index(&mut self) -> u32 {
        let index = self.next_index;
        self.next_index += 1;
        index
    }

    /// A tool call is told from the others by its index. An endpoint that leaves the index out
    /// (Moonshot's does) lines the calls up by their place in the delta instead: there a new id,
    /// or another name, starts a call, and a delta with neither continues the last one started.
    fn tool_call(
        &mut self,
        call: &Json,
        place: u64,
        out: &mut Vec<StreamEvent>,
    ) -> Result<(), Error> {
        let key = match call.get("index") {
            None | Some(Json::Null) => None,
            Some(Json::Number(number)) => match number.as_u64() {
                Some(index) => Some(index),
                None => return Err(self.bad_index(&call["index"])),
            },
            Some(other) => return Err(self.bad_index(other)),
        };
        let id = call["id"].as_str().filter(|id| !id.is_empty());
        let name = call["function"]["name"].as_str().unwrap_or_default();
        let last = |key: u64| {
            self.tools
                .get(&key)
                .and_then(|calls| calls.last())
                .map(|tool| (tool.index, tool.name.as_str()))
        };
        let by_id = || {
            id.and_then(|id| {
                self.tools
                    .values()
                    .flatten()
                    .rev()
                    .find(|tool| tool.id.as_deref() == Some(id))
                    .map(|tool| tool.index)
            })
        };
        // What the delta continues: the call of its index; without one, the call of its id, or
        // else the last call started at its place unless the delta names another function.
        let known = match key {
            Some(key) => last(key).map(|call| call.0),
            None if id.is_some() => by_id(),
            None => match last(place) {
                Some((index, started)) if name.is_empty() || name == started => Some(index),
                _ => None,
            },
        };
        let mut events = Vec::with_capacity(2);
        let index = known.unwrap_or_else(|| {
            let index = self.take_index();
            self.tools
                .entry(key.unwrap_or(place))
                .or_default()
                .push(Tool {
                    index,
                    id: id.map(str::to_owned),
                    name: name.to_owned(),
                });
            events.push(StreamEvent::ToolCallStart {
                index,
                // Some endpoints omit the ID; a deterministic one keeps results matchable.
                id: id.map_or_else(|| ToolCallId::new(format!("call_{index}")), ToolCallId::new),
                name: name.to_owned(),
                executor: Executor::Client,
            });
            index
        });
        if let Some(json) = call["function"]["arguments"]
            .as_str()
            .filter(|a| !a.is_empty())
        {
            events.push(StreamEvent::ToolCallDelta {
                index,
                json: json.to_owned(),
            });
        }
        // The wire has no end for a tool call: a block opened for another call would close the
        // one being streamed before the rest of its deltas arrived. So the other calls wait for
        // the finish reason, and a call that waits keeps waiting: its block is not open yet, and
        // a delta let out before its start would be dropped.
        if self.waiting.contains(&index)
            || matches!(self.current, Some((Kind::Tool, open)) if open != index)
        {
            self.waiting.insert(index);
            self.held.append(&mut events);
        } else {
            self.current = Some((Kind::Tool, index));
            out.append(&mut events);
        }
        Ok(())
    }

    /// A tool call whose index is neither a number nor left out cannot be lined up with the
    /// others; the chunk is malformed.
    fn bad_index(&self, index: &Json) -> Error {
        let written = index
            .as_str()
            .map_or_else(|| index.to_string(), str::to_owned);
        Error::new(
            ErrorKind::Decode,
            format!("invalid tool call index `{written}`"),
        )
        .with_provider(self.provider.clone())
    }

    /// Why the choice ended, from the reason the endpoint states for it.
    fn stop_reason(&self, reason: &str) -> StopReason {
        match reason {
            "stop" => StopReason::EndTurn,
            "tool_calls" | "function_call" => StopReason::ToolUse,
            "length" => StopReason::MaxTokens,
            "content_filter" => StopReason::ContentFilter,
            // What the endpoint calls it when the protocol has no word for it: the profile's
            // word, else the reason as written.
            other => self
                .finish_reasons
                .get(other)
                .cloned()
                .unwrap_or_else(|| StopReason::Unknown(other.to_owned())),
        }
    }
}

/// Chat Completions counts cached tokens inside `prompt_tokens` and reasoning tokens inside
/// `completion_tokens`; the spec counts cache reads and writes separately and reasoning inside
/// output. Where the endpoints put the cache reads differs: OpenAI inside
/// `prompt_tokens_details`, `DeepSeek` in `prompt_cache_hit_tokens`, Kimi in a top-level
/// `cached_tokens`. A cache write is reported by OpenRouter-compatible endpoints only.
///
/// xAI counts its reasoning beside `completion_tokens`: its `total_tokens` is the sum of the
/// prompt, the completion and the reasoning, where OpenAI's is of the first two. The body's own
/// total says which it is, and the reasoning joins the output, as the spec counts it.
///
/// What a request cost is read where the endpoint says it, and nowhere else. Venice says it beside
/// the usage on the reply, `cost: { usd, diem }`; a gateway may say it as a number; xAI counts
/// ticks in the usage, `cost_in_usd_ticks`, a tick being 10⁻¹⁰ dollars. `frame` is the chunk the
/// usage was found on.
fn usage(u: &Json, frame: &Json) -> Usage {
    let count = |value: &Json| value.as_u64().unwrap_or(0);
    let prompt = count(&u["prompt_tokens"]);
    let cached = u["prompt_tokens_details"]["cached_tokens"]
        .as_u64()
        .or_else(|| u["prompt_cache_hit_tokens"].as_u64())
        .or_else(|| u["cached_tokens"].as_u64())
        .unwrap_or(0)
        .min(prompt);
    let written = count(&u["prompt_tokens_details"]["cache_write_tokens"]).min(prompt - cached);
    let completion = count(&u["completion_tokens"]);
    let reasoning = u["completion_tokens_details"]["reasoning_tokens"]
        .as_u64()
        .or_else(|| u["reasoning_tokens"].as_u64())
        .unwrap_or(0);
    let beside = reasoning > 0
        && count(&u["total_tokens"]) == prompt.saturating_add(completion).saturating_add(reasoning);
    let output = if beside {
        completion.saturating_add(reasoning)
    } else {
        completion
    };
    let used = Usage::new(prompt - cached - written, output)
        .with_cache(cached, written)
        .with_reasoning(reasoning);
    // The ticks of a request's cost stay below 2^53, where every integer is a float's to hold.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a cost in ticks is far below 2^53"
    )]
    let cost = frame["cost"]["usd"]
        .as_f64()
        .or_else(|| frame["cost"].as_f64())
        .or_else(|| {
            u["cost_in_usd_ticks"]
                .as_u64()
                .map(|ticks| ticks as f64 * 1e-10)
        });
    match cost {
        Some(dollars) => used.with_cost(dollars),
        None => used,
    }
}

#[cfg(test)]
mod tests {
    use super::super::StreamDecoder;
    use super::*;
    use crate::ai::accumulate::Accumulator;
    use crate::ai::normalize::check_order;
    use serde_json::json;

    fn sse(data: &Json) -> SseEvent {
        SseEvent {
            event: None,
            data: data.to_string(),
        }
    }

    #[test]
    fn usage_accounting_moves_cache_out_of_input() {
        let u = usage(
            &json!({
                "prompt_tokens": 1000,
                "completion_tokens": 300,
                "prompt_tokens_details": { "cached_tokens": 800 },
                "completion_tokens_details": { "reasoning_tokens": 200 }
            }),
            &json!({}),
        );
        assert_eq!(
            (u.input, u.cache_read, u.output, u.reasoning),
            (200, 800, 300, 200)
        );
        assert_eq!(u.total_input(), 1000);
    }

    #[test]
    fn usage_counts_the_reasoning_inside_the_output_however_the_endpoint_counts_it() {
        // OpenAI's own: the reasoning is inside the completion, and the total is of two.
        let openai = usage(
            &json!({
                "prompt_tokens": 100,
                "completion_tokens": 300,
                "total_tokens": 400,
                "completion_tokens_details": { "reasoning_tokens": 200 }
            }),
            &json!({}),
        );
        assert_eq!(
            (openai.input, openai.output, openai.reasoning),
            (100, 300, 200)
        );
        assert_eq!(openai.cost, None);
        // xAI's, as the AI SDK recorded it: the reasoning is beside the completion, the total is
        // of three, and the cost comes in ticks of 10⁻¹⁰ dollars.
        let xai = usage(
            &json!({
                "prompt_tokens": 291,
                "completion_tokens": 26,
                "total_tokens": 513,
                "prompt_tokens_details": { "cached_tokens": 290 },
                "completion_tokens_details": { "reasoning_tokens": 196 },
                "cost_in_usd_ticks": 1_330_500
            }),
            &json!({}),
        );
        assert_eq!(
            (xai.input, xai.cache_read, xai.output, xai.reasoning),
            (1, 290, 222, 196)
        );
        assert!((xai.cost.unwrap() - 0.000_133_05).abs() < 1e-15);
        // A total that is not the sum of the three leaves the completion as it is.
        let quiet = usage(
            &json!({
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15,
                "completion_tokens_details": { "reasoning_tokens": 2 }
            }),
            &json!({}),
        );
        assert_eq!((quiet.output, quiet.reasoning), (5, 2));
    }

    #[test]
    fn usage_carries_the_cost_an_endpoint_reports_beside_the_usage() {
        // Venice's, as rig recorded it: said beside the usage, on the last chunk of the stream.
        let venice = usage(
            &json!({ "prompt_tokens": 966, "completion_tokens": 1064, "total_tokens": 2030 }),
            &json!({ "choices": [], "cost": { "diem": 0, "usd": 0.000_256_2 } }),
        );
        assert_eq!((venice.input, venice.output), (966, 1064));
        assert!((venice.cost.unwrap() - 0.000_256_2).abs() < 1e-15);
        // A gateway's number.
        let gateway = usage(&json!({ "prompt_tokens": 1 }), &json!({ "cost": 0.5 }));
        assert_eq!(gateway.cost, Some(0.5));
        // Nothing said in dollars: no cost is guessed, not from another currency, not from a price.
        let diem = usage(
            &json!({ "prompt_tokens": 1 }),
            &json!({ "cost": { "diem": 3 } }),
        );
        assert_eq!(diem.cost, None);
    }

    #[test]
    fn error_chunk_is_classified() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (_, result) = m.map(&sse(
            &json!({ "error": { "message": "Slow down.", "type": "rate_limit_error" } }),
        ));
        let err = result.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.to_string(), "slow down (provider: openai)");
    }

    #[test]
    fn cut_stream_without_finish_reason_is_a_network_error() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, _) = m.map(&sse(
            &json!({ "id": "x", "choices": [{ "delta": { "content": "Hel" } }] }),
        ));
        assert_eq!(m.finish().unwrap_err().kind(), ErrorKind::Network);
    }

    #[test]
    fn missing_done_after_finish_reason_still_stops() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, _) = m.map(&sse(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] }),
        ));
        assert_eq!(
            m.finish().unwrap(),
            vec![StreamEvent::Stop {
                reason: StopReason::MaxTokens,
                state: None
            }]
        );
    }

    #[test]
    fn content_in_parts_reads_its_text_and_thinking() {
        // Mistral's reasoning models: the delta's `content` is an array of parts, not a string.
        // What a frame says of text and reasoning: the kind, its block and its text.
        let said = |events: &[StreamEvent]| -> Vec<(&'static str, u32, String)> {
            events
                .iter()
                .filter_map(|event| match event {
                    StreamEvent::ReasoningDelta { index, text, .. } => {
                        Some(("reasoning", *index, text.clone()))
                    }
                    StreamEvent::TextDelta { index, text, .. } => {
                        Some(("text", *index, text.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, first) = m.map(&sse(&json!({ "choices": [{ "delta": { "content": [
            { "type": "thinking", "thinking": [
                { "type": "text", "text": "Think" },
                { "type": "signature", "text": "not read" }
            ] },
            { "type": "reference", "reference_ids": [1] },
            { "type": "text", "text": "" }
        ] } }] })));
        assert_eq!(
            said(&first.unwrap()),
            [("reasoning", 0, "Think".to_owned())]
        );
        let (m, second) = m.map(&sse(&json!({ "choices": [{ "delta": { "content": [
            { "type": "thinking", "thinking": [{ "type": "text", "text": "ing" }] },
            { "type": "text", "text": "Answer" }
        ] } }] })));
        // The reasoning goes on in its block, and the text opens one of its own.
        assert_eq!(
            said(&second.unwrap()),
            [
                ("reasoning", 0, "ing".to_owned()),
                ("text", 1, "Answer".to_owned())
            ]
        );
        // A string is read as before.
        let (_, third) = m.map(&sse(&json!({ "choices": [{ "delta": {
            "content": "!", "tool_calls": null
        } }] })));
        assert_eq!(said(&third.unwrap()), [("text", 1, "!".to_owned())]);
    }

    #[test]
    fn a_frame_without_a_choice_or_usage_does_not_start_the_stream() {
        // Azure's first frame: the prompt's filter results, and an empty id and model.
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, first) = m.map(&sse(
            &json!({ "id": "", "model": "", "choices": [], "prompt_filter_results": [] }),
        ));
        assert_eq!(first.unwrap(), []);
        let (_, second) = m.map(&sse(
            &json!({ "id": "chatcmpl-1", "model": "gpt-5-nano", "choices": [{ "delta": { "content": "Hi" } }] }),
        ));
        let second = second.unwrap();
        let [StreamEvent::Start { meta }, delta] = &second[..] else {
            panic!("{second:?}")
        };
        assert_eq!(meta.provider.as_deref(), Some("openai"));
        assert_eq!(meta.model.as_deref(), Some("gpt-5-nano"));
        assert_eq!(meta.response_id.as_deref(), Some("chatcmpl-1"));
        assert!(
            matches!(delta, StreamEvent::TextDelta { text, .. } if text == "Hi"),
            "{delta:?}"
        );
    }

    #[test]
    fn a_stream_that_says_nothing_still_starts_and_names_its_provider() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, first) = m.map(&sse(
            &json!({ "id": "", "model": "", "choices": [], "prompt_filter_results": [] }),
        ));
        assert_eq!(first.unwrap(), []);
        let (_, out) = m.map(&SseEvent {
            event: None,
            data: "[DONE]".to_owned(),
        });
        let out = out.unwrap();
        let [StreamEvent::Start { meta }, stop] = &out[..] else {
            panic!("{out:?}")
        };
        assert_eq!(meta.provider.as_deref(), Some("openai"));
        assert_eq!(meta.model, None);
        assert!(matches!(stop, StreamEvent::Stop { .. }), "{stop:?}");
    }
    /// The tool calls a chunk started: block, id and name.
    fn starts(out: &[StreamEvent]) -> Vec<(u32, &str, &str)> {
        out.iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallStart {
                    index, id, name, ..
                } => Some((*index, id.as_str(), name.as_str())),
                _ => None,
            })
            .collect()
    }

    /// The argument pieces a chunk carried: block and piece.
    fn deltas(out: &[StreamEvent]) -> Vec<(u32, &str)> {
        out.iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallDelta { index, json } => Some((*index, json.as_str())),
                _ => None,
            })
            .collect()
    }

    /// Feeds a body through the decoder as the shell does and hands back what came out, the
    /// failure last if there was one.
    fn decode(chunks: &[Json]) -> (Vec<StreamEvent>, Option<Error>) {
        let mut text = String::new();
        for chunk in chunks {
            text.push_str("data: ");
            text.push_str(&chunk.to_string());
            text.push_str("\n\n");
        }
        let (decoder, mut items) = StreamDecoder::new(&Quirks::openai()).feed(text.as_bytes());
        items.extend(decoder.finish());
        let failure = match items.pop() {
            Some(Err(err)) => Some(err),
            other => {
                items.extend(other);
                None
            }
        };
        let events = items.into_iter().map(|item| item.unwrap()).collect();
        (events, failure)
    }

    /// A tool call whose delta carries no index is told from the others by its place. The wire
    /// interleaves the two calls; the second waits for the first, whose deltas stay together.
    #[test]
    fn a_tool_call_without_an_index_is_told_by_its_place() {
        let chunk = |delta: Json| json!({ "choices": [{ "index": 0, "delta": delta }] });
        let (mapper, out) = ResponseMapper::new(&Quirks::openai()).map(&sse(&chunk(json!({
            "tool_calls": [
                { "id": "a", "type": "function", "function": { "name": "weather", "arguments": "" } },
                { "id": "b", "type": "function", "function": { "name": "time", "arguments": "" } }
            ]
        }))));
        assert_eq!(starts(&out.unwrap()), [(0, "a", "weather")]);
        // The arguments that follow carry neither an index nor an id: the place says which call.
        let (mapper, out) = mapper.map(&sse(&chunk(json!({
            "tool_calls": [
                { "function": { "arguments": "{\"city\":\"Paris\"}" } },
                { "function": { "arguments": "{\"zone\":\"UTC\"}" } }
            ]
        }))));
        assert_eq!(deltas(&out.unwrap()), [(0, "{\"city\":\"Paris\"}")]);
        // The finish reason lets the second call go, whole.
        let (_, out) = mapper.map(&sse(&json!({
            "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }]
        })));
        let out = out.unwrap();
        assert_eq!(starts(&out), [(1, "b", "time")]);
        assert_eq!(deltas(&out), [(1, "{\"zone\":\"UTC\"}")]);
    }

    /// An endpoint that leaves the index out starts a second call where the first one was when
    /// the calls come one after the other: its id, or another name, tells it from a continuation.
    #[test]
    fn an_indexless_call_that_starts_where_another_ended_is_another_call() {
        let (events, failure) = decode(&[
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "id": "a", "type": "function", "function": { "name": "weather", "arguments": "" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "function": { "arguments": "{\"city\":\"Paris\"}" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "id": "b", "type": "function", "function": { "name": "time", "arguments": "" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "function": { "arguments": "{\"zone\":\"UTC\"}" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
        ]);
        assert!(failure.is_none(), "{failure:?}");
        check_order(&events).unwrap();
        let calls: Vec<_> = events
            .iter()
            .fold(Accumulator::new(), Accumulator::apply)
            .message()
            .tool_calls()
            .map(|call| {
                (
                    call.id.as_str().to_owned(),
                    call.name.clone(),
                    call.args.clone(),
                )
            })
            .collect();
        assert_eq!(
            calls,
            [
                ("a".into(), "weather".into(), json!({ "city": "Paris" })),
                ("b".into(), "time".into(), json!({ "zone": "UTC" }))
            ]
        );
    }

    /// The calls that waited for the one being streamed are not lost with a body that is cut:
    /// they go out before the error, with whatever of their arguments arrived.
    #[test]
    fn a_body_that_is_cut_hands_over_the_calls_that_waited() {
        let (events, failure) = decode(&[
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "id": "a", "type": "function", "function": { "name": "weather", "arguments": "" } },
                { "id": "b", "type": "function", "function": { "name": "time", "arguments": "" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "function": { "arguments": "{\"city\":\"Paris\"}" } },
                { "function": { "arguments": "{\"zone\":\"UT" } }
            ] } }] }),
        ]);
        assert_eq!(failure.unwrap().kind(), ErrorKind::Network);
        assert_eq!(starts(&events), [(0, "a", "weather"), (1, "b", "time")]);
        assert_eq!(
            deltas(&events),
            [(0, "{\"city\":\"Paris\"}"), (1, "{\"zone\":\"UT")]
        );
    }

    /// The same when a chunk cannot be read: the calls that waited go out before the failure.
    #[test]
    fn the_calls_that_waited_go_out_before_a_failed_chunk() {
        let (events, failure) = decode(&[
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "id": "a", "type": "function", "function": { "name": "weather", "arguments": "{}" } },
                { "id": "b", "type": "function", "function": { "name": "time", "arguments": "{}" } }
            ] } }] }),
            json!({ "error": { "message": "Slow down.", "type": "rate_limit_error" } }),
        ]);
        assert_eq!(failure.unwrap().kind(), ErrorKind::RateLimited);
        assert_eq!(starts(&events), [(0, "a", "weather"), (1, "b", "time")]);
    }

    #[test]
    fn a_tool_call_index_that_is_not_a_number_is_a_malformed_chunk() {
        let err = ResponseMapper::new(&Quirks::openai())
            .map(&sse(&json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "index": "not-a-number", "id": "a", "function": { "name": "weather", "arguments": "{}" } }
            ] } }] })))
            .1
            .err()
            .unwrap();
        assert_eq!(err.kind(), ErrorKind::Decode);
        assert_eq!(
            err.to_string(),
            "invalid tool call index `not-a-number` (provider: openai)"
        );
    }

    /// A call that waits keeps waiting while text comes in between: the text opens a block of
    /// its own, and the call's deltas that follow are not let out before its start.
    #[test]
    fn a_call_that_waits_keeps_waiting_through_text_in_between() {
        let (events, failure) = decode(&[
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "index": 0, "id": "a", "type": "function", "function": { "name": "weather", "arguments": "" } },
                { "index": 1, "id": "b", "type": "function", "function": { "name": "time", "arguments": "" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "index": 0, "function": { "arguments": "{\"city\":\"Paris\"}" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "content": "Checking." } }] }),
            json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [
                { "index": 1, "function": { "arguments": "{\"zone\":\"UTC\"}" } }
            ] } }] }),
            json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
        ]);
        assert!(failure.is_none(), "{failure:?}");
        check_order(&events).unwrap();
        let message = events
            .iter()
            .fold(Accumulator::new(), Accumulator::apply)
            .message();
        assert_eq!(message.text(), "Checking.");
        let calls: Vec<_> = message
            .tool_calls()
            .map(|call| (call.id.as_str().to_owned(), call.args.clone()))
            .collect();
        assert_eq!(
            calls,
            [
                ("a".into(), json!({ "city": "Paris" })),
                ("b".into(), json!({ "zone": "UTC" }))
            ]
        );
    }

    /// Some endpoints put the usage on the choice instead of the chunk; the chunk's own wins.
    #[test]
    fn usage_is_read_from_the_chunk_or_else_from_the_choice() {
        let usage_of = |chunk: &Json| -> Vec<(u64, u64)> {
            let out = ResponseMapper::new(&Quirks::openai())
                .map(&sse(chunk))
                .1
                .unwrap();
            out.iter()
                .filter_map(|event| match event {
                    StreamEvent::Usage(usage) => Some((usage.input, usage.output)),
                    _ => None,
                })
                .collect()
        };
        let on_the_choice = json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop",
            "usage": { "prompt_tokens": 12, "completion_tokens": 5 } }] });
        assert_eq!(usage_of(&on_the_choice), [(12, 5)]);
        let mut on_both = on_the_choice.clone();
        on_both["usage"] = json!({ "prompt_tokens": 99, "completion_tokens": 33 });
        assert_eq!(usage_of(&on_both), [(99, 33)]);
        assert_eq!(
            usage_of(&json!({ "choices": [{ "index": 0, "delta": { "content": "a" } }] })),
            []
        );
    }

    #[test]
    fn usage_counts_cache_reads_and_writes_as_the_endpoints_report_them() {
        // A top-level `cached_tokens` (Kimi), a cache write in the details, reasoning at the top.
        let read = usage(
            &json!({
                "prompt_tokens": 100, "completion_tokens": 40, "cached_tokens": 30,
                "prompt_tokens_details": { "cache_write_tokens": 20 }, "reasoning_tokens": 10
            }),
            &json!({}),
        );
        assert_eq!((read.input, read.output), (50, 40));
        assert_eq!((read.cache_read, read.cache_write), (30, 20));
        assert_eq!(read.reasoning, 10);
        // The details' `cached_tokens` come before the top-level one; a write cannot exceed what
        // is left of the prompt.
        let read = usage(
            &json!({
                "prompt_tokens": 100, "completion_tokens": 40,
                "prompt_tokens_details": { "cached_tokens": 80, "cache_write_tokens": 40 }
            }),
            &json!({}),
        );
        assert_eq!(read.input, 0);
        assert_eq!((read.cache_read, read.cache_write), (80, 20));
    }
}
