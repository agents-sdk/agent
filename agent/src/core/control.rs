//! Channel C4 (`communication.md`): control messages from `Agent` handles to a running run.
//!
//! They travel through an internal pipe (the run's mailbox) and become `Input`s of the state machine,
//! read only at the points the lifecycle defines, so control never races the run. Abort is not a
//! message: it is dropping the run's `RunStream`. Approval is not a message: it is the `approve` hook.

/// A control message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Control<M> {
    /// Injected before the next model call of the current run.
    Steer(M),
    /// Starts another round after the current run would otherwise finish.
    FollowUp(M),
}

impl<M> Control<M> {
    /// The message, when there is no run to deliver it to.
    pub(crate) fn into_message(self) -> M {
        match self {
            Self::Steer(m) | Self::FollowUp(m) => m,
        }
    }
}
