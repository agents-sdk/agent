//! The items of channel C3 and their fold. Pure.

use crate::provider::{
    Content, Json, Message, ModelId, Reasoning, Role, ToolCall, ToolCallId, ToolResult, Unknown,
    Usage, Warning,
};

/// What happens in a run, in order. The only outward interface of a run: UIs, logs, persistence and
/// observability all consume these.
///
/// Per turn: `Text` / `Thinking` / `ToolCall` in model order; then `ToolProgress` and `ToolResult`
/// of that turn's tool calls (concurrent calls in completion order); then `Committed` with the
/// turn's messages and `TurnDone`. Exactly one `Done`, always last.
///
/// Every change a run makes to the history is an event: the history after a run is the history it
/// was given, with every `Committed` appended and every `Compacted` replacing it. Persistence
/// subscribes to these like any other consumer.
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
    /// A setting of a model call's request did not take effect as asked (RFC 0010), for example a
    /// seed the protocol cannot send.
    Warning(Warning),
    /// The run finished. Always the last event.
    Done(Summary),
    /// Provider data this version does not recognize. No stability promise: the contents follow the
    /// vendor.
    Raw(Unknown),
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
    #[must_use]
    pub fn text(&self) -> String {
        self.message.text()
    }
}

/// How a run ended.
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
            Event::ToolProgress { .. }
            | Event::ToolResult(_)
            | Event::Raw(_)
            | Event::Warning(_)
            | Event::TurnStart { .. }
            | Event::ToolInput { .. }
            | Event::Committed(_)
            | Event::Compacted(_) => {}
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
