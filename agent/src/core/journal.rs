//! [`Entry`] and [`Checkpoint`]: a run's durable boundaries as data, and the fold that turns them
//! into what a run needs to continue. Pure.
//!
//! Hides from users: which run states are durable boundaries, and how an open turn's calls and
//! results are kept. A durable executor stores entries (or the folded checkpoint) and decides
//! everything else: where, how, and what to do with a call that was cut off (RFC 0014).

use std::collections::{BTreeMap, BTreeSet};

use super::approval::Approval;
use crate::provider::{Content, Message, ToolCall, ToolCallId, ToolResult, Usage};

/// One durable boundary of a run, handed to [`Hooks::journal`](super::Hooks::journal) before the
/// run goes past it. Folded by [`Checkpoint::apply`].
///
/// ```
/// use agent::core::{Checkpoint, Entry};
/// use agent::Message;
///
/// let entry = Entry::committed(vec![Message::user("hi")]);
/// let checkpoint = Checkpoint::default().apply(entry);
/// assert_eq!(checkpoint.history().len(), 1);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Entry<M = Message> {
    /// Messages committed to the history, right before `Event::Committed`, with the run's turn
    /// count and usage at that point. Closes the open turn, if any.
    Committed {
        /// The messages, as in `Event::Committed`.
        messages: Vec<M>,
        /// The number of the run's latest turn (0 before the first model call).
        turn: u32,
        /// The run's usage so far.
        usage: Usage,
    },
    /// The history replaced by `compact` or `prepare`, right before `Event::Compacted`.
    Compacted(Vec<M>),
    /// A response that asked for client tools, after `repair` and approval, before any of its calls
    /// runs. Opens a turn.
    Response {
        /// The turn's number.
        turn: u32,
        /// The assistant message, with the calls as they will run (repaired, rewritten).
        message: Message,
        /// Every client call of the turn, in the model's order; denied calls' results follow as
        /// `Finished`.
        calls: Vec<ToolCall>,
        /// The run's usage so far, this response included.
        usage: Usage,
    },
    /// Calls of the open turn that wait for a decision the `approve` hook deferred
    /// ([`Approval::Suspend`]), right after the turn's `Response`. They do not run in this run.
    Suspended {
        /// The waiting calls, in the model's order.
        calls: Vec<ToolCallId>,
    },
    /// A call's code is about to run.
    Started {
        /// The call.
        id: ToolCallId,
        /// 1 on the call's first run.
        attempt: u32,
    },
    /// A call's result, after `after_tool`, before the run takes it; for a denied call, right after
    /// the turn's `Response`.
    Finished {
        /// The result the model will see.
        result: ToolResult,
        /// Whether the tool asked to end the run ([`Output::terminate`](super::Output::terminate)).
        terminate: bool,
    },
}

impl<M> Entry<M> {
    /// A `Committed` entry at turn 0 with no usage: the first messages of a run.
    ///
    /// ```
    /// use agent::core::Entry;
    /// use agent::Message;
    ///
    /// let entry = Entry::committed(vec![Message::user("hi")]);
    /// assert!(matches!(entry, Entry::Committed { turn: 0, .. }));
    /// ```
    #[must_use]
    pub fn committed(messages: Vec<M>) -> Self {
        Self::Committed {
            messages,
            turn: 0,
            usage: Usage::default(),
        }
    }
}

