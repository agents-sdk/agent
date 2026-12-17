//! Folding a provider's [`StreamEvent`]s into a [`Message`]. Pure: no IO, no clock.
//!
//! The accumulator is tolerant on purpose — it never fails and never panics on a malformed stream.
//! Checking that providers follow the ordering rules is the conformance suite's job, not this one's.

use std::collections::BTreeMap;

use crate::provider::{
    Content, Executor, Json, Message, Meta, Reasoning, Role, StopReason, StreamEvent, Text,
    ToolCall, ToolCallId, TransportInfo, Unknown, Usage, Warning,
};

/// The state of one response being received.
#[allow(
    dead_code,
    reason = "used by agent::core, which is not implemented yet"
)]
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Accumulator {
    meta: Meta,
    blocks: BTreeMap<u32, Block>,
    usage: Usage,
    stop: Option<StopReason>,
    unknown: Vec<Unknown>,
    warnings: Vec<Warning>,
    transport: Option<TransportInfo>,
}

#[derive(Clone, Debug, PartialEq)]
enum Block {
    Text(String),
    Reasoning(String),
    ToolCall {
        id: ToolCallId,
        name: String,
        executor: Executor,
        json: String,
    },
    /// A block whose complete value the provider sent; authoritative over any deltas.
    Done(Content),
}

#[allow(
    dead_code,
    reason = "used by agent::core, which is not implemented yet"
)]
impl Accumulator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Applies one event. Events that do not fit the current state (a text delta for a tool-call
    /// block, a delta after `BlockDone`) are ignored rather than guessed at.
    pub(crate) fn apply(mut self, event: &StreamEvent) -> Self {
        match event {
            StreamEvent::Start { meta } => self.meta = meta.clone(),
            StreamEvent::TextDelta { index, text } => {
                if let Block::Text(acc) = self
                    .blocks
                    .entry(*index)
                    .or_insert_with(|| Block::Text(String::new()))
                {
                    acc.push_str(text);
                }
            }
            StreamEvent::ReasoningDelta { index, text } => {
                if let Block::Reasoning(acc) = self
                    .blocks
                    .entry(*index)
                    .or_insert_with(|| Block::Reasoning(String::new()))
                {
                    acc.push_str(text);
                }
            }
            StreamEvent::ToolCallStart {
                index,
                id,
                name,
                executor,
            } => {
                self.blocks
                    .entry(*index)
                    .or_insert_with(|| Block::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        executor: *executor,
                        json: String::new(),
                    });
            }
            StreamEvent::ToolCallDelta { index, json } => {
                if let Some(Block::ToolCall { json: acc, .. }) = self.blocks.get_mut(index) {
                    acc.push_str(json);
                }
            }
            // The arguments are parsed when the message is assembled, so a stream cut off before
            // `ToolCallEnd` and one that completed are handled by the same code.
            StreamEvent::ToolCallEnd { .. } => {}
            StreamEvent::BlockDone { index, content } => {
                self.blocks.insert(*index, Block::Done(content.clone()));
            }
            StreamEvent::Usage(usage) => self.usage = usage.clone(),
            StreamEvent::Stop { reason, state } => {
                self.stop = Some(reason.clone());
                if state.is_some() {
                    self.meta.state.clone_from(state);
                }
            }
            StreamEvent::Unknown(u) => self.unknown.push(u.clone()),
            StreamEvent::Warning(w) => self.warnings.push(w.clone()),
            StreamEvent::Transport(t) => self.transport = Some(t.clone()),
        }
        self
    }

    /// Whether any content has started: text, reasoning or a tool call.
    pub(crate) fn has_output(&self) -> bool {
        !self.blocks.is_empty()
    }

    /// The message received so far. Valid at any point: after an abort it is a prefix of what was
    /// streamed.
    pub(crate) fn message(&self) -> Message {
        let content = self.blocks.values().filter_map(block_content).collect();
        Message::new(Role::Assistant, content).with_meta(self.meta.clone())
    }

    /// The current value of one block, including an empty one. `None` if the index was never seen.
    pub(crate) fn block(&self, index: u32) -> Option<Content> {
        self.blocks.get(&index).map(|block| match block {
            Block::Text(text) => Content::Text(Text::new(text.clone())),
            Block::Reasoning(text) => Content::Reasoning(Reasoning::new(text.clone())),
            other => block_content(other).unwrap_or_else(|| Content::text(String::new())),
        })
    }

    /// The latest usage reported.
    pub(crate) fn usage(&self) -> &Usage {
        &self.usage
    }

    /// Why the response ended, once it has.
    pub(crate) fn stop_reason(&self) -> Option<&StopReason> {
        self.stop.as_ref()
    }

    /// What the transport knew about the response, when it said.
    pub(crate) fn transport(&self) -> Option<&TransportInfo> {
        self.transport.as_ref()
    }

    /// The meta the response started with.
    pub(crate) fn meta(&self) -> &Meta {
        &self.meta
    }

    /// The request's warnings, in arrival order.
    pub(crate) fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Events this version did not recognize, in arrival order.
    pub(crate) fn unknown_events(&self) -> &[Unknown] {
        &self.unknown
    }
}

