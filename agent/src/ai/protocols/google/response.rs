//! generateContent stream chunks → `StreamEvent`s. Pure.
//!
//! The mapper only translates. It does not emit `Start` before the first chunk and does not close
//! plain text blocks; the normalizer does. The stream has no final frame, so the body ending is what
//! ends the reply, with the last finish reason the model sent. It sends `BlockDone` itself only
//! where the wire carries a value the deltas cannot: a thought signature, or a part this version
//! does not know, which is kept whole so it can be sent back unchanged.

use serde_json::json;

use super::error::stream_error;
use super::{Quirks, own_id};
use crate::ai::sse::SseEvent;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Meta, ProviderState, Reasoning, StopReason,
    StreamEvent, ToolCallId, Unknown, Usage,
};

/// The block that text or thought parts are being added to.
#[derive(Clone, Debug)]
struct Open {
    index: u32,
    /// Thought parts make a reasoning block.
    thought: bool,
    text: String,
    /// The signature of the first signed thought part in the block.
    signature: Option<String>,
}

/// A call whose arguments stream as `partialArgs`: its parts arrive over several chunks.
#[derive(Clone, Debug)]
struct StreamingCall {
    index: u32,
    args: Args,
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    started: bool,
    /// An error ended the response.
    ended: bool,
    /// The index of the next block.
    next: u32,
    open: Option<Open>,
    call: Option<StreamingCall>,
    /// Whether the reply holds a call for the client to run.
    called_tool: bool,
    finish: Option<StopReason>,
    state: Option<ProviderState>,
    // The counts as last reported; a chunk may leave one out.
    prompt: u64,
    tool_prompt: u64,
    cached: u64,
    candidates: u64,
    thoughts: u64,
    usage: Usage,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            started: false,
            ended: false,
            next: 0,
            open: None,
            call: None,
            called_tool: false,
            finish: None,
            state: None,
            prompt: 0,
            tool_prompt: 0,
            cached: 0,
            candidates: 0,
            thoughts: 0,
            usage: Usage::default(),
        }
    }

    /// Maps one SSE event: a JSON chunk. An error chunk becomes `Err`; nothing after it is
    /// translated.
    pub(super) fn map(mut self, event: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.ended {
            return (self, Ok(Vec::new()));
        }
        let data: Json = match serde_json::from_str(&event.data) {
            Ok(data) => data,
            Err(e) => {
                let err = Error::new(ErrorKind::Decode, format!("invalid stream chunk: {e}"))
                    .with_provider(self.provider.clone());
                return (self, Err(err));
            }
        };
        let mut out = Vec::new();
        let result = self.chunk(&data, &mut out);
        (self, result.map(|()| out))
    }

    fn chunk(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        if let Some(error) = data.get("error").filter(|error| error.is_object()) {
            // An error ends the response; nothing after it is translated.
            self.ended = true;
            return Err(stream_error(error, &self.provider));
        }
        if !self.started {
            self.started = true;
            let mut meta = Meta::default().with_provider(self.provider.clone());
            if let Some(model) = data["modelVersion"]
                .as_str()
                .filter(|model| !model.is_empty())
            {
                meta = meta.with_model(model);
            }
            if let Some(id) = data["responseId"].as_str().filter(|id| !id.is_empty()) {
                meta = meta.with_response_id(id);
            }
            out.push(StreamEvent::Start { meta });
        }
        let mut known = false;
        if data["usageMetadata"].is_object() {
            known = true;
            if let Some(usage) = self.merge_usage(&data["usageMetadata"]) {
                self.usage = usage.clone();
                out.push(StreamEvent::Usage(usage));
            }
        }
        if let Some(candidate) = data["candidates"]
            .as_array()
            .and_then(|candidates| candidates.first())
        {
            // Only the first candidate is asked for; nothing is done with the others.
            known = true;
            if let Some(parts) = candidate["content"]["parts"].as_array() {
                for part in parts {
                    self.part(part, out);
                }
            }
            match &candidate["finishReason"] {
                Json::String(reason) => self.finish = Some(stop_reason(reason)),
                // A reason this version does not know arrives as its number.
                Json::Number(reason) => self.finish = Some(StopReason::Unknown(reason.to_string())),
                _ => {}
            }
            if let Some(token) = candidate["continuationToken"]
                .as_str()
                .filter(|token| !token.is_empty())
            {
                self.state = Some(ProviderState::new(
                    self.provider.clone(),
                    json!({ "continuationToken": token }),
                ));
            }
        }
        if let Some(feedback) = data
            .get("promptFeedback")
            .filter(|feedback| feedback["blockReason"].is_string())
        {
            // The prompt was blocked, so nothing of it was run and nothing else is coming.
            known = true;
            out.push(StreamEvent::Unknown(unknown(
                "promptFeedback",
                feedback.clone(),
                &self.provider,
            )));
            self.finish = Some(StopReason::ContentFilter);
        }
        if !known {
            // A chunk this version does not know is kept, not dropped: a consumer may understand it.
            out.push(StreamEvent::Unknown(unknown(
                "chunk",
                data.clone(),
                &self.provider,
            )));
        }
        Ok(())
    }

    /// Counts are cumulative over the chunks and a chunk may leave one out: a count that arrives
    /// replaces the earlier one, nothing ever decreases. What the spec reports follows its own
    /// accounting: the part of the prompt read from the cache is not input, thoughts are output.
    fn merge_usage(&mut self, usage: &Json) -> Option<Usage> {
        let count = |key: &str| usage[key].as_u64();
        let later = |new: Option<u64>, previous: u64| new.map_or(previous, |n| n.max(previous));
        self.prompt = later(count("promptTokenCount"), self.prompt);
        self.tool_prompt = later(count("toolUsePromptTokenCount"), self.tool_prompt);
        self.cached = later(count("cachedContentTokenCount"), self.cached);
        self.candidates = later(count("candidatesTokenCount"), self.candidates);
        self.thoughts = later(count("thoughtsTokenCount"), self.thoughts);
        let next = Usage::new(
            (self.prompt + self.tool_prompt).saturating_sub(self.cached),
            self.candidates + self.thoughts,
        )
        .with_cache(self.cached, 0)
        .with_reasoning(self.thoughts);
        (next != self.usage).then_some(next)
    }

    fn part(&mut self, part: &Json, out: &mut Vec<StreamEvent>) {
        if let Some(call) = part.get("functionCall").filter(|call| call.is_object()) {
            self.function_call(call, part, out);
            return;
        }
        if let Some(text) = part.get("text").and_then(Json::as_str) {
            if part["thought"].as_bool() == Some(true) {
                self.thought(text, signature_of(part), out);
            } else {
                if !text.is_empty() {
                    self.text(text, out);
                }
                // The signature of a text part has no field in the spec; it is kept as it came.
                keep_signature(part, &self.provider, out);
            }
            return;
        }
        // Any other part is kept whole, so it can be sent back unchanged. It is a block of its
        // own, so the text that follows is a new block.
        self.end_open(out);
        out.push(StreamEvent::BlockDone {
            index: self.reserve(),
            content: Content::Unknown(unknown(&kind_of(part), part.clone(), &self.provider)),
        });
    }

    /// Text parts continue the text block that is open; a thought part or a call ends it.
    fn text(&mut self, text: &str, out: &mut Vec<StreamEvent>) {
        let index = self.open_block(false, out);
        if let Some(open) = self.open.as_mut() {
            open.text.push_str(text);
        }
        out.push(StreamEvent::TextDelta {
            index,
            text: text.to_owned(),
        });
    }

    /// Thought parts continue the reasoning block that is open. One signature per block is what
    /// the spec carries; a further one is kept as it came.
    fn thought(&mut self, text: &str, signature: Option<&str>, out: &mut Vec<StreamEvent>) {
        let index = self.open_block(true, out);
        if let Some(open) = self.open.as_mut() {
            open.text.push_str(text);
            if open.signature.is_none() {
                open.signature = signature.map(str::to_owned);
            } else {
                keep_signature_of(signature, &self.provider, out);
            }
        }
        if !text.is_empty() {
            out.push(StreamEvent::ReasoningDelta {
                index,
                text: text.to_owned(),
            });
        }
    }

    /// The block that text of this kind is added to: the one that is open, or a new one. A block
    /// of the other kind ends here; a signed thought is then sent complete.
    fn open_block(&mut self, thought: bool, out: &mut Vec<StreamEvent>) -> u32 {
        self.end_call(out);
        if let Some(open) = self.open.as_ref().filter(|open| open.thought == thought) {
            return open.index;
        }
        self.end_open(out);
        let index = self.reserve();
        self.open = Some(Open {
            index,
            thought,
            text: String::new(),
            signature: None,
        });
        index
    }

    /// Ends the open block, as far as this mapper holds one.
    fn end_open(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some(open) = self.open.take() {
            Self::send_signed(open, out);
        }
    }

    /// A thought that carries a signature is sent complete, since only the complete block can
    /// carry it. Anything else is left to the normalizer.
    fn send_signed(open: Open, out: &mut Vec<StreamEvent>) {
        if let (true, Some(signature)) = (open.thought, open.signature) {
            out.push(StreamEvent::BlockDone {
                index: open.index,
                content: Content::Reasoning(Reasoning {
                    text: open.text,
                    signature: Some(signature),
                    encrypted: None,
                }),
            });
        }
    }

    /// A function call arrives whole, or its arguments stream as `partialArgs` over several parts:
    /// the first names the function, the ones that follow add arguments, an empty one ends it.
    fn function_call(&mut self, call: &Json, part: &Json, out: &mut Vec<StreamEvent>) {
        let name = call["name"].as_str().filter(|name| !name.is_empty());
        let partial = call["partialArgs"].as_array();
        let streams = partial.is_some() || call["willContinue"].as_bool() == Some(true);
        match (name, streams) {
            (Some(name), false) => self.complete_call(call, name, out),
            (Some(name), true) => {
                self.start_call(call, name, out);
                self.stream_arguments(call, out);
            }
            // Arguments of the call that is streaming.
            (None, true) if partial.is_some() => self.stream_arguments(call, out),
            // The empty part that ends a call whose arguments streamed.
            (None, false) if call.get("args").is_none() => self.end_call(out),
            // A call without a name: kept as it came.
            _ => out.push(StreamEvent::Unknown(unknown(
                "functionCall",
                part.clone(),
                &self.provider,
            ))),
        }
        // The signature of a call has no field in the spec; it is kept as it came.
        keep_signature(part, &self.provider, out);
    }

    fn complete_call(&mut self, call: &Json, name: &str, out: &mut Vec<StreamEvent>) {
        self.end_call(out);
        self.end_open(out);
        let index = self.reserve();
        out.push(StreamEvent::ToolCallStart {
            index,
            id: call_id(call, index),
            name: name.to_owned(),
            executor: Executor::Client,
        });
        if let Some(args) = call.get("args").filter(|args| !args.is_null()) {
            // A compatible endpoint may send the arguments as JSON text.
            let text = match args {
                Json::String(text) => text.clone(),
                other => other.to_string(),
            };
            out.push(StreamEvent::ToolCallDelta { index, json: text });
        }
        out.push(StreamEvent::ToolCallEnd { index });
        self.called_tool = true;
    }

    fn start_call(&mut self, call: &Json, name: &str, out: &mut Vec<StreamEvent>) {
        self.end_call(out);
        self.end_open(out);
        let index = self.reserve();
        out.push(StreamEvent::ToolCallStart {
            index,
            id: call_id(call, index),
            name: name.to_owned(),
            executor: Executor::Client,
        });
        self.call = Some(StreamingCall {
            index,
            args: Args::default(),
        });
        self.called_tool = true;
    }

    /// Adds the `partialArgs` of one part to the call that is streaming, and ends the call when
    /// nothing of it continues.
    fn stream_arguments(&mut self, call: &Json, out: &mut Vec<StreamEvent>) {
        let Some(partial) = call["partialArgs"].as_array() else {
            return;
        };
        let Some(mut active) = self.call.take() else {
            // Arguments of a call that never started are kept as they came.
            out.push(StreamEvent::Unknown(unknown(
                "functionCall",
                call.clone(),
                &self.provider,
            )));
            return;
        };
        let mut continues = call["willContinue"].as_bool() == Some(true);
        for arg in partial {
            continues |= arg["willContinue"].as_bool() == Some(true);
            if let Some(delta) = active.args.push(arg) {
                out.push(StreamEvent::ToolCallDelta {
                    index: active.index,
                    json: delta,
                });
            }
        }
        if continues {
            self.call = Some(active);
        } else {
            Self::finish_call(&active, out);
        }
    }

    fn end_call(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some(active) = self.call.take() {
            Self::finish_call(&active, out);
        }
    }

    /// Ends a call whose arguments streamed: what is left to close of the JSON text, then
    /// `ToolCallEnd`.
    fn finish_call(active: &StreamingCall, out: &mut Vec<StreamEvent>) {
        out.push(StreamEvent::ToolCallDelta {
            index: active.index,
            json: active.args.close(),
        });
        out.push(StreamEvent::ToolCallEnd {
            index: active.index,
        });
    }

    fn reserve(&mut self) -> u32 {
        let index = self.next;
        self.next = self.next.saturating_add(1);
        index
    }

    /// The body ended: the trailing events, or the error that explains why the response is
    /// incomplete.
    pub(super) fn finish(mut self) -> Result<Vec<StreamEvent>, Error> {
        if self.ended {
            return Ok(Vec::new());
        }
        let Some(reason) = self.finish.clone() else {
            return Err(incomplete(&self.provider));
        };
        let mut out = Vec::new();
        self.end_call(&mut out);
        self.end_open(&mut out);
        // `STOP` after a call for the client means the model waits for its result.
        let reason = match reason {
            StopReason::EndTurn if self.called_tool => StopReason::ToolUse,
            reason => reason,
        };
        out.push(StreamEvent::Stop {
            reason,
            state: self.state.clone(),
        });
        Ok(out)
    }
}

