//! Responses API stream events → `StreamEvent`s. Pure.
//!
//! The mapper only translates. Every event names its output item by `output_index`, and one output
//! item is one block. `BlockDone` is sent from `response.output_item.done` (or, for an item the
//! stream never closed, from the terminal event), because the complete item carries what the deltas
//! cannot: annotations, a reasoning item's id and encrypted content, and the final `call_id` of a
//! tool call.

use std::collections::{BTreeMap, BTreeSet};

use super::Quirks;
use super::error::stream_error;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Meta, ProviderState, Reasoning,
    StopReason, StreamEvent, Text, ToolCall, ToolCallId, Unknown, Usage,
};
use serde_json::json;

/// What is kept about one output item from `response.output_item.added` until it is done.
#[derive(Clone, Debug)]
struct Item {
    /// Our block index.
    index: u32,
    kind: String,
    id: String,
    /// The item's `call_id` as first announced; `output_item.done` has the final one.
    call: String,
    name: String,
    /// The encrypted content as first announced, in case the complete item leaves it out.
    encrypted: String,
    /// Whether the block was opened with a `ToolCallStart`.
    started: bool,
    /// What the deltas carried, for an item the stream never completes.
    streamed: String,
}

impl Item {
    fn new(index: u32, item: &Json) -> Self {
        Self {
            index,
            kind: kind_of(item).to_owned(),
            id: item["id"].as_str().unwrap_or_default().to_owned(),
            call: call_of(item).to_owned(),
            name: name_of(item, kind_of(item)).to_owned(),
            encrypted: item["encrypted_content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            started: false,
            streamed: String::new(),
        }
    }
}

/// How far the stream has got. The reply is named once, by its first event or its last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    AwaitingStart,
    Started,
    Ended,
}

