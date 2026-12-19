//! What became of a queued message: delivered at a turn, appended, or lost with the run. Pure data.

/// What became of a message sent with [`Agent::steer`](super::Agent::steer),
/// [`Agent::interrupt`](super::Agent::interrupt) or [`Agent::follow_up`](super::Agent::follow_up).
///
/// ```
/// use agent::core::Delivery;
/// use agent::testing::Faux;
/// use agent::Agent;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let agent = Agent::new(Faux::new().model());
/// match agent.steer("use metric units").await {
///     Delivery::Delivered { turn } => println!("model call {turn} saw it"),
///     Delivery::Appended => println!("waiting for the next prompt"),
///     Delivery::NotDelivered { reason } => println!("lost: {reason:?}"),
///     _ => {}
/// }
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Delivery {
    /// Committed to the running prompt's history; model call `turn` is the first to see it.
    Delivered {
        /// The turn whose model call first sees the message.
        turn: u32,
    },
    /// Appended to the conversation without a model call seeing it: no prompt was running, or the
    /// prompt ended first (completed, stopped, terminated, or at its turn limit). The next prompt
    /// sees it.
    Appended,
    /// Lost with the run: it was aborted or failed before the message was committed.
    NotDelivered {
        /// Why the message never reached the history.
        reason: Undelivered,
    },
}

/// Why a message sent to a running prompt never reached the history.
///
/// ```
/// use agent::core::{Delivery, Undelivered};
///
/// fn should_resend(delivery: Delivery) -> bool {
///     // A failed run lost the message; send it again to the next one.
///     matches!(delivery, Delivery::NotDelivered { reason: Undelivered::Failed })
/// }
/// assert!(!should_resend(Delivery::Appended));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Undelivered {
    /// The run was dropped (aborted) first.
    Aborted,
    /// The run failed first.
    Failed,
    /// The run suspended first ([`Outcome::Suspended`](super::Outcome::Suspended)): its turn is
    /// open, so nothing may be added to the history before it ends. Send it again after resuming.
    Suspended,
}

impl Delivery {
    pub(crate) const fn not_delivered(reason: Undelivered) -> Self {
        Self::NotDelivered { reason }
    }

    /// Whether a model call of the running prompt saw the message.
    ///
    /// ```
    /// use agent::core::Delivery;
    ///
    /// assert!(Delivery::Delivered { turn: 2 }.is_delivered());
    /// assert!(!Delivery::Appended.is_delivered());
    /// ```
    #[must_use]
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Delivered { .. })
    }
}

/// A message's place in the run's queues: the run reports its delivery by this number, so the pure
/// core never holds a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ticket(pub(crate) u64);
