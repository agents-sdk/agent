//! The agent runtime.
//!
//! Hides from users: the run state machine, tool scheduling, queues, cancellation, task ownership and
//! event reduction. What users see are the run's channels (`communication.md`): [`RunStream`] and
//! [`Event`] outward (C3), [`ToolCx`] for tools (C5), and [`Agent::steer`] / [`Agent::follow_up`]
//! inward (C4). The lifecycle is specified in `docs/design/runtime.md`.

mod agent;
mod approval;
mod control;
mod drive;
mod event;
mod message;
mod run_stream;
mod step;
mod tool;
mod tool_cx;

pub use agent::{Agent, Run, RunFuture};
pub use approval::Approval;
pub use event::{Event, Outcome, Summary};
pub use message::AppMessage;
pub use run_stream::RunStream;
pub use tool::{Output, Tool};
pub use tool_cx::ToolCx;
