//! What became of a queued message: delivered at a turn, appended, or lost with the run. Pure data.

/// What became of a message sent with [`Agent::steer`](super::Agent::steer),
/// [`Agent::interrupt`](super::Agent::interrupt) or [`Agent::follow_up`](super::Agent::follow_up).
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Undelivered {
    /// The run was dropped (aborted) first.
    Aborted,
    /// The run failed first.
    Failed,
}

impl Delivery {
    pub(crate) const fn not_delivered(reason: Undelivered) -> Self {
        Self::NotDelivered { reason }
    }

    /// Whether a model call of the running prompt saw the message.
    #[must_use]
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Delivered { .. })
    }
}

/// A message's place in the run's queues: the run reports its delivery by this number, so the pure
/// core never holds a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Ticket(pub(crate) u64);
