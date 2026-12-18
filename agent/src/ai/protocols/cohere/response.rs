//! Native chat API stream events → `StreamEvent`s. Pure.
//!
//! The mapper only translates. One reply is told of by server-sent events: a content part — text,
//! or thinking — opens with `content-start`, grows with `content-delta` and closes with
//! `content-end`; a tool call likewise (`tool-call-start`, `tool-call-delta`, `tool-call-end`), its
//! arguments arriving as fragments of JSON text; the plan the model makes before its calls arrives
//! as `tool-plan-delta` and is a reasoning block; a citation arrives whole in `citation-start` and
//! is kept on the text part it was stated in; `message-end` carries the finish reason and the
//! usage.
//!
//! Each block gets an index of ours, in the order the reply opens it: the API numbers content
//! parts, tool calls and citations each from zero, and a folded message is ordered by index.
//! `BlockDone` is sent when a part closes, because what closes it carries what its deltas cannot:
//! the citations of a text, and the arguments of a call as JSON — `null`, or nothing at all, for a
//! call to a tool that takes no arguments.

use std::collections::BTreeMap;

use serde_json::json;

use super::Quirks;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Meta, Reasoning, StopReason,
    StreamEvent, Text, ToolCall, ToolCallId, Unknown, Usage,
};

/// What one content part holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Thinking,
    /// A type this version does not know: its deltas are kept whole, as unknown events.
    Other,
}

/// One content part, from `content-start` to `content-end`.
#[derive(Clone, Debug)]
struct Part {
    /// Our block index.
    index: u32,
    kind: Kind,
    /// What the deltas carried.
    streamed: String,
    /// The citations stated while this part was the one being written.
    citations: Vec<Annotation>,
}

/// One tool call, from `tool-call-start` to `tool-call-end`.
#[derive(Clone, Debug)]
struct Call {
    /// Our block index.
    index: u32,
    id: String,
    name: String,
    /// What the deltas carried, as the model wrote it.
    arguments: String,
}

