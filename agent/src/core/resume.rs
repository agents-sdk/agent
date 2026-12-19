//! Resuming a run inside its open turn: which of the turn's calls run, again or for the first
//! time, and which the application must settle first. Pure.
//!
//! Hides from users: the rules of RFC 0014's resume table, applied to a checkpoint's open turn.

use std::collections::{BTreeMap, BTreeSet};

use super::journal::OpenTurn;
use super::tools::Replay;
use crate::provider::{Error, ErrorKind, Message, ToolCall, ToolCallId, ToolResult};

/// The open turn as a resumed run takes it up.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resumed {
    pub(crate) message: Message,
    pub(crate) calls: Vec<ToolCall>,
    pub(crate) results: BTreeMap<ToolCallId, ToolResult>,
    pub(crate) terminating: BTreeSet<ToolCallId>,
    /// The calls that run, with the attempt each runs as.
    pub(crate) attempts: BTreeMap<ToolCallId, u32>,
}

/// The plan for `open`, given each tool's replay rule (`None`: the agent has no such tool).
///
/// A finished or settled call keeps its result; a call that never started runs as attempt 1 (a
/// call to a tool the agent does not have gets the unknown-tool result, as in any run); a call that
/// started and did not finish runs again only if its tool is [`Replay::Safe`]. Any other such call
/// is an error naming it: the application settles it first.
pub(crate) fn plan(
    open: &OpenTurn,
    replay: impl Fn(&str) -> Option<Replay>,
) -> Result<Resumed, Error> {
    let mut attempts = BTreeMap::new();
    let mut blocked = Vec::new();
    let mut undecided = Vec::new();
    for call in open
        .calls
        .iter()
        .filter(|c| !open.results.contains_key(&c.id))
    {
        if open.awaiting.contains(&call.id) {
            undecided.push(format!("`{}` ({})", call.id.as_str(), call.name));
            continue;
        }
        match open.started.get(&call.id) {
            None => {
                attempts.insert(call.id.clone(), 1);
            }
            Some(attempt) if replay(&call.name) == Some(Replay::Safe) => {
                attempts.insert(call.id.clone(), attempt.saturating_add(1));
            }
            Some(_) => blocked.push(format!("`{}` ({})", call.id.as_str(), call.name)),
        }
    }
    if !undecided.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidRequest,
            format!(
                "cannot resume: these calls wait for a decision: {}; decide them first \
                 (Checkpoint::decide)",
                undecided.join(", ")
            ),
        ));
    }
    if !blocked.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidRequest,
            format!(
                "cannot resume: these calls started and did not finish, and running them again is \
                 not known to be safe: {}; settle them first (Checkpoint::settle)",
                blocked.join(", ")
            ),
        ));
    }
    Ok(Resumed {
        message: open.message.clone(),
        calls: open.calls.clone(),
        results: open.results.clone(),
        terminating: open.terminating.clone(),
        attempts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn open(started: &[(&str, u32)], finished: &[&str]) -> OpenTurn {
        let calls: Vec<ToolCall> = [("a", "read"), ("b", "send"), ("c", "read"), ("d", "gone")]
            .iter()
            .map(|(id, name)| ToolCall::new(*id, *name, json!({})))
            .collect();
        OpenTurn {
            message: Message::assistant(""),
            calls,
            started: started
                .iter()
                .map(|(id, n)| (ToolCallId::new(*id), *n))
                .collect(),
            results: finished
                .iter()
                .map(|id| (ToolCallId::new(*id), ToolResult::text(*id, "ok")))
                .collect(),
            terminating: BTreeSet::new(),
            awaiting: BTreeSet::new(),
        }
    }

    fn replay(name: &str) -> Option<Replay> {
        match name {
            "read" => Some(Replay::Safe),
            "send" => Some(Replay::Never),
            _ => None,
        }
    }

    fn attempts(r: &Resumed) -> Vec<(&str, u32)> {
        r.attempts.iter().map(|(id, n)| (id.as_str(), *n)).collect()
    }

    #[test]
    fn finished_calls_stay_unstarted_calls_run_safe_calls_run_again() {
        let r = plan(&open(&[("a", 2), ("b", 1)], &["b"]), replay).unwrap();
        assert_eq!(attempts(&r), [("a", 3), ("c", 1), ("d", 1)]);
        assert_eq!(r.results.len(), 1);
    }

    #[test]
    fn an_unsafe_or_unknown_call_in_doubt_must_be_settled() {
        let err = plan(&open(&[("b", 1), ("d", 1)], &[]), replay).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        let text = err.to_string();
        assert!(
            text.contains("`b` (send)") && text.contains("`d` (gone)"),
            "{text}"
        );
    }

    #[test]
    fn a_call_waiting_for_a_decision_must_be_decided() {
        let mut turn = open(&[], &["a", "c", "d"]);
        turn.awaiting.insert(ToolCallId::new("b"));
        let err = plan(&turn, replay).unwrap_err();
        assert!(
            err.to_string().contains("wait for a decision: `b` (send)"),
            "{err}"
        );
    }

    #[test]
    fn a_turn_whose_calls_all_finished_runs_nothing() {
        let r = plan(&open(&[], &["a", "b", "c", "d"]), replay).unwrap();
        assert!(r.attempts.is_empty());
    }
}
