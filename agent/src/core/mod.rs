//! The agent runtime.
//!
//! Hides from users: the run state machine, tool scheduling, queues, cancellation, task ownership and
//! event reduction. What users see are the run's channels (`communication.md`): [`RunStream`] and
//! [`Event`] outward (C3), [`ToolCx`] for tools (C5), and [`Agent::steer`] / [`Agent::follow_up`]
//! inward (C4). The lifecycle is specified in `docs/design/runtime.md`; the traits users implement
//! ([`Tool`], [`ToolSet`], [`Hooks`], [`AppMessage`]) in `docs/design/extension-points.md`.

mod agent;
mod approval;
mod context;
mod control;
mod delivery;
mod drive;
mod event;
mod history;
mod hooks;
mod journal;
mod layers;
mod message;
mod observe;
mod prepare;
mod resume;
mod run;
mod run_stream;
mod snapshot;
mod steering;
mod step;
mod sub_agent;
mod tool_cx;
mod tools;
mod turn;
mod wire;

pub use agent::Agent;
pub use approval::Approval;
pub use context::RunContext;
pub use delivery::{Delivery, Undelivered};
pub use event::{Event, ModelCall, Outcome, Summary};
pub use history::turns;
pub use hooks::Hooks;
pub use journal::{Checkpoint, Entry};
pub use message::AppMessage;
pub use prepare::{Prepared, Upcoming};
pub use run::{Run, RunFuture};
pub use run_stream::RunStream;
pub use snapshot::Snapshot;
pub use steering::Steering;
pub use tool_cx::ToolCx;
pub use tools::{Output, Replay, Tool, ToolSet, Tools, tool};
pub use turn::{Decision, Turn};