/// How far the stream has got. The reply is named once, by its first event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    AwaitingStart,
    Started,
    Ended,
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    stage: Stage,
    next_index: u32,
    /// Content parts by the index their events name them by, while they are open.
    parts: BTreeMap<u64, Part>,
    /// Tool calls by the index their events name them by, while they are open.
    calls: BTreeMap<u64, Call>,
    /// The block the tool plan is written to, from its first delta until the first call begins.
    plan: Option<(u32, String)>,
    /// Citations that arrived while no text part was being written: they go on the next one.
    pending: Vec<(Annotation, Json)>,
    /// Whether a call the client is to run was started in this reply.
    called: bool,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            stage: Stage::AwaitingStart,
            next_index: 0,
            parts: BTreeMap::new(),
            calls: BTreeMap::new(),
            plan: None,
            pending: Vec::new(),
            called: false,
        }
    }

    /// Maps one SSE event. An unreadable event is an error, which ends the stream.
    pub(super) fn map(mut self, sse: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.stage == Stage::Ended || sse.data.trim().is_empty() {
            return (self, Ok(Vec::new()));
        }
        // The sentinel after the last event, which the API sends with no event name; nothing
        // follows it.
        if sse.data.trim() == "[DONE]" {
            return (self, Ok(Vec::new()));
        }
        let data: Json = match serde_json::from_str(&sse.data) {
            Ok(data) => data,
            Err(e) => {
                let err = Error::new(ErrorKind::Decode, format!("invalid stream event: {e}"))
                    .with_provider(self.provider.clone());
                return (self, Err(err));
            }
        };
        // Every implementation dispatches on the JSON `type`; the `event:` line only mirrors it.
        let kind = data["type"].as_str().or(sse.event.as_deref());
        let mut out = Vec::new();
        let result = match kind {
            Some("message-start") => {
                self.start(data["id"].as_str(), &mut out);
                Ok(())
            }
            Some("content-start") => {
                self.start(None, &mut out);
                self.content_start(&data, &mut out);
                Ok(())
            }
            Some("content-delta") => {
                self.start(None, &mut out);
                self.content_delta(&data, &mut out);
                Ok(())
            }
            Some("content-end") => {
                self.start(None, &mut out);
                self.content_end(&data, &mut out);
                Ok(())
            }
            Some("tool-plan-delta") => {
                self.start(None, &mut out);
                self.plan_delta(&data, &mut out);
                Ok(())
            }
            Some("tool-call-start") => {
                self.start(None, &mut out);
                self.call_start(&data, &mut out);
                Ok(())
            }
            Some("tool-call-delta") => {
                self.start(None, &mut out);
                self.call_delta(&data, &mut out);
                Ok(())
            }
            Some("tool-call-end") => {
                self.start(None, &mut out);
                self.call_end(&data, &mut out);
                Ok(())
            }
            Some("citation-start") => {
                self.start(None, &mut out);
                self.citation(&data, &mut out);
                Ok(())
            }
            // The API closes a citation by its index alone; the citation arrived whole.
            Some("citation-end") => Ok(()),
            Some("message-end") => {
                self.start(None, &mut out);
                self.end(&data, &mut out);
                Ok(())
            }
            // An event this version does not know is kept, not dropped: a consumer may understand it.
            _ => {
                self.start(None, &mut out);
                out.push(StreamEvent::Unknown(
                    Unknown::new(kind.unwrap_or("event"), data.clone())
                        .with_provider(&self.provider),
                ));
                Ok(())
            }
        };
        (self, result.map(|()| out))
    }

    /// The body ended. The response is complete only if `message-end` arrived; otherwise the
    /// connection was cut and the caller gets the partial content with this error.
    pub(super) fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        if self.stage == Stage::Ended {
            return Ok(Vec::new());
        }
        Err(Error::new(
            ErrorKind::Network,
            "the stream ended before the response finished",
        )
        .with_provider(self.provider))
    }

    fn take_index(&mut self) -> u32 {
        let index = self.next_index;
        self.next_index += 1;
        index
    }

    /// The reply is named once, by its first event: `message-start` carries the id.
    fn start(&mut self, id: Option<&str>, out: &mut Vec<StreamEvent>) {
        if self.stage != Stage::AwaitingStart {
            return;
        }
        self.stage = Stage::Started;
        let mut meta = Meta::default().with_provider(self.provider.clone());
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            meta = meta.with_response_id(id);
        }
        out.push(StreamEvent::Start { meta });
    }

    fn wire_index(data: &Json) -> u64 {
        data["index"].as_u64().unwrap_or(0)
    }

    /// The kind of a content part, from its start event or from the field its delta carries.
    fn kind_of(content: &Json) -> Kind {
        match content["type"].as_str() {
            Some("thinking") => Kind::Thinking,
            Some("text") => Kind::Text,
            Some(_) => Kind::Other,
            // A delta names its part by the one field it carries.
            None if content.get("thinking").is_some() => Kind::Thinking,
            None => Kind::Text,
        }
    }

    /// The part an event names, opened by its start event — or by its first delta, should the
    /// start have been lost.
    fn part_at(&mut self, data: &Json, kind: Kind) -> u32 {
        let at = Self::wire_index(data);
        if let Some(part) = self.parts.get(&at) {
            return part.index;
        }
        let index = self.take_index();
        self.parts.insert(
            at,
            Part {
                index,
                kind,
                streamed: String::new(),
                citations: Vec::new(),
            },
        );
        index
    }

    fn content_start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let content = &data["delta"]["message"]["content"];
        let kind = Self::kind_of(content);
        let index = self.part_at(data, kind);
        // The start can carry text of its own.
        if let Some(text) = content["text"].as_str().filter(|t| !t.is_empty()) {
            self.grow(index, Kind::Text, text, out);
        }
        if let Some(thinking) = content["thinking"].as_str().filter(|t| !t.is_empty()) {
            self.grow(index, Kind::Thinking, thinking, out);
        }
        if kind == Kind::Other {
            out.push(StreamEvent::Unknown(
                Unknown::new("content-start", data.clone()).with_provider(&self.provider),
            ));
        }
    }

    /// One delta, appended to its part and streamed.
    fn grow(&mut self, index: u32, kind: Kind, text: &str, out: &mut Vec<StreamEvent>) {
        if let Some(part) = self.parts.values_mut().find(|part| part.index == index) {
            part.streamed.push_str(text);
        }
        match kind {
            Kind::Text => out.push(StreamEvent::TextDelta {
                index,
                text: text.to_owned(),
            }),
            Kind::Thinking => out.push(StreamEvent::ReasoningDelta {
                index,
                text: text.to_owned(),
            }),
            Kind::Other => {}
        }
    }

    fn content_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let content = &data["delta"]["message"]["content"];
        let at = Self::wire_index(data);
        // A part that is open takes the one field it holds; a delta carrying another is not its
        // text. A part no start announced is named by the one field its delta carries.
        let (kind, text) = match self.parts.get(&at).map(|part| part.kind) {
            Some(Kind::Text) => (Kind::Text, content["text"].as_str()),
            Some(Kind::Thinking) => (Kind::Thinking, content["thinking"].as_str()),
            // Nothing this version reads: kept whole, not dropped.
            Some(Kind::Other) => {
                out.push(StreamEvent::Unknown(
                    Unknown::new("content-delta", data.clone()).with_provider(&self.provider),
                ));
                return;
            }
            None => match (content["text"].as_str(), content["thinking"].as_str()) {
                (Some(text), _) => (Kind::Text, Some(text)),
                (None, Some(thinking)) => (Kind::Thinking, Some(thinking)),
                (None, None) => {
                    out.push(StreamEvent::Unknown(
                        Unknown::new("content-delta", data.clone()).with_provider(&self.provider),
                    ));
                    return;
                }
            },
        };
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return;
        };
        let index = self.part_at(data, kind);
        self.grow(index, kind, text, out);
    }

    fn content_end(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let at = Self::wire_index(data);
        match self.parts.remove(&at) {
            // Its events were kept whole as they arrived.
            Some(Part {
                kind: Kind::Other, ..
            }) => out.push(StreamEvent::Unknown(
                Unknown::new("content-end", data.clone()).with_provider(&self.provider),
            )),
            Some(part) => {
                let part = self.take_pending(part);
                Self::close_part(&part, out);
            }
            None => {}
        }
    }

    /// Citations that waited for a text part go on it.
    fn take_pending(&mut self, part: Part) -> Part {
        if part.kind != Kind::Text || self.pending.is_empty() {
            return part;
        }
        Part {
            citations: part
                .citations
                .into_iter()
                .chain(self.pending.drain(..).map(|(annotation, _)| annotation))
                .collect(),
            ..part
        }
    }

    /// A part, complete: what was streamed, and what its closing carries — the citations of a
    /// text. A part that streamed nothing is no block.
    fn close_part(part: &Part, out: &mut Vec<StreamEvent>) {
        let content = match part.kind {
            _ if part.streamed.is_empty() => return,
            Kind::Text => Content::Text(Text {
                text: part.streamed.clone(),
                annotations: part.citations.clone(),
            }),
            Kind::Thinking => Content::Reasoning(Reasoning::new(part.streamed.clone())),
            Kind::Other => return,
        };
        out.push(StreamEvent::BlockDone {
            index: part.index,
            content,
        });
    }

    /// A fragment of the plan the model makes before its tool calls. The plan has no start event:
    /// its first delta opens the block.
    fn plan_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let Some(text) = data["delta"]["message"]["tool_plan"]
            .as_str()
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        // A fragment after the plan closed (a call began) opens a block of its own.
        let index = if let Some((index, written)) = self.plan.as_mut() {
            written.push_str(text);
            *index
        } else {
            let index = self.take_index();
            self.plan = Some((index, text.to_owned()));
            index
        };
        out.push(StreamEvent::ReasoningDelta {
            index,
            text: text.to_owned(),
        });
    }

    /// The plan is whole once the calls it plans begin, or the reply ends.
    fn close_plan(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some((index, written)) = self.plan.take() {
            if !written.is_empty() {
                out.push(StreamEvent::BlockDone {
                    index,
                    content: Content::Reasoning(Reasoning::new(written)),
                });
            }
        }
    }

    fn call_start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        self.close_plan(out);
        let at = Self::wire_index(data);
        if self.calls.contains_key(&at) {
            return;
        }
        let call = &data["delta"]["message"]["tool_calls"];
        let (Some(id), Some(name)) = (call["id"].as_str(), call["function"]["name"].as_str())
        else {
            // A call with no id or no name cannot be run: kept whole.
            out.push(StreamEvent::Unknown(
                Unknown::new("tool-call-start", data.clone()).with_provider(&self.provider),
            ));
            return;
        };
        let index = self.take_index();
        let arguments = call["function"]["arguments"].as_str().unwrap_or_default();
        out.push(StreamEvent::ToolCallStart {
            index,
            id: ToolCallId::new(id),
            name: name.to_owned(),
            executor: Executor::Client,
        });
        self.calls.insert(
            at,
            Call {
                index,
                id: id.to_owned(),
                name: name.to_owned(),
                arguments: arguments.to_owned(),
            },
        );
        self.called = true;
        // The start can carry arguments of its own.
        if !arguments.is_empty() {
            out.push(StreamEvent::ToolCallDelta {
                index,
                json: arguments.to_owned(),
            });
        }
    }

    fn call_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let Some(fragment) = data["delta"]["message"]["tool_calls"]["function"]["arguments"]
            .as_str()
            .filter(|fragment| !fragment.is_empty())
        else {
            return;
        };
        let at = Self::wire_index(data);
        match self.calls.get_mut(&at) {
            Some(call) => {
                call.arguments.push_str(fragment);
                out.push(StreamEvent::ToolCallDelta {
                    index: call.index,
                    json: fragment.to_owned(),
                });
            }
            // Arguments of a call no start announced cannot be run: kept whole.
            None => out.push(StreamEvent::Unknown(
                Unknown::new("tool-call-delta", data.clone()).with_provider(&self.provider),
            )),
        }
    }

    /// A call, complete: what was streamed, and its arguments as JSON. The API writes `null`, or
    /// nothing at all, for a call to a tool that takes no arguments: both are no arguments.
    fn call_end(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let at = Self::wire_index(data);
        let Some(call) = self.calls.remove(&at) else {
            return;
        };
        out.push(StreamEvent::ToolCallEnd { index: call.index });
        let written = call.arguments.trim();
        let arguments = match written {
            "" | "null" => json!({}),
            _ => serde_json::from_str(call.arguments.as_str())
                .unwrap_or_else(|_| Json::String(call.arguments.clone())),
        };
        out.push(StreamEvent::BlockDone {
            index: call.index,
            content: Content::ToolCall(
                ToolCall::new(call.id, call.name, arguments).with_executor(Executor::Client),
            ),
        });
    }

    /// The citations of a `citation-start` event: one, or a list. Each goes on the text part being
    /// written, as a citation of the document it names; one that names no document (a tool's
    // output) is not a citation of a source, and is kept whole.
    fn citation(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let citations = &data["delta"]["message"]["citations"];
        let listed: Vec<&Json> = match citations {
            Json::Array(items) => items.iter().collect(),
            citation @ Json::Object(_) => vec![citation],
            // Stated without a citation.
            _ => return,
        };
        for raw in listed {
            let Some(annotation) = document_cited(raw) else {
                // A citation of a tool's output alone is no citation of a source: dropped, as
                // the AI SDK drops it. Any other is kept whole: a consumer may understand it.
                if !cites_a_tool_alone(raw) {
                    out.push(StreamEvent::Unknown(
                        Unknown::new("citation", raw.clone()).with_provider(&self.provider),
                    ));
                }
                continue;
            };
            match self
                .parts
                .values_mut()
                .rev()
                .find(|part| part.kind == Kind::Text)
            {
                Some(part) => part.citations.push(annotation),
                None => self.pending.push((annotation, raw.clone())),
            }
        }
    }

    /// The reply's end: every block still open is complete; then the usage, when one is stated,
    /// and the reason. A reply that states an error keeps its text, as an event this version does
    /// not interpret.
    fn end(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        self.stage = Stage::Ended;
        self.close_plan(out);
        let open: Vec<Part> = self.parts.values().cloned().collect();
        self.parts.clear();
        for part in open {
            let part = self.take_pending(part);
            Self::close_part(&part, out);
        }
        for (_, raw) in self.pending.drain(..) {
            out.push(StreamEvent::Unknown(
                Unknown::new("citation", raw).with_provider(&self.provider),
            ));
        }
        let delta = &data["delta"];
        if let Some(error) = delta["error"].as_str().filter(|error| !error.is_empty()) {
            out.push(StreamEvent::Unknown(
                Unknown::new("error", json!({ "error": error })).with_provider(&self.provider),
            ));
        }
        // A usage that was not stated is not one of no tokens.
        if delta["usage"].is_object() {
            out.push(StreamEvent::Usage(usage(&delta["usage"])));
        }
        let reason = match delta["finish_reason"].as_str() {
            Some(reason) => stop_of(reason),
            // The end came without a reason: the reply is over, and a call the client is to run
            // is what it waits for, as the agent API's end is read.
            None if self.called => StopReason::ToolUse,
            None => StopReason::EndTurn,
        };
        out.push(StreamEvent::Stop {
            reason,
            state: None,
        });
    }
}