/// What the model's reply ends in, when the API does not say why it stopped: the reply to a
/// tool call is the tool call; a refusal is the content filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Ending {
    #[default]
    Open,
    ToolCall,
    Refusal,
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    stage: Stage,
    next_index: u32,
    /// Output items by `output_index`, from their first event until they are done.
    items: BTreeMap<u64, Item>,
    /// Output items that received their `output_item.done`.
    closed: BTreeSet<u64>,
    /// The model asked the client to run a tool: the reply then ends in a tool call.
    ending: Ending,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            stage: Stage::AwaitingStart,
            next_index: 0,
            items: BTreeMap::new(),
            closed: BTreeSet::new(),
            ending: Ending::Open,
        }
    }

    /// Maps one SSE event. An error event or a failed response becomes `Err`; the stream ends there.
    pub(super) fn map(mut self, sse: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.stage == Stage::Ended || sse.data.trim().is_empty() {
            return (self, Ok(Vec::new()));
        }
        // The Chat Completions sentinel, which some clients add to a recorded body; nothing follows it.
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
            Some("response.created" | "response.in_progress") => {
                self.start(&data, &mut out);
                Ok(())
            }
            Some("response.output_item.added") => {
                self.item_added(&data, &mut out);
                Ok(())
            }
            Some("response.output_text.delta" | "response.refusal.delta") => {
                self.text_delta(kind == Some("response.refusal.delta"), &data, &mut out);
                Ok(())
            }
            Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => {
                self.reasoning_delta(&data, &mut out);
                Ok(())
            }
            Some("response.function_call_arguments.delta") => {
                self.arguments_delta(&data, "function_call", &mut out);
                Ok(())
            }
            Some("response.mcp_call_arguments.delta") => {
                self.arguments_delta(&data, "mcp_call", &mut out);
                Ok(())
            }
            Some("response.output_item.done") => {
                self.item_done(&data, &mut out);
                Ok(())
            }
            Some("response.completed" | "response.incomplete") => {
                self.terminal(kind == Some("response.incomplete"), &data, &mut out);
                Ok(())
            }
            Some("response.failed" | "error") => {
                self.stage = Stage::Ended;
                Err(stream_error(&data, &self.provider))
            }
            Some("response.refusal.done") => {
                if data["refusal"].as_str().is_some_and(|r| !r.is_empty()) {
                    self.refused();
                }
                Ok(())
            }
            // Events whose content the complete item carries again.
            Some(
                "response.queued"
                | "response.content_part.added"
                | "response.content_part.done"
                | "response.output_text.done"
                | "response.output_text.annotation.added"
                | "response.function_call_arguments.done"
                | "response.reasoning_summary_part.added"
                | "response.reasoning_summary_part.done"
                | "response.reasoning_summary_text.done"
                | "response.reasoning_text.done",
            ) => Ok(()),
            // An event this version does not know is kept, not dropped: a consumer may understand it.
            _ => {
                out.push(StreamEvent::Unknown(self.unknown(kind, &data)));
                Ok(())
            }
        };
        (self, result.map(|()| out))
    }

    /// The body ended. The response is complete only if a terminal event arrived; otherwise the
    /// connection was cut and the caller gets the partial content with this error.
    pub(super) fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        if self.stage == Stage::Ended {
            return Ok(Vec::new());
        }
        Err(incomplete(&self.provider))
    }

    /// The response object comes with the first event; its id and model name the reply.
    fn start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        if self.stage == Stage::Started {
            return;
        }
        self.stage = Stage::Started;
        let response = &data["response"];
        let mut meta = Meta::default().with_provider(self.provider.clone());
        if let Some(model) = response["model"].as_str() {
            meta = meta.with_model(model);
        }
        if let Some(id) = response["id"].as_str() {
            meta = meta.with_response_id(id);
        }
        out.push(StreamEvent::Start { meta });
    }

    /// A refusal ends the reply on the content filter, unless the model went on to call a tool.
    fn refused(&mut self) {
        if self.ending == Ending::Open {
            self.ending = Ending::Refusal;
        }
    }

    fn item_added(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let item = &data["item"];
        let Some(position) = data["output_index"].as_u64() else {
            // Without its position the item cannot be followed; its complete form arrives with
            // `output_item.done`.
            return;
        };
        if self.closed.contains(&position) {
            return;
        }
        let kind = kind_of(item);
        let index = self.open(position, item);
        if kind == "function_call" {
            self.ending = Ending::ToolCall;
        }
        if is_call(kind) {
            let (call, name) = match self.items.get_mut(&position) {
                Some(state) => {
                    state.started = true;
                    (state.call.clone(), state.name.clone())
                }
                None => return,
            };
            out.push(StreamEvent::ToolCallStart {
                index,
                id: ToolCallId::new(call_id(&call, position)),
                name,
                executor: executor_of(kind),
            });
        }
    }

    fn text_delta(&mut self, refusal: bool, data: &Json, out: &mut Vec<StreamEvent>) {
        if refusal {
            self.refused();
        }
        let Some(position) = self.position(data, "message") else {
            return;
        };
        let Some(text) = piece(&data["delta"]) else {
            return;
        };
        let Some(state) = self.items.get_mut(&position) else {
            return;
        };
        state.streamed.push_str(&text);
        out.push(StreamEvent::TextDelta {
            index: state.index,
            text,
        });
    }

    fn reasoning_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let Some(position) = self.position(data, "reasoning") else {
            return;
        };
        let Some(text) = piece(&data["delta"]) else {
            return;
        };
        let Some(state) = self.items.get_mut(&position) else {
            return;
        };
        state.streamed.push_str(&text);
        out.push(StreamEvent::ReasoningDelta {
            index: state.index,
            text,
        });
    }

    fn arguments_delta(&mut self, data: &Json, kind: &str, out: &mut Vec<StreamEvent>) {
        let Some(position) = self.position(data, kind) else {
            return;
        };
        let Some(json) = piece(&data["delta"]) else {
            return;
        };
        let Some(state) = self.items.get_mut(&position) else {
            return;
        };
        // Arguments that arrive before the item was announced still belong to a call.
        if !state.started {
            state.started = true;
            out.push(StreamEvent::ToolCallStart {
                index: state.index,
                id: ToolCallId::new(call_id(&state.call, position)),
                name: state.name.clone(),
                executor: executor_of(&state.kind),
            });
        }
        state.streamed.push_str(&json);
        out.push(StreamEvent::ToolCallDelta {
            index: state.index,
            json,
        });
    }

    /// The complete item closes its block with what only it carries.
    fn item_done(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let item = &data["item"];
        let position = data["output_index"].as_u64().or_else(|| {
            self.items
                .iter()
                .find(|(_, state)| state.id == item["id"])
                .map(|(position, _)| *position)
        });
        let Some(position) = position else {
            out.push(StreamEvent::Unknown(
                self.unknown(Some(kind_of(item)), item),
            ));
            return;
        };
        if self.closed.contains(&position) {
            return;
        }
        let state = self.take(position, item);
        self.closed.insert(position);
        let index = state.index;
        let kind = kind_of(item).to_owned();
        let content = match kind.as_str() {
            "message" => {
                if has_refusal(item) {
                    self.refused();
                }
                let text = message_text(item);
                let text = if text.is_empty() {
                    state.streamed.clone()
                } else {
                    text
                };
                if text.is_empty() {
                    return;
                }
                Content::Text(Text {
                    text,
                    annotations: annotations(item, &self.provider),
                })
            }
            "reasoning" => {
                let reasoning = reasoning_of(item, &state);
                if reasoning.text.is_empty()
                    && reasoning.signature.is_none()
                    && reasoning.encrypted.is_none()
                {
                    return;
                }
                Content::Reasoning(reasoning)
            }
            "function_call" => {
                self.ending = Ending::ToolCall;
                let call = call_id(item["call_id"].as_str().unwrap_or(&state.call), position);
                let name = name_of(item, &state.name).to_owned();
                if !state.started {
                    out.push(StreamEvent::ToolCallStart {
                        index,
                        id: ToolCallId::new(call.clone()),
                        name: name.clone(),
                        executor: Executor::Client,
                    });
                }
                out.push(StreamEvent::ToolCallEnd { index });
                Content::ToolCall(
                    ToolCall::new(call, name, arguments(&item["arguments"], &state.streamed))
                        .with_executor(Executor::Client),
                )
            }
            kind if is_call(kind) => {
                let call = call_id(&state.call, position);
                if !state.started {
                    out.push(StreamEvent::ToolCallStart {
                        index,
                        id: ToolCallId::new(call),
                        name: state.name.clone(),
                        executor: Executor::Provider,
                    });
                }
                out.push(StreamEvent::ToolCallEnd { index });
                Content::Unknown(unknown(kind, item, &self.provider))
            }
            kind => Content::Unknown(unknown(kind, item, &self.provider)),
        };
        out.push(StreamEvent::BlockDone { index, content });
    }

    /// The response is over: what the stream left open is closed from the response's own output,
    /// then usage and the stop reason follow.
    fn terminal(&mut self, incomplete: bool, data: &Json, out: &mut Vec<StreamEvent>) {
        // A stream can go straight to its last event; it is still named by the response it carries.
        self.start(data, out);
        self.stage = Stage::Ended;
        let response = &data["response"];
        for (position, item) in response["output"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if !self.closed.contains(&(position as u64)) {
                self.item_done(&json!({ "item": item, "output_index": position }), out);
            }
        }
        // An item the response does not list is closed with what streamed.
        let open: Vec<u64> = self.items.keys().copied().collect();
        for position in open {
            if let Some(state) = self.items.remove(&position) {
                self.close_streamed(&state, position, out);
            }
        }
        if response["usage"].is_object() {
            out.push(StreamEvent::Usage(usage(&response["usage"])));
        }
        let reason = match response["incomplete_details"]["reason"].as_str() {
            Some("max_output_tokens") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::ContentFilter,
            Some(other) => StopReason::Unknown(other.to_owned()),
            None => match (self.ending, incomplete) {
                (Ending::ToolCall, _) => StopReason::ToolUse,
                (Ending::Refusal, _) => StopReason::ContentFilter,
                (Ending::Open, true) => StopReason::Unknown("incomplete".into()),
                (Ending::Open, false) => StopReason::EndTurn,
            },
        };
        // A stored response can be continued by its id; only its producer can read that token.
        let state = (response["store"] == true)
            .then(|| response["id"].as_str())
            .flatten()
            .map(|id| ProviderState::new(self.provider.clone(), Json::String(id.to_owned())));
        out.push(StreamEvent::Stop { reason, state });
    }

    /// Closes an item from its deltas alone: the stream ended before its complete form arrived.
    fn close_streamed(&self, state: &Item, position: u64, out: &mut Vec<StreamEvent>) {
        let index = state.index;
        let content = match state.kind.as_str() {
            "message" if !state.streamed.is_empty() => Content::Text(Text {
                text: state.streamed.clone(),
                annotations: Vec::new(),
            }),
            "reasoning" if !state.streamed.is_empty() => Content::Reasoning(Reasoning {
                text: state.streamed.clone(),
                signature: (!state.id.is_empty()).then(|| state.id.clone()),
                encrypted: (!state.encrypted.is_empty()).then(|| state.encrypted.clone()),
            }),
            "function_call" => Content::ToolCall(
                ToolCall::new(
                    call_id(&state.call, position),
                    state.name.clone(),
                    arguments(&Json::Null, &state.streamed),
                )
                .with_executor(Executor::Client),
            ),
            kind if is_call(kind) => Content::Unknown(unknown(
                &state.kind,
                &json!({ "type": state.kind, "id": state.id }),
                &self.provider,
            )),
            _ => return,
        };
        if state.started {
            out.push(StreamEvent::ToolCallEnd { index });
        }
        out.push(StreamEvent::BlockDone { index, content });
    }

    /// Opens an output item and returns its block index.
    fn open(&mut self, position: u64, item: &Json) -> u32 {
        let index = self.next_index;
        self.next_index += 1;
        self.items.insert(position, Item::new(index, item));
        index
    }

    /// The state of an output item. One the stream never announced is opened here, so that it
    /// still gets a block.
    fn take(&mut self, position: u64, item: &Json) -> Item {
        self.items.remove(&position).unwrap_or_else(|| {
            let index = self.next_index;
            self.next_index += 1;
            Item::new(index, item)
        })
    }

    /// The output item an event is about. By `output_index`, else by the id of an item already
    /// announced; `None` when the block is closed, so a late event changes nothing.
    fn position(&mut self, data: &Json, kind: &str) -> Option<u64> {
        if let Some(position) = data["output_index"].as_u64() {
            if self.items.contains_key(&position) {
                return Some(position);
            }
            return (!self.closed.contains(&position)).then(|| {
                self.open(
                    position,
                    &json!({ "type": kind, "id": data["item_id"], "name": "" }),
                );
                position
            });
        }
        let id = &data["item_id"];
        self.items
            .iter()
            .find(|(_, state)| id.is_string() && state.id == *id)
            .map(|(position, _)| *position)
    }

    fn unknown(&self, kind: Option<&str>, raw: &Json) -> Unknown {
        unknown(kind.unwrap_or("event"), raw, &self.provider)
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

fn kind_of(item: &Json) -> &str {
    item["type"].as_str().unwrap_or("unknown")
}

/// A tool the provider runs itself has a type that ends in `_call`; `function_call` is the one the
/// client runs.
fn is_call(kind: &str) -> bool {
    kind.ends_with("_call")
}

fn executor_of(kind: &str) -> Executor {
    if kind == "function_call" {
        Executor::Client
    } else {
        Executor::Provider
    }
}

/// Some endpoints omit the ID; a deterministic one keeps results matchable.
fn call_id(call: &str, position: u64) -> String {
    if call.is_empty() {
        format!("call_{position}")
    } else {
        call.to_owned()
    }
}

/// The id a result is tied to: a function call's `call_id`. A tool the provider runs itself has
/// none; its item id names it.
fn call_of(item: &Json) -> &str {
    item["call_id"]
        .as_str()
        .or_else(|| item["id"].as_str())
        .unwrap_or_default()
}

fn name_of<'a>(item: &'a Json, fallback: &'a str) -> &'a str {
    item["name"].as_str().unwrap_or(fallback)
}

fn piece(delta: &Json) -> Option<String> {
    delta.as_str().filter(|d| !d.is_empty()).map(str::to_owned)
}

/// The arguments as the model wrote them. Text that is not JSON any more (a reply cut inside the
/// arguments) is kept as written.
fn arguments(written: &Json, streamed: &str) -> Json {
    let written = written
        .as_str()
        .filter(|w| !w.is_empty())
        .unwrap_or(streamed);
    serde_json::from_str(written).unwrap_or_else(|_| Json::String(written.to_owned()))
}

fn message_text(item: &Json) -> String {
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str() {
            Some("output_text") => part["text"].as_str(),
            Some("refusal") => part["refusal"].as_str(),
            _ => None,
        })
        .collect()
}

