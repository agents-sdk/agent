//! The spec v1 ordering rules (protocol-v1 § Stream events and ordering) as a check over a recorded
//! stream. Pure.
//!
//! Each rule has the ID of the conformance invariant that enforces it, so a failure names the rule.

use std::collections::BTreeSet;
use std::fmt;

use super::{StreamEvent, Usage};

/// The first event is `Start`, and it appears once.
pub(crate) const START: &str = "stream.start";
/// Exactly one `Stop`, and it is the last event.
pub(crate) const STOP: &str = "stream.stop";
/// Deltas of one block are contiguous, end with `BlockDone`, and nothing follows a block's
/// `BlockDone`.
pub(crate) const BLOCKS: &str = "stream.blocks";
/// Tool-call deltas sit between a `ToolCallStart` and its `ToolCallEnd`, which precede the block's
/// `BlockDone`.
pub(crate) const TOOL_PAIRS: &str = "tools.pairs";
/// `Usage` never decreases.
pub(crate) const USAGE_MONOTONIC: &str = "usage.monotonic";

/// The first rule a stream breaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Violation {
    /// The rule's invariant ID.
    pub(crate) rule: &'static str,
    /// The position of the offending event; the length of the stream for a missing final event.
    pub(crate) at: usize,
    pub(crate) message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at event {}: {}", self.rule, self.at, self.message)
    }
}

/// Checks a complete stream against every ordering rule. Returns the first violation.
pub(crate) fn check(events: &[StreamEvent]) -> Result<(), Violation> {
    let mut seen_stop = false;
    let mut current: Option<u32> = None;
    let mut closed = BTreeSet::new();
    let mut open_tools = BTreeSet::new();
    let mut usage: Option<Usage> = None;
    for (at, event) in events.iter().enumerate() {
        let fail = |rule: &'static str, message: &str| {
            Err(Violation {
                rule,
                at,
                message: format!("{message} ({event:?})"),
            })
        };
        if at == 0 && !matches!(event, StreamEvent::Start { .. }) {
            return fail(START, "the first event must be Start");
        }
        if at > 0 && matches!(event, StreamEvent::Start { .. }) {
            return fail(START, "Start may appear only once");
        }
        if seen_stop {
            return fail(STOP, "nothing may follow Stop");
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
                return fail(BLOCKS, "event for a block that already received BlockDone");
            }
            if current.is_some_and(|open| open != index) {
                return fail(
                    BLOCKS,
                    "deltas of the previous block were not closed with BlockDone",
                );
            }
            current = Some(index);
        }
        match event {
            StreamEvent::ToolCallStart { index, .. } => {
                open_tools.insert(*index);
            }
            StreamEvent::ToolCallDelta { index, .. } if !open_tools.contains(index) => {
                return fail(
                    TOOL_PAIRS,
                    "ToolCallDelta outside ToolCallStart..ToolCallEnd",
                );
            }
            StreamEvent::ToolCallEnd { index } if !open_tools.remove(index) => {
                return fail(TOOL_PAIRS, "ToolCallEnd without ToolCallStart");
            }
            StreamEvent::BlockDone { index, .. } => {
                if open_tools.contains(index) {
                    return fail(TOOL_PAIRS, "BlockDone before ToolCallEnd");
                }
                closed.insert(*index);
                current = None;
            }
            StreamEvent::Usage(u) => {
                if let Some(prev) = &usage {
                    if u.total_input() < prev.total_input() || u.output < prev.output {
                        return fail(USAGE_MONOTONIC, "usage decreased");
                    }
                }
                usage = Some(u.clone());
            }
            StreamEvent::Stop { .. } => {
                if current.is_some() {
                    return fail(BLOCKS, "Stop while a block is still open");
                }
                seen_stop = true;
            }
            _ => {}
        }
    }
    if !seen_stop {
        return Err(Violation {
            rule: STOP,
            at: events.len(),
            message: "the last event must be Stop".into(),
        });
    }
    Ok(())
}
