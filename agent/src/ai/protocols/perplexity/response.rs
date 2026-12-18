//! Agent API stream events → `StreamEvent`s. Pure.
//!
//! The mapper only translates. One reply is a `response` whose output is a list of items, told of
//! by `response.*` events. A message item holds text parts, each one block. A tool call arrives
//! whole, in its item. The tools the API runs itself leave a trace that is announced and never
//! completed: the final output does not list it, and no tool call goes out for it.
//!
//! `BlockDone` is sent from `response.output_item.done` (or, for an item the stream never closed,
//! from the terminal event), because the complete item carries what the deltas cannot: the sources
//! the answer cites. A thought the reply reasons aloud goes in a reasoning block of its own.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::Quirks;
use super::error::stream_error;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Meta, ProviderState, StopReason,
    StreamEvent, Text, ToolCallId, Unknown, Usage,
};

/// One text part of a message item, from its first delta until the item is done.
#[derive(Clone, Debug)]
struct Part {
    /// Our block index.
    index: u32,
    /// What the deltas carried, so that a text the API states whole is not sent twice.
    streamed: String,
}

impl Part {
    /// `text` is the whole of the part: what the deltas left out goes out now, when what came is
    /// the start of it. Nothing is guessed when it is not.
    fn complete(&mut self, text: &str, out: &mut Vec<StreamEvent>) {
        if text.starts_with(&self.streamed) && text.len() > self.streamed.len() {
            let rest = &text[self.streamed.len()..];
            self.streamed.push_str(rest);
            out.push(StreamEvent::TextDelta {
                index: self.index,
                text: rest.to_owned(),
            });
        }
    }
}

/// A message item from its first event until it is done: its text parts by `content_index`.
#[derive(Clone, Debug, Default)]
struct Message {
    parts: BTreeMap<u64, Part>,
}

/// How far the stream has got. The reply is named once, by its first event or its last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    AwaitingStart,
    Started,
    Ended,
}

/// The sources of a reply in the order they came, once per URL: what its answer cites. A later
/// source of a URL known already replaces it when it says what the first left out.
#[derive(Clone, Debug, Default)]
struct Sources {
    found: Vec<(String, Annotation)>,
}

impl Sources {
    fn add(&mut self, url: String, citation: Annotation) {
        match self.found.iter_mut().find(|(known, _)| *known == url) {
            Some((_, known)) => {
                if says_more(&citation, known) {
                    *known = citation;
                }
            }
            None => self.found.push((url, citation)),
        }
    }

    fn annotations(&self) -> Vec<Annotation> {
        self.found
            .iter()
            .map(|(_, citation)| citation.clone())
            .collect()
    }
}

