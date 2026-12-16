//! [`Faux`]: a scripted model, for tests that spend no tokens.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use super::script::{Reply, events};
use crate::ai::Model;
use crate::provider::{Error, ErrorKind, EventStream, ModelId, Provider, Request, StreamEvent};

/// A scripted model: each call answers with the next reply of its script, as a spec-conformant
/// stream (`Start`, deltas, `BlockDone`, `Usage`, `Stop`), and every request it was sent is kept to
/// assert on. A cheap `Clone` handle: keep one to inspect after the run.
///
/// Replies report zero usage; tool calls get the IDs `call_1`, `call_2`, … in script order. A call
/// past the end of the script fails with `ErrorKind::Provider`, naming how many replies there were.
///
/// ```
/// use agent::testing::{Faux, Transcript};
/// use agent::{Agent, tool};
/// use serde_json::json;
///
/// /// Look up the weather for a city
/// #[tool]
/// fn weather(city: String) -> String {
///     format!("Sunny, 22°C in {city}")
/// }
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let faux = Faux::new()
///     .call("weather", json!({ "city": "Shanghai" }))
///     .say("It is sunny in Shanghai.");
/// let agent = Agent::new(faux.model()).tool(WeatherTool);
///
/// let run = Transcript::of(agent.prompt("Weather in Shanghai?")).await;
/// run.assert_valid();
/// assert_eq!(run.tool_calls(), ["weather"]);
/// assert_eq!(run.text(), "It is sunny in Shanghai.");
/// // The second request carried the tool's result back to the model.
/// assert_eq!(faux.requests().len(), 2);
/// # }
/// ```
#[derive(Clone, Default)]
pub struct Faux {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    script: VecDeque<Reply>,
    played: usize,
    next_call: usize,
    requests: Vec<Request>,
}

impl Faux {
    /// An empty script.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a reply with text that ends the turn.
    #[must_use]
    pub fn say(self, text: impl Into<String>) -> Self {
        self.push(Reply::Text(text.into()))
    }

    /// Adds a reply that calls one tool, run by the client, with these arguments.
    #[must_use]
    pub fn call(self, tool: impl Into<String>, args: Value) -> Self {
        self.push(Reply::Calls(vec![(tool.into(), args)]))
    }

    /// Adds a reply that calls several tools at once.
    #[must_use]
    pub fn calls<N: Into<String>>(self, calls: impl IntoIterator<Item = (N, Value)>) -> Self {
        self.push(Reply::Calls(
            calls
                .into_iter()
                .map(|(name, args)| (name.into(), args))
                .collect(),
        ))
    }

    /// Adds a reply that fails with `error` before any content.
    #[must_use]
    pub fn fail(self, error: Error) -> Self {
        self.push(Reply::Fail(error))
    }

    /// Adds a reply of exactly these events: for streams the other replies do not cover (reasoning,
    /// usage, a malformed stream to test the normalizer).
    #[must_use]
    pub fn events(self, events: impl IntoIterator<Item = StreamEvent>) -> Self {
        self.push(Reply::Events(events.into_iter().collect()))
    }

    /// The model that plays this script, `faux/scripted`. Every model from one `Faux` shares its
    /// script and its record of requests.
    #[must_use]
    pub fn model(&self) -> Model {
        Model::new(self.clone(), ModelId::known("faux", "scripted"))
    }

    /// Every request the model was sent, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<Request> {
        self.lock().requests.clone()
    }

    /// How many replies are left.
    #[must_use]
    pub fn unplayed(&self) -> usize {
        self.lock().script.len()
    }

    fn push(self, reply: Reply) -> Self {
        self.lock().script.push_back(reply);
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Each critical section is one push or pop: a poisoned lock is still whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Provider for Faux {
    fn stream(&self, request: Request) -> EventStream {
        let mut state = self.lock();
        state.requests.push(request);
        let played = state.played;
        let Some(reply) = state.script.pop_front() else {
            return EventStream::from_events([Err(Error::new(
                ErrorKind::Provider,
                format!("faux: the script has {played} replies, and a call asked for one more"),
            )
            .with_provider("faux"))]);
        };
        state.played += 1;
        let (stream, used) = events(reply, state.next_call);
        state.next_call += used;
        EventStream::from_events(stream)
    }
}

impl std::fmt::Debug for Faux {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        f.debug_struct("Faux")
            .field("unplayed", &state.script.len())
            .field("requests", &state.requests.len())
            .finish()
    }
}
