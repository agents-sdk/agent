//! The invariant registry of spec v1: what the suite checks, the spec section each check enforces,
//! and the level that requires it. Pure.

use crate::provider::Level;
use crate::provider::order;

/// One rule of the spec, as the suite checks it.
///
/// ```
/// for invariant in agent::conformance::invariants() {
///     println!("{:<24} L{}  {}", invariant.id, invariant.level.number(), invariant.rule);
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Invariant {
    /// Stable ID, `area.rule`: `stream.start`. Never reused for another rule.
    pub id: &'static str,
    /// The lowest level that requires it.
    pub level: Level,
    /// The spec section it enforces: a file and anchor under `docs/design/`.
    pub section: &'static str,
    /// What it requires, in one sentence.
    pub rule: &'static str,
}

const ORDER: &str = "protocol-v1.md#stream-events-and-ordering";
const USAGE: &str = "protocol-v1.md#usage-accounting";
const ERRORS: &str = "protocol-v1.md#errors";
const LEVELS: &str = "providers.md#capability-levels";

/// Every invariant of spec v1 this version of the suite checks, by level. IDs are never removed or
/// reused; an invariant is added only to a level that is not sealed.
pub(crate) const INVARIANTS: &[Invariant] = &[
    // L1 text
    invariant(
        order::START,
        Level::Text,
        ORDER,
        "the first event is `Start`, and it appears once",
    ),
    invariant(
        order::STOP,
        Level::Text,
        ORDER,
        "exactly one `Stop`, and it is the last event",
    ),
    invariant(
        order::BLOCKS,
        Level::Text,
        ORDER,
        "deltas of one block are contiguous and end with `BlockDone`; nothing follows it",
    ),
    invariant(
        "stream.block-content",
        Level::Text,
        ORDER,
        "a text or reasoning block's `BlockDone` holds exactly its deltas, joined",
    ),
    invariant(
        order::USAGE_MONOTONIC,
        Level::Text,
        USAGE,
        "`Usage` never decreases",
    ),
    invariant(
        "usage.reported",
        Level::Text,
        USAGE,
        "a response reports `Usage` with its output tokens",
    ),
    invariant(
        "text.answer",
        Level::Text,
        LEVELS,
        "a text request streams a non-empty answer",
    ),
    invariant(
        "stop.end-turn",
        Level::Text,
        ORDER,
        "a finished answer stops with `EndTurn`",
    ),
    invariant(
        "error.classified",
        Level::Text,
        ERRORS,
        "a request for a model that does not exist fails before any content, with a kind other than `Provider`, `Decode` or `Network`",
    ),
    // L2 tools
    invariant(
        order::TOOL_PAIRS,
        Level::Tools,
        ORDER,
        "tool-call deltas sit between `ToolCallStart` and `ToolCallEnd`, before the block's `BlockDone`",
    ),
    invariant(
        "tools.call",
        Level::Tools,
        LEVELS,
        "a request that needs a tool calls it, run by the client, with the arguments its schema asks for",
    ),
    invariant(
        "tools.args",
        Level::Tools,
        ORDER,
        "a tool call's arguments are a JSON object, equal to its streamed argument deltas parsed",
    ),
    invariant(
        "stop.tool-use",
        Level::Tools,
        ORDER,
        "a response that ends with client tool calls stops with `ToolUse`",
    ),
    invariant(
        "tools.parallel",
        Level::Tools,
        LEVELS,
        "a request that needs a tool twice gets both calls in one response",
    ),
    invariant(
        "tools.result",
        Level::Tools,
        LEVELS,
        "a conversation holding a tool call and its result gets a text answer that ends the turn",
    ),
];

/// The levels whose invariant sets are complete and frozen for spec v1. Only these can be reached;
/// a level becomes sealed in a suite release, and its set never changes after that.
pub(crate) const SEALED: &[Level] = &[Level::Text, Level::Tools];

const fn invariant(
    id: &'static str,
    level: Level,
    section: &'static str,
    rule: &'static str,
) -> Invariant {
    Invariant {
        id,
        level,
        section,
        rule,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_levels_ordered() {
        let mut ids: Vec<_> = INVARIANTS.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), INVARIANTS.len());
        assert!(INVARIANTS.windows(2).all(|w| w[0].level <= w[1].level));
        for level in SEALED {
            assert!(
                INVARIANTS.iter().any(|i| i.level == *level),
                "{level} is sealed but empty"
            );
        }
    }
}
