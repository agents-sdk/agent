//! How protocols and providers meet. A profile names a [`Protocol`] from [`PROTOCOLS`]; the protocol
//! reads the profile's quirks into an [`Endpoint`]: the request it sends, how its body becomes
//! events, and how a failure reads. All of it pure: the HTTP shell (`protocols::shell`) runs it over
//! the network, the provider suite runs it over recordings.

use std::fmt::Debug;
use std::time::Duration;

use std::sync::Arc;

use super::Decoder;
use crate::provider::{Error, Json, ModelInfo, Request, Warning};

/// A protocol with one provider's quirks.
pub(crate) trait Endpoint: Debug + Send + Sync {
    /// The provider's name: on errors, events and the `provider_options` it reads.
    fn provider(&self) -> &str;

    /// Where requests go, after the base URL: `/chat/completions`.
    fn path(&self) -> &'static str;

    /// The body of the request this provider is sent. `model` is the model's catalog entry, when
    /// the catalog has one: a protocol whose wire format requires a value the request may leave out
    /// (the Messages API's `max_tokens`) takes the model's own from it, never a number of its own.
    fn request_body(&self, req: &Request, model: Option<&ModelInfo>) -> Result<Json, Error>;

    /// The settings of `req` that `body` does not carry as asked (RFC 0010): sent in the stream
    /// right after `Start`. Pure; reads the request and the body it produced.
    fn warnings(&self, req: &Request, body: &Json) -> Vec<Warning> {
        let _ = (req, body);
        Vec::new()
    }

    /// Headers the protocol sends with every request (an API version), besides the content type
    /// and the key.
    fn headers(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    /// The response header carrying the provider's request ID, if its API sends one: read into
    /// `Meta::request_id` and onto errors.
    fn request_id_header(&self) -> Option<&'static str> {
        None
    }

    /// A fresh decoder of this provider's response body.
    fn decoder(&self) -> Box<dyn Decoder>;

    /// The error a non-success HTTP response stands for; `retry_after` is the response's header.
    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error;
}

/// A protocol that providers can speak through a profile.
pub(crate) struct Protocol {
    /// The name a profile's `protocol` key gives.
    pub(crate) id: &'static str,
    /// Reads the profile's `[quirks]` (`None` when it has none) for the provider `id`. A quirk the
    /// protocol does not know goes into the warnings, or refuses the profile when marked
    /// `required`.
    pub(crate) configure: Configure,
}

/// How a protocol reads a profile's quirks: `(id, quirks, warnings) -> endpoint`.
pub(crate) type Configure =
    fn(&str, Option<toml::Table>, &mut Vec<String>) -> Result<Arc<dyn Endpoint>, Error>;

/// Every protocol that profiles can name. Adding a protocol adds an entry; adding a provider
/// adds none.
pub(crate) const PROTOCOLS: &[Protocol] = &[
    #[cfg(feature = "openai")]
    Protocol {
        id: "openai-chat",
        configure: super::openai_chat::configure,
    },
    #[cfg(feature = "openai")]
    Protocol {
        id: "openai-responses",
        configure: super::openai_responses::configure,
    },
    #[cfg(feature = "anthropic")]
    Protocol {
        id: "anthropic-messages",
        configure: super::anthropic::configure,
    },
    #[cfg(feature = "perplexity")]
    Protocol {
        id: "perplexity-agent",
        configure: super::perplexity::configure,
    },
    #[cfg(feature = "cohere")]
    Protocol {
        id: "cohere-chat",
        configure: super::cohere::configure,
    },
];

/// Every protocol a profile may name, compiled in or not, with the feature that compiles it in:
/// a profile naming one that is left out is refused with the feature to enable. `build.rs` keeps
/// the same list, to compile each provider's suite only with its protocol.
pub(crate) const FEATURES: &[(&str, &str)] = &[
    ("openai-chat", "openai"),
    ("openai-responses", "openai"),
    ("anthropic-messages", "anthropic"),
    ("perplexity-agent", "perplexity"),
    ("cohere-chat", "cohere"),
];

/// The protocol a profile names.
pub(crate) fn find(id: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|protocol| protocol.id == id)
}
