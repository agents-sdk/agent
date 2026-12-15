//! `Run`: one run of an agent, awaited for its summary or streamed for its events.

use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::task::{Context, Poll};

use super::event::Summary;
use super::run_stream::RunStream;
use crate::provider::{Error, Message};

/// One run of an [`Agent`](super::Agent): `.await` it for the [`Summary`], or call
/// [`stream`](Self::stream) for its events.
///
/// Nothing happens until it is awaited or streamed. Dropping it before it finishes cancels the run.
#[must_use = "a run does nothing unless awaited or streamed"]
pub struct Run<M = Message> {
    stream: RunStream<M>,
}

impl<M> Run<M> {
    pub(crate) fn new(stream: RunStream<M>) -> Self {
        Self { stream }
    }

    /// The run's events as they happen.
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
