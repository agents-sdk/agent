//! The items of channel C3 and their fold. Pure.

use std::time::{Duration, SystemTime};

use super::journal::Checkpoint;

use crate::provider::{
    Content, Json, Message, Meta, ModelId, Reasoning, Role, StopReason, ToolCall, ToolCallId,
    ToolResult, TransportInfo, Unknown, Usage, Warning,
};

/// What happens in a run, in order. The only outward interface of a run: UIs, logs, persistence and
/// observability all consume these.
///
/// Per turn: `TurnStart`; `Text` / `Thinking` / `ToolCall` in model order; `ModelCall` when the
/// call ends; then, per tool call, `ToolStart`, its `ToolProgress`, `ToolDone` and `ToolResult`
/// (concurrent calls in completion order); then `Committed` with the turn's messages and
/// `TurnDone`. Exactly one `Done`, always last.
///
/// Every change a run makes to the history is an event: the history after a run is the history it
/// was given, with every `Committed` appended and every `Compacted` replacing it. Persistence
/// subscribes to these like any other consumer.
///
/// ```
/// use agent::testing::Faux;
/// use agent::{Agent, Event};
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let agent = Agent::new(Faux::new().say("Hi").model());
/// let mut run = agent.prompt("hello").stream();
/// while let Some(event) = run.next().await {
///     match event? {
///         Event::Text(text) => print!("{text}"),
///         Event::ToolCall(call) => println!("\n→ {}", call.name),
///         Event::Committed(messages) => { /* persist */ let _ = messages; }
///         Event::Done(summary) => println!("\n({} turns)", summary.turns),
///         _ => {} // non-exhaustive: new events may be added
///     }
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event<M = Message> {
    /// A piece of the assistant's text.
    Text(String),
    /// A piece of the assistant's reasoning.
    Thinking(String),
    /// The model asked for a tool call (before approval).
    ToolCall(ToolCall),
    /// A piece of a tool call's arguments as the model writes them (raw JSON text, possibly
    /// incomplete), so a UI can show the call before it is complete. `Event::ToolCall` follows with
    /// the whole call.
    #[non_exhaustive]
    ToolInput {
        /// The call.
        id: ToolCallId,
        /// The next piece of its argument JSON.
        delta: String,
    },
    /// A running tool reported progress.
    #[non_exhaustive]
    ToolProgress {
        /// The call reporting.
        id: ToolCallId,
        /// What it reported: data defined by the tool (a string, a percentage, a structured
        /// status). Presentation is the subscriber's decision.
        data: Json,
    },
    /// A tool call finished; this is what the model will see.
    ToolResult(ToolResult),
    /// Messages appended to the history: the prompt, a finished turn (the assistant message and
    /// its tool results), or queued steering and follow-ups.
    Committed(Vec<M>),
    /// The `compact` hook replaced the history; this is the whole history from now on.
    Compacted(Vec<M>),
    /// A model call is about to be made: the turn's number, from 1, and the model it goes to (which
    /// the `prepare` hook may have changed).
    #[non_exhaustive]
    TurnStart {
        /// The turn's number.
        turn: u32,
        /// The model the call goes to.
        model: ModelId,
    },
    /// One model call finished.
    #[non_exhaustive]
    TurnDone {
        /// That turn's usage.
        usage: Usage,
    },
    /// A model call ended: completed, failed, or dropped (an interrupt, an abort). Sent by the run's
    /// shell, which keeps the clock, before the turn's `Committed` / `TurnDone`.
    ModelCall(ModelCall),
    /// A tool call started running, after approval and scheduling. Sent by the run's shell.
    #[non_exhaustive]
    ToolStart {
        /// The call.
        id: ToolCallId,
        /// When it started.
        at: SystemTime,
    },
    /// A tool call finished running, `after_tool` included; its `ToolResult` follows. Sent by the
    /// run's shell.
    #[non_exhaustive]
    ToolDone {
        /// The call.
        id: ToolCallId,
        /// How long it ran.
        duration: Duration,
    },
    /// A setting of a model call's request did not take effect as asked (RFC 0010), for example a
    /// seed the protocol cannot send.
    Warning(Warning),
    /// The run ended waiting for decisions it may not make itself ([`Approval::Suspend`]): the
    /// checkpoint to continue from, with the turn open. Decide its
    /// [`awaiting`](super::Checkpoint::awaiting) calls with
    /// [`Checkpoint::decide`](super::Checkpoint::decide), then
    /// [`Agent::resume`](super::Agent::resume). Right before `Done`.
    ///
    /// [`Approval::Suspend`]: super::Approval::Suspend
    Suspended(Checkpoint<M>),
    /// The run goes on from a checkpoint ([`Agent::resume`](super::Agent::resume)); always its first
    /// event. The turn the checkpoint left open, if any, follows as its `ToolCall` events (and the
    /// `ToolResult` of each call that finished before), then the calls that run.
    #[non_exhaustive]
    Resumed {
        /// The turns that finished before the crash; the summary counts them.
        turns: u32,
        /// The usage counted before the crash; the summary counts it.
        usage: Usage,
    },
    /// The run finished. Always the last event.
    Done(Summary),
    /// Provider data this version does not recognize. No stability promise: the contents follow the
    /// vendor.
    Raw(Unknown),
}

