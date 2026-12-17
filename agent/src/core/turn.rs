//! What the `finish_turn` hook sees and answers. Pure data.

use super::context::RunContext;
use crate::provider::{Message, ToolResult, Usage};

/// A finished turn: one model call and the tool calls it asked for, already committed to the
/// history. Given to [`Hooks::finish_turn`](super::Hooks::finish_turn).
///
/// ```
/// use agent::core::{Decision, Turn};
///
/// // Stop as soon as the model calls `answer`: its arguments are the result.
/// fn finished(turn: &Turn) -> Option<Decision> {
///     turn.called("answer").then_some(Decision::Stop)
/// }
/// # let _ = finished;
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Turn {
    /// The turn's number in the run, from 1.
    pub number: u32,
    /// The assistant message of this turn.
    pub message: Message,
    /// The results of its client tool calls, in the order the model asked for them; empty when the
    /// model called no tools.
    pub results: Vec<ToolResult>,
    /// The turn's usage.
    pub usage: Usage,
    /// Whether every tool call of the turn asked to end the run ([`Output::terminate`]). Without a
    /// decision, the run then ends with [`Outcome::Terminated`].
    ///
    /// [`Output::terminate`]: super::Output::terminate
    /// [`Outcome::Terminated`]: super::Outcome::Terminated
    pub terminate: bool,
    /// The run's context.
    pub context: RunContext,
}

impl Turn {
    /// Whether the model called the tool `name` in this turn (client or provider tool).
    ///
    /// ```
    /// use agent::core::Turn;
    /// use agent::provider::{Content, Message, Role, ToolCall};
    ///
    /// let message = Message::new(
    ///     Role::Assistant,
    ///     vec![Content::ToolCall(ToolCall::new("call_1", "answer", serde_json::json!({})))],
    /// );
    /// let turn = Turn::new(1, message);
    /// assert!(turn.called("answer"));
    /// assert!(!turn.called("search"));
    /// ```
    #[must_use]
    pub fn called(&self, name: &str) -> bool {
        self.message.tool_calls().any(|call| call.name == name)
    }

    /// A turn with this number and message, no results, no usage and no terminate request: for
    /// tests of a `finish_turn` hook.
    ///
    /// ```
    /// let turn = agent::core::Turn::new(3, agent::Message::assistant("done"));
    /// assert_eq!(turn.number, 3);
    /// assert!(turn.results.is_empty());
    /// ```
    #[must_use]
    pub fn new(number: u32, message: Message) -> Self {
        Self {
            number,
            message,
            results: Vec::new(),
            usage: Usage::default(),
            terminate: false,
            context: RunContext::new(),
        }
    }
}

/// What the `finish_turn` hook decides about the run after a turn. The hook returns
/// `Option<Decision>`: `None` keeps the loop's own rule (continue while tools ran or messages are
/// queued, end otherwise).
///
/// ```
/// use agent::Message;
/// use agent::core::Decision;
///
/// // The application, not the framework, writes the message that keeps the run going.
/// let keep_going: Decision =
///     Decision::Continue(vec![Message::user("Run the tests before you stop.")]);
/// assert!(matches!(keep_going, Decision::Continue(ref m) if m.len() == 1));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Decision<M = Message> {
    /// End the run now, with [`Outcome::Stopped`](super::Outcome::Stopped).
    Stop,
    /// Make another model call, after committing these messages (they may be none). Queued
    /// steering is committed with them. `max_turns` still applies.
    Continue(Vec<M>),
}
