//! Anthropic Messages API.
//!
//! Hides from users: the Messages wire format — block types, stream events, thinking signatures,
//! cache accounting and error types — behind the same
//! [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation happens
//! here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP shell
//! only feeds body bytes to [`decoder`] and forwards what comes out.

#![allow(
    dead_code,
    unused_imports,
    reason = "the pure core has no HTTP shell until the transport is public"
)]

mod error;
mod request;
mod response;

#[cfg(test)]
mod replay_tests;

pub(crate) use error::{status_error, stream_error};
pub(crate) use request::request_body;

use super::decoder::StreamDecoder;
use response::ResponseMapper;

/// The `provider_options` namespace, and the provider in message metadata.
pub(crate) const PROVIDER: &str = "anthropic";

/// Decodes a Messages stream: response body bytes → spec-conformant events.
pub(crate) type MessagesDecoder = StreamDecoder<ResponseMapper>;

/// A decoder for a new stream.
pub(crate) fn decoder() -> MessagesDecoder {
    StreamDecoder::new(ResponseMapper::new())
}