/// One model call as observed by the run: what it asked for, who answered, and how long it took.
/// What an OpenTelemetry span or a log line of the call needs, with no hook.
///
/// ```
/// use agent::core::ModelCall;
/// use agent::testing::Faux;
/// use agent::{Agent, Event};
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let agent = Agent::new(Faux::new().say("hi").model());
/// let mut run = agent.prompt("hello").stream();
/// let mut calls: Vec<ModelCall> = Vec::new();
/// while let Some(Ok(event)) = run.next().await {
///     if let Event::ModelCall(call) = event {
///         calls.push(call);
///     }
/// }
/// assert_eq!(calls.len(), 1);
/// assert_eq!(calls[0].turn, 1);
/// assert!(calls[0].stop.is_some(), "it completed");
/// # }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ModelCall {
    /// The turn the call belongs to. A call dropped by an interrupt and the call made again share it.
    pub turn: u32,
    /// The model the call went to.
    pub model: ModelId,
    /// The response's meta as it started: the model that actually answered (`meta.model`), the
    /// response and request IDs. Empty when the call failed before a response started.
    pub meta: Meta,
    /// The response's HTTP status and headers (rate limits), when the transport has them.
    pub transport: Option<TransportInfo>,
    /// The usage the call reported.
    pub usage: Usage,
    /// Why the response ended; `None` when the call failed or was dropped.
    pub stop: Option<StopReason>,
    /// When the call was made.
    pub started: SystemTime,
    /// How long it took, to its last event.
    pub duration: Duration,
    /// How long until its first content (text, reasoning or a tool call), if it produced any.
    pub first_output: Option<Duration>,
}

/// The result of a run.
///
/// ```
/// use agent::core::{Outcome, Summary};
///
/// let summary = Summary::default();
/// assert_eq!(summary.outcome, Outcome::Completed);
/// assert_eq!(summary.text(), "");
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Summary {
    /// The last assistant message.
    pub message: Message,
    /// Usage summed over every turn.
    pub usage: Usage,
    /// Model calls made.
    pub turns: u32,
    /// How the run ended.
    pub outcome: Outcome,
}

impl Summary {
    /// The last assistant message's text.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let summary = Agent::new(Faux::new().say("Done").model()).prompt("go").await?;
    /// assert_eq!(summary.text(), "Done");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn text(&self) -> String {
        self.message.text()
    }
}

/// How a run ended.
///
/// ```
/// use agent::Agent;
/// use agent::core::Outcome;
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let summary = Agent::new(Faux::new().say("ok").model()).prompt("go").await?;
/// match summary.outcome {
///     Outcome::Completed => {}
///     Outcome::MaxTurns => eprintln!("stopped by the turn limit"),
///     _ => eprintln!("did not complete"),
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Outcome {
    /// The model finished without asking for more tool calls.
    #[default]
    Completed,
    /// The `finish_turn` hook decided to stop ([`Decision::Stop`](super::Decision::Stop)).
    Stopped,
    /// Every tool call of the last turn asked to end the run
    /// ([`Output::terminate`](super::Output::terminate)).
    Terminated,
    /// The `max_turns` safety limit was reached.
    MaxTurns,
    /// The run was aborted; the summary holds what was produced until then.
    Aborted,
    /// The run failed; see the error that ended it.
    Failed,
    /// The `approve` hook answered [`Approval::Suspend`](super::Approval::Suspend) for a call: the
    /// turn's other calls ran, and the run ended with its turn open. `Event::Suspended` carries the
    /// checkpoint to resume from.
    Suspended,
}

