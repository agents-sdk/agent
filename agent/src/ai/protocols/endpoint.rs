//! How protocols and providers meet. A profile names a [`Protocol`] from [`PROTOCOLS`]; the protocol
//! reads the profile's quirks into an [`Endpoint`]: the request it sends, how its body becomes
//! events, and how a failure reads. All of it pure: the HTTP shell (`protocols::shell`) runs it over
//! the network, the provider suite runs it over recordings.

use std::fmt::Debug;
use std::time::Duration;

use std::sync::Arc;

use crate::provider::{Error, Json, Request, StreamEvent};

/// A protocol with one provider's quirks.
pub(crate) trait Endpoint: Debug + Send + Sync {
    /// The provider's name: on errors, events and the `provider_options` it reads.
    fn provider(&self) -> &str;

    /// Where requests go, after the base URL: `/chat/completions`.
    fn path(&self) -> &'static str;

    /// The body of the request this provider is sent.
    fn request_body(&self, req: &Request) -> Result<Json, Error>;

    /// A fresh decoder of this provider's response body.
    fn decoder(&self) -> Box<dyn Decoder>;

    /// The error a non-success HTTP response stands for; `retry_after` is the response's header.
    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error;
}

/// Response body bytes in, spec-conformant events out. Pure apart from its own state.
pub(crate) trait Decoder: Send {
    /// Consumes one network chunk.
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<StreamEvent, Error>>;

    /// The body ended.
    fn finish(self: Box<Self>) -> Vec<Result<StreamEvent, Error>>;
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
pub(crate) const PROTOCOLS: &[Protocol] = &[Protocol {
    id: "openai-chat",
    configure: super::openai_chat::configure,
}];

/// The protocol a profile names.
pub(crate) fn find(id: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|protocol| protocol.id == id)
}
