//! Test doubles for applications and provider authors: a scripted model ([`Faux`]), recorded HTTP
//! exchanges ([`Cassette`]), a run's events to assert on ([`Transcript`]), and one tool call outside
//! a run ([`call`]).
//!
//! Hides from users: the stream a scripted reply becomes, the cassette format and secret
//! redaction, the transport a replayed model runs on, and the run event rules a transcript checks.

#[cfg(feature = "core")]
mod call;
#[cfg(profiles)]
mod cassette;
mod faux;
#[cfg(feature = "core")]
mod rules;
mod script;
#[cfg(profiles)]
#[cfg_attr(
    not(any(feature = "reqwest", all(test, feature = "openai"))),
    allow(dead_code, reason = "written by recording, which needs `reqwest`")
)]
mod tape;
#[cfg(feature = "core")]
mod transcript;

#[cfg(feature = "core")]
pub use call::{call, call_with};
#[cfg(profiles)]
pub use cassette::Cassette;
pub use faux::Faux;
#[cfg(feature = "core")]
pub use transcript::Transcript;
