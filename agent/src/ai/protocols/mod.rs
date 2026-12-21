//! Wire protocols. No type or field name defined here leaves this module.
//!
//! A protocol is Rust code; a provider that speaks one is data (`agent/providers/<id>/`). The two
//! meet in `PROTOCOLS`: a profile names its protocol, and the protocol reads the profile's
//! `[quirks]` into an `Endpoint`. Adding a provider touches nothing here; adding a protocol adds
//! one entry to the table.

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

#[cfg(feature = "perplexity")]
pub(crate) mod perplexity;

#[cfg(feature = "cohere")]
pub(crate) mod cohere;

// The protocols that providers can speak through a profile (`cfg(profiles)`: `openai`, `anthropic`
// `perplexity` or `cohere`). Without `reqwest` nothing resolves a model ID yet, so the table is read
// by the tests alone.
#[cfg(profiles)]
#[cfg_attr(
    not(all(feature = "openai", feature = "reqwest")),
    allow(
        dead_code,
        reason = "read by `agent::model`, which needs `reqwest`; only `openai-chat` has quirks of its own yet"
    )
)]
pub(crate) mod quirk;

#[cfg(profiles)]
#[cfg_attr(
    not(feature = "reqwest"),
    allow(dead_code, reason = "read by `agent::model`, which needs `reqwest`")
)]
mod endpoint;

#[cfg(profiles)]
pub(crate) use endpoint::{Endpoint, Envelope, FEATURES, PROTOCOLS, find};

// The decoder every protocol shares; a protocol writes only its `Mapper`.
#[cfg(any(
    feature = "openai",
    feature = "anthropic",
    feature = "google",
    feature = "bedrock",
    feature = "perplexity",
    feature = "cohere"
))]
#[cfg_attr(
    not(all(profiles, any(feature = "reqwest", feature = "testing"))),
    allow(
        dead_code,
        reason = "driven by the HTTP shell, which needs a profile protocol and `reqwest` or `testing`"
    )
)]
pub(crate) mod pipeline;

#[cfg(profiles)]
pub(crate) use pipeline::Decoder;

#[cfg(all(profiles, any(feature = "reqwest", feature = "testing")))]
pub(crate) mod shell;

#[cfg(all(test, feature = "openai", feature = "anthropic"))]
mod conversion_tests;
