//! [`Transcript`]: everything a run emitted, to assert on.

use super::rules;
use crate::core::{AppMessage, Event, Run, Summary};
use crate::provider::{Error, Executor, Message, ToolResult};

/// Everything one run emitted, in order, and how it ended: what a test asserts on. The history after
/// the run is a fold over these events ([`history`](Self::history)), and
/// [`assert_valid`](Self::assert_valid) checks the run event rules every run keeps.
///
/// See [`Faux`](super::Faux) for an example.
#[derive(Clone, Debug)]
pub struct Transcript<M = Message> {
    events: Vec<Event<M>>,
    error: Option<Error>,
}

impl<M: AppMessage> Transcript<M> {
    /// Drives `run` to its end and keeps what it emitted.
    ///
    /// Cancellation safe: dropping the future drops the run.
    pub async fn of(run: Run<M>) -> Self {
        let mut stream = run.stream();
        let mut events = Vec::new();
        let mut error = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => events.push(event),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        Self { events, error }
    }

    /// Every event, in order.
    #[must_use]
    pub fn events(&self) -> &[Event<M>] {
        &self.events
    }

    /// The error that ended the run, if one did.
    #[must_use]
    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    /// The run's summary: its `Done` event. `None` when it failed.
    #[must_use]
    pub fn summary(&self) -> Option<&Summary> {
        self.events.iter().rev().find_map(|event| match event {
            Event::Done(summary) => Some(summary),
            _ => None,
        })
    }

    /// The text the model streamed, every turn's joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The names of the tools the model called (run by the client), in order.
    #[must_use]
    pub fn tool_calls(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::ToolCall(call) if call.executor == Executor::Client => {
                    Some(call.name.as_str())
                }
                _ => None,
            })
            .collect()
    }

    /// The tool results, in the order the run emitted them (completion order).
    #[must_use]
    pub fn tool_results(&self) -> Vec<&ToolResult> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::ToolResult(result) => Some(result),
                _ => None,
            })
            .collect()
    }

    /// The history after the run, given the one it started from: every `Committed` appended, every
    /// `Compacted` replacing it. For a `prompt`, start from the agent's history before the prompt.
    #[must_use]
    pub fn history(&self, start: Vec<M>) -> Vec<M>
    where
        M: Clone,
    {
        self.events
            .iter()
            .fold(start, |mut history, event| match event {
                Event::Committed(messages) => {
                    history.extend(messages.iter().cloned());
                    history
                }
                Event::Compacted(messages) => messages.clone(),
                _ => history,
            })
    }

    /// Panics, listing every broken rule, unless the run kept the run event rules: one `Done`, last
    /// (none when the run failed); each client tool call answered once, after it was made, and
    /// before a completed run ends; progress only for a running call; one `TurnDone` per turn the
    /// summary counts.
    ///
    /// # Panics
    ///
    /// When a rule is broken.
    #[track_caller]
    pub fn assert_valid(&self) {
        let broken = rules::violations(&self.events, self.error.is_some());
        assert!(
            broken.is_empty(),
            "the run broke the run event rules:\n  {}",
            broken.join("\n  ")
        );
    }
}
