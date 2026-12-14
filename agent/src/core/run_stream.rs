//! Channel C3 (`communication.md`): the receiver of a run's events.

use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use super::event::{Event, Outcome, RunFold, Summary};
use crate::provider::pipe::Receiver;
use crate::provider::{Error, ErrorKind};
use futures_core::Stream;

/// The events of a run as they happen.
///
/// Owns the run: dropping the stream cancels it, including model calls and tool calls in flight.
/// [`abort`](Self::abort) cancels it and returns what was produced. An error ends the stream and
/// carries the last assistant message produced so far in [`Error::partial`].
#[must_use = "a run does nothing unless its stream is read"]
pub struct RunStream {
    rx: Receiver<Result<Event, Error>>,
    fold: RunFold,
    ended: bool,
}

impl RunStream {
    pub(crate) fn new(rx: Receiver<Result<Event, Error>>) -> Self {
        Self {
            rx,
            fold: RunFold::default(),
            ended: false,
        }
    }

    /// The next event, or `None` after [`Event::Done`] or an error.
    ///
    /// Cancellation safe.
    pub async fn next(&mut self) -> Option<Result<Event, Error>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }

    fn poll_event(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Event, Error>>> {
        if self.ended {
            return Poll::Ready(None);
        }
        Poll::Ready(match ready!(self.rx.poll_recv(cx)) {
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
        })
    }

    /// What the run has produced so far.
    #[must_use]
    pub fn summary(&self) -> &Summary {
        self.fold.summary()
    }

    /// Cancels the run and returns what it produced, with [`Outcome::Aborted`] (or the final summary,
    /// if the run had already finished).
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

impl Stream for RunStream {
    type Item = Result<Event, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_event(cx)
    }
}

impl fmt::Debug for RunStream {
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
            let _ = tx.send(Ok(Event::Text("so far".into())));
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
