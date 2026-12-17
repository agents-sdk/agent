//! What became of a message sent to a running prompt with `steer`, `interrupt` or `follow_up`.
//!
//! Hides from users: the channel each message carries back to its sender, and how the run reports
//! on it at the points where it commits queued messages or ends.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use super::delivery::{Delivery, Undelivered};
use crate::provider::pipe::{self, Receiver, Sender};

/// A message sent to a running prompt: `.await` it for its [`Delivery`]. Dropping it changes
/// nothing; the message is sent either way.
///
/// ```
/// use agent::core::Delivery;
/// use agent::testing::Faux;
/// use agent::Agent;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let agent = Agent::new(Faux::new().say("hi").model());
/// // No prompt is running: the message joins the conversation for the next one.
/// assert_eq!(agent.steer("use metric units").await, Delivery::Appended);
/// # }
/// ```
pub struct Steering {
    outcome: Receiver<Delivery>,
}

/// Where a run reports a message's [`Delivery`].
pub(crate) type Notify = Sender<Delivery>;

impl Steering {
    /// A handle and the sender the run reports on.
    pub(crate) fn pending() -> (Notify, Self) {
        let (tx, rx) = pipe::pipe();
        (tx, Self { outcome: rx })
    }
}

impl Future for Steering {
    type Output = Delivery;

    /// Cancellation safe: polling only reads the report.
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Delivery> {
        self.outcome.poll_recv(cx).map(|report| {
            // The run went away without reporting: it was dropped.
            report.unwrap_or(Delivery::not_delivered(Undelivered::Aborted))
        })
    }
}

impl fmt::Debug for Steering {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Steering").finish_non_exhaustive()
    }
}