/// The error for a body that ended before the model said why it stopped.
pub(super) fn incomplete(provider: &str) -> Error {
    Error::new(
        ErrorKind::Network,
        "the stream ended before the response finished",
    )
    .with_provider(provider)
}

/// The id of a call: the one the model sent, or one made here, which keeps its result matchable.
fn call_id(call: &Json, index: u32) -> ToolCallId {
    call["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map_or_else(|| own_id(index), ToolCallId::new)
}

/// `STOP` is the turn ending because the model is done. Reasons this version does not know are
/// kept as written, so a consumer can still act on them.
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "STOP" => StopReason::EndTurn,
        "MAX_TOKENS" => StopReason::MaxTokens,
        "STOP_SEQUENCE" => StopReason::StopSequence,
        "SAFETY"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "MODEL_ARMOR" => StopReason::ContentFilter,
        other => StopReason::Unknown(other.to_owned()),
    }
}

fn signature_of(part: &Json) -> Option<&str> {
    part["thoughtSignature"]
        .as_str()
        .filter(|signature| !signature.is_empty())
}

/// Keeps a signature the spec has no field for, as an event of its own.
fn keep_signature(part: &Json, provider: &str, out: &mut Vec<StreamEvent>) {
    keep_signature_of(signature_of(part), provider, out);
}

