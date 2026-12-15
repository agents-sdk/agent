//! Embeddings: the `Embedder` capability, separate from `Provider` (spec v1, signature only).
//!
//! No protocol implements it in this version. It exists so that adding embeddings never needs a
//! new method on [`Provider`](super::Provider).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use super::{Error, Json, ModelId, Usage};

/// A source of embeddings. Object-safe, like [`Provider`](super::Provider).
///
/// ```
/// use agent::provider::{EmbedFuture, EmbedRequest, Embedder, Embeddings, Usage};
///
/// /// Every text becomes its length.
/// struct Lengths;
///
/// impl Embedder for Lengths {
///     fn embed(&self, req: EmbedRequest) -> EmbedFuture {
///         EmbedFuture::new(async move {
///             let vectors = req.inputs.iter().map(|text| vec![text.len() as f32]).collect();
///             Ok(Embeddings::new(vectors, Usage::default()))
///         })
///     }
/// }
/// ```
pub trait Embedder: Send + Sync + 'static {
    /// Embeds every input, in order. Dropping the future cancels the call.
    fn embed(&self, req: EmbedRequest) -> EmbedFuture;
}

/// What to embed.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct EmbedRequest {
    /// The embedding model.
    pub model: ModelId,
    /// The texts, one vector each.
    pub inputs: Vec<String>,
    /// Vendor-specific options, namespaced by provider, as in [`Request`](super::Request).
    pub provider_options: Json,
}

impl EmbedRequest {
    /// A request to embed `inputs` with `model`.
    #[must_use]
    pub fn new(model: ModelId, inputs: Vec<String>) -> Self {
        Self {
            model,
            inputs,
            provider_options: Json::Object(serde_json::Map::new()),
        }
    }
}

/// The vectors of an [`EmbedRequest`], in input order.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Embeddings {
    /// One vector per input.
    pub vectors: Vec<Vec<f32>>,
    /// What the call used.
    pub usage: Usage,
}

impl Embeddings {
    /// Vectors and usage.
    #[must_use]
    pub fn new(vectors: Vec<Vec<f32>>, usage: Usage) -> Self {
        Self { vectors, usage }
    }
}

/// The future an [`Embedder`] returns. Like [`EventStream`](super::EventStream), it keeps the trait
/// object-safe without `Pin<Box<..>>` in its signature.
#[must_use = "futures do nothing unless awaited"]
pub struct EmbedFuture(Pin<Box<dyn Future<Output = Result<Embeddings, Error>> + Send>>);

impl EmbedFuture {
    /// Wraps the work of one call.
    pub fn new(work: impl Future<Output = Result<Embeddings, Error>> + Send + 'static) -> Self {
        Self(Box::pin(work))
    }
}

impl Future for EmbedFuture {
    type Output = Result<Embeddings, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

impl fmt::Debug for EmbedFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EmbedFuture")
    }
}
