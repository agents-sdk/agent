//! The run event rules (runtime.md § Run events) as a check over what a run emitted. Pure.

use std::collections::BTreeMap;

use crate::core::{Event, Outcome};
use crate::provider::{Executor, Usage};

/// Every rule `events` breaks, one line each; empty when it keeps them all. `failed` says whether
/// the run ended with an error instead of `Done`.
pub(crate) fn violations<M>(events: &[Event<M>], failed: bool) -> Vec<String> {
    let mut out = Vec::new();
    let done: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(at, e)| matches!(e, Event::Done(_)).then_some(at))
        .collect();
    match (failed, done.as_slice()) {
        (false, [at]) if *at + 1 == events.len() => {}
        (false, []) => out.push("run.done: the run ended without `Done`".to_owned()),
        (false, _) => out.push(format!(
            "run.done: `Done` must be the one last event; found at {done:?} of {}",
            events.len()
        )),
        (true, []) => {}
        (true, _) => out.push("run.done: a failed run emitted `Done`".to_owned()),
    }

    // Each client tool call is answered once, after it was made; progress belongs to a call that
    // is still running.
    let mut open: BTreeMap<String, usize> = BTreeMap::new();
    let mut answered: BTreeMap<String, usize> = BTreeMap::new();
    for (at, event) in events.iter().enumerate() {
        match event {
            Event::ToolCall(call) if call.executor == Executor::Client => {
                if open.insert(call.id.as_str().to_owned(), at).is_some()
                    || answered.contains_key(call.id.as_str())
                {
                    out.push(format!(
                        "run.calls: tool call `{}` made twice (event {at})",
                        call.id.as_str()
                    ));
                }
            }
            Event::ToolProgress { id, .. } if !open.contains_key(id.as_str()) => {
                out.push(format!(
                    "run.progress: progress for `{}`, which is not running (event {at})",
                    id.as_str()
                ));
            }
            Event::ToolResult(result) => {
                let id = result.call_id.as_str().to_owned();
                if open.remove(&id).is_none() {
                    out.push(format!("run.results: result for `{id}`, which was not called or was answered (event {at})"));
                }
                answered.insert(id, at);
            }
            _ => {}
        }
    }
    let summary = events.iter().rev().find_map(|e| match e {
        Event::Done(summary) => Some(summary),
        _ => None,
    });
    if let Some(summary) = summary {
        if matches!(summary.outcome, Outcome::Completed | Outcome::MaxTurns) && !open.is_empty() {
            out.push(format!(
                "run.results: a finished run left calls unanswered: {:?}",
                open.keys().collect::<Vec<_>>()
            ));
        }
        let turns: Vec<&Usage> = events
            .iter()
            .filter_map(|e| match e {
                Event::TurnDone { usage } => Some(usage),
                _ => None,
            })
            .collect();
        // A resumed run's summary also counts the turns finished before the crash.
        let before = events
            .iter()
            .find_map(|e| match e {
                Event::Resumed { turns, .. } => Some(*turns),
                _ => None,
            })
            .unwrap_or(0);
        if usize::try_from(summary.turns.saturating_sub(before)).ok() != Some(turns.len()) {
            out.push(format!(
                "run.turns: the summary counts {} turns ({before} before a resume), the run \
                 emitted {} `TurnDone`",
                summary.turns,
                turns.len()
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::core::Summary;
    use crate::provider::{Message, ToolCall, ToolResult};

    fn call(id: &str) -> Event {
        Event::ToolCall(ToolCall::new(id, "t", json!({})))
    }

    fn result(id: &str) -> Event {
        Event::ToolResult(ToolResult::text(id, "ok"))
    }

    fn turn() -> Event {
        Event::TurnDone {
            usage: Usage::default(),
        }
    }

    fn done(turns: u32, outcome: Outcome) -> Event {
        Event::Done(Summary {
            message: Message::assistant("done"),
            usage: Usage::default(),
            turns,
            outcome,
        })
    }

    fn broken(events: &[Event], failed: bool) -> Vec<String> {
        violations(events, failed)
            .iter()
            .map(|line| line.split(':').next().unwrap_or_default().to_owned())
            .collect()
    }

    #[test]
    fn a_run_that_keeps_the_rules_breaks_none() {
        let events = [
            call("a"),
            result("a"),
            turn(),
            turn(),
            done(2, Outcome::Completed),
        ];
        assert_eq!(broken(&events, false), Vec::<String>::new());
        assert_eq!(broken(&[call("a"), turn()], true), Vec::<String>::new());
    }

    /// Every rule can fail, and names itself.
    #[test]
    fn every_rule_can_fail() {
        let completed = |turns| done(turns, Outcome::Completed);
        for (events, failed, rule) in [
            (vec![turn()], false, "run.done"),
            (vec![completed(0), turn()], false, "run.done"),
            (vec![completed(0)], true, "run.done"),
            (
                vec![call("a"), call("a"), result("a"), completed(0)],
                false,
                "run.calls",
            ),
            (
                vec![
                    Event::ToolProgress {
                        id: "a".into(),
                        data: json!(1),
                    },
                    completed(0),
                ],
                false,
                "run.progress",
            ),
            (vec![result("a"), completed(0)], false, "run.results"),
            (vec![call("a"), turn(), completed(1)], false, "run.results"),
            (vec![turn(), completed(2)], false, "run.turns"),
        ] {
            let got = broken(&events, failed);
            assert!(
                got.iter().any(|r| r == rule),
                "{rule}: {got:?} for {events:?}"
            );
        }
        // An aborted run may leave calls unanswered.
        assert!(broken(&[call("a"), done(0, Outcome::Aborted)], false).is_empty());
    }
}