fn keep_signature_of(signature: Option<&str>, provider: &str, out: &mut Vec<StreamEvent>) {
    if let Some(signature) = signature {
        out.push(StreamEvent::Unknown(unknown(
            "thoughtSignature",
            json!({ "thoughtSignature": signature }),
            provider,
        )));
    }
}

/// What a part this version does not know is called: its first field that is not a signature.
fn kind_of(part: &Json) -> String {
    let Some(fields) = part.as_object() else {
        return "part".to_owned();
    };
    fields
        .keys()
        .find(|key| key.as_str() != "thoughtSignature")
        .or_else(|| fields.keys().next())
        .map_or_else(|| "part".to_owned(), Clone::clone)
}

fn unknown(kind: &str, raw: Json, provider: &str) -> Unknown {
    Unknown::new(kind, raw).with_provider(provider)
}

/// Arguments that arrive as `partialArgs`: each entry is the value at a JSON path, a piece of a
/// string, or an empty container. The call's deltas must read as the JSON text of the arguments cut
/// at any point, so the tree keeps the order the entries arrived in and its text is emitted as it
/// grows, with the containers still being filled left open.
#[derive(Clone, Debug, Default)]
struct Args {
    /// An object: function arguments always are one.
    root: Node,
    /// The JSON text emitted so far.
    emitted: String,
    /// The path of a string that is still receiving pieces: its closing quote is not emitted yet.
    open: Option<Vec<Step>>,
}

#[derive(Clone, Debug)]
enum Node {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    Leaf(Json),
}

impl Default for Node {
    /// A container is created where a path continues, and arguments are an object.
    fn default() -> Self {
        Node::Object(Vec::new())
    }
}

