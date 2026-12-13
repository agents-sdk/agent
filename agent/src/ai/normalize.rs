//! Turning what a protocol mapper (or a third-party provider) emits into a stream that follows the
//! spec's ordering rules. Pure.
//!
//! Providers only translate wire events. They do not have to emit `Start` first, close tool calls,
//! or send `BlockDone`; this module does it, so every consumer sees the same guarantees:
//!
//! - the first event is `Start`, and nothing follows the single `Stop`;
//! - deltas for one index are contiguous and end with `BlockDone`;
//! - every `ToolCallStart` is followed by `ToolCallEnd` before its `BlockDone`;
//! - deltas for a closed block are dropped rather than reordered.
//!
//! The rules are checked by `check_order` in the tests (and later by the conformance suite).

use std::collections::BTreeSet;

use super::accumulate::Accumulator;
use crate::provider::{Meta, StreamEvent};

#[derive(Clone, Debug, Default)]
pub(crate) struct Normalizer {
    acc: Accumulator,
    started: bool,
    stopped: bool,
    /// The block currently receiving deltas.
    current: Option<u32>,
    /// Tool calls started and not yet ended.
    open_tools: BTreeSet<u32>,
    /// Blocks that received `BlockDone`.
    closed: BTreeSet<u32>,
}

impl Normalizer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Processes one event, returning the events to emit in its place.
    pub(crate) fn apply(mut self, event: StreamEvent) -> (Self, Vec<StreamEvent>) {
        let mut out = Vec::new();
        if self.stopped {
            return (self, out);
        }
        if !self.started {
            self.started = true;
            match event {
                StreamEvent::Start { .. } => {
                    self.emit(&mut out, event);
                    return (self, out);
                }
                _ => self.emit(
                    &mut out,
                    StreamEvent::Start {
                        meta: Meta::default(),
                    },
                ),
            }
        }
        match event {
            StreamEvent::Start { .. } => {}
            StreamEvent::TextDelta { index, .. }
            | StreamEvent::ReasoningDelta { index, .. }
            | StreamEvent::ToolCallStart { index, .. } => {
                if !self.closed.contains(&index) {
                    self.switch_to(&mut out, index);
                    if matches!(event, StreamEvent::ToolCallStart { .. }) {
                        self.open_tools.insert(index);
                    }
                    self.emit(&mut out, event);
                }
            }
            StreamEvent::ToolCallDelta { index, .. } => {
                if self.open_tools.contains(&index) {
                    self.switch_to(&mut out, index);
                    self.emit(&mut out, event);
                }
            }
            // The block stays open after `ToolCallEnd`: the provider may still send its
            // authoritative `BlockDone`. It is closed on the next block or at `Stop`.
            StreamEvent::ToolCallEnd { index } => {
                if self.open_tools.contains(&index) {
                    self.switch_to(&mut out, index);
                    self.open_tools.remove(&index);
                    self.emit(&mut out, event);
                }
            }
            StreamEvent::BlockDone { index, .. } => {
                if !self.closed.contains(&index) {
                    self.switch_to(&mut out, index);
                    if self.open_tools.remove(&index) {
                        self.emit(&mut out, StreamEvent::ToolCallEnd { index });
                    }
                    self.emit(&mut out, event);
                    self.closed.insert(index);
                    self.current = None;
                }
            }
            StreamEvent::Stop { .. } => {
                if let Some(index) = self.current {
                    self.close(&mut out, index);
                }
                self.emit(&mut out, event);
                self.stopped = true;
            }
            StreamEvent::Usage(_) | StreamEvent::Unknown(_) => self.emit(&mut out, event),
        }
        (self, out)
    }

    /// Whether `Stop` has been emitted.
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn switch_to(&mut self, out: &mut Vec<StreamEvent>, index: u32) {
        match self.current {
            Some(current) if current == index => {}
            Some(current) => {
                self.close(out, current);
                self.current = Some(index);
            }
            None => self.current = Some(index),
        }
    }

    /// Ends a block: `ToolCallEnd` if it is an open tool call, then `BlockDone` with its value.
    fn close(&mut self, out: &mut Vec<StreamEvent>, index: u32) {
        if self.open_tools.remove(&index) {
            self.emit(out, StreamEvent::ToolCallEnd { index });
        }
        if let Some(content) = self.acc.block(index) {
            self.emit(out, StreamEvent::BlockDone { index, content });
        }
        self.closed.insert(index);
        if self.current == Some(index) {
            self.current = None;
        }
    }

    fn emit(&mut self, out: &mut Vec<StreamEvent>, event: StreamEvent) {
        self.acc = std::mem::take(&mut self.acc).apply(&event);
        out.push(event);
    }
}

