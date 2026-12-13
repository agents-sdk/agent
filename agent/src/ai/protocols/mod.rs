//! Wire protocols. No type or field name defined here leaves this module.

// Only Messages uses the shared decoder so far; Chat Completions carries its own until it moves.
#[cfg(feature = "anthropic")]
mod decoder;
#[cfg(any(feature = "openai", feature = "anthropic"))]
mod json;

#[cfg(feature = "openai")]
pub(crate) mod openai_chat;

#[cfg(feature = "anthropic")]
pub(crate) mod anthropic;
