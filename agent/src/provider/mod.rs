//! Provider spec v1: the types shared by every provider, framework and gateway.
//!
//! This module hides nothing from users on purpose: it *is* the contract. It is kept as small as
//! possible and evolves more conservatively than the rest of the crate — additions only, each through
//! an RFC. The semantics (event order, usage accounting, abort behavior) are described on each type
//! and defined executably by the conformance suite released under [`SPEC_VERSION`].
//!
//! See `docs/design/protocol-v1.md`.

mod embed;
mod error;
mod event;
mod ids;
mod message;
mod model;
#[cfg_attr(
    not(feature = "conformance"),
    allow(dead_code, reason = "read by the conformance suite and the tests")
)]
pub(crate) mod order;
pub(crate) mod pipe;
mod request;
mod settings;
mod stream;
pub(crate) mod wire;

pub use embed::{EmbedFuture, EmbedRequest, Embedder, Embeddings};
pub use error::{Error, ErrorKind};
pub use event::{StopReason, StreamEvent, TransportInfo, Usage, Warning};
pub use ids::{ModelId, ToolCallId};
pub use message::{
    Annotation, Content, Executor, Media, MediaSource, Message, Meta, ProviderState, Reasoning,
    Role, Text, ToolCall, ToolResult, Unknown,
};
pub use model::{Level, ModelInfo, Provider};
pub use request::{JsonSchema, Request, ToolSpec};
pub use settings::{Effort, ToolChoice};
pub use stream::{EventSender, EventStream, StreamClosed};

/// A JSON value. The only JSON type that appears in public signatures.
///
/// ```
/// use agent::provider::Json;
///
/// let args: Json = serde_json::json!({ "city": "Paris" });
/// assert_eq!(args["city"], "Paris");
/// ```
pub type Json = serde_json::Value;

/// Version of the protocol spec implemented by this module.
/// The conformance suite is released under the same number.
///
/// ```
/// // Written into wire data so readers know which spec it follows.
/// assert_eq!(agent::provider::SPEC_VERSION, 1);
/// ```
pub const SPEC_VERSION: u32 = 1;