impl Default for Summary {
    fn default() -> Self {
        Self {
            message: empty_assistant(),
            usage: Usage::default(),
            turns: 0,
            outcome: Outcome::Completed,
        }
    }
}

fn empty_assistant() -> Message {
    Message::new(Role::Assistant, Vec::new())
}

/// The state a C3 receiver keeps: a fold over the events it delivered, so that `abort()` and errors
/// can report what happened without asking the (cancelled) run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RunFold {
    summary: Summary,
    /// Whether the current turn has started producing content (the next content after `TurnDone`
    /// starts a new assistant message).
    turn_open: bool,
    done: bool,
}

impl RunFold {
    pub(crate) fn apply<M>(mut self, event: &Event<M>) -> Self {
        match event {
            Event::Text(text) => self.open_turn().push_text(text),
            Event::Thinking(text) => self.open_turn().push_thinking(text),
            Event::ToolCall(call) => self
                .open_turn()
                .summary
                .message
                .content
                .push(Content::ToolCall(call.clone())),
            Event::TurnDone { usage } => {
                self.summary.usage = std::mem::take(&mut self.summary.usage) + usage.clone();
                self.summary.turns += 1;
                self.turn_open = false;
            }
            Event::Done(summary) => {
                self.summary = summary.clone();
                self.done = true;
            }
            Event::Resumed { turns, usage } => {
                self.summary.turns = *turns;
                self.summary.usage = usage.clone();
            }
            Event::ToolProgress { .. }
            | Event::ToolResult(_)
            | Event::Raw(_)
            | Event::Warning(_)
            | Event::TurnStart { .. }
            | Event::ToolInput { .. }
            | Event::ModelCall(_)
            | Event::ToolStart { .. }
            | Event::ToolDone { .. }
            | Event::Committed(_)
            | Event::Compacted(_)
            | Event::Suspended(_) => {}
        }
        self
    }

    /// The summary so far.
    pub(crate) fn summary(&self) -> &Summary {
        &self.summary
    }

    /// Whether `Done` was delivered.
    pub(crate) fn is_done(&self) -> bool {
        self.done
    }

    /// The summary to report when the run stops early: what was produced, marked `outcome`.
    pub(crate) fn interrupted(&self, outcome: Outcome) -> Summary {
        if self.done {
            return self.summary.clone();
        }
        Summary {
            outcome,
            ..self.summary.clone()
        }
    }

    fn open_turn(&mut self) -> &mut Self {
        if !self.turn_open {
            self.summary.message = empty_assistant();
            self.turn_open = true;
        }
        self
    }

    fn push_text(&mut self, text: &str) {
        match self.summary.message.content.last_mut() {
            Some(Content::Text(t)) => t.text.push_str(text),
            _ => self.summary.message.content.push(Content::text(text)),
        }
    }

    fn push_thinking(&mut self, text: &str) {
        match self.summary.message.content.last_mut() {
            Some(Content::Reasoning(r)) => r.text.push_str(text),
            _ => self
                .summary
                .message
                .content
                .push(Content::Reasoning(Reasoning::new(text))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fold(events: &[Event]) -> RunFold {
        events.iter().fold(RunFold::default(), RunFold::apply)
    }

    #[test]
    fn keeps_the_last_turns_message_and_sums_usage() {
        let f = fold(&[
            Event::Text("Let me ".into()),
            Event::Text("check.".into()),
            Event::ToolCall(ToolCall::new("c1", "weather", json!({}))),
            Event::ToolResult(ToolResult::text("c1", "sunny")),
            Event::TurnDone {
                usage: Usage::new(10, 5),
            },
            Event::Thinking("ok".into()),
            Event::Text("Sunny.".into()),
            Event::TurnDone {
                usage: Usage::new(20, 3),
            },
        ]);
        let s = f.summary();
        assert_eq!(s.text(), "Sunny.");
        assert_eq!((s.usage.input, s.usage.output, s.turns), (30, 8, 2));
        assert!(!f.is_done());
        assert_eq!(f.interrupted(Outcome::Aborted).outcome, Outcome::Aborted);
    }

    #[test]
    fn done_is_authoritative() {
        let final_summary = Summary {
            turns: 7,
            ..Summary::default()
        };
        let f = fold(&[Event::Text("x".into()), Event::Done(final_summary.clone())]);
        assert_eq!(f.summary(), &final_summary);
        assert_eq!(f.interrupted(Outcome::Aborted), final_summary);
    }
}
