//! Wire protocols. No type or field name defined here leaves this module.

#[cfg(feature = "bedrock")]
pub(crate) mod bedrock;

#[cfg(feature = "openai")]
pub(crate) mod openai_responses;

#[cfg(feature = "openai")]
pub(crate) mod openai_chat;

#[cfg(feature = "anthropic")]
pub(crate) mod anthropic;

#[cfg(feature = "openai")]
pub(crate) mod azure_openai;

#[cfg(feature = "google")]
pub(crate) mod google;

#[cfg(all(feature = "anthropic", feature = "google"))]
pub(crate) mod google_vertex;
