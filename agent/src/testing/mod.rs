//! Test doubles: cassette record and replay; scripted `Faux` models and event assertions follow
//! (plan step 2.3).
//!
//! Hides from users: the cassette format, secret redaction, and the transport a replayed model
//! runs on.

#[cfg(feature = "openai")]
mod cassette;
#[cfg(feature = "openai")]
#[cfg_attr(
    not(any(feature = "reqwest", test)),
    allow(dead_code, reason = "written by recording, which needs `reqwest`")
)]
mod tape;

#[cfg(feature = "openai")]
pub use cassette::Cassette;
