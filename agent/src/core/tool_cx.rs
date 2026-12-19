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
///
/// ```
/// use agent::{ToolCx, tool};
///
/// /// Index every file in a directory
/// #[tool]
/// async fn index(dir: String, cx: ToolCx) -> String {
///     let files = ["a.rs", "b.rs"];
///     for (i, file) in files.iter().enumerate() {
///         if cx.is_cancelled() {
///             break;
///         }
///         cx.progress(serde_json::json!({ "done": i, "of": files.len(), "file": file }));
///     }
///     format!("indexed {dir}")
/// }
/// ```
#[derive(Clone)]
pub struct ToolCx {
    call_id: ToolCallId,
    attempt: u32,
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
            attempt: 1,
            progress,
            context,
        }
    }

    pub(crate) fn with_attempt(mut self, attempt: u32) -> Self {
        self.attempt = attempt;
        self
    }

    /// Which run of this call this is: 1, unless a resumed run runs it again after it was cut off
    /// ([`Agent::resume`](super::Agent::resume), for [`Replay::Safe`](super::Replay::Safe) tools).
    /// A tool can look before acting on a later attempt; with [`call_id`](Self::call_id), which
    /// stays the same across attempts, it can build an idempotency key.
    ///
    /// ```
    /// use agent::{ToolCx, tool};
    ///
    /// /// Store a file
    /// #[tool(replay = "safe")]
    /// async fn store(name: String, cx: ToolCx) -> String {
    ///     if cx.attempt() > 1 {
    ///         // A run before this one may have stored it already: look first.
    ///     }
    ///     format!("stored {name} (key {})", cx.call_id().as_str())
    /// }
    /// ```
    #[must_use]
    pub fn attempt(&self) -> u32 {
        self.attempt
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
    ///
    /// ```
    /// use agent::{ToolCx, tool};
    ///
    /// /// Start a long job and return its handle
    /// #[tool]
    /// fn start_job(cx: ToolCx) -> String {
    ///     // The call ID ties the job to the tool call in logs and events.
    ///     format!("job for {}", cx.call_id().as_str())
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let out = agent::testing::call(&StartJobTool, serde_json::json!({})).await?;
    /// assert_eq!(out, agent::Output::text("job for test_call"));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn call_id(&self) -> &ToolCallId {
        &self.call_id
    }

    /// Reports progress as data of the tool's choosing (`"halfway"`, `0.5`, `json!({..})`). Ignored if
    /// the run is gone.
    ///
    /// ```
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, Event, ToolCx, tool};
    /// use serde_json::json;
    ///
    /// /// Download a file
    /// #[tool]
    /// fn download(url: String, cx: ToolCx) -> String {
    ///     cx.progress(0.5);
    ///     cx.progress("almost there");
    ///     format!("downloaded {url}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let faux = Faux::new()
    ///     .call("download", json!({ "url": "https://example.com" }))
    ///     .say("Done.");
    /// let agent = Agent::new(faux.model()).tool(DownloadTool);
    /// let run = Transcript::of(agent.prompt("Get it")).await;
    /// let progress = run.events().iter();
    /// let progress = progress.filter(|e| matches!(e, Event::ToolProgress { .. })).count();
    /// assert_eq!(progress, 2);
    /// # }
    /// ```
    pub fn progress(&self, data: impl Into<Json>) {
        let _ = self.progress.send((self.call_id.clone(), data.into()));
    }

    /// Whether the run was cancelled.
    ///
    /// ```
    /// use agent::{ToolCx, tool};
    ///
    /// /// Count to a large number
    /// #[tool]
    /// fn count(to: u64, cx: ToolCx) -> u64 {
    ///     let mut n = 0;
    ///     while n < to && !cx.is_cancelled() {
    ///         n += 1;
    ///     }
    ///     n
    /// }
    /// ```
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.progress.is_closed()
    }

    /// Completes when the run is cancelled.
    ///
    /// Cancellation safe.
    ///
    /// ```
    /// use agent::{ToolCx, tool};
    ///
    /// /// Wait for a webhook
    /// #[tool]
    /// async fn wait_for_webhook(id: String, cx: ToolCx) -> String {
    ///     let webhook = std::future::pending::<String>(); // e.g. a channel fed by an HTTP server
    ///     // Hand the cancellation on to work the tool does not own.
    ///     tokio::select! {
    ///         body = webhook => body,
    ///         () = cx.cancelled() => format!("stopped waiting for {id}"),
    ///     }
    /// }
    /// ```
    pub async fn cancelled(&self) {
        self.progress.closed().await;
    }
}

impl fmt::Debug for ToolCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCx")
            .field("call_id", &self.call_id)
            .field("attempt", &self.attempt)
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
