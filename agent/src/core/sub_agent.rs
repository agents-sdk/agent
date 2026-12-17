//! [`Agent::as_tool`]: an agent another agent calls as a tool.

use serde::Serialize;
use serde_json::json;

use super::agent::Agent;
use super::event::Event;
use super::message::AppMessage;
use super::tool_cx::ToolCx;
use super::tools::{Output, Tool};
use crate::provider::{Error, ErrorKind, Json, JsonSchema, Message, ToolSpec};

impl<M: AppMessage + Serialize> Agent<M> {
    /// This agent as a tool of another: the caller's model writes a `task`, this agent runs it on a
    /// fresh history (the stateless [`run`](Self::run), so calls are independent and may overlap),
    /// and its final answer's text is the tool's result.
    ///
    /// The sub-agent's events reach the caller's run as `Event::ToolProgress` for the call, each
    /// one's `data` the sub-agent's event in agent event wire v1, so a UI shows the nested run and
    /// a sub-agent's own sub-agents nest the same way. The only argument is `task`, a string; the
    /// description is the caller's to write, as for every tool. A sub-run that fails is an error
    /// result the caller's model sees, like any tool's.
    ///
    /// ```
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, Event};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let researcher = Agent::new(Faux::new().say("Rust 1.0 shipped in May 2015.").model());
    /// let lead = Agent::new(
    ///     Faux::new()
    ///         .call("research", json!({ "task": "When did Rust 1.0 ship?" }))
    ///         .say("May 2015.")
    ///         .model(),
    /// )
    /// .tool(researcher.as_tool("research", "Answer a factual question about Rust"));
    ///
    /// let run = Transcript::of(lead.prompt("When did Rust 1.0 ship?")).await;
    /// run.assert_valid();
    /// assert!(matches!(
    ///     &run.tool_results()[0].content[0],
    ///     agent::provider::Content::Text(t) if t.text == "Rust 1.0 shipped in May 2015."
    /// ));
    /// // The researcher's own events, nested.
    /// assert!(run.events().iter().any(|e| matches!(e, Event::ToolProgress { data, .. } if data["type"] == "done")));
    /// # }
    /// ```
    #[must_use]
    pub fn as_tool(&self, name: impl Into<String>, description: impl Into<String>) -> impl Tool {
        SubAgent {
            agent: self.clone(),
            spec: ToolSpec::new(
                name,
                description,
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": { "task": { "type": "string" } },
                    "required": ["task"]
                })),
            ),
        }
    }
}

struct SubAgent<M: AppMessage> {
    agent: Agent<M>,
    spec: ToolSpec,
}

impl<M: AppMessage + Serialize> Tool for SubAgent<M> {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, args: Json, cx: ToolCx) -> impl Future<Output = Result<Output, Error>> + Send {
        let name = self.spec.name.clone();
        let task = args
            .get("task")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidRequest,
                    format!("invalid arguments for `{name}`: `task` must be a string"),
                )
            });
        let agent = self.agent.clone();
        async move {
            // The sub-agent works for the same request: the parent run's context over its own.
            let run = agent
                .run(vec![M::from(Message::user(task?))])
                .inherit(cx.context());
            let mut stream = run.stream();
            while let Some(event) = stream.next().await {
                let event = event?;
                // Serializing an application message can fail; the nested view then skips it.
                if let Ok(data) = serde_json::to_value(&event) {
                    cx.progress(data);
                }
                if let Event::Done(summary) = event {
                    return Ok(Output::text(summary.text()));
                }
            }
            Err(Error::new(
                ErrorKind::Provider,
                format!("sub-agent `{name}` ended without an answer"),
            ))
        }
    }
}
