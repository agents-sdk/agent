//! How hook layers combine: one pure step per hook.
//!
//! Hides from users: the order in which layers run and what each layer sees. An agent's hooks are
//! layers, run in the order they were added (`Agent::hooks`, `Agent::approve`, …). For each layer the
//! shell awaits the hook and hands its answer to the step here, which says what the next layer sees
//! (`Continue`) or that the chain is over (`Break`). When every layer has answered, the matching
//! `*_done` function gives the combined answer.

use std::ops::ControlFlow::{self, Break, Continue};

use super::approval::Approval;
use super::prepare::{Prepared, Upcoming};
use super::turn::Decision;
use crate::provider::{ToolCall, ToolResult};

/// `approve`: a `Rewrite` changes the arguments the next layer sees; the first `Deny` or `Suspend`
/// ends the chain.
/// The state is the call as rewritten so far and whether any layer rewrote it.
pub(crate) fn approve(
    (mut call, rewritten): (ToolCall, bool),
    answer: Approval,
) -> ControlFlow<Approval, (ToolCall, bool)> {
    match answer {
        Approval::Allow => Continue((call, rewritten)),
        Approval::Rewrite { args } => {
            call.args = args;
            Continue((call, true))
        }
        stop @ (Approval::Deny { .. } | Approval::Suspend) => Break(stop),
    }
}

/// The combined approval when no layer denied: `Rewrite` with the last arguments if any layer
/// rewrote them, `Allow` otherwise.
pub(crate) fn approve_done((call, rewritten): (ToolCall, bool)) -> Approval {
    if rewritten {
        Approval::rewrite(call.args)
    } else {
        Approval::Allow
    }
}

/// `repair`: the first layer that repairs the call ends the chain; a repaired call is no longer
/// broken, so later layers have nothing to do. When no layer repairs it, the result is `None`.
pub(crate) fn repair(call: ToolCall, answer: Option<ToolCall>) -> ControlFlow<ToolCall, ToolCall> {
    match answer {
        Some(repaired) => Break(repaired),
        None => Continue(call),
    }
}

/// `after_tool`: each layer sees the result the layers before it left, which keeps the call's ID.
/// The state is that result and whether any layer replaced it.
pub(crate) fn after_tool(
    (result, replaced): (ToolResult, bool),
    answer: Option<ToolResult>,
) -> (ToolResult, bool) {
    match answer {
        Some(mut next) => {
            next.call_id = result.call_id;
            (next, true)
        }
        None => (result, replaced),
    }
}

/// The combined `after_tool` answer: the last result if any layer replaced it.
pub(crate) fn after_tool_done((result, replaced): (ToolResult, bool)) -> Option<ToolResult> {
    replaced.then_some(result)
}

/// `compact`: each layer sees the history the layers before it left.
pub(crate) fn compact<M>(
    (history, replaced): (Vec<M>, bool),
    answer: Option<Vec<M>>,
) -> (Vec<M>, bool) {
    match answer {
        Some(next) => (next, true),
        None => (history, replaced),
    }
}

/// The start of the `prepare` chain, after every `compact`: the upcoming call with the compacted
/// history, and the change that history is.
pub(crate) fn prepare_start<M: Clone>(
    mut upcoming: Upcoming<M>,
    (history, replaced): (Vec<M>, bool),
) -> (Upcoming<M>, Option<Prepared<M>>) {
    if replaced {
        upcoming.history.clone_from(&history);
        (upcoming, Some(Prepared::new().with_history(history)))
    } else {
        (upcoming, None)
    }
}

/// `prepare`: each layer sees the upcoming call with the changes of the layers before it; for each
/// setting the last layer that set it wins.
pub(crate) fn prepare<M: Clone>(
    (mut upcoming, changes): (Upcoming<M>, Option<Prepared<M>>),
    answer: Option<Prepared<M>>,
) -> (Upcoming<M>, Option<Prepared<M>>) {
    match answer {
        Some(more) => {
            upcoming.apply(&more);
            (upcoming, Some(changes.unwrap_or_default().then(more)))
        }
        None => (upcoming, changes),
    }
}