/// What a run needs to continue: the history, the run's counters, and the open turn, if any (a
/// response whose calls have not all finished). A pure fold over [`Entry`] values: folding any
/// prefix of a run's entries gives a checkpoint, so a store can append entries and fold them back,
/// or keep the folded value.
///
/// Configuration (model, tools, hooks) and the run context are code, not state, and are not kept.
/// Serialized as checkpoint wire v1 when `M` is serializable.
///
/// ```
/// use agent::core::{Checkpoint, Entry};
/// use agent::provider::{Content, ToolCall, ToolResult, Usage};
/// use agent::Message;
/// use serde_json::json;
///
/// let call = ToolCall::new("c1", "send", json!({ "to": "ada" }));
/// let checkpoint = Checkpoint::new(vec![Message::user("Write to Ada")])
///     .apply(Entry::Response {
///         turn: 1,
///         message: Message::assistant("").with(Content::ToolCall(call.clone())),
///         calls: vec![call],
///         usage: Usage::new(10, 5),
///     })
///     .apply(Entry::Started { id: "c1".into(), attempt: 1 });
/// assert_eq!(checkpoint.in_doubt().len(), 1);
///
/// // The application decides what an interrupted call returned.
/// let settled = checkpoint.settle(ToolResult::error("c1", "interrupted; it may have been sent"));
/// assert!(settled.in_doubt().is_empty());
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Checkpoint<M = Message> {
    history: Vec<M>,
    turn: u32,
    usage: Usage,
    open: Option<OpenTurn>,
}

/// A turn whose response asked for tools and whose calls have not all been committed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OpenTurn {
    pub(crate) message: Message,
    pub(crate) calls: Vec<ToolCall>,
    /// The calls whose code started, with the latest attempt.
    pub(crate) started: BTreeMap<ToolCallId, u32>,
    pub(crate) results: BTreeMap<ToolCallId, ToolResult>,
    /// The finished calls that asked to end the run.
    pub(crate) terminating: BTreeSet<ToolCallId>,
    /// The calls that wait for a decision ([`Approval::Suspend`]).
    pub(crate) awaiting: BTreeSet<ToolCallId>,
}

impl<M> Default for Checkpoint<M> {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl<M> Checkpoint<M> {
    /// A checkpoint of `history` before any turn of the run.
    ///
    /// ```
    /// use agent::core::Checkpoint;
    /// use agent::Message;
    ///
    /// let checkpoint = Checkpoint::new(vec![Message::user("hi")]);
    /// assert_eq!(checkpoint.turn(), 0);
    /// ```
    #[must_use]
    pub fn new(history: Vec<M>) -> Self {
        Self {
            history,
            turn: 0,
            usage: Usage::default(),
            open: None,
        }
    }

    /// The checkpoint after `entry`. Never fails: an entry about a call the open turn does not
    /// have changes nothing.
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::Message;
    ///
    /// // What a store does on resume: fold the entries it kept.
    /// let entries = vec![
    ///     Entry::committed(vec![Message::user("hi")]),
    ///     Entry::Started { id: "nobody".into(), attempt: 1 }, // no open turn: ignored
    /// ];
    /// let checkpoint = entries.into_iter().fold(Checkpoint::default(), Checkpoint::apply);
    /// assert_eq!(checkpoint.history().len(), 1);
    /// ```
    #[must_use]
    pub fn apply(mut self, entry: Entry<M>) -> Self {
        match entry {
            Entry::Committed {
                messages,
                turn,
                usage,
            } => {
                self.history.extend(messages);
                self.turn = turn;
                self.usage = usage;
                self.open = None;
            }
            Entry::Compacted(history) => self.history = history,
            Entry::Response {
                turn,
                message,
                calls,
                usage,
            } => {
                self.turn = turn;
                self.usage = usage;
                self.open = Some(OpenTurn {
                    message,
                    calls,
                    started: BTreeMap::new(),
                    results: BTreeMap::new(),
                    terminating: BTreeSet::new(),
                    awaiting: BTreeSet::new(),
                });
            }
            Entry::Suspended { calls } => {
                if let Some(open) = self.open.as_mut() {
                    open.awaiting = calls.into_iter().filter(|id| open.has(id)).collect();
                }
            }
            Entry::Started { id, attempt } => {
                if let Some(open) = self.open.as_mut().filter(|o| o.has(&id)) {
                    open.started.insert(id, attempt);
                }
            }
            Entry::Finished { result, terminate } => {
                if let Some(open) = self.open.as_mut().filter(|o| o.has(&result.call_id)) {
                    if terminate {
                        open.terminating.insert(result.call_id.clone());
                    } else {
                        open.terminating.remove(&result.call_id);
                    }
                    // A finished call is no longer in doubt, nor waiting.
                    open.started.remove(&result.call_id);
                    open.awaiting.remove(&result.call_id);
                    open.results.insert(result.call_id.clone(), result);
                }
            }
        }
        self
    }

