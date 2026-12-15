//! `Retry`: call again after a failure that happened before any content arrived.

use std::sync::Arc;
#[cfg(feature = "tokio")]
use std::time::Duration;

use super::{Middleware, Next, Opening, forward, opening};
use crate::provider::{ErrorKind, EventStream, Request};

/// Calls again after a failure that happened before any content arrived. Add it with
/// [`Model::retry`](crate::Model::retry).
///
/// Nothing is chosen for the application: how many attempts, how long to wait between them (no
/// wait unless [`backoff`](Self::backoff) is set) and whether the provider's `retry-after` is
/// honored. Which failures count is a fact about them: by default the transient ones
/// (`RateLimited`, `Overloaded`, `Network`, `Timeout`); [`on`](Self::on) changes the set.
///
/// ```
/// use agent::ai::middleware::Retry;
/// use agent::ErrorKind;
///
/// let retry = Retry::attempts(3).on(&[ErrorKind::RateLimited]);
/// # let _ = retry;
/// ```
#[derive(Clone, Debug)]
pub struct Retry {
    attempts: u32,
    on: Arc<[ErrorKind]>,
    #[cfg(feature = "tokio")]
    backoff: Option<Duration>,
    #[cfg(feature = "tokio")]
    honor_retry_after: bool,
}

impl Retry {
    /// At most `attempts` calls in all, the first one included (at least one).
    #[must_use]
    pub fn attempts(attempts: u32) -> Self {
        Self {
            attempts: attempts.max(1),
            on: Arc::from([
                ErrorKind::RateLimited,
                ErrorKind::Overloaded,
                ErrorKind::Network,
                ErrorKind::Timeout,
            ]),
            #[cfg(feature = "tokio")]
            backoff: None,
            #[cfg(feature = "tokio")]
            honor_retry_after: false,
        }
    }

    /// Retries only failures of these kinds.
    #[must_use]
    pub fn on(mut self, kinds: &[ErrorKind]) -> Self {
        self.on = Arc::from(kinds);
        self
    }

    /// Waits `wait` before each new attempt.
    #[cfg(feature = "tokio")]
    #[must_use]
    pub fn backoff(mut self, wait: Duration) -> Self {
        self.backoff = Some(wait);
        self
    }

    /// Waits as long as the provider's `retry-after` says, when it says, instead of the backoff.
    #[cfg(feature = "tokio")]
    #[must_use]
    pub fn honor_retry_after(mut self) -> Self {
        self.honor_retry_after = true;
        self
    }
}

impl Middleware for Retry {
    fn call(&self, request: Request, next: Next) -> EventStream {
        let retry = self.clone();
        EventStream::new(move |tx| async move {
            let mut attempt = 1;
            loop {
                let mut stream = next.run(request.clone());
                match opening(&mut stream).await {
                    Opening::Open(held) => return forward(&tx, held, stream).await,
                    Opening::Failed(err)
                        if attempt < retry.attempts && retry.on.contains(&err.kind()) =>
                    {
                        attempt += 1;
                        #[cfg(feature = "tokio")]
                        {
                            let wait = err
                                .retry_after()
                                .filter(|_| retry.honor_retry_after)
                                .or(retry.backoff);
                            if let Some(wait) = wait {
                                crate::ai::time::sleep(wait).await;
                            }
                        }
                    }
                    Opening::Failed(err) => {
                        let _ = tx.fail(err);
                        return;
                    }
                }
            }
        })
    }
}