/// Whether `new` says what `known` leaves out.
fn says_more(new: &Annotation, known: &Annotation) -> bool {
    matches!(
        (new, known),
        (
            Annotation::Citation { title: Some(_), .. },
            Annotation::Citation { title: None, .. }
        )
    )
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    stage: Stage,
    next_index: u32,
    /// The block the `response.reasoning.*` events write their thoughts into, while one is open.
    reasoning: Option<u32>,
    /// Message items by the key their events name them by, from their first event until they are done.
    messages: BTreeMap<String, Message>,
    /// Output items that received their `output_item.done`.
    closed: BTreeSet<u64>,
    /// The tool calls sent so far, by `call_id`: one told by an item and again by the terminal
    /// response goes out once.
    calls: BTreeSet<String>,
    sources: Sources,
    /// Whether the sources went on a text block already: they belong to the answer as a whole.
    cited: bool,
    /// Whether the reply asked the client to run a tool.
    tool_call: bool,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            stage: Stage::AwaitingStart,
            next_index: 0,
            reasoning: None,
            messages: BTreeMap::new(),
            closed: BTreeSet::new(),
            calls: BTreeSet::new(),
            sources: Sources::default(),
            cited: false,
            tool_call: false,
        }
    }

    /// Maps one SSE event. A failed response becomes `Err`; the stream ends there.
    pub(super) fn map(mut self, sse: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.stage == Stage::Ended || sse.data.trim().is_empty() {
            return (self, Ok(Vec::new()));
        }
        // The Chat Completions sentinel, which the AI SDK's test helper adds to a recorded body;
        // nothing follows it.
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
            Some("response.output_text.delta") => {
                self.text_delta(&data, &mut out);
                Ok(())
            }
            Some("response.output_text.done") => {
                self.text_done(&data, &mut out);
                Ok(())
            }
            // An item is read once it is complete; until then the trace of a native tool is all
            // an `added` event holds.
            Some("response.output_item.added") => Ok(()),
            Some("response.output_item.done") => {
                if let Some(position) = data["output_index"].as_u64() {
                    self.closed.insert(position);
                    self.item(&data["item"], position, &mut out);
                }
                Ok(())
            }
            Some(
                "response.reasoning.started"
                | "response.reasoning.search_queries"
                | "response.reasoning.fetch_url_queries"
                | "response.reasoning.search_results"
                | "response.reasoning.fetch_url_results"
                | "response.reasoning.stopped",
            ) => {
                self.reasoning(&data, &mut out);
                Ok(())
            }
            Some("response.completed" | "response.incomplete") => {
                self.terminal(kind == Some("response.incomplete"), &data, &mut out)
            }
            Some("response.failed") => {
                self.stage = Stage::Ended;
                Err(stream_error(&data, &self.provider))
            }
            // An event this version does not know is kept, not dropped: a consumer may understand it.
            _ => {
                out.push(StreamEvent::Unknown(
                    Unknown::new(kind.unwrap_or("event"), data.clone())
                        .with_provider(&self.provider),
                ));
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

    /// The response object comes with the first event; its id and model name the reply.
    fn start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        if self.stage == Stage::Started {
            return;
        }
        self.stage = Stage::Started;
        let response = &data["response"];
        let mut meta = Meta::default().with_provider(self.provider.clone());
        if let Some(model) = response["model"].as_str().filter(|model| !model.is_empty()) {
            meta = meta.with_model(model);
        }
        if let Some(id) = response["id"].as_str().filter(|id| !id.is_empty()) {
            meta = meta.with_response_id(id);
        }
        out.push(StreamEvent::Start { meta });
    }

    /// The key of the message item an event names: the item's id, or its position when the event
    /// names none.
    fn key(id: &Json, position: &Json) -> String {
        match id.as_str().filter(|id| !id.is_empty()) {
            Some(id) => id.to_owned(),
            None => format!("#{position}"),
        }
    }

    /// The key and the place of the text part an event names.
    fn part_key(data: &Json) -> (String, u64) {
        (
            Self::key(&data["item_id"], &data["output_index"]),
            data["content_index"].as_u64().unwrap_or(0),
        )
    }

    /// Opens the text part an event names, if it is the first event to; its block index.
    fn open_part(&mut self, key: &str, at: u64) -> u32 {
        let known = self
            .messages
            .get(key)
            .and_then(|message| message.parts.get(&at))
            .map(|part| part.index);
        if let Some(index) = known {
            return index;
        }
        let index = self.take_index();
        self.messages
            .entry(key.to_owned())
            .or_default()
            .parts
            .insert(
                at,
                Part {
                    index,
                    streamed: String::new(),
                },
            );
        index
    }

    fn text_delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let Some(delta) = data["delta"].as_str().filter(|delta| !delta.is_empty()) else {
            return;
        };
        let (key, at) = Self::part_key(data);
        let index = self.open_part(&key, at);
        if let Some(part) = self
            .messages
            .get_mut(&key)
            .and_then(|message| message.parts.get_mut(&at))
        {
            part.streamed.push_str(delta);
        }
        out.push(StreamEvent::TextDelta {
            index,
            text: delta.to_owned(),
        });
    }

    fn text_done(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        let Some(text) = data["text"].as_str() else {
            return;
        };
        let (key, at) = Self::part_key(data);
        self.open_part(&key, at);
        if let Some(part) = self
            .messages
            .get_mut(&key)
            .and_then(|message| message.parts.get_mut(&at))
        {
            part.complete(text, out);
        }
    }

    /// A thought the reply reasons aloud, and the sources its search gathered: all of it told
    /// again by the complete items, so only what no item carries is kept from here.
    fn reasoning(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        if let Some(thought) = data["thought"]
            .as_str()
            .filter(|thought| !thought.is_empty())
        {
            // Every thought of the reply goes in one block, opened by the first of them.
            let index = if let Some(index) = self.reasoning {
                index
            } else {
                let index = self.take_index();
                self.reasoning = Some(index);
                index
            };
            out.push(StreamEvent::ReasoningDelta {
                index,
                text: thought.to_owned(),
            });
        }
        if data["type"] == "response.reasoning.search_results" {
            self.results_of(&data["results"]);
        }
        if data["type"] == "response.reasoning.fetch_url_results" {
            self.fetched_of(&data["contents"]);
        }
    }

    /// An output item, complete.
    fn item(&mut self, item: &Json, position: u64, out: &mut Vec<StreamEvent>) {
        match kind_of(item) {
            "message" => self.message_done(item, position, out),
            "function_call" => self.call_done(item, out),
            "search_results" => self.results_of(&item["results"]),
            "fetch_url_results" => self.fetched_of(&item["contents"]),
            // The trace of a tool this version does not know is kept whole, not dropped: it goes
            // back to no request, and a consumer may understand it.
            kind => out.push(StreamEvent::BlockDone {
                index: self.take_index(),
                content: Content::Unknown(
                    Unknown::new(kind, item.clone()).with_provider(&self.provider),
                ),
            }),
        }
    }

    /// The text parts of a message item: each closes its block with the item's text and what it
    /// cites. A part that streamed nothing is sent whole.
    fn message_done(&mut self, item: &Json, position: u64, out: &mut Vec<StreamEvent>) {
        let key = Self::key(&item["id"], &json!(position));
        let message = self.messages.remove(&key).unwrap_or_default();
        for (at, part) in item["content"].as_array().into_iter().flatten().enumerate() {
            if part["type"] != "output_text" {
                continue;
            }
            let text = part["text"].as_str().unwrap_or_default();
            // A part no event told of yet gets a block here, and its text whole.
            let mut state = message
                .parts
                .get(&(at as u64))
                .cloned()
                .unwrap_or_else(|| Part {
                    index: self.take_index(),
                    streamed: String::new(),
                });
            state.complete(text, out);
            let mut annotations = Vec::new();
            // The sources are the answer's: they go on its first text part, once.
            if !self.cited {
                self.cited = true;
                annotations.extend(self.sources.annotations());
            }
            annotations.extend(
                part["annotations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|note| annotation(note, &self.provider)),
            );
            out.push(StreamEvent::BlockDone {
                index: state.index,
                content: Content::Text(Text {
                    text: text.to_owned(),
                    annotations,
                }),
            });
        }
    }

    /// A call the client runs: whole in its item, so it starts with all of its arguments.
    fn call_done(&mut self, item: &Json, out: &mut Vec<StreamEvent>) {
        let (Some(call), Some(name), Some(arguments)) = (
            item["call_id"].as_str(),
            item["name"].as_str(),
            item["arguments"].as_str(),
        ) else {
            return;
        };
        if !self.calls.insert(call.to_owned()) {
            return;
        }
        self.tool_call = true;
        let index = self.take_index();
        out.push(StreamEvent::ToolCallStart {
            index,
            id: ToolCallId::new(call),
            name: name.to_owned(),
            executor: Executor::Client,
        });
        if !arguments.is_empty() {
            out.push(StreamEvent::ToolCallDelta {
                index,
                json: arguments.to_owned(),
            });
        }
        out.push(StreamEvent::ToolCallEnd { index });
    }

    /// Search results, each a source: its URL, title and the passage the answer drew on.
    fn results_of(&mut self, results: &Json) {
        for result in results.as_array().into_iter().flatten() {
            let Some(url) = result["url"].as_str().filter(|url| !url.is_empty()) else {
                continue;
            };
            self.sources.add(
                url.to_owned(),
                Annotation::Citation {
                    url: Some(url.to_owned()),
                    title: result["title"].as_str().map(str::to_owned),
                    quote: result["snippet"].as_str().map(str::to_owned),
                },
            );
        }
    }

    /// The pages a fetch read, each a source too.
    fn fetched_of(&mut self, contents: &Json) {
        for content in contents.as_array().into_iter().flatten() {
            let Some(url) = content["url"].as_str().filter(|url| !url.is_empty()) else {
                continue;
            };
            self.sources.add(
                url.to_owned(),
                Annotation::Citation {
                    url: Some(url.to_owned()),
                    title: content["title"].as_str().map(str::to_owned),
                    quote: content["snippet"].as_str().map(str::to_owned),
                },
            );
        }
    }

    /// The last event: the items the stream did not close, the usage, and why the reply ended.
    fn terminal(
        &mut self,
        incomplete: bool,
        data: &Json,
        out: &mut Vec<StreamEvent>,
    ) -> Result<(), Error> {
        // A stream can go straight to its last event; it is still named by the response it carries.
        self.start(data, out);
        self.stage = Stage::Ended;
        let response = &data["response"];
        if !response.is_object() {
            // The event came without its response: the reply ended, and nothing says why.
            out.push(StreamEvent::Stop {
                reason: match (self.tool_call, incomplete) {
                    (true, _) => StopReason::ToolUse,
                    (false, true) => StopReason::Unknown("incomplete".into()),
                    (false, false) => StopReason::EndTurn,
                },
                state: None,
            });
            return Ok(());
        }
        // A reply that failed can come under the status of a success: its response says so.
        if response["error"].is_object() || response["status"] == "failed" {
            return Err(stream_error(data, &self.provider));
        }
        for (position, item) in response["output"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let position = position as u64;
            if !self.closed.contains(&position) {
                self.item(item, position, out);
            }
        }
        if response["usage"].is_object() {
            out.push(StreamEvent::Usage(usage(&response["usage"])));
        }
        let reason = match response["incomplete_details"]["reason"].as_str() {
            Some("max_output_tokens") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::ContentFilter,
            Some(other) => StopReason::Unknown(other.to_owned()),
            None => {
                match response["status"].as_str() {
                    Some("completed") if !self.tool_call => StopReason::EndTurn,
                    Some("completed" | "requires_action") => StopReason::ToolUse,
                    // A call the client is to run is why the reply waits, whatever it calls that.
                    _ if self.tool_call => StopReason::ToolUse,
                    // Cancelled, queued, in progress: a reason this version does not read.
                    Some(other) => StopReason::Unknown(other.to_owned()),
                    None if incomplete => StopReason::Unknown("incomplete".into()),
                    None => StopReason::EndTurn,
                }
            }
        };
        // A stored response can be continued by its id; only its producer can read that token.
        let state = (response["store"] == true)
            .then(|| response["id"].as_str())
            .flatten()
            .map(|id| ProviderState::new(self.provider.clone(), Json::String(id.to_owned())));
        out.push(StreamEvent::Stop { reason, state });
        Ok(())
    }
}

