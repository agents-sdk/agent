//! [`Transcript`]: everything a run emitted, to assert on.

use super::rules;
use crate::core::{AppMessage, Event, Run, Summary};
use crate::provider::{Error, Executor, Message, ToolResult};

/// Everything one run emitted, in order, and how it ended: what a test asserts on. The history after
/// the run is a fold over these events ([`history`](Self::history)), and
/// [`assert_valid`](Self::assert_valid) checks the run event rules every run keeps.
///
/// See [`Faux`](super::Faux) for an example.
///
/// ```
/// /// Look up the weather for a city
/// #[tool]
/// fn weather(city: String) -> String {
///     format!("Sunny in {city}")
/// }
///
/// use agent::testing::{Faux, Transcript};
/// use agent::{Agent, tool};
/// use serde_json::json;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
/// let agent = Agent::new(faux.model()).tool(WeatherTool);
/// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
/// run.assert_valid();
/// assert_eq!(run.text(), "Sunny in Rome.");
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
pub struct Transcript<M = Message> {
    events: Vec<Event<M>>,
    error: Option<Error>,
}

impl<M: AppMessage> Transcript<M> {
    /// Drives `run` to its end and keeps what it emitted.
    ///
    /// Cancellation safe: dropping the future drops the run.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::{Faux, Transcript};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let run = Transcript::of(Agent::new(Faux::new().say("hi").model()).prompt("hello")).await;
    /// assert!(run.error().is_none());
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// assert!(matches!(run.events().last(), Some(agent::Event::Done(_))));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn events(&self) -> &[Event<M>] {
        &self.events
    }

    /// The error that ended the run, if one did.
    ///
    /// ```
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, Error, ErrorKind};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().fail(Error::new(ErrorKind::Auth, "bad key"));
    /// let run = Transcript::of(Agent::new(faux.model()).prompt("hi")).await;
    /// assert_eq!(run.error().map(Error::kind), Some(ErrorKind::Auth));
    /// assert!(run.summary().is_none());
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn error(&self) -> Option<&Error> {
        self.error.as_ref()
    }

    /// The run's summary: its `Done` event. `None` when it failed.
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// assert_eq!(run.summary().map(|s| s.turns), Some(2));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn summary(&self) -> Option<&Summary> {
        self.events.iter().rev().find_map(|event| match event {
            Event::Done(summary) => Some(summary),
            _ => None,
        })
    }

    /// The text the model streamed, every turn's joined.
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// assert_eq!(run.text(), "Sunny in Rome.");
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// assert_eq!(run.tool_calls(), ["weather"]);
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// assert!(!run.tool_results()[0].is_error);
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// let history = run.history(Vec::new());
    /// // the prompt; the call; its result; the answer
    /// assert_eq!(history.len(), 4);
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Rome" })).say("Sunny in Rome.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// let run = Transcript::of(agent.prompt("Weather in Rome?")).await;
    /// run.assert_valid(); // one `Done`, last; every call answered once; one `TurnDone` per turn
    /// # Ok(()) }
    /// ```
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
