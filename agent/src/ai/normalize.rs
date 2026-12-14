//! Normalizes provider events at the SDK boundary while preserving per-block order.

use std::collections::{BTreeMap, BTreeSet};

use super::accumulate::Accumulator;
use crate::provider::{Content, Error, ErrorKind, Executor, Meta, StreamEvent, ToolCallId, Usage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Text,
    Reasoning,
    Tool(Executor),
    ToolEnded(Executor),
    Closed,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Normalizer {
    acc: Accumulator,
    started: bool,
    ended: bool,
    blocks: BTreeMap<u32, Block>,
    client_calls: BTreeSet<ToolCallId>,
}

impl Normalizer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Processes one provider event. A contract violation is a terminal provider error.
    pub(crate) fn apply(mut self, event: StreamEvent) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let mut out = Vec::new();
        if self.ended {
            return (self, out);
        }

        if !self.started {
            self.started = true;
            if matches!(event, StreamEvent::Start { .. }) {
                self.emit(&mut out, event);
                return (self, out);
            }
            self.emit(
                &mut out,
                StreamEvent::Start {
                    meta: Meta::default(),
                },
            );
        }

        if let Err(err) = self.process(event, &mut out) {
            self.ended = true;
            out.push(Err(err));
        }
        (self, out)
    }

    /// Whether a stop or a provider contract error has been emitted.
    pub(crate) fn is_ended(&self) -> bool {
        self.ended
    }

    fn process(
        &mut self,
        event: StreamEvent,
        out: &mut Vec<Result<StreamEvent, Error>>,
    ) -> Result<(), Error> {
        match event {
            StreamEvent::Start { .. } => return Err(violation("start appeared more than once")),
            StreamEvent::TextDelta { index, .. } => self.delta(index, Block::Text)?,
            StreamEvent::ReasoningDelta { index, .. } => self.delta(index, Block::Reasoning)?,
            StreamEvent::ToolCallStart {
                index, executor, ..
            } => {
                if self.blocks.contains_key(&index) {
                    return Err(violation(format!("block {index} was already started")));
                }
                self.blocks.insert(index, Block::Tool(executor));
            }
            StreamEvent::ToolCallDelta { index, .. } => {
                if !matches!(self.blocks.get(&index), Some(Block::Tool(_))) {
                    return Err(violation(format!("tool delta for inactive block {index}")));
                }
            }
            StreamEvent::ToolCallEnd { index } => {
                let Some(&Block::Tool(executor)) = self.blocks.get(&index) else {
                    return Err(violation(format!("tool end for inactive block {index}")));
                };
                self.blocks.insert(index, Block::ToolEnded(executor));
            }
            StreamEvent::BlockDone { index, content } => {
                return self.close(out, index, content);
            }
            StreamEvent::Usage(ref usage) if usage_decreased(self.acc.usage(), usage) => {
                return Err(violation("cumulative token usage decreased"));
            }
            StreamEvent::Stop { .. } => {
                let open: Vec<_> = self
                    .blocks
                    .iter()
                    .filter_map(|(&index, &block)| (block != Block::Closed).then_some(index))
                    .collect();
                for index in open {
                    if let Some(content) = self.acc.block(index) {
                        self.close(out, index, content)?;
                    }
                }
                self.ended = true;
            }
            StreamEvent::Usage(_) | StreamEvent::Unknown(_) => {}
        }
        self.emit(out, event);
        Ok(())
    }

    fn delta(&mut self, index: u32, kind: Block) -> Result<(), Error> {
        if *self.blocks.entry(index).or_insert(kind) != kind {
            return Err(violation(format!("delta does not match block {index}")));
        }
        Ok(())
    }

    fn close(
        &mut self,
        out: &mut Vec<Result<StreamEvent, Error>>,
        index: u32,
        content: Content,
    ) -> Result<(), Error> {
        let previous = self.blocks.get(&index).copied();
        let valid = match previous {
            None => true,
            Some(Block::Text) => matches!(content, Content::Text(_)),
            Some(Block::Reasoning) => matches!(content, Content::Reasoning(_)),
            Some(Block::Tool(executor) | Block::ToolEnded(executor)) => match &content {
                Content::ToolCall(call) => call.executor == executor,
                // Some provider-run tools need their opaque wire form for a subsequent request.
                Content::Unknown(_) => executor == Executor::Provider,
                _ => false,
            },
            Some(Block::Closed) => false,
        };
        if !valid {
            return Err(violation(format!(
                "completed content does not match block {index}"
            )));
        }
        if let Content::ToolCall(call) = &content {
            if call.executor == Executor::Client && !self.client_calls.insert(call.id.clone()) {
                return Err(violation(format!(
                    "duplicate client tool call id `{}`",
                    call.id
                )));
            }
        }
        if matches!(previous, Some(Block::Tool(_))) {
            self.emit(out, StreamEvent::ToolCallEnd { index });
        }
        self.blocks.insert(index, Block::Closed);
        self.emit(out, StreamEvent::BlockDone { index, content });
        Ok(())
    }

    fn emit(&mut self, out: &mut Vec<Result<StreamEvent, Error>>, event: StreamEvent) {
        self.acc = std::mem::take(&mut self.acc).apply(&event);
        out.push(Ok(event));
    }
}