fn has_refusal(item: &Json) -> bool {
    item["content"].as_array().is_some_and(|parts| {
        parts.iter().any(|part| {
            part["type"] == "refusal" && part["refusal"].as_str().is_some_and(|r| !r.is_empty())
        })
    })
}

/// Summary parts, else reasoning text parts, else what streamed.
fn reasoning_of(item: &Json, state: &Item) -> Reasoning {
    let text = joined(&item["summary"], "text");
    let text = if text.is_empty() {
        joined(&item["content"], "text")
    } else {
        text
    };
    let text = if text.is_empty() {
        state.streamed.clone()
    } else {
        text
    };
    let id = item["id"].as_str().unwrap_or(&state.id);
    let encrypted = item["encrypted_content"]
        .as_str()
        .filter(|e| !e.is_empty())
        .unwrap_or(&state.encrypted);
    Reasoning {
        text,
        signature: (!id.is_empty()).then(|| id.to_owned()),
        encrypted: (!encrypted.is_empty()).then(|| encrypted.to_owned()),
    }
}

fn joined(parts: &Json, key: &str) -> String {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part[key].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn annotations(item: &Json, provider: &str) -> Vec<Annotation> {
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "output_text")
        .filter_map(|part| part["annotations"].as_array())
        .flatten()
        .map(|a| annotation(a, provider))
        .collect()
}

