//! The agent runtime.
//!
//! Hides from users: the run state machine, tool scheduling, queues, cancellation, task ownership and
//! event reduction. What users see are the run's channels (`communication.md`): [`RunStream`] and
//! [`Event`] outward (C3), [`ToolCx`] for tools (C5), and — with `Agent`, plan step 1.3 — steering
//! and follow-ups inward (C4).

#![allow(
    dead_code,
    reason = "the drive loop and `Agent` that use these internals arrive in plan step 1.3"
)]

mod control;
mod event;
mod run_stream;
mod tool_cx;

pub use event::{Event, Outcome, Summary};
pub use run_stream::RunStream;
pub use tool_cx::ToolCx;