    /// The committed history: whole turns.
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::Message;
    ///
    /// let checkpoint = Checkpoint::default().apply(Entry::committed(vec![Message::user("hi")]));
    /// assert_eq!(checkpoint.history()[0].text(), "hi");
    /// ```
    #[must_use]
    pub fn history(&self) -> &[M] {
        &self.history
    }

    /// The number of the run's latest turn.
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::provider::Usage;
    /// use agent::Message;
    ///
    /// let entry = Entry::Committed {
    ///     messages: vec![Message::assistant("done")],
    ///     turn: 3,
    ///     usage: Usage::new(40, 10),
    /// };
    /// assert_eq!(Checkpoint::default().apply(entry).turn(), 3);
    /// ```
    #[must_use]
    pub fn turn(&self) -> u32 {
        self.turn
    }

    /// The run's usage so far. A model call cut off before its response ended is not counted.
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::provider::Usage;
    /// use agent::Message;
    ///
    /// let entry = Entry::Committed {
    ///     messages: vec![Message::assistant("done")],
    ///     turn: 1,
    ///     usage: Usage::new(40, 10),
    /// };
    /// assert_eq!(Checkpoint::default().apply(entry).usage(), &Usage::new(40, 10));
    /// ```
    #[must_use]
    pub fn usage(&self) -> &Usage {
        &self.usage
    }

    /// The calls of the open turn that started and did not finish, with their latest attempt: their
    /// effect may or may not have happened.
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::provider::{Content, ToolCall, Usage};
    /// use agent::Message;
    /// use serde_json::json;
    ///
    /// let call = ToolCall::new("c1", "charge", json!({ "cents": 500 }));
    /// let checkpoint: Checkpoint = Checkpoint::default()
    ///     .apply(Entry::Response {
    ///         turn: 1,
    ///         message: Message::assistant("").with(Content::ToolCall(call.clone())),
    ///         calls: vec![call],
    ///         usage: Usage::default(),
    ///     })
    ///     .apply(Entry::Started { id: "c1".into(), attempt: 1 });
    /// let (call, attempt) = checkpoint.in_doubt()[0];
    /// assert_eq!((call.name.as_str(), attempt), ("charge", 1));
    /// ```
    #[must_use]
    pub fn in_doubt(&self) -> Vec<(&ToolCall, u32)> {
        self.open.as_ref().map_or_else(Vec::new, |open| {
            open.calls
                .iter()
                .filter(|c| !open.results.contains_key(&c.id))
                .filter_map(|c| open.started.get(&c.id).map(|attempt| (c, *attempt)))
                .collect()
        })
    }

    /// The checkpoint with `result` as the result of the open turn's call with its ID: the
    /// application's answer for a call that will not run again. Changes nothing if the open turn
    /// has no such call.
    ///
    /// ```
    /// use agent::core::Checkpoint;
    /// use agent::provider::ToolResult;
    /// use agent::Message;
    ///
    /// // With no open turn there is nothing to settle.
    /// let checkpoint = Checkpoint::new(vec![Message::user("hi")]);
    /// let same = checkpoint.clone().settle(ToolResult::error("c1", "interrupted"));
    /// assert_eq!(same, checkpoint);
    /// ```
    #[must_use]
    pub fn settle(self, result: ToolResult) -> Self {
        self.apply(Entry::Finished {
            result,
            terminate: false,
        })
    }