fn violation(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Provider, message)
}

fn usage_decreased(previous: &Usage, next: &Usage) -> bool {
    let total =
        |u: &Usage| u128::from(u.input) + u128::from(u.cache_read) + u128::from(u.cache_write);
    total(next) < total(previous) || next.output < previous.output
}

/// Runs pure transport recordings through the same normalizer used by a model.
#[cfg(all(test, feature = "openai"))]
pub(crate) fn normalize_recording(
    items: Vec<Result<StreamEvent, Error>>,
) -> Vec<Result<StreamEvent, Error>> {
    let mut normalizer = Normalizer::new();
    let mut out = Vec::new();
    for item in items {
        match item {
            Ok(event) => {
                let (next, produced) = normalizer.apply(event);
                normalizer = next;
                out.extend(produced);
                if normalizer.is_ended() {
                    break;
                }
            }
            Err(err) => {
                out.push(Err(err));
                break;
            }
        }
    }
    out
}

/// Checks a successful normalized stream without relying on the provider or transport.
#[cfg(test)]
pub(crate) fn check_order(events: &[StreamEvent]) -> Result<(), String> {
    let mut seen_stop = false;
    let mut open = BTreeSet::new();
    let mut closed = BTreeSet::new();
    let mut open_tools = BTreeSet::new();
    let mut usage: Option<&Usage> = None;
    for (i, event) in events.iter().enumerate() {
        let at = |msg: &str| Err(format!("event {i} ({event:?}): {msg}"));
        if matches!(event, StreamEvent::Start { .. }) != (i == 0) {
            return at("Start must occur exactly once, first");
        }
        if seen_stop {
            return at("nothing may follow Stop");
        }
        match event {
            StreamEvent::TextDelta { index, .. } | StreamEvent::ReasoningDelta { index, .. } => {
                if closed.contains(index) {
                    return at("delta for a closed block");
                }
                open.insert(*index);
            }
            StreamEvent::ToolCallStart { index, .. } => {
                if closed.contains(index) || !open.insert(*index) {
                    return at("tool start for a used index");
                }
                open_tools.insert(*index);
            }
            StreamEvent::ToolCallDelta { index, .. } if !open_tools.contains(index) => {
                return at("ToolCallDelta outside ToolCallStart..ToolCallEnd");
            }
            StreamEvent::ToolCallEnd { index } if !open_tools.remove(index) => {
                return at("ToolCallEnd without ToolCallStart");
            }
            StreamEvent::BlockDone { index, .. } => {
                if open_tools.contains(index) || !closed.insert(*index) {
                    return at("unexpected BlockDone");
                }
                open.remove(index);
            }
            StreamEvent::Usage(next) => {
                if usage.is_some_and(|previous| usage_decreased(previous, next)) {
                    return at("usage decreased");
                }
                usage = Some(next);
            }
            StreamEvent::Stop { .. } => {
                if !open.is_empty() {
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
    use crate::provider::{Content, Executor, StopReason};
    use proptest::prelude::*;

    fn run(events: Vec<StreamEvent>) -> Vec<StreamEvent> {
        events
            .into_iter()
            .fold((Normalizer::new(), Vec::new()), |(n, mut out), e| {
                let (n, emitted) = n.apply(e);
                out.extend(emitted.into_iter().collect::<Result<Vec<_>, _>>().unwrap());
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
    fn interleaved_text_blocks_close_without_losing_deltas() {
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
                text: "c".into(),
            },
            stop(),
            StreamEvent::TextDelta {
                index: 2,
                text: "after".into(),
            },
        ]);
        check_order(&out).unwrap();
        let content: Vec<_> = out
            .iter()
            .filter_map(|event| match event {
                StreamEvent::BlockDone { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(content, [Content::text("ac"), Content::text("b")]);
    }

    proptest! {
        #[test]
        fn normalizing_interleaved_blocks_preserves_content_and_is_idempotent(
            deltas in prop::collection::vec((0u32..4, "[a-z]{1,3}"), 0..40),
        ) {
            let mut expected = BTreeMap::<u32, String>::new();
            let mut input = Vec::new();
            for (index, text) in deltas {
                expected.entry(index).or_default().push_str(&text);
                input.push(StreamEvent::TextDelta { index, text });
            }
            input.push(stop());
            let out = run(input);
            prop_assert!(check_order(&out).is_ok());
            let actual: Vec<_> = out.iter().filter_map(|event| match event {
                StreamEvent::BlockDone { index, content } => Some((*index, content.clone())),
                _ => None,
            }).collect();
            let expected: Vec<_> = expected.into_iter()
                .map(|(index, text)| (index, Content::text(text)))
                .collect();
            prop_assert_eq!(actual, expected);
            prop_assert_eq!(run(out.clone()), out);
        }
    }
}
