//! Test doubles: cassette record and replay; scripted `Faux` models and event assertions follow
//! (plan step 2.3).
//!
//! Hides from users: the cassette format, secret redaction, and the transport a replayed model
//! runs on.

#[cfg(profiles)]
mod cassette;
#[cfg(profiles)]
#[cfg_attr(
    not(any(feature = "reqwest", all(test, feature = "openai"))),
    allow(dead_code, reason = "written by recording, which needs `reqwest`")
)]
mod tape;

#[cfg(profiles)]
pub use cassette::Cassette;