/// Checks the spec v1 ordering rules. Returns the first violation.
#[cfg(test)]
pub(crate) fn check_order(events: &[StreamEvent]) -> Result<(), String> {
    use crate::provider::Usage;

    let mut seen_stop = false;
    let mut current: Option<u32> = None;
    let mut closed = BTreeSet::new();
    let mut open_tools = BTreeSet::new();
    let mut usage: Option<Usage> = None;
    for (i, event) in events.iter().enumerate() {
        let at = |msg: &str| Err(format!("event {i} ({event:?}): {msg}"));
        if i == 0 && !matches!(event, StreamEvent::Start { .. }) {
            return at("the first event must be Start");
        }
        if i > 0 && matches!(event, StreamEvent::Start { .. }) {
            return at("Start may appear only once");
        }
        if seen_stop {
            return at("nothing may follow Stop");
        }
        let index = match event {
            StreamEvent::TextDelta { index, .. }
            | StreamEvent::ReasoningDelta { index, .. }
            | StreamEvent::ToolCallStart { index, .. }
            | StreamEvent::ToolCallDelta { index, .. }
            | StreamEvent::ToolCallEnd { index }
            | StreamEvent::BlockDone { index, .. } => Some(*index),
            _ => None,
        };
        if let Some(index) = index {
            if closed.contains(&index) {
                return at("event for a block that already received BlockDone");
            }
            if let Some(c) = current {
                if c != index {
                    return at("deltas of the previous block were not closed with BlockDone");
                }
            }
            current = Some(index);
        }
        match event {
            StreamEvent::ToolCallStart { index, .. } => {
                open_tools.insert(*index);
            }
            StreamEvent::ToolCallDelta { index, .. } if !open_tools.contains(index) => {
                return at("ToolCallDelta outside ToolCallStart..ToolCallEnd");
            }
            StreamEvent::ToolCallEnd { index } if !open_tools.remove(index) => {
                return at("ToolCallEnd without ToolCallStart");
            }
            StreamEvent::BlockDone { index, .. } => {
                if open_tools.contains(index) {
                    return at("BlockDone before ToolCallEnd");
                }
                closed.insert(*index);
                current = None;
            }
            StreamEvent::Usage(u) => {
                if let Some(prev) = &usage {
                    if u.total_input() < prev.total_input() || u.output < prev.output {
                        return at("usage decreased");
                    }
                }
                usage = Some(u.clone());
            }
            StreamEvent::Stop { .. } => {
                if current.is_some() {
                    return at("Stop while a block is still open");
                }
                seen_stop = true;
            }
            _ => {}
        }
    }
    if !seen_stop {
        return Err("the last event must be Stop".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Content, Executor, StopReason, Usage};
    use proptest::prelude::*;

    fn run(events: Vec<StreamEvent>) -> Vec<StreamEvent> {
        events
            .into_iter()
            .fold((Normalizer::new(), Vec::new()), |(n, mut out), e| {
                let (n, emitted) = n.apply(e);
                out.extend(emitted);
                (n, out)
            })
            .1
    }

    fn stop() -> StreamEvent {
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        }
    }

    #[test]
    fn synthesizes_start_tool_end_and_block_done() {
        let out = run(vec![
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "hm".into(),
            },
            StreamEvent::TextDelta {
                index: 1,
                text: "hi".into(),
            },
            StreamEvent::ToolCallStart {
                index: 2,
                id: "c".into(),
                name: "t".into(),
                executor: Executor::Client,
            },
            StreamEvent::ToolCallDelta {
                index: 2,
                json: "{}".into(),
            },
            stop(),
        ]);
        check_order(&out).unwrap();
        let done: Vec<_> = out
            .iter()
            .filter_map(|e| match e {
                StreamEvent::BlockDone { index, content } => Some((*index, content.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(done.len(), 3);
        assert!(matches!(&done[1].1, Content::Text(t) if t.text == "hi"));
        assert!(matches!(&done[2].1, Content::ToolCall(c) if c.args == serde_json::json!({})));
    }

    #[test]
    fn drops_late_deltas_and_events_after_stop() {
        let out = run(vec![
            StreamEvent::TextDelta {
                index: 0,
                text: "a".into(),
            },
            StreamEvent::TextDelta {
                index: 1,
                text: "b".into(),
            },
            StreamEvent::TextDelta {
                index: 0,
                text: "late".into(),
            },
            stop(),
            StreamEvent::TextDelta {
                index: 2,
                text: "after".into(),
            },
        ]);
        check_order(&out).unwrap();
        let text: String = out
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "ab");
    }

    fn arb_event() -> impl Strategy<Value = StreamEvent> {
        let index = 0u32..4;
        prop_oneof![
            Just(StreamEvent::Start {
                meta: Meta::default()
            }),
            (index.clone(), "[a-z]{0,3}")
                .prop_map(|(index, text)| StreamEvent::TextDelta { index, text }),
            (index.clone(), "[a-z]{0,3}")
                .prop_map(|(index, text)| StreamEvent::ReasoningDelta { index, text }),
            index.clone().prop_map(|index| StreamEvent::ToolCallStart {
                index,
                id: format!("c{index}").into(),
                name: "t".into(),
                executor: Executor::Client
            }),
            (index.clone(), "[{}a-z:\"]{0,4}")
                .prop_map(|(index, json)| StreamEvent::ToolCallDelta { index, json }),
            index
                .clone()
                .prop_map(|index| StreamEvent::ToolCallEnd { index }),
            index.prop_map(|index| StreamEvent::BlockDone {
                index,
                content: Content::text("done")
            }),
            (0u64..100, 0u64..100).prop_map(|(i, o)| StreamEvent::Usage(Usage::new(i, o))),
        ]
    }

    proptest! {
        /// Whatever a provider emits, the normalized stream (plus the Stop the mapper always sends)
        /// follows every ordering rule except usage monotonicity, which is the provider's to keep.
        #[test]
        fn output_always_follows_the_ordering_rules(events in prop::collection::vec(arb_event(), 0..30)) {
            let events: Vec<_> = events
                .into_iter()
                .filter(|e| !matches!(e, StreamEvent::Usage(_)))
                .chain([stop()])
                .collect();
            let out = run(events);
            prop_assert!(check_order(&out).is_ok(), "{:?}\n{:?}", check_order(&out), out);
        }

        /// Normalizing twice changes nothing, so a provider that already normalizes (the built-in
        /// protocols do) passes through the model layer unchanged.
        #[test]
        fn normalizing_is_idempotent(events in prop::collection::vec(arb_event(), 0..30)) {
            let once = run(events.into_iter().chain([stop()]).collect());
            prop_assert_eq!(run(once.clone()), once);
        }
    }
}