    /// The calls of the open turn that wait for a decision ([`Approval::Suspend`]): `resume`
    /// refuses the checkpoint until each is [decided](Self::decide).
    ///
    /// ```
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::provider::{Content, ToolCall, Usage};
    /// use agent::Message;
    /// use serde_json::json;
    ///
    /// let call = ToolCall::new("c1", "refund", json!({ "cents": 90_000 }));
    /// let checkpoint: Checkpoint = Checkpoint::default()
    ///     .apply(Entry::Response {
    ///         turn: 1,
    ///         message: Message::assistant("").with(Content::ToolCall(call.clone())),
    ///         calls: vec![call],
    ///         usage: Usage::default(),
    ///     })
    ///     .apply(Entry::Suspended { calls: vec!["c1".into()] });
    /// assert_eq!(checkpoint.awaiting()[0].name, "refund");
    /// ```
    #[must_use]
    pub fn awaiting(&self) -> Vec<&ToolCall> {
        self.open.as_ref().map_or_else(Vec::new, |open| {
            open.calls
                .iter()
                .filter(|c| open.awaiting.contains(&c.id))
                .collect()
        })
    }

    /// The checkpoint with `approval` as the decision for the waiting call `id`: `Allow` lets it
    /// run when the run resumes, `Rewrite` lets it run with new arguments (the history records
    /// them), `Deny` gives it an error result with the reason, verbatim, and `Suspend` keeps it
    /// waiting. Changes nothing if no call `id` waits.
    ///
    /// ```
    /// use agent::core::{Approval, Checkpoint, Entry};
    /// use agent::provider::{Content, ToolCall, Usage};
    /// use agent::Message;
    /// use serde_json::json;
    ///
    /// let call = ToolCall::new("c1", "refund", json!({ "cents": 90_000 }));
    /// let checkpoint: Checkpoint = Checkpoint::default()
    ///     .apply(Entry::Response {
    ///         turn: 1,
    ///         message: Message::assistant("").with(Content::ToolCall(call.clone())),
    ///         calls: vec![call],
    ///         usage: Usage::default(),
    ///     })
    ///     .apply(Entry::Suspended { calls: vec!["c1".into()] });
    /// // A person approved a smaller refund the next morning.
    /// let decided = checkpoint.decide("c1", Approval::rewrite(json!({ "cents": 50_000 })));
    /// assert!(decided.awaiting().is_empty());
    /// ```
    #[must_use]
    pub fn decide(mut self, id: impl Into<ToolCallId>, approval: Approval) -> Self {
        let id = id.into();
        let Some(open) = self.open.as_mut().filter(|o| o.awaiting.contains(&id)) else {
            return self;
        };
        match approval {
            Approval::Allow => {
                open.awaiting.remove(&id);
            }
            Approval::Rewrite { args } => {
                open.awaiting.remove(&id);
                open.rewrite(&id, &args);
            }
            Approval::Deny { reason } => {
                return self.settle(ToolResult::error(id, reason));
            }
            Approval::Suspend => {}
        }
        self
    }

    pub(crate) fn into_parts(self) -> (Vec<M>, u32, Usage, Option<OpenTurn>) {
        (self.history, self.turn, self.usage, self.open)
    }

    pub(crate) fn parts(&self) -> (&[M], u32, &Usage, Option<&OpenTurn>) {
        (&self.history, self.turn, &self.usage, self.open.as_ref())
    }

    pub(crate) fn from_parts(
        history: Vec<M>,
        turn: u32,
        usage: Usage,
        open: Option<OpenTurn>,
    ) -> Self {
        Self {
            history,
            turn,
            usage,
            open,
        }
    }
}

impl OpenTurn {
    fn has(&self, id: &ToolCallId) -> bool {
        self.calls.iter().any(|c| &c.id == id)
    }

