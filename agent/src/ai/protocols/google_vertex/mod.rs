//! Google Vertex AI: Gemini and Claude in a Google Cloud project. Pure.
//!
//! Hides from users: where a model runs on Vertex AI — the host each location is served from, and
//! the model's place in the URL — and the two things its hosted protocols do otherwise than at
//! their makers': a request to Claude carries the version it speaks, and a failed request is
//! reported in Google's envelope whatever made the model. The bodies and the streams are the Gemini
//! and the Messages cores', given the quirks built here; nothing of them is repeated. The URLs are
//! built here, as values; sending them, and obtaining the token, is the transport's.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod error;
mod request;

pub(crate) use error::status_error;
pub(crate) use request::{
    ANTHROPIC_VERSION, API_KEY_HEADER, AUTH_HEADER, Endpoint, TOKEN_SCOPE, authorization,
    claude_body, claude_quirks, gemini_quirks,
};

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "google-vertex";

#[cfg(test)]
mod replay_tests;
