//! Channel C4 (`communication.md`): control messages from `Agent` handles to a running run.
//!
//! They travel through an internal pipe (the run's mailbox) and become `Input`s of the state machine,
//! read only at the points the lifecycle defines, so control never races the run. Abort is not a
//! message: it is dropping the run's `RunStream`. Approval is not a message: it is the `approve` hook.

use super::steering::Notify;

/// How a message joins the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Before the next model call, after the current turn's tools.
    Steer,
    /// As `Steer`, and the model call in flight is made again with it if it has produced nothing.
    Interrupt,
    /// When the prompt would complete.
    FollowUp,
}

/// One message for a running prompt, and where to report what became of it.
#[derive(Clone)]
pub(crate) struct Control<M> {
    pub(crate) kind: Kind,
    pub(crate) message: M,
    pub(crate) notify: Notify,
}