/// Whether a citation names the output of a tool alone, and no document.
fn cites_a_tool_alone(citation: &Json) -> bool {
    citation["sources"]
        .as_array()
        .is_some_and(|sources| sources.iter().all(|source| source["type"] == "tool"))
}

/// A citation as an annotation: the document it names, by title, and the passage of the answer it
/// covers as its quote. Offsets are the API's own and stay in the raw event.
fn document_cited(citation: &Json) -> Option<Annotation> {
    let document = citation["sources"].as_array()?.iter().find_map(|source| {
        source["document"]
            .as_object()
            .filter(|_| source["type"].is_null() || source["type"] == "document")
    })?;
    Some(Annotation::Citation {
        url: document
            .get("url")
            .and_then(Json::as_str)
            .map(str::to_owned),
        // A document without a title is still a document, as the AI SDK names it.
        title: Some(
            document
                .get("title")
                .and_then(Json::as_str)
                .unwrap_or("Document")
                .to_owned(),
        ),
        quote: citation["text"].as_str().map(str::to_owned),
    })
}

/// How a `finish_reason` ends the turn. `ERROR`, `TIMEOUT` and any reason the API does not
/// document are kept as they are named.
fn stop_of(reason: &str) -> StopReason {
    match reason {
        "COMPLETE" => StopReason::EndTurn,
        "STOP_SEQUENCE" => StopReason::StopSequence,
        "MAX_TOKENS" => StopReason::MaxTokens,
        "TOOL_CALL" => StopReason::ToolUse,
        other => StopReason::Unknown(other.to_owned()),
    }
}

