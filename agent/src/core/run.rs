//! `Run`: one run of an agent, awaited for its summary or streamed for its events.

use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::task::{Context, Poll};

use std::sync::{Arc, Mutex, PoisonError};

use super::context::RunContext;
use super::event::Summary;
use super::run_stream::RunStream;
use crate::provider::{Error, Message};

/// One run of an [`Agent`](super::Agent): `.await` it for the [`Summary`], or call
/// [`stream`](Self::stream) for its events.
///
/// Nothing happens until it is awaited or streamed. Dropping it before it finishes cancels the run.
///
/// ```
/// use agent::testing::Faux;
/// use agent::{Agent, Event};
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let agent = Agent::new(Faux::new().say("Hi").say("Hello").model());
///
/// let summary = agent.prompt("hello").await?; // all at once
/// assert_eq!(summary.text(), "Hi");
///
/// let mut run = agent.prompt("again").stream(); // event by event
/// while let Some(event) = run.next().await {
///     if let Event::Text(text) = event? {
///         print!("{text}");
///     }
/// }
/// # Ok(()) }
/// ```
#[must_use = "a run does nothing unless awaited or streamed"]
pub struct Run<M = Message> {
    stream: RunStream<M>,
    /// Where `context` adds values before the run starts; `None` for a run that failed to start.
    slot: Option<ContextSlot>,
}

/// The run's context until it is first polled.
pub(crate) type ContextSlot = Arc<Mutex<RunContext>>;

impl<M> Run<M> {
    pub(crate) fn new(stream: RunStream<M>) -> Self {
        Self { stream, slot: None }
    }

    pub(crate) fn with_slot(mut self, slot: ContextSlot) -> Self {
        self.slot = Some(slot);
        self
    }

    /// Adds every value of `context`, replacing values of the same types: how a sub-agent gets the
    /// context of the run that called it.
    pub(crate) fn inherit(self, context: &RunContext) -> Self {
        if let Some(slot) = &self.slot {
            let mut current = slot.lock().unwrap_or_else(PoisonError::into_inner);
            *current = current.merged(context);
        }
        self
    }

    /// Adds `value` to this run's [`RunContext`], replacing a value of the same type, the agent's
    /// included. Tools read it through [`ToolCx::context`](super::ToolCx::context); hooks receive
    /// it. A run takes its context when it starts, so values are added before it is awaited or
    /// streamed.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::core::Upcoming;
    /// use agent::testing::Faux;
    ///
    /// struct Tenant(&'static str);
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("ok").model()).prepare(|upcoming: Upcoming| async move {
    ///     assert_eq!(upcoming.context.get::<Tenant>().map(|t| t.0), Some("acme"));
    ///     None
    /// });
    /// agent.prompt("hi").context(Tenant("acme")).await?;
    /// # Ok(()) }
    /// ```
    pub fn context<T: Send + Sync + 'static>(self, value: T) -> Self {
        if let Some(slot) = &self.slot {
            let mut context = slot.lock().unwrap_or_else(PoisonError::into_inner);
            *context = std::mem::take(&mut *context).with(value);
        }
        self
    }

    /// The run's events as they happen.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Agent, Event};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("Hi").model());
    /// let mut run = agent.prompt("hello").stream();
    /// let mut last = None;
    /// while let Some(event) = run.next().await {
    ///     last = Some(event?);
    /// }
    /// assert!(matches!(last, Some(Event::Done(_)))); // always the last event
    /// # Ok(()) }
    /// ```
    pub fn stream(self) -> RunStream<M> {
        self.stream
    }
}

impl<M> fmt::Debug for Run<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Run")
    }
}

impl<M: Send + 'static> IntoFuture for Run<M> {
    type Output = Result<Summary, Error>;
    type IntoFuture = RunFuture;

    fn into_future(self) -> RunFuture {
        RunFuture(Box::pin(self.stream.collect()))
    }
}

/// The future of an awaited [`Run`]. Dropping it cancels the run.
///
/// ```
/// use std::future::IntoFuture;
/// use agent::Agent;
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// // `.await` on a run goes through `RunFuture`; it can be stored and awaited later.
/// let agent = Agent::new(Faux::new().say("later").model());
/// let pending = agent.prompt("hi").into_future();
/// assert_eq!(pending.await?.text(), "later");
/// # Ok(()) }
/// ```
#[must_use = "futures do nothing unless awaited"]
pub struct RunFuture(Pin<Box<dyn Future<Output = Result<Summary, Error>> + Send>>);

impl Future for RunFuture {
    type Output = Result<Summary, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

impl fmt::Debug for RunFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunFuture")
    }
}