/// One step of a JSON path: `$.recipe.ingredients[0].name` is `Key`, `Key`, `Index`, `Key`.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Key(String),
    Index(usize),
}

impl Args {
    /// Adds one entry and returns what is new in the JSON text. `None` when nothing was added: the
    /// entry ends what is open, or cannot be appended to the text already emitted.
    fn push(&mut self, arg: &Json) -> Option<String> {
        let mut next = self.clone();
        next.apply(arg);
        let text = next.text();
        // Entries arrive in the order of the document; one out of order cannot be appended.
        if !text.starts_with(&self.emitted) {
            return None;
        }
        let delta = text[self.emitted.len()..].to_owned();
        next.emitted = text;
        *self = next;
        (!delta.is_empty()).then_some(delta)
    }

    fn apply(&mut self, arg: &Json) {
        let Some(path) = arg["jsonPath"].as_str() else {
            return;
        };
        // A path that ends in `[]` or `{}` is an empty container, or ends the container there.
        let (path, empty) = match path.strip_suffix("{}") {
            Some(path) => (path, Some(true)),
            None => match path.strip_suffix("[]") {
                Some(path) => (path, Some(false)),
                None => (path, None),
            },
        };
        let Some(steps) = parse_steps(path) else {
            return;
        };
        let continuing = arg["willContinue"].as_bool() == Some(true);
        let Some(value) = value_of(arg) else {
            // Nothing is added at a path that has a value: the entry ends what is open there. An
            // empty container is the one entry sent for its path.
            if at(&self.root, &steps).is_some() || continuing {
                if !continuing && self.open.as_deref() == Some(steps.as_slice()) {
                    self.open = None;
                }
            } else {
                self.set(&steps, Node::empty(empty.unwrap_or(true)));
            }
            return;
        };
        if self.set(&steps, Node::Leaf(value.clone())) {
            self.open = (continuing && value.is_string()).then(|| steps.clone());
        }
    }

    /// Puts `value` at `steps`. The tree changes only when the whole path was reached.
    fn set(&mut self, steps: &[Step], value: Node) -> bool {
        let mut root = self.root.clone();
        if !set(&mut root, steps, value) {
            return false;
        }
        self.root = root;
        true
    }

    /// The JSON text of the arguments so far, cut where they stop: the containers on the way to
    /// the last value, and a string still receiving pieces, are left open.
    fn text(&self) -> String {
        let mut out = String::new();
        if !matches!(&self.root, Node::Object(members) if members.is_empty()) {
            self.write(&self.root, true, 0, true, &mut out);
        }
        out
    }

    /// What is left of the JSON text once no more arguments come.
    fn close(&self) -> String {
        let mut full = String::new();
        self.write(&self.root, false, 0, false, &mut full);
        full[self.emitted.len()..].to_owned()
    }

    /// Writes `node` as JSON text. `tail` tells that the node is on the way to the last value, so
    /// what is still being filled is left open; `depth` and `on_path` tell whether the node is the
    /// string that is still receiving pieces.
    fn write(&self, node: &Node, tail: bool, depth: usize, on_path: bool, out: &mut String) {
        let leads_to_open = |step: &Step| {
            on_path && self.open.as_ref().and_then(|open| open.get(depth)) == Some(step)
        };
        match node {
            Node::Leaf(Json::String(text)) => {
                let quoted = Json::String(text.clone()).to_string();
                let open = on_path && self.open.as_ref().is_some_and(|open| open.len() == depth);
                out.push_str(&quoted[..quoted.len() - 1]);
                if !open {
                    out.push('"');
                }
            }
            Node::Leaf(value) => out.push_str(&value.to_string()),
            Node::Object(members) => {
                out.push('{');
                let last = members.len().checked_sub(1);
                for (at, (key, node)) in members.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    out.push_str(&Json::String(key.clone()).to_string());
                    out.push(':');
                    let on_path = leads_to_open(&Step::Key(key.clone()));
                    self.write(node, tail && Some(at) == last, depth + 1, on_path, out);
                }
                // An empty container is complete.
                if !tail || members.is_empty() {
                    out.push('}');
                }
            }
            Node::Array(items) => {
                out.push('[');
                let last = items.len().checked_sub(1);
                for (at, node) in items.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    let on_path = leads_to_open(&Step::Index(at));
                    self.write(node, tail && Some(at) == last, depth + 1, on_path, out);
                }
                if !tail || items.is_empty() {
                    out.push(']');
                }
            }
        }
    }
}

impl Node {
    fn empty(object: bool) -> Node {
        if object {
            Node::Object(Vec::new())
        } else {
            Node::Array(Vec::new())
        }
    }
}

/// The value of one entry: the first typed field that is set. `nullValue` is a value, not a field
/// left out.
fn value_of(arg: &Json) -> Option<Json> {
    for key in ["stringValue", "numberValue", "boolValue"] {
        match arg.get(key) {
            Some(Json::Null) | None => {}
            Some(value) => return Some(value.clone()),
        }
    }
    arg.get("nullValue").map(|_| Json::Null)
}

/// `$.recipe.ingredients[0].name` → `Key`, `Key`, `Index`, `Key`. `None` for a path that names no
/// member of the root object.
fn parse_steps(path: &str) -> Option<Vec<Step>> {
    let rest = path.strip_prefix("$.")?;
    let mut steps = Vec::new();
    for part in rest.split('.') {
        let mut piece = part;
        while let Some(at) = piece.find('[') {
            let key = &piece[..at];
            if !key.is_empty() {
                steps.push(Step::Key(key.to_owned()));
            }
            let end = piece[at..].find(']')? + at;
            steps.push(Step::Index(piece[at + 1..end].parse().ok()?));
            piece = &piece[end + 1..];
        }
        if !piece.is_empty() {
            steps.push(Step::Key(piece.to_owned()));
        }
    }
    (!steps.is_empty()).then_some(steps)
}

