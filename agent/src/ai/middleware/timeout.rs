//! `Timeout`: fail a call that takes longer than the application allows.

use std::future::Future;
use std::time::Duration;

use super::{Middleware, Next};
use crate::ai::time::{Instant, sleep_until};
use crate::provider::{Error, ErrorKind, EventStream, Request};

/// Fails a call with [`ErrorKind::Timeout`] when a limit passes; what arrived before stays with
/// the error as its partial content. Add it with [`Model::timeout`](crate::Model::timeout).
///
/// No limit is built in: each is set by the application, and any combination may be.
///
/// ```
/// use std::time::Duration;
/// use agent::ai::middleware::Timeout;
///
/// let timeout = Timeout::new()
///     .first_event(Duration::from_secs(30))
///     .idle(Duration::from_secs(60));
/// # let _ = timeout;
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Timeout {
    first_event: Option<Duration>,
    idle: Option<Duration>,
    total: Option<Duration>,
}

impl Timeout {
    /// No limit yet: add them with the methods below.
    ///
    /// ```
    /// use std::time::Duration;
    /// use agent::ai::middleware::Timeout;
    ///
    /// let model = agent::testing::Faux::new()
    ///     .model()
    ///     .timeout(Timeout::new().total(Duration::from_secs(120)));
    /// # let _ = model;
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The longest wait for the call's first event.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// // A provider that has not started answering after 30 s is not going to.
    /// let timeout = agent::ai::middleware::Timeout::new().first_event(Duration::from_secs(30));
    /// # let _ = timeout;
    /// ```
    #[must_use]
    pub fn first_event(mut self, limit: Duration) -> Self {
        self.first_event = Some(limit);
        self
    }

    /// The longest silence between two events.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// // Long answers are fine; a stalled stream is not.
    /// let timeout = agent::ai::middleware::Timeout::new().idle(Duration::from_secs(20));
    /// # let _ = timeout;
    /// ```
    #[must_use]
    pub fn idle(mut self, limit: Duration) -> Self {
        self.idle = Some(limit);
        self
    }

    /// The longest a call may take in all.
    ///
    /// ```
    /// use std::time::Duration;
    /// use agent::ai::middleware::Timeout;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let model = Faux::new()
    ///     .say("in time")
    ///     .model()
    ///     .timeout(Timeout::new().total(Duration::from_secs(10)));
    /// assert_eq!(model.prompt("hi").await?.text(), "in time");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn total(mut self, limit: Duration) -> Self {
        self.total = Some(limit);
        self
    }
}

impl Middleware for Timeout {
    fn call(&self, request: Request, next: Next) -> EventStream {
        let limits = *self;
        let mut stream = next.run(request);
        EventStream::new(move |tx| async move {
            let started = Instant::now();
            let end = limits.total.map(|total| started + total);
            let mut first = true;
            loop {
                let wait = if first {
                    limits.first_event
                } else {
                    limits.idle
                };
                let deadline = [wait.map(|wait| Instant::now() + wait), end]
                    .into_iter()
                    .flatten()
                    .min();
                let item = match deadline {
                    None => stream.next().await,
                    Some(deadline) => {
                        let Some(item) = first_of(stream.next(), sleep_until(deadline)).await
                        else {
                            let what = if Some(deadline) == end {
                                "the call took longer than its total limit"
                            } else if first {
                                "no event arrived within the limit for the first one"
                            } else {
                                "no event arrived within the idle limit"
                            };
                            let _ = tx.fail(Error::new(ErrorKind::Timeout, what));
                            return;
                        };
                        item
                    }
                };
                first = false;
                let sent = match item {
                    Some(Ok(event)) => tx.send(event),
                    Some(Err(err)) => tx.fail(err),
                    None => return,
                };
                if sent.is_err() {
                    return;
                }
            }
        })
    }
}

/// The output of `work`, or `None` if `timer` finishes first. Dropping the loser cancels it.
async fn first_of<T>(work: impl Future<Output = T>, timer: impl Future<Output = ()>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut timer = std::pin::pin!(timer);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(out) = work.as_mut().poll(cx) {
            return std::task::Poll::Ready(Some(out));
        }
        timer.as_mut().poll(cx).map(|()| None)
    })
    .await
}