fn block_content(block: &Block) -> Option<Content> {
    match block {
        Block::Text(text) if text.is_empty() => None,
        Block::Text(text) => Some(Content::Text(Text::new(text.clone()))),
        Block::Reasoning(text) if text.is_empty() => None,
        Block::Reasoning(text) => Some(Content::Reasoning(Reasoning::new(text.clone()))),
        Block::ToolCall {
            id,
            name,
            executor,
            json,
        } => Some(Content::ToolCall(
            ToolCall::new(id.clone(), name.clone(), parse_args(json)).with_executor(*executor),
        )),
        Block::Done(content) => Some(content.clone()),
    }
}

/// Tool arguments as JSON. No arguments means `{}`; text that is not valid JSON (a truncated stream,
/// a model mistake) is kept as a JSON string so nothing is lost and the model can be shown the error.
fn parse_args(json: &str) -> Json {
    if json.trim().is_empty() {
        return Json::Object(serde_json::Map::new());
    }
    serde_json::from_str(json).unwrap_or_else(|_| Json::String(json.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn fold<'a>(events: impl IntoIterator<Item = &'a StreamEvent>) -> Accumulator {
        events
            .into_iter()
            .fold(Accumulator::new(), Accumulator::apply)
    }

    fn start() -> StreamEvent {
        StreamEvent::Start {
            meta: Meta::default().with_provider("test").with_model("m"),
        }
    }

    fn stop(reason: StopReason) -> StreamEvent {
        StreamEvent::Stop {
            reason,
            state: None,
        }
    }

    fn text(index: u32, text: &str) -> StreamEvent {
        StreamEvent::TextDelta {
            index,
            text: text.into(),
        }
    }

    #[test]
    fn assembles_text_reasoning_and_tool_calls_in_index_order() {
        let events = [
            start(),
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "think".into(),
            },
            text(1, "Let me "),
            text(1, "check."),
            StreamEvent::ToolCallStart {
                index: 2,
                id: "call_1".into(),
                name: "weather".into(),
                executor: Executor::Client,
            },
            StreamEvent::ToolCallDelta {
                index: 2,
                json: r#"{"city":"#.into(),
            },
            StreamEvent::ToolCallDelta {
                index: 2,
                json: r#""Shanghai"}"#.into(),
            },
            StreamEvent::ToolCallEnd { index: 2 },
            StreamEvent::Usage(Usage::new(10, 3)),
            StreamEvent::Usage(Usage::new(10, 7)),
            stop(StopReason::ToolUse),
        ];
        let acc = fold(&events);
        let msg = acc.message();
        assert_eq!(msg.role, Role::Assistant);
        assert_eq!(msg.meta.provider.as_deref(), Some("test"));
        assert_eq!(msg.text(), "Let me check.");
        assert!(matches!(&msg.content[0], Content::Reasoning(r) if r.text == "think"));
        let call = msg.tool_calls().next().unwrap();
        assert_eq!(call.args, json!({ "city": "Shanghai" }));
        assert_eq!(acc.usage().output, 7);
        assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    }

    #[test]
    fn block_done_is_authoritative() {
        let signed = Content::Reasoning(Reasoning {
            text: "think".into(),
            signature: Some("sig".into()),
            encrypted: None,
        });
        let events = [
            start(),
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "thi".into(),
            },
            StreamEvent::BlockDone {
                index: 0,
                content: signed.clone(),
            },
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "ignored".into(),
            },
        ];
        assert_eq!(fold(&events).message().content, vec![signed]);
    }

    #[test]
    fn truncated_or_empty_tool_arguments_are_kept() {
        let call = |json: &str| {
            fold(&[
                StreamEvent::ToolCallStart {
                    index: 0,
                    id: "c".into(),
                    name: "t".into(),
                    executor: Executor::Client,
                },
                StreamEvent::ToolCallDelta {
                    index: 0,
                    json: json.into(),
                },
            ])
            .message()
            .tool_calls()
            .next()
            .unwrap()
            .args
            .clone()
        };
        assert_eq!(call(""), json!({}));
        assert_eq!(call(r#"{"city":"Sha"#), json!(r#"{"city":"Sha"#));
    }

    #[test]
    fn mismatched_deltas_are_ignored_not_guessed() {
        let events = [
            text(0, "hi"),
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "x".into(),
            },
            StreamEvent::ToolCallDelta {
                index: 9,
                json: "{}".into(),
            },
        ];
        assert_eq!(fold(&events).message().text(), "hi");
    }

    #[test]
    fn stop_state_lands_in_meta() {
        let state = crate::provider::ProviderState::new("openai", json!({ "id": "resp_1" }));
        let events = [
            start(),
            StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: Some(state.clone()),
            },
        ];
        assert_eq!(fold(&events).message().meta.state, Some(state));
    }

    /// Text split into deltas at arbitrary char boundaries.
    fn chunked(s: String) -> impl Strategy<Value = (String, Vec<String>)> {
        let len = s.chars().count();
        prop::collection::btree_set(0..=len, 0..8).prop_map(move |cuts| {
            let chars: Vec<char> = s.chars().collect();
            let mut pieces = Vec::new();
            let mut last = 0;
            for cut in cuts.into_iter().chain([len]) {
                pieces.push(chars[last..cut].iter().collect());
                last = cut;
            }
            (s.clone(), pieces)
        })
    }

    proptest! {
        /// Folding an event sequence split at any chunk boundary gives the same message.
        #[test]
        fn delta_boundaries_do_not_matter((whole, pieces) in any::<String>().prop_flat_map(chunked)) {
            let one = fold(&[text(0, &whole)]).message();
            let events: Vec<_> = pieces.iter().map(|p| text(0, p)).collect();
            prop_assert_eq!(fold(&events).message(), one);
        }

        /// Tool-argument JSON split anywhere parses to the same value.
        #[test]
        fn argument_fragments_do_not_matter(
            (json, pieces) in prop::collection::btree_map("[a-z]{1,5}", any::<i32>(), 0..4)
                .prop_map(|m| serde_json::to_string(&m).unwrap())
                .prop_flat_map(chunked)
        ) {
            let mut events = vec![StreamEvent::ToolCallStart {
                index: 0, id: "c".into(), name: "t".into(), executor: Executor::Client,
            }];
            events.extend(pieces.iter().map(|p| StreamEvent::ToolCallDelta { index: 0, json: p.clone() }));
            events.push(StreamEvent::ToolCallEnd { index: 0 });
            let args = fold(&events).message().tool_calls().next().unwrap().args.clone();
            prop_assert_eq!(args, serde_json::from_str::<Json>(&json).unwrap());
        }

        /// At any point (as after an abort), the text received is a prefix of the final text.
        #[test]
        fn every_prefix_is_a_prefix((_, pieces) in any::<String>().prop_flat_map(chunked)) {
            let events: Vec<_> = pieces.iter().map(|p| text(0, p)).collect();
            let full = fold(&events).message().text();
            for n in 0..=events.len() {
                let partial = fold(&events[..n]).message().text();
                prop_assert!(full.starts_with(&partial));
            }
        }
    }
}