    /// The call `id` with `args`, in the turn's calls and in its message.
    fn rewrite(&mut self, id: &ToolCallId, args: &crate::provider::Json) {
        for call in self.calls.iter_mut().filter(|c| &c.id == id) {
            call.args.clone_from(args);
        }
        for content in &mut self.message.content {
            if let Content::ToolCall(call) = content {
                if &call.id == id {
                    call.args.clone_from(args);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn call(id: &str) -> ToolCall {
        ToolCall::new(id, "t", json!({}))
    }

    fn response(ids: &[&str]) -> Entry {
        let calls: Vec<ToolCall> = ids.iter().map(|id| call(id)).collect();
        let mut message = Message::assistant("");
        for c in &calls {
            message = message.with(crate::provider::Content::ToolCall(c.clone()));
        }
        Entry::Response {
            turn: 1,
            message,
            calls,
            usage: Usage::new(3, 2),
        }
    }

    fn started(id: &str, attempt: u32) -> Entry {
        Entry::Started {
            id: ToolCallId::new(id),
            attempt,
        }
    }

    fn finished(id: &str) -> Entry {
        Entry::Finished {
            result: ToolResult::text(id, "ok"),
            terminate: false,
        }
    }

    fn fold(entries: Vec<Entry>) -> Checkpoint {
        entries
            .into_iter()
            .fold(Checkpoint::default(), Checkpoint::apply)
    }

    #[test]
    fn a_turn_opens_at_its_response_and_closes_at_its_commit() {
        let open = fold(vec![
            Entry::committed(vec![Message::user("go")]),
            response(&["a", "b", "c"]),
            started("a", 1),
            finished("a"),
            started("b", 1),
        ]);
        assert_eq!(open.turn(), 1);
        assert_eq!(open.usage(), &Usage::new(3, 2));
        let doubt: Vec<&str> = open.in_doubt().iter().map(|(c, _)| c.id.as_str()).collect();
        assert_eq!(doubt, ["b"], "a finished, c never started");

        let closed = open.apply(Entry::Committed {
            messages: vec![Message::assistant("done")],
            turn: 1,
            usage: Usage::new(3, 2),
        });
        assert!(closed.in_doubt().is_empty());
        assert_eq!(closed.history().len(), 2);
    }

    #[test]
    fn compaction_replaces_the_history() {
        let c = fold(vec![
            Entry::committed(vec![Message::user("a"), Message::user("b")]),
            Entry::Compacted(vec![Message::user("summary")]),
        ]);
        assert_eq!(c.history(), [Message::user("summary")]);
    }

    #[test]
    fn entries_about_calls_the_turn_does_not_have_change_nothing() {
        let before = fold(vec![response(&["a"])]);
        let after = before.clone().apply(started("x", 1)).apply(finished("x"));
        assert_eq!(before, after);
        let idle = Checkpoint::<Message>::default().apply(started("a", 1));
        assert_eq!(idle, Checkpoint::default());
    }

    #[test]
    fn settling_keeps_the_applications_result() {
        let c = fold(vec![response(&["a"]), started("a", 2)]);
        assert_eq!(c.in_doubt()[0].1, 2);
        let c = c.settle(ToolResult::error("a", "interrupted"));
        assert!(c.in_doubt().is_empty());
    }

    proptest! {
        /// The fold never panics, and splitting a sequence at any point and folding on from the
        /// first part's checkpoint equals folding it whole.
        #[test]
        fn folding_split_at_any_point_equals_folding_whole(
            ops in proptest::collection::vec((0u8..5, 0usize..3), 0..30),
            split in 0usize..30,
        ) {
            let ids = ["a", "b", "c"];
            let entries: Vec<Entry> = ops.iter().map(|(kind, i)| match kind {
                0 => Entry::committed(vec![Message::user(ids[*i])]),
                1 => response(&ids[..=*i]),
                2 => started(ids[*i], 1),
                3 => finished(ids[*i]),
                _ => Entry::Compacted(vec![Message::user("s")]),
            }).collect();
            let split = split.min(entries.len());
            let whole = fold(entries.clone());
            let first = fold(entries[..split].to_vec());
            let rest = entries[split..].iter().cloned().fold(first, Checkpoint::apply);
            prop_assert_eq!(whole, rest);
        }
    }
}
