//! Channel C3 (`communication.md`): the receiver of a run's events.

use std::fmt;
use std::future::poll_fn;

use super::event::{Event, Outcome, RunFold, Summary};
use crate::provider::pipe::Receiver;
use crate::provider::{Error, ErrorKind, Message};

/// The events of a run as they happen.
///
/// Owns the run: dropping the stream cancels it, including model calls and tool calls in flight.
/// [`abort`](Self::abort) cancels it and returns what was produced. An error ends the stream and
/// carries the last assistant message produced so far in [`Error::partial`].
///
/// ```
/// use agent::testing::Faux;
/// use agent::{Agent, Event};
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let agent = Agent::new(Faux::new().say("Hello").model());
/// let mut run = agent.prompt("hi").stream();
/// while let Some(event) = run.next().await {
///     match event? {
///         Event::Text(text) => print!("{text}"),
///         Event::Done(summary) => assert_eq!(summary.text(), "Hello"),
///         _ => {}
///     }
/// }
/// # Ok(()) }
/// ```
#[must_use = "a run does nothing unless its stream is read"]
pub struct RunStream<M = Message> {
    rx: Receiver<Result<Event<M>, Error>>,
    fold: RunFold,
    ended: bool,
}

impl<M> RunStream<M> {
    pub(crate) fn new(rx: Receiver<Result<Event<M>, Error>>) -> Self {
        Self {
            rx,
            fold: RunFold::default(),
            ended: false,
        }
    }

    /// The next event, or `None` after [`Event::Done`] or an error.
    ///
    /// Cancellation safe.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Agent, Event};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("Hi").model());
    /// let mut run = agent.prompt("hi").stream();
    /// let mut events = Vec::new();
    /// while let Some(event) = run.next().await {
    ///     events.push(event?);
    /// }
    /// assert!(matches!(events.first(), Some(Event::Committed(_)))); // the prompt
    /// # Ok(()) }
    /// ```
    pub async fn next(&mut self) -> Option<Result<Event<M>, Error>> {
        if self.ended {
            return None;
        }
        let item = poll_fn(|cx| self.rx.poll_recv(cx)).await;
        match item {
            Some(Ok(event)) => {
                self.fold = std::mem::take(&mut self.fold).apply(&event);
                if self.fold.is_done() {
                    self.ended = true;
                }
                Some(Ok(event))
            }
            Some(Err(err)) => {
                self.ended = true;
                Some(Err(self.with_partial(err)))
            }
            None => {
                self.ended = true;
                let err = Error::new(ErrorKind::Provider, "the run ended without a done event");
                Some(Err(self.with_partial(err)))
            }
        }
    }

    /// What the run has produced so far.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("Hi").model());
    /// let mut run = agent.prompt("hi").stream();
    /// assert_eq!(run.summary().turns, 0);
    /// while let Some(event) = run.next().await {
    ///     event?;
    /// }
    /// assert_eq!(run.summary().turns, 1);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn summary(&self) -> &Summary {
        self.fold.summary()
    }

    /// Cancels the run and returns what it produced, with [`Outcome::Aborted`] (or the final summary,
    /// if the run had already finished).
    ///
    /// ```
    /// use agent::core::Outcome;
    /// use agent::testing::Faux;
    /// use agent::Agent;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("A very long essay").model());
    /// let mut run = agent.prompt("Write an essay").stream();
    /// run.next().await; // the prompt is committed
    /// let summary = run.abort(); // the user pressed stop
    /// assert_eq!(summary.outcome, Outcome::Aborted);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn abort(self) -> Summary {
        self.fold.interrupted(Outcome::Aborted)
    }

    /// Reads to the end.
    pub(crate) async fn collect(mut self) -> Result<Summary, Error> {
        while let Some(event) = self.next().await {
            event?;
        }
        Ok(self.fold.summary().clone())
    }

    fn with_partial(&self, err: Error) -> Error {
        let message = &self.fold.summary().message;
        if err.partial().is_some() || message.content.is_empty() {
            err
        } else {
            err.with_partial(message.clone())
        }
    }
}

impl<M> fmt::Debug for RunStream<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunStream")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Usage;
    use crate::provider::pipe;
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    fn stream(items: Vec<Result<Event, Error>>) -> RunStream {
        RunStream::new(pipe::from_items(items))
    }

    #[test]
    fn ends_after_done() {
        let done = Summary {
            turns: 1,
            ..Summary::default()
        };
        let mut s = stream(vec![
            Ok(Event::Text("hi".into())),
            Ok(Event::Done(done.clone())),
            Ok(Event::Text("never".into())),
        ]);
        assert!(block_on(s.next()).is_some());
        assert!(block_on(s.next()).is_some());
        assert!(block_on(s.next()).is_none());
        assert_eq!(
            block_on(stream(vec![Ok(Event::Done(done.clone()))]).collect()).unwrap(),
            done
        );
    }

    #[test]
    fn errors_carry_the_partial_message() {
        let s = stream(vec![
            Ok(Event::Text("partial".into())),
            Err(Error::new(ErrorKind::Network, "reset")),
        ]);
        let err = block_on(s.collect()).unwrap_err();
        assert_eq!(err.partial().unwrap().text(), "partial");
    }

    #[test]
    fn a_run_without_done_is_an_error() {
        let err = block_on(stream(vec![Ok(Event::Text("x".into()))]).collect()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Provider);
    }

    #[test]
    fn abort_returns_the_fold_and_drops_the_run() {
        let (side_tx, side_rx) = std::sync::mpsc::channel();
        let rx = pipe::produced(move |tx| async move {
            let _ = tx.send(Ok(Event::<crate::provider::Message>::Text("so far".into())));
            let _ = tx.send(Ok(Event::TurnDone {
                usage: Usage::new(3, 2),
            }));
            side_tx.send(tx.clone()).unwrap();
            std::future::pending::<()>().await;
        });
        let mut s = RunStream::new(rx);
        block_on(s.next()).unwrap().unwrap();
        block_on(s.next()).unwrap().unwrap();
        let sender = side_rx.recv().unwrap();
        let summary = s.abort();
        assert_eq!(
            (summary.text().as_str(), summary.outcome, summary.turns),
            ("so far", Outcome::Aborted, 1)
        );
        assert!(sender.is_closed(), "the run was not cancelled");
    }
}