/// `finish_turn`: any `Stop` stops, ending the chain; the messages of every `Continue` are
/// committed, in layer order.
pub(crate) fn finish_turn<M>(
    decision: Option<Decision<M>>,
    answer: Option<Decision<M>>,
) -> ControlFlow<Decision<M>, Option<Decision<M>>> {
    match (decision, answer) {
        (_, Some(Decision::Stop)) => Break(Decision::Stop),
        (Some(Decision::Continue(mut first)), Some(Decision::Continue(more))) => {
            first.extend(more);
            Continue(Some(Decision::Continue(first)))
        }
        (decision, None) => Continue(decision),
        (_, answer) => Continue(answer),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

    use serde_json::json;

    use super::*;
    use crate::provider::{Message, ModelId};

    /// Runs a chain of answers through a step the way the shell does.
    fn chain<S, A, R>(
        mut state: S,
        answers: Vec<A>,
        step: impl Fn(S, A) -> ControlFlow<R, S>,
        done: impl FnOnce(S) -> R,
    ) -> (R, usize) {
        let mut asked = 0;
        for answer in answers {
            asked += 1;
            match step(state, answer) {
                Continue(next) => state = next,
                Break(result) => return (result, asked),
            }
        }
        (done(state), asked)
    }

    type RepairRow = (Vec<Option<ToolCall>>, Option<&'static str>, usize);

    fn call() -> ToolCall {
        ToolCall::new("c1", "write", json!({ "path": "a" }))
    }

    #[test]
    fn approve_rules() {
        let deny = Approval::deny("no");
        let rewrite = |p: &str| Approval::rewrite(json!({ "path": p }));
        let table: Vec<(Vec<Approval>, Approval, usize)> = vec![
            (vec![], Approval::Allow, 0),
            (vec![Approval::Allow, Approval::Allow], Approval::Allow, 2),
            // The first deny ends the chain: later layers are not asked.
            (vec![deny.clone(), rewrite("b")], deny.clone(), 1),
            (
                vec![Approval::Allow, deny.clone(), Approval::Allow],
                deny.clone(),
                2,
            ),
            // Rewrites chain; the last one wins.
            (vec![rewrite("b"), Approval::Allow], rewrite("b"), 2),
            (vec![rewrite("b"), rewrite("c")], rewrite("c"), 2),
            // A deny after a rewrite is still a deny.
            (vec![rewrite("b"), deny.clone()], deny, 2),
        ];
        for (answers, expected, asked) in table {
            let label = format!("{answers:?}");
            let got = chain((call(), false), answers, approve, approve_done);
            assert_eq!(got, (expected, asked), "{label}");
        }
    }

    #[test]
    fn a_rewrite_is_what_the_next_layer_sees() {
        let Continue((seen, true)) =
            approve((call(), false), Approval::rewrite(json!({ "path": "b" })))
        else {
            panic!("a rewrite continues the chain")
        };
        assert_eq!(seen.args, json!({ "path": "b" }));
        assert_eq!(seen.id, call().id);
    }

    #[test]
    fn repair_rules() {
        let fixed = |n: &str| ToolCall::new("c1", n, json!({}));
        let table: Vec<RepairRow> = vec![
            (vec![], None, 0),
            (vec![None, None], None, 2),
            (
                vec![None, Some(fixed("read")), Some(fixed("list"))],
                Some("read"),
                2,
            ),
        ];
        for (answers, expected, asked) in table {
            let (got, n) = chain(
                call(),
                answers,
                |c, a| repair(c, a).map_break(Some),
                |_| None,
            );
            assert_eq!(
                (got.map(|c| c.name), n),
                (expected.map(str::to_owned), asked)
            );
        }
    }

    #[test]
    fn after_tool_rules() {
        let start = ToolResult::text("c1", "raw");
        let other = |t: &str| Some(ToolResult::text("someone-else", t));
        let table: Vec<(Vec<Option<ToolResult>>, Option<&str>)> = vec![
            (vec![], None),
            (vec![None, None], None),
            (vec![other("trimmed"), None], Some("trimmed")),
            (vec![other("trimmed"), other("redacted")], Some("redacted")),
        ];
        for (answers, expected) in table {
            let state = answers.into_iter().fold((start.clone(), false), after_tool);
            let got = after_tool_done(state);
            assert_eq!(
                got.as_ref().map(ToolResult::content_text).as_deref(),
                expected
            );
            // Whatever a layer returns, the result stays the call's.
            assert!(got.is_none_or(|r| r.call_id.as_str() == "c1"));
        }
    }

    #[test]
    fn compact_then_prepare_chain() {
        let model = ModelId::parse("test/m").unwrap();
        let upcoming = Upcoming::new(model, vec![Message::user("old"), Message::user("new")]);
        let compacted = [None, Some(vec![Message::user("summary")]), None]
            .into_iter()
            .fold((upcoming.history.clone(), false), compact);
        let (upcoming, changes) = prepare_start(upcoming, compacted);
        assert_eq!(
            upcoming.history.len(),
            1,
            "prepare sees the compacted history"
        );

        let answers = [
            Some(Prepared::new().with_system("one").with_tools(["read"])),
            None,
            Some(Prepared::new().with_system("two")),
        ];
        let (upcoming, changes) = answers.into_iter().fold((upcoming, changes), prepare);
        let changes = changes.unwrap();
        assert_eq!(changes.history.unwrap().len(), 1);
        assert_eq!(
            changes.system.as_deref(),
            Some("two"),
            "the last setting wins"
        );
        assert_eq!(
            changes.tools,
            Some(vec!["read".to_owned()]),
            "earlier settings stay"
        );
        assert_eq!(upcoming.tools, ["read"], "later layers see earlier changes");
    }

    #[test]
    fn nothing_changed_is_no_change() {
        let model = ModelId::parse("test/m").unwrap();
        let upcoming = Upcoming::new(model, vec![Message::user("hi")]);
        let compacted = [None::<Vec<Message>>]
            .into_iter()
            .fold((upcoming.history.clone(), false), compact);
        let (upcoming, changes) = prepare_start(upcoming, compacted);
        let (_, changes) = [None].into_iter().fold((upcoming, changes), prepare);
        assert!(changes.is_none());
    }

    #[test]
    fn finish_turn_rules() {
        let go = |t: &str| Some(Decision::Continue(vec![Message::user(t)]));
        let texts = |d: &Option<Decision>| match d {
            Some(Decision::Continue(ms)) => Some(ms.iter().map(Message::text).collect::<Vec<_>>()),
            _ => None,
        };
        let stop: Option<Decision> = Some(Decision::Stop);
        let table: Vec<(Vec<Option<Decision>>, &str, usize)> = vec![
            (vec![], "none", 0),
            (vec![None, None], "none", 2),
            (vec![go("a"), stop.clone(), go("b")], "stop", 2),
            (vec![None, stop.clone()], "stop", 2),
            (vec![go("a"), None, go("b")], "a,b", 3),
        ];
        for (answers, expected, asked) in table {
            let (got, n) = chain(
                None,
                answers,
                |d, a| finish_turn(d, a).map_break(Some),
                |d| d,
            );
            let shown = match &got {
                None => "none".to_owned(),
                Some(Decision::Stop) => "stop".to_owned(),
                continued => texts(continued).unwrap().join(","),
            };
            assert_eq!((shown.as_str(), n), (expected, asked));
        }
    }
}