/// The API counts cached tokens inside `tokens.input_tokens` and reasoning tokens inside
/// `tokens.output_tokens`; the spec counts cache reads apart and reasoning inside output. The
/// `billed_units` are units Cohere bills, not tokens, and are not read as any. The API states no
/// price, so no cost is guessed.
fn usage(u: &Json) -> Usage {
    let tokens = &u["tokens"];
    let input = count(&tokens["input_tokens"]);
    let read = count(&u["cached_tokens"]).min(input);
    Usage::new(input - read, count(&tokens["output_tokens"]))
        .with_cache(read, 0)
        .with_reasoning(count(&tokens["reasoning_tokens"]))
}

/// A token count, as a number or as the digits of one.
fn count(value: &Json) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|digits| digits.trim().parse().ok()))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapper() -> ResponseMapper {
        ResponseMapper::new(&Quirks::new("cohere"))
    }

    fn sse(event: &str, data: &str) -> SseEvent {
        SseEvent {
            event: Some(event.to_owned()),
            data: data.to_owned(),
        }
    }

    /// Feeds events one by one and returns what came out, and how the body ended.
    fn run(events: &[SseEvent]) -> (Vec<StreamEvent>, Option<Error>) {
        let mut mapper = mapper();
        let mut out = Vec::new();
        for event in events {
            let (next, items) = mapper.map(event);
            mapper = next;
            out.extend(items.unwrap());
        }
        match mapper.finish() {
            Ok(tail) => out.extend(tail),
            Err(err) => return (out, Some(err)),
        }
        (out, None)
    }

    fn text(stream: &[StreamEvent]) -> String {
        stream
            .iter()
            .filter_map(|event| match event {
                StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn shapes(stream: &[StreamEvent]) -> Vec<String> {
        stream
            .iter()
            .map(|event| match event {
                StreamEvent::TextDelta { index, text } => format!("text {index} {text:?}"),
                StreamEvent::ReasoningDelta { index, text } => format!("thinking {index} {text:?}"),
                StreamEvent::ToolCallStart { index, name, .. } => {
                    format!("call-start {index} {name}")
                }
                StreamEvent::ToolCallDelta { index, .. } => format!("call-delta {index}"),
                StreamEvent::ToolCallEnd { index } => format!("call-end {index}"),
                StreamEvent::BlockDone { index, .. } => format!("done {index}"),
                _ => String::new(),
            })
            .filter(|line| !line.is_empty())
            .collect()
    }

    #[test]
    fn usage_accounting_moves_the_cache_out_of_the_input() {
        // The usage of the AI SDK's recorded text reply.
        let used = usage(&json!({
            "billed_units": { "input_tokens": 12, "output_tokens": 7 },
            "tokens": { "input_tokens": 507, "output_tokens": 10 },
            "cached_tokens": 448
        }));
        assert_eq!(
            (used.input, used.cache_read, used.cache_write),
            (59, 448, 0)
        );
        assert_eq!((used.output, used.reasoning), (10, 0));
        assert_eq!(used.cost, None);
        // Reasoning is inside the output; the AI SDK's own example.
        let used = usage(&json!({
            "billed_units": { "input_tokens": 3, "output_tokens": 4 },
            "tokens": { "input_tokens": 120, "output_tokens": 45, "reasoning_tokens": 5 },
            "cached_tokens": 20
        }));
        assert_eq!((used.input, used.cache_read), (100, 20));
        assert_eq!((used.output, used.reasoning), (45, 5));
        // Absent, or billed units alone: nothing is read as tokens.
        assert_eq!(usage(&json!(null)), Usage::new(0, 0));
        assert_eq!(
            usage(&json!({ "billed_units": { "input_tokens": 3, "output_tokens": 4 } })),
            Usage::new(0, 0)
        );
        // A cache count past the input is no more than the input.
        assert_eq!(
            usage(&json!({ "tokens": { "input_tokens": 5 }, "cached_tokens": 9 })).input,
            0
        );
    }

    #[test]
    fn finish_reasons_map_to_stop_reasons() {
        for (reason, expected) in [
            ("COMPLETE", StopReason::EndTurn),
            ("STOP_SEQUENCE", StopReason::StopSequence),
            ("MAX_TOKENS", StopReason::MaxTokens),
            ("TOOL_CALL", StopReason::ToolUse),
            ("ERROR", StopReason::Unknown("ERROR".into())),
            ("TIMEOUT", StopReason::Unknown("TIMEOUT".into())),
            ("NEW", StopReason::Unknown("NEW".into())),
        ] {
            assert_eq!(stop_of(reason), expected, "{reason}");
        }
    }

    /// A `tool-call-delta` event as the API writes it.
    fn call_delta(index: u64, arguments: &str) -> SseEvent {
        sse(
            "tool-call-delta",
            &json!({
                "type": "tool-call-delta",
                "index": index,
                "delta": { "message": { "tool_calls": { "function": { "arguments": arguments } } } }
            })
            .to_string(),
        )
    }

    #[test]
    fn a_part_without_a_start_and_a_call_without_one_lose_nothing() {
        let (stream, error) = run(&[
            sse("message-start", r#"{"type":"message-start","id":"m1"}"#),
            // No `content-start` came for part 0.
            sse(
                "content-delta",
                r#"{"type":"content-delta","index":0,"delta":{"message":{"content":{"text":"Hi"}}}}"#,
            ),
            sse("content-end", r#"{"type":"content-end","index":0}"#),
            // Arguments of a call no start announced.
            call_delta(0, "{"),
            sse(
                "message-end",
                r#"{"type":"message-end","delta":{"finish_reason":"COMPLETE","usage":null}}"#,
            ),
        ]);
        assert!(error.is_none(), "{error:?}");
        assert_eq!(text(&stream), "Hi");
        assert!(
            matches!(
                &stream[3],
                StreamEvent::Unknown(u) if u.kind == "tool-call-delta"
            ),
            "{stream:?}"
        );
        assert!(matches!(
            stream.last(),
            Some(StreamEvent::Stop {
                reason: StopReason::EndTurn,
                ..
            })
        ));
    }

    #[test]
    fn a_reply_that_states_an_error_keeps_its_text_and_reason() {
        let (stream, error) = run(&[
            sse("message-start", r#"{"type":"message-start","id":"m1"}"#),
            sse(
                "message-end",
                r#"{"type":"message-end","delta":{"finish_reason":"ERROR","error":"overloaded","usage":{"tokens":{"input_tokens":3,"output_tokens":0}}}}"#,
            ),
        ]);
        assert!(error.is_none());
        let unknown: Vec<_> = stream
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Unknown(u) => Some((u.kind.as_str(), u.raw["error"].as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(unknown, [("error", Some("overloaded"))]);
        assert!(matches!(
            stream.last(),
            Some(StreamEvent::Stop { reason: StopReason::Unknown(reason), .. }) if reason == "ERROR"
        ));
    }

    #[test]
    fn the_recorded_stream_of_a_tool_plan_and_a_call() {
        // rig@6099c374c9 `…/cohere/native/a_streamed_tool_plan_and_call_replay_natively.yaml`, its
        // events in its order.
        let (stream, error) = run(&[
            sse(
                "message-start",
                r#"{"delta":{"message":{"citations":[],"content":[],"role":"assistant","tool_calls":[],"tool_plan":""}},"id":"8b46a216","type":"message-start"}"#,
            ),
            sse(
                "tool-plan-delta",
                r#"{"delta":{"message":{"tool_plan":"I"}},"type":"tool-plan-delta"}"#,
            ),
            sse(
                "tool-plan-delta",
                r#"{"delta":{"message":{"tool_plan":" will"}},"type":"tool-plan-delta"}"#,
            ),
            sse(
                "tool-call-start",
                r#"{"delta":{"message":{"tool_calls":{"function":{"arguments":"","name":"subtract"},"id":"subtract_d41p","type":"function"}}},"index":0,"type":"tool-call-start"}"#,
            ),
            call_delta(0, r#"{"x":"#),
            call_delta(0, "2}"),
            sse("tool-call-end", r#"{"index":0,"type":"tool-call-end"}"#),
            sse(
                "message-end",
                r#"{"delta":{"finish_reason":"TOOL_CALL","usage":{"billed_units":{"input_tokens":77,"output_tokens":24},"cached_tokens":112,"tokens":{"input_tokens":1518,"output_tokens":56}}},"type":"message-end"}"#,
            ),
        ]);
        assert!(error.is_none(), "{error:?}");
        // The plan leads, as it streamed; the call follows under its own index.
        assert_eq!(
            shapes(&stream),
            [
                "thinking 0 \"I\"".to_owned(),
                "thinking 0 \" will\"".to_owned(),
                "done 0".to_owned(),
                "call-start 1 subtract".to_owned(),
                "call-delta 1".to_owned(),
                "call-delta 1".to_owned(),
                "call-end 1".to_owned(),
                "done 1".to_owned(),
            ]
        );
        let done: Vec<(u32, Content)> = stream
            .iter()
            .filter_map(|event| match event {
                StreamEvent::BlockDone { index, content } => Some((*index, content.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(done.len(), 2, "{done:?}");
        assert_eq!(done[0].0, 0);
        assert!(matches!(&done[0].1, Content::Reasoning(r) if r.text == "I will"));
        assert_eq!(done[1].0, 1);
        let Content::ToolCall(call) = &done[1].1 else {
            panic!("{:?}", done[1].1)
        };
        assert_eq!(call.id.as_str(), "subtract_d41p");
        assert_eq!(call.name, "subtract");
        assert_eq!(call.args, json!({ "x": 2 }));
        assert_eq!(call.executor, Executor::Client);
        assert!(matches!(
            stream.last(),
            Some(StreamEvent::Stop {
                reason: StopReason::ToolUse,
                state: None
            })
        ));
        assert!(stream.iter().any(|event| matches!(
            event,
            StreamEvent::Usage(used) if *used == Usage::new(1406, 56).with_cache(112, 0)
        )));
        assert!(matches!(
            stream[0],
            StreamEvent::Start { ref meta } if meta.provider.as_deref() == Some("cohere")
                && meta.response_id.as_deref() == Some("8b46a216")
        ));
    }

    #[test]
    fn arguments_written_as_null_or_nothing_are_no_arguments() {
        for fragments in [&["null"][..], &[][..], &[" ", "null"][..]] {
            let mut events = vec![
                sse("message-start", r#"{"type":"message-start","id":"m1"}"#),
                sse(
                    "tool-call-start",
                    r#"{"delta":{"message":{"tool_calls":{"function":{"arguments":"","name":"currentTime"},"id":"c1","type":"function"}}},"index":0,"type":"tool-call-start"}"#,
                ),
            ];
            for fragment in fragments {
                let event = json!({
                    "type": "tool-call-delta",
                    "index": 0,
                    "delta": { "message": { "tool_calls": { "function": { "arguments": fragment } } } }
                });
                events.push(sse("tool-call-delta", &event.to_string()));
            }
            events.push(sse(
                "tool-call-end",
                r#"{"type":"tool-call-end","index":0}"#,
            ));
            events.push(sse(
                "message-end",
                r#"{"type":"message-end","delta":{"finish_reason":"TOOL_CALL","usage":null}}"#,
            ));
            let (stream, error) = run(&events);
            assert!(error.is_none(), "{error:?}");
            let done: Vec<Json> = stream
                .iter()
                .filter_map(|event| match event {
                    StreamEvent::BlockDone {
                        content: Content::ToolCall(call),
                        ..
                    } => Some(call.args.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(done, [json!({})], "{fragments:?}");
        }
    }

    #[test]
    fn an_end_that_states_no_reason_ends_the_turn_or_waits_for_a_call() {
        let end = r#"{"type":"message-end","delta":{}}"#;
        let (stream, error) = run(&[
            sse("message-start", r#"{"type":"message-start","id":"m1"}"#),
            sse(
                "content-delta",
                r#"{"type":"content-delta","index":0,"delta":{"message":{"content":{"text":"Hi"}}}}"#,
            ),
            sse("message-end", end),
        ]);
        assert!(error.is_none(), "{error:?}");
        assert!(matches!(
            stream.last(),
            Some(StreamEvent::Stop {
                reason: StopReason::EndTurn,
                ..
            })
        ));
        // No usage was stated: none is an event.
        assert!(
            !stream
                .iter()
                .any(|event| matches!(event, StreamEvent::Usage(_))),
            "{stream:?}"
        );

        let (stream, error) = run(&[
            sse(
                "tool-call-start",
                r#"{"delta":{"message":{"tool_calls":{"function":{"arguments":"","name":"clock"},"id":"c1","type":"function"}}},"index":0,"type":"tool-call-start"}"#,
            ),
            sse("tool-call-end", r#"{"type":"tool-call-end","index":0}"#),
            sse("message-end", end),
        ]);
        assert!(error.is_none(), "{error:?}");
        assert!(matches!(
            stream.last(),
            Some(StreamEvent::Stop {
                reason: StopReason::ToolUse,
                ..
            })
        ));
    }
}
