//! Channel C5 (`communication.md`): what a running tool can say to, and learn from, its run.

use std::fmt;

use super::context::RunContext;
use crate::provider::pipe::Sender;
use crate::provider::{Json, ToolCallId};

/// What a tool reports while it runs; the run turns it into `Event::ToolProgress`.
pub(crate) type Progress = (ToolCallId, Json);

/// A tool call's connection to its run. Owned and cheap to clone; add it as a tool parameter only
/// when the tool needs it.
///
/// - [`progress`](Self::progress) reports progress, which the run emits as
///   [`Event::ToolProgress`](super::Event::ToolProgress);
/// - [`is_cancelled`](Self::is_cancelled) / [`cancelled`](Self::cancelled) tell whether the run was
///   dropped. A tool's future is dropped on cancellation anyway; these exist for work the tool hands
///   to threads or processes of its own.
#[derive(Clone)]
pub struct ToolCx {
    call_id: ToolCallId,
    progress: Sender<Progress>,
    context: RunContext,
}

impl ToolCx {
    pub(crate) fn new(
        call_id: ToolCallId,
        progress: Sender<Progress>,
        context: RunContext,
    ) -> Self {
        Self {
            call_id,
            progress,
            context,
        }
    }

    /// The run's [`RunContext`]: the application's values for this run, by type.
    ///
    /// ```
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, ToolCx, tool};
    /// use serde_json::json;
    ///
    /// struct User {
    ///     name: String,
    /// }
    ///
    /// /// Greet the signed-in user
    /// #[tool]
    /// fn greet(cx: ToolCx) -> agent::Result<String> {
    ///     let user = cx.context().require::<User>()?;
    ///     Ok(format!("Hello, {}", user.name))
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let faux = Faux::new().call("greet", json!({})).say("done");
    /// let agent = Agent::new(faux.model()).tool(GreetTool);
    /// let run = agent.prompt("Say hello").context(User { name: "Ada".into() });
    /// let run = Transcript::of(run).await;
    /// assert_eq!(run.tool_results()[0].content_text(), "Hello, Ada");
    /// # }
    /// ```
    #[must_use]
    pub fn context(&self) -> &RunContext {
        &self.context
    }

    /// The ID of this tool call.
    #[must_use]
    pub fn call_id(&self) -> &ToolCallId {
        &self.call_id
    }

    /// Reports progress as data of the tool's choosing (`"halfway"`, `0.5`, `json!({..})`). Ignored if
    /// the run is gone.
    pub fn progress(&self, data: impl Into<Json>) {
        let _ = self.progress.send((self.call_id.clone(), data.into()));
    }

    /// Whether the run was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.progress.is_closed()
    }

    /// Completes when the run is cancelled.
    ///
    /// Cancellation safe.
    pub async fn cancelled(&self) {
        self.progress.closed().await;
    }
}

impl fmt::Debug for ToolCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCx")
            .field("call_id", &self.call_id)
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::pipe;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn progress_reaches_the_run_and_cancellation_reaches_the_tool() {
        let (tx, mut rx) = pipe::pipe();
        let cx = ToolCx::new("call_1".into(), tx.clone(), RunContext::new());
        cx.progress("halfway");
        let mut task_cx = Context::from_waker(Waker::noop());
        match rx.poll_recv(&mut task_cx) {
            Poll::Ready(Some((id, data))) => {
                assert_eq!((id.as_str(), data.as_str()), ("call_1", Some("halfway")));
            }
            other => panic!("{other:?}"),
        }
        assert!(!cx.is_cancelled());
        drop(rx);
        assert!(cx.is_cancelled());
        cx.progress("ignored after cancellation");
    }
}