fn kind_of(item: &Json) -> &str {
    item["type"].as_str().unwrap_or("unknown")
}

/// An annotation on an output text part. The API's carry a URL and a title, under `url_citation`
/// or under no type at all.
fn annotation(note: &Json, provider: &str) -> Annotation {
    match note["url"].as_str() {
        Some(url) => Annotation::Citation {
            url: Some(url.to_owned()),
            title: note["title"].as_str().map(str::to_owned),
            quote: None,
        },
        None => Annotation::Unknown(
            Unknown::new(note["type"].as_str().unwrap_or("annotation"), note.clone())
                .with_provider(provider),
        ),
    }
}

/// The Agent API counts cached tokens inside `input_tokens` and reasoning tokens inside
/// `output_tokens`; the spec counts cache reads and writes apart and reasoning inside output. The
/// reply says what it cost too, in its currency: read when that is the dollar.
fn usage(u: &Json) -> Usage {
    let input = u["input_tokens"].as_u64().unwrap_or(0);
    let read = u["input_tokens_details"]["cache_read_input_tokens"]
        .as_u64()
        .or_else(|| u["input_tokens_details"]["cached_tokens"].as_u64())
        .unwrap_or(0)
        .min(input);
    let written = u["input_tokens_details"]["cache_creation_input_tokens"]
        .as_u64()
        .unwrap_or(0)
        .min(input - read);
    let used = Usage::new(
        input - read - written,
        u["output_tokens"].as_u64().unwrap_or(0),
    )
    .with_cache(read, written)
    .with_reasoning(
        u["output_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .unwrap_or(0),
    );
    let dollars = u["cost"]["currency"].is_null() || u["cost"]["currency"] == "USD";
    match u["cost"]["total_cost"].as_f64().filter(|_| dollars) {
        Some(cost) => used.with_cost(cost),
        None => used,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The usage of the recorded reply, as the AI SDK captured it.
    fn recorded() -> Json {
        json!({
            "input_tokens": 3007,
            "input_tokens_details": {
                "cache_creation_input_tokens": 0,
                "cache_read_input_tokens": 3004,
                "cached_tokens": 3004
            },
            "output_tokens": 37,
            "output_tokens_details": { "reasoning_tokens": 0 },
            "total_tokens": 3044,
            "tool_calls_details": { "search_web": { "cost_usd": 0.001, "invocation": 1 } },
            "cost": {
                "cache_read_cost": 3e-05, "currency": "USD", "input_cost": 0, "output_cost": 2e-05,
                "tool_calls_cost": 0.001, "total_cost": 0.00105
            }
        })
    }

    #[test]
    fn usage_accounting_moves_the_cache_out_of_the_input() {
        let used = usage(&recorded());
        assert_eq!(
            (used.input, used.cache_read, used.cache_write),
            (3, 3004, 0)
        );
        assert_eq!((used.output, used.reasoning), (37, 0));
        assert!((used.cost.unwrap() - 0.001_05).abs() < 1e-12);
        // The AI SDK's own example, with the other names of the cache counts and a cache write.
        let used = usage(&json!({
            "input_tokens": 120,
            "input_tokens_details": { "cache_creation_input_tokens": 10, "cached_tokens": 20 },
            "output_tokens": 45,
            "output_tokens_details": { "reasoning_tokens": 5 }
        }));
        assert_eq!(
            (used.input, used.cache_read, used.cache_write),
            (90, 20, 10)
        );
        assert_eq!((used.output, used.reasoning), (45, 5));
        assert_eq!(used.cost, None);
    }

    #[test]
    fn a_cost_in_another_currency_is_not_guessed() {
        let mut other = recorded();
        other["cost"]["currency"] = json!("EUR");
        assert_eq!(usage(&other).cost, None);
        other["cost"]
            .as_object_mut()
            .map(|cost| cost.remove("currency"));
        other["cost"]["total_cost"] = json!(0.5);
        assert_eq!(usage(&other).cost, Some(0.5));
        assert_eq!(usage(&json!({})), Usage::new(0, 0));
    }

    #[test]
    fn a_source_once_per_url_and_the_fuller_one_stays() {
        let mut sources = Sources::default();
        sources.add(
            "https://a.example".into(),
            Annotation::Citation {
                url: None,
                title: None,
                quote: None,
            },
        );
        // The same URL again with its title: the first said less.
        sources.add(
            "https://a.example".into(),
            Annotation::Citation {
                url: Some("https://a.example".into()),
                title: Some("A".into()),
                quote: Some("passage".into()),
            },
        );
        sources.add(
            "https://b.example".into(),
            Annotation::Citation {
                url: None,
                title: None,
                quote: None,
            },
        );
        assert_eq!(
            sources.annotations(),
            [
                Annotation::Citation {
                    url: Some("https://a.example".into()),
                    title: Some("A".into()),
                    quote: Some("passage".into())
                },
                Annotation::Citation {
                    url: None,
                    title: None,
                    quote: None
                },
            ]
        );
    }
}