/// Puts `value` at `steps`. An array index must be an element or the next one: arrays stream in
/// order, and a gap would be filled with empty values without bound.
fn set(node: &mut Node, steps: &[Step], value: Node) -> bool {
    let Some((step, rest)) = steps.split_first() else {
        return false;
    };
    if !rest.is_empty() {
        // A container is an array when the step after it is an index.
        let array = matches!(rest.first(), Some(Step::Index(_)));
        return child(node, step, array).is_some_and(|node| set(node, rest, value));
    }
    let index = match (&*node, step) {
        (Node::Array(_), Step::Key(key)) => key.parse::<usize>().ok().map(Step::Index),
        _ => None,
    };
    let step = index.as_ref().unwrap_or(step);
    match (node, step) {
        (Node::Object(members), Step::Key(key)) => {
            match members.iter().position(|(name, _)| name == key) {
                // A string that arrives again continues the one at the path.
                Some(at) => match (&mut members[at].1, &value) {
                    (Node::Leaf(Json::String(text)), Node::Leaf(Json::String(piece))) => {
                        text.push_str(piece);
                    }
                    (slot, _) => *slot = value,
                },
                None => members.push((key.clone(), value)),
            }
            true
        }
        (Node::Array(items), Step::Index(index)) => {
            if *index > items.len() {
                return false;
            }
            match items.get(*index) {
                // A string that arrives again continues the one there, as a member's does.
                Some(Node::Leaf(Json::String(text))) => {
                    let Node::Leaf(Json::String(piece)) = &value else {
                        items[*index] = value;
                        return true;
                    };
                    items[*index] = Node::Leaf(Json::String(format!("{text}{piece}")));
                }
                Some(_) => items[*index] = value,
                None => items.push(value),
            }
            true
        }
        // A key names a member of an object, an index an element of an array.
        _ => false,
    }
}

/// The child of `node` at `step`, created as a container when missing: an array when `array`, for
/// the index that follows. `None` when a value is in the way or an index would leave a gap.
fn child<'a>(node: &'a mut Node, step: &Step, array: bool) -> Option<&'a mut Node> {
    let index = match (&*node, step) {
        (Node::Array(_), Step::Key(key)) => key.parse::<usize>().ok().map(Step::Index),
        _ => None,
    };
    let step = index.as_ref().unwrap_or(step);
    let empty = || {
        if array {
            Node::Array(Vec::new())
        } else {
            Node::default()
        }
    };
    let slot = match (node, step) {
        (Node::Object(members), Step::Key(key)) => {
            if let Some(at) = members.iter().position(|(name, _)| name == key) {
                &mut members[at].1
            } else {
                members.push((key.clone(), empty()));
                &mut members.last_mut()?.1
            }
        }
        (Node::Array(items), Step::Index(index)) => {
            if *index > items.len() {
                return None;
            }
            if *index < items.len() {
                &mut items[*index]
            } else {
                items.push(empty());
                items.last_mut()?
            }
        }
        _ => return None,
    };
    match slot {
        Node::Leaf(_) => None,
        slot => Some(slot),
    }
}

