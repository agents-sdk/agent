//! Azure OpenAI: OpenAI's Chat Completions and Responses APIs as Microsoft hosts them.
//!
//! Hides from users: what the hosted service does differently from OpenAI's own endpoint — where
//! the deployment and the API version go, which header carries the key, the reasoning field of the
//! models of other makers it hosts, and the error code that states the HTTP status — behind the
//! same [`StreamEvent`](crate::provider::StreamEvent)s and errors as OpenAI's. The request and
//! reply mapping is the OpenAI cores', given the quirks built here; nothing of it is repeated.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod request;

pub(crate) use request::{Api, Endpoint, KEY_HEADER, chat_quirks, responses_quirks};

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "azure-openai";

#[cfg(test)]
mod replay_tests;