/// A citation reduced to the fields every kind shares: web citations add a URL, file citations name
/// the file.
fn annotation(citation: &Json, provider: &str) -> Annotation {
    let field = |key: &str| citation[key].as_str().map(str::to_owned);
    match citation["type"].as_str() {
        Some("url_citation") => Annotation::Citation {
            url: field("url"),
            title: field("title"),
            quote: None,
        },
        Some("file_citation" | "container_file_citation") => Annotation::Citation {
            url: None,
            title: field("filename"),
            quote: None,
        },
        _ => Annotation::Unknown(unknown(
            citation["type"].as_str().unwrap_or("annotation"),
            citation,
            provider,
        )),
    }
}

fn unknown(kind: &str, raw: &Json, provider: &str) -> Unknown {
    Unknown::new(kind, raw.clone()).with_provider(provider)
}

/// Responses counts cached tokens inside `input_tokens` and reasoning tokens inside `output_tokens`;
/// the spec counts cache reads and writes apart and reasoning inside output.
fn usage(u: &Json) -> Usage {
    let input = u["input_tokens"].as_u64().unwrap_or(0);
    let read = u["input_tokens_details"]["cached_tokens"]
        .as_u64()
        .unwrap_or(0)
        .min(input);
    let write = u["input_tokens_details"]["cache_write_tokens"]
        .as_u64()
        .unwrap_or(0)
        .min(input - read);
    Usage::new(
        input - read - write,
        u["output_tokens"].as_u64().unwrap_or(0),
    )
    .with_cache(read, write)
    .with_reasoning(
        u["output_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sse(event: &str, data: &Json) -> SseEvent {
        SseEvent {
            event: Some(event.to_owned()),
            data: data.to_string(),
        }
    }

    /// Folds events through a mapper, returning the mapper and everything it produced.
    fn run(mapper: ResponseMapper, events: &[SseEvent]) -> (ResponseMapper, Vec<StreamEvent>) {
        events
            .iter()
            .fold((mapper, Vec::new()), |(m, mut out), event| {
                let (m, result) = m.map(event);
                out.extend(result.expect("the events are valid"));
                (m, out)
            })
    }

    fn item(kind: &str, output_index: u64, extra: &Json) -> SseEvent {
        let mut item = json!({ "type": kind });
        for (key, value) in extra.as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        sse(
            "response.output_item.done",
            &json!({ "type": "response.output_item.done", "output_index": output_index, "item": item }),
        )
    }

    #[test]
    fn usage_accounting_moves_cache_out_of_input() {
        let u = usage(&json!({
            "input_tokens": 1000,
            "input_tokens_details": { "cached_tokens": 800, "cache_write_tokens": 100 },
            "output_tokens": 300,
            "output_tokens_details": { "reasoning_tokens": 200 }
        }));
        assert_eq!(
            (u.input, u.cache_read, u.cache_write, u.output, u.reasoning),
            (100, 800, 100, 300, 200)
        );
        assert_eq!(u.total_input(), 1000);
        assert_eq!(u.cost, None, "no catalog price, so no cost");
    }

    #[test]
    fn the_final_call_id_and_the_arguments_of_the_complete_item_win() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[
                sse(
                    "response.output_item.added",
                    &json!({
                        "type": "response.output_item.added", "output_index": 0,
                        "item": { "type": "function_call", "id": "fc_1", "call_id": "call_provisional", "name": "weather", "arguments": "", "status": "in_progress" }
                    }),
                ),
                sse(
                    "response.function_call_arguments.delta",
                    &json!({
                        "type": "response.function_call_arguments.delta", "output_index": 0, "item_id": "fc_1", "delta": "{\"city\""
                    }),
                ),
                item(
                    "function_call",
                    0,
                    &json!({
                        "id": "fc_1", "call_id": "call_final", "name": "weather", "arguments": "{\"city\":\"Paris\"}", "status": "completed"
                    }),
                ),
            ],
        );
        // The block opens under the id announced first; the complete item has the id results go to.
        assert_eq!(
            calls(&out),
            [("call_provisional".to_owned(), Executor::Client)]
        );
        let StreamEvent::BlockDone { content, .. } = &out[out.len() - 1] else {
            panic!("the complete item closes the block, {out:?}")
        };
        assert!(
            matches!(content, Content::ToolCall(c) if c.id.as_str() == "call_final" && c.args == json!({ "city": "Paris" }))
        );
        assert_ne!(m.stage, Stage::Ended);
    }

    fn calls(events: &[StreamEvent]) -> Vec<(String, Executor)> {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallStart { id, executor, .. } => {
                    Some((id.as_str().to_owned(), *executor))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn arguments_cut_by_the_token_limit_stay_as_written() {
        let (_, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[item(
                "function_call",
                0,
                &json!({ "call_id": "call_1", "name": "add", "arguments": "{\"x\": 48151" }),
            )],
        );
        // Announced, ended and closed by the one event that carries the complete item.
        assert!(matches!(&out[0], StreamEvent::ToolCallStart { .. }));
        assert!(matches!(&out[1], StreamEvent::ToolCallEnd { index: 0 }));
        let StreamEvent::BlockDone { content, .. } = &out[2] else {
            panic!("{out:?}")
        };
        assert!(matches!(content, Content::ToolCall(c) if c.args == json!("{\"x\": 48151")));
    }

    #[test]
    fn a_refusal_is_text_and_the_content_filter() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[
                sse(
                    "response.refusal.delta",
                    &json!({ "type": "response.refusal.delta", "output_index": 0, "item_id": "msg_1", "delta": "I'm sorry" }),
                ),
                item(
                    "message",
                    0,
                    &json!({ "id": "msg_1", "role": "assistant", "status": "completed", "content": [{ "type": "refusal", "refusal": "I'm sorry" }] }),
                ),
            ],
        );
        assert_eq!(m.ending, Ending::Refusal);
        assert!(
            matches!(&out[0], StreamEvent::TextDelta { index: 0, text } if text == "I'm sorry")
        );
    }

    #[test]
    fn a_reasoning_item_keeps_its_id_and_encrypted_content() {
        let (_, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[
                sse(
                    "response.reasoning_summary_text.delta",
                    &json!({ "type": "response.reasoning_summary_text.delta", "output_index": 0, "item_id": "rs_1", "summary_index": 0, "delta": "Think" }),
                ),
                item(
                    "reasoning",
                    0,
                    &json!({ "id": "rs_1", "summary": [{ "type": "summary_text", "text": "Thinking" }], "encrypted_content": "gAAAA" }),
                ),
            ],
        );
        assert!(
            matches!(&out[0], StreamEvent::ReasoningDelta { index: 0, text } if text == "Think")
        );
        let StreamEvent::BlockDone { content, .. } = &out[1] else {
            panic!("{out:?}")
        };
        assert!(
            matches!(content, Content::Reasoning(r) if r.text == "Thinking" && r.signature.as_deref() == Some("rs_1") && r.encrypted.as_deref() == Some("gAAAA"))
        );
    }

    #[test]
    fn an_item_the_stream_never_closes_is_taken_from_the_response() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[
                sse(
                    "response.created",
                    &json!({ "type": "response.created", "response": { "id": "resp_1", "model": "gpt-5", "store": false } }),
                ),
                sse(
                    "response.completed",
                    &json!({
                        "type": "response.completed",
                        "response": {
                            "id": "resp_1", "model": "gpt-5", "status": "completed", "store": false,
                            "output": [{ "type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "ping", "arguments": "{}" }],
                            "usage": { "input_tokens": 7, "input_tokens_details": { "cached_tokens": 5 }, "output_tokens": 3, "output_tokens_details": { "reasoning_tokens": 2 } }
                        }
                    }),
                ),
            ],
        );
        insta::assert_debug_snapshot!(out);
        assert_eq!(m.stage, Stage::Ended);
    }

    #[test]
    fn stop_reasons() {
        let stop = |incomplete: &str, output: Json| {
            let (_, out) = run(
                ResponseMapper::new(&Quirks::openai()),
                &[sse(
                    "response.incomplete",
                    &json!({ "type": "response.incomplete", "response": {
                        "id": "resp_1", "status": "incomplete", "store": true, "incomplete_details": { "reason": incomplete }, "output": output, "usage": null }
                    }),
                )],
            );
            out.into_iter().find_map(|event| match event {
                StreamEvent::Stop { reason, state } => Some((reason, state)),
                _ => None,
            })
        };
        assert_eq!(
            stop("max_output_tokens", json!([])).unwrap().0,
            StopReason::MaxTokens
        );
        assert_eq!(
            stop("content_filter", json!([])).unwrap().0,
            StopReason::ContentFilter
        );
        assert_eq!(
            stop("new_reason", json!([])).unwrap().0,
            StopReason::Unknown("new_reason".into())
        );
        // A stored response hands back the token that continues it.
        let state = stop("max_output_tokens", json!([]))
            .unwrap()
            .1
            .expect("stored");
        assert_eq!(state.provider, "openai");
        assert_eq!(state.data, json!("resp_1"));
    }

    #[test]
    fn a_stream_without_a_terminal_event_is_a_network_error() {
        let (m, _) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[sse(
                "response.output_text.delta",
                &json!({ "type": "response.output_text.delta", "output_index": 0, "item_id": "msg_1", "delta": "Hel" }),
            )],
        );
        assert_eq!(m.finish().unwrap_err().kind(), ErrorKind::Network);
    }

    #[test]
    fn events_after_a_delta_for_a_closed_block_change_nothing() {
        let (m, out) = run(
            ResponseMapper::new(&Quirks::openai()),
            &[
                item(
                    "message",
                    0,
                    &json!({ "id": "msg_1", "content": [{ "type": "output_text", "text": "Done", "annotations": [] }] }),
                ),
                sse(
                    "response.output_text.delta",
                    &json!({ "type": "response.output_text.delta", "output_index": 0, "item_id": "msg_1", "delta": "late" }),
                ),
            ],
        );
        assert_eq!(out.len(), 1);
        assert_ne!(m.stage, Stage::Ended);
    }
}