/// The node at `steps`.
fn at<'a>(node: &'a Node, steps: &[Step]) -> Option<&'a Node> {
    let (step, rest) = steps.split_first()?;
    let node = match (node, step) {
        (Node::Object(members), Step::Key(key)) => &members.iter().find(|(name, _)| name == key)?.1,
        (Node::Array(items), Step::Index(index)) => items.get(*index)?,
        // A dotted index (`items.0`) names an element of an array.
        (Node::Array(items), Step::Key(key)) => items.get(key.parse::<usize>().ok()?)?,
        _ => return None,
    };
    if rest.is_empty() {
        Some(node)
    } else {
        at(node, rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::normalize::Normalizer;
    use crate::ai::protocols::google::PROVIDER;
    use serde_json::json;

    fn chunk(data: &Json) -> SseEvent {
        SseEvent {
            event: None,
            data: data.to_string(),
        }
    }

    /// Runs chunks through the mapper and the normalizer, as the decoder does.
    fn run(chunks: &[Json]) -> (Vec<StreamEvent>, Option<Error>) {
        let mut normalizer = Normalizer::new();
        let mut mapper = ResponseMapper::new(&Quirks::google());
        let mut events = Vec::new();
        let mut error = None;
        for data in chunks {
            let (next, result) = mapper.map(&chunk(data));
            mapper = next;
            match result {
                Ok(items) => {
                    for item in items {
                        let (next, emitted) = normalizer.apply(item);
                        normalizer = next;
                        events.extend(emitted);
                    }
                }
                Err(err) => error = Some(err),
            }
        }
        match mapper.finish() {
            Ok(items) => {
                for item in items {
                    let (next, emitted) = normalizer.apply(item);
                    events.extend(emitted);
                    normalizer = next;
                }
            }
            Err(err) => error = Some(err),
        }
        (events, error)
    }

    fn usage(events: &[StreamEvent]) -> Vec<Usage> {
        events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Usage(usage) => Some(usage.clone()),
                _ => None,
            })
            .collect()
    }

    fn stop(events: &[StreamEvent]) -> StopReason {
        match events.last() {
            Some(StreamEvent::Stop { reason, .. }) => reason.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn usage_follows_the_spec_accounting_and_never_decreases() {
        // Counts of a recorded reply: rig-cassette
        // `cached_content_matrix/edge_cached_code_execution.yaml`.
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "text": "x" }] } }], "usageMetadata": { "promptTokenCount": 1107, "toolUsePromptTokenCount": 1175, "cachedContentTokenCount": 1081, "candidatesTokenCount": 21, "thoughtsTokenCount": 45, "totalTokenCount": 2348 } }),
            // A chunk without a count keeps the one before; a smaller count is not a decrease.
            json!({ "candidates": [{ "content": { "parts": [{ "text": "y" }] } }], "usageMetadata": { "promptTokenCount": 1107, "candidatesTokenCount": 4 } }),
            json!({ "candidates": [{ "finishReason": "STOP" }], "usageMetadata": { "promptTokenCount": 1107, "toolUsePromptTokenCount": 1175, "cachedContentTokenCount": 1081, "candidatesTokenCount": 30, "thoughtsTokenCount": 45 } }),
        ]);
        assert!(error.is_none(), "{error:?}");
        let usage = usage(&events);
        assert_eq!(
            usage.len(),
            2,
            "a count that did not change is not reported again"
        );
        // The part of the prompt read from the cache is not input; thoughts are output.
        let (input, cache_read, output, reasoning) = (
            usage[0].input,
            usage[0].cache_read,
            usage[0].output,
            usage[0].reasoning,
        );
        assert_eq!(
            (input, cache_read, usage[0].cache_write, output, reasoning),
            (1201, 1081, 0, 66, 45)
        );
        let last = usage.last().unwrap();
        assert_eq!((last.output, last.reasoning), (75, 45));
        assert_eq!(last.total_input(), 2282);
        assert_eq!(last.cost, None);
    }

    #[test]
    fn stop_reasons() {
        for (wire, expected) in [
            ("STOP", StopReason::EndTurn),
            ("MAX_TOKENS", StopReason::MaxTokens),
            ("STOP_SEQUENCE", StopReason::StopSequence),
            ("SAFETY", StopReason::ContentFilter),
            ("BLOCKLIST", StopReason::ContentFilter),
            ("PROHIBITED_CONTENT", StopReason::ContentFilter),
            ("SPII", StopReason::ContentFilter),
            ("IMAGE_SAFETY", StopReason::ContentFilter),
            ("MODEL_ARMOR", StopReason::ContentFilter),
            ("RECITATION", StopReason::Unknown("RECITATION".into())),
            (
                "MALFORMED_FUNCTION_CALL",
                StopReason::Unknown("MALFORMED_FUNCTION_CALL".into()),
            ),
            ("CONTINUATION", StopReason::Unknown("CONTINUATION".into())),
        ] {
            assert_eq!(stop_reason(wire), expected, "{wire}");
        }
    }

    #[test]
    fn the_last_finish_reason_decides_and_a_number_is_kept() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "text": "a" }] } }] }),
            json!({ "candidates": [{ "finishReason": "MAX_TOKENS" }] }),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
        ]);
        assert!(error.is_none());
        assert_eq!(stop(&events), StopReason::EndTurn);

        let (events, error) = run(&[json!({ "candidates": [{ "finishReason": 7 }] })]);
        assert!(error.is_none());
        assert_eq!(stop(&events), StopReason::Unknown("7".into()));
    }

    #[test]
    fn stop_after_a_call_for_the_client_is_the_tool_use() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "functionCall": { "name": "ping", "args": {} } }] } }] }),
            json!({ "candidates": [{ "content": { "parts": [{ "text": "" }] }, "finishReason": "STOP" }] }),
        ]);
        assert!(error.is_none());
        assert_eq!(stop(&events), StopReason::ToolUse);
    }

    #[test]
    fn a_body_that_ends_without_a_finish_reason_is_a_network_failure() {
        let (events, error) =
            run(&[json!({ "candidates": [{ "content": { "parts": [{ "text": "cut" }] } }] })]);
        let error = error.unwrap();
        assert_eq!(error.kind(), ErrorKind::Network);
        assert_eq!(error.provider(), Some(PROVIDER));
        // What arrived before is still a reply.
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::TextDelta { text, .. } if text == "cut"))
        );
    }

    #[test]
    fn a_blocked_prompt_is_the_content_filter() {
        let (events, error) = run(&[json!({
            "promptFeedback": { "blockReason": "SAFETY" },
            "usageMetadata": { "promptTokenCount": 3 },
        })]);
        assert!(error.is_none());
        assert_eq!(stop(&events), StopReason::ContentFilter);
        assert!(
            events.iter().any(
                |event| matches!(event, StreamEvent::Unknown(u) if u.kind == "promptFeedback")
            ),
            "{events:?}"
        );
    }

    #[test]
    fn a_continuation_token_is_kept_as_state() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "text": "part one" }] }, "finishReason": "CONTINUATION", "continuationToken": "tok_1" }] }),
        ]);
        assert!(error.is_none());
        match events.last() {
            Some(StreamEvent::Stop { reason, state }) => {
                assert_eq!(reason, &StopReason::Unknown("CONTINUATION".into()));
                assert_eq!(
                    state.as_ref().map(|state| state.data.clone()),
                    Some(json!({ "continuationToken": "tok_1" }))
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_error_chunk_ends_the_response() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "text": "before" }] } }] }),
            json!({ "error": { "code": 429, "message": "Resource has been exhausted.", "status": "RESOURCE_EXHAUSTED" } }),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
        ]);
        let error = error.unwrap();
        assert_eq!(error.kind(), ErrorKind::RateLimited);
        // Nothing is translated after the error, not even the stop.
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, StreamEvent::Stop { .. }))
        );
    }

    #[test]
    fn a_chunk_that_is_not_json_is_a_decode_error() {
        let (_, result) = ResponseMapper::new(&Quirks::google()).map(&SseEvent {
            event: None,
            data: "{not json".to_owned(),
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Decode);
    }

    #[test]
    fn what_this_version_does_not_know_is_kept() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [
                { "executableCode": { "language": "PYTHON", "code": "print(1)" } },
                { "executableCode": { "language": "PYTHON", "code": "print(2)" }, "thoughtSignature": "sig_code" },
                { "videoMetadata": { "startOffset": "0s" }, "thoughtSignature": "sig_video" },
                {}
            ] } }] }),
            json!({ "groundingMetadata": { "webSearchQueries": ["x"] } }),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
        ]);
        assert!(error.is_none());
        let kept: Vec<(u32, String)> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::BlockDone {
                    index,
                    content: Content::Unknown(u),
                } => Some((*index, u.kind.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            kept,
            [
                (0, "executableCode".to_owned()),
                (1, "executableCode".to_owned()),
                (2, "videoMetadata".to_owned()),
                (3, "part".to_owned())
            ]
        );
        let chunks: Vec<&Json> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Unknown(u) if u.kind == "chunk" => Some(&u.raw),
                _ => None,
            })
            .collect();
        assert_eq!(
            chunks,
            [&json!({ "groundingMetadata": { "webSearchQueries": ["x"] } })]
        );
    }

    #[test]
    fn a_signature_the_spec_cannot_carry_is_an_event_of_its_own() {
        let (events, error) = run(&[json!({ "candidates": [{ "content": { "parts": [
            { "text": "answer", "thoughtSignature": "sig_text" },
            { "functionCall": { "name": "ping", "args": {} }, "thoughtSignature": "sig_call" },
            { "text": "", "thoughtSignature": "sig_tail" }
        ] }, "finishReason": "STOP" }] })]);
        assert!(error.is_none());
        let signatures: Vec<&Json> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::Unknown(u) if u.kind == "thoughtSignature" => {
                    Some(&u.raw["thoughtSignature"])
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            signatures,
            [&json!("sig_text"), &json!("sig_call"), &json!("sig_tail")]
        );
    }

    #[test]
    fn consecutive_thought_parts_are_one_block_that_carries_its_signature() {
        let (events, error) = run(&[json!({ "candidates": [{ "content": { "parts": [
            { "text": "first ", "thought": true, "thoughtSignature": "sig_1" },
            { "text": "second", "thought": true, "thoughtSignature": "sig_2" },
            { "text": "the answer" },
            { "text": "again", "thought": true },
            { "text": "", "thought": true, "thoughtSignature": "sig_4" }
        ] }, "finishReason": "STOP" }] })]);
        assert!(error.is_none());
        let done: Vec<(u32, Content)> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::BlockDone { index, content } => Some((*index, content.clone())),
                _ => None,
            })
            .collect();
        let reasoning = |text: &str, signature: Option<&str>| {
            Content::Reasoning(Reasoning {
                text: text.to_owned(),
                signature: signature.map(str::to_owned),
                encrypted: None,
            })
        };
        assert_eq!(
            done,
            [
                (0, reasoning("first second", Some("sig_1"))),
                (1, Content::text("the answer")),
                (2, reasoning("again", Some("sig_4"))),
            ]
        );
        // The second signature of the first block did not fit; it is still there.
        assert_eq!(
            events
                .iter()
                .filter(
                    |event| matches!(event, StreamEvent::Unknown(u) if u.kind == "thoughtSignature")
                )
                .count(),
            1
        );
    }

    #[test]
    fn a_call_the_model_sent_no_id_for_gets_one_that_is_known_to_be_ours() {
        let (events, error) = run(&[json!({ "candidates": [{ "content": { "parts": [
            { "functionCall": { "name": "first" } },
            { "functionCall": { "name": "second", "id": "call_922115" } }
        ] }, "finishReason": "STOP" }] })]);
        assert!(error.is_none());
        let calls: Vec<(u32, ToolCallId, String)> = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallStart {
                    index, id, name, ..
                } => Some((*index, id.clone(), name.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1.as_str(), "call:0");
        assert_eq!(calls[1].1.as_str(), "call_922115");
        assert_eq!(calls[1].2, "second");
        // A call without arguments has none, not an empty string of JSON.
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, StreamEvent::ToolCallDelta { index: 0, .. }))
        );
    }

    fn partial(path: &str, value: Json, continuing: bool) -> Json {
        let mut arg = json!({ "jsonPath": path });
        let key = match &value {
            Json::Bool(_) => "boolValue",
            Json::Number(_) => "numberValue",
            Json::Null => "nullValue",
            _ => "stringValue",
        };
        arg[key] = value;
        if continuing {
            arg["willContinue"] = json!(true);
        }
        arg
    }

    /// Feeds entries to an accumulator and returns the JSON text each of them added, then what
    /// closing the arguments added.
    fn stream(entries: &[Json]) -> Vec<String> {
        let mut args = Args::default();
        let mut out = Vec::new();
        for entry in entries {
            if let Some(delta) = args.push(entry) {
                out.push(delta);
            }
        }
        out.push(args.close());
        out
    }

    #[test]
    fn streamed_arguments_read_as_the_json_text_of_the_arguments() {
        // The entries of a recorded reply: vercel-ai
        // `packages/google/src/__fixtures__/google-vertex-stream-tool-call-arguments-nested.1.chunks.txt`.
        let deltas = stream(&[
            partial("$.recipe.ingredients[0].amount", json!("16 oz"), true),
            partial("$.recipe.ingredients[0].amount", json!(""), true),
            partial(
                "$.recipe.ingredients[0].name",
                json!("Lasagna noodles"),
                true,
            ),
            partial("$.recipe.ingredients[0].name", json!(""), true),
            partial("$.recipe.ingredients[1].amount", json!("1 lb"), true),
        ]);
        assert_eq!(
            deltas,
            [
                "{\"recipe\":{\"ingredients\":[{\"amount\":\"16 oz",
                "\",\"name\":\"Lasagna noodles",
                "\"},{\"amount\":\"1 lb",
                "\"}]}}",
            ]
        );
        assert_eq!(
            deltas.concat(),
            r#"{"recipe":{"ingredients":[{"amount":"16 oz","name":"Lasagna noodles"},{"amount":"1 lb"}]}}"#
        );
    }

    #[test]
    fn a_string_among_the_elements_of_an_array_grows_over_its_pieces() {
        // The entries of the recorded reply above: two of the steps arrive in two pieces, each
        // saying that more is coming.
        let deltas = stream(&[
            partial(
                "$.recipe.steps[0]",
                json!("Cook lasagna noodles, drain and set aside"),
                true,
            ),
            partial("$.recipe.steps[0]", json!("."), true),
            partial("$.recipe.steps[0]", json!(""), false),
            partial(
                "$.recipe.steps[1]",
                json!("In a baking dish, spread a"),
                true,
            ),
            partial(
                "$.recipe.steps[1]",
                json!(" thin layer of meat sauce."),
                true,
            ),
            partial("$.recipe.steps[1]", json!(""), false),
        ]);
        assert_eq!(
            deltas.concat(),
            r#"{"recipe":{"steps":["Cook lasagna noodles, drain and set aside.","In a baking dish, spread a thin layer of meat sauce."]}}"#
        );
    }

    #[test]
    fn every_value_and_container_of_streamed_arguments() {
        let deltas = stream(&[
            // An empty object, an empty array.
            json!({ "jsonPath": "$.notes{}", "willContinue": false }),
            json!({ "jsonPath": "$.tags[]" }),
            partial("$.done", json!(true), false),
            partial("$.missing", json!(null), false),
            partial("$.ratio", json!(0.5), false),
            partial("$.text", json!("a \"quoted\" \\ piece"), true),
            partial("$.text", json!(" and more"), false),
            // Elements of an array, in order.
            partial("$.list[0]", json!("one"), false),
            partial("$.list[1]", json!(2), false),
            // A gap in an array, a value in the way and an empty piece add nothing.
            partial("$.list[7]", json!("far"), false),
            partial("$.done.nested", json!(1), false),
            partial("$.text", json!(""), true),
            // Out of order: a value that came before cannot be changed, and a string that was
            // closed cannot grow.
            partial("$.ratio", json!(9), false),
            partial("$.text", json!(" late"), false),
        ]);
        assert_eq!(
            deltas.concat(),
            r#"{"notes":{},"tags":[],"done":true,"missing":null,"ratio":0.5,"text":"a \"quoted\" \\ piece and more","list":["one",2]}"#
        );
        // The last delta only closes what the ones before left open.
        assert_eq!(deltas.last(), Some(&"]}".to_owned()));
        assert_eq!(
            serde_json::from_str::<Json>(&deltas.concat()).unwrap(),
            json!({ "notes": {}, "tags": [], "done": true, "missing": null, "ratio": 0.5, "text": "a \"quoted\" \\ piece and more", "list": ["one", 2] })
        );
    }

    #[test]
    fn a_dotted_index_names_an_element_of_an_array_that_exists() {
        assert_eq!(
            stream(&[
                partial("$.list[0]", json!("one"), false),
                partial("$.list.1", json!(2), false),
            ])
            .concat(),
            r#"{"list":["one",2]}"#
        );
        // Where nothing exists yet, a dotted index is a key like any other.
        assert_eq!(
            stream(&[partial("$.list.0", json!("one"), false)]).concat(),
            r#"{"list":{"0":"one"}}"#
        );
    }

    #[test]
    fn arguments_without_entries_are_an_empty_object() {
        assert_eq!(stream(&[]), ["{}"]);
        // Entries that end what is open add nothing.
        assert_eq!(
            stream(&[json!({ "jsonPath": "$.a[]", "willContinue": true })]),
            ["{}"]
        );
    }

    #[test]
    fn a_path_that_names_nothing_is_ignored() {
        for path in [
            "",
            "$",
            "a.b",
            "$.",
            "$.a[",
            "$.a[x]",
            "$.[0]",
            "$.a[99999999999999999999]",
        ] {
            assert_eq!(stream(&[partial(path, json!(1), false)]), ["{}"], "{path}");
        }
    }

    #[test]
    fn a_call_whose_arguments_stream_is_one_block() {
        let (events, error) = run(&[json!({ "candidates": [{ "content": { "parts": [
            { "functionCall": { "name": "getWeather", "willContinue": true }, "thoughtSignature": "sig" },
            { "functionCall": { "partialArgs": [{ "jsonPath": "$.location", "stringValue": "Boston", "willContinue": true }], "willContinue": true } },
            { "functionCall": { "partialArgs": [{ "jsonPath": "$.location", "stringValue": "" }] } },
            { "functionCall": {} }
        ] }, "finishReason": "STOP" }] })]);
        assert!(error.is_none());
        assert_eq!(stop(&events), StopReason::ToolUse);
        let text: String = events
            .iter()
            .filter_map(|event| match event {
                StreamEvent::ToolCallDelta { json, .. } => Some(json.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, r#"{"location":"Boston"}"#);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, StreamEvent::ToolCallEnd { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn arguments_of_a_call_that_never_started_are_kept() {
        let (events, error) = run(&[
            json!({ "candidates": [{ "content": { "parts": [{ "functionCall": { "partialArgs": [{ "jsonPath": "$.a", "numberValue": 1 }] } }] } }] }),
            json!({ "candidates": [{ "finishReason": "STOP" }] }),
        ]);
        assert!(error.is_none());
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::Unknown(u) if u.kind == "functionCall"))
        );
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, StreamEvent::ToolCallStart { .. }))
        );
    }
}
