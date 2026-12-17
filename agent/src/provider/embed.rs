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
///
/// ```
/// use agent::provider::{EmbedRequest, ModelId};
///
/// let req = EmbedRequest::new(
///     ModelId::parse("openai/text-embedding-3-small")?,
///     vec!["hello".into()],
/// );
/// assert_eq!(req.inputs.len(), 1);
/// # Ok::<(), agent::Error>(())
/// ```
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
    ///
    /// ```
    /// use agent::provider::{EmbedRequest, ModelId};
    ///
    /// let req = EmbedRequest::new(
    ///     ModelId::parse("openai/text-embedding-3-small")?,
    ///     vec!["a".into(), "b".into()],
    /// );
    /// assert_eq!(req.model.model(), "text-embedding-3-small");
    /// # Ok::<(), agent::Error>(())
    /// ```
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
///
/// ```
/// use agent::provider::{Embeddings, Usage};
///
/// let result = Embeddings::new(vec![vec![0.1, 0.2], vec![0.3, 0.4]], Usage::new(4, 0));
/// assert_eq!(result.vectors.len(), 2);
/// ```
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
    ///
    /// ```
    /// let result = agent::provider::Embeddings::new(vec![vec![1.0]], Default::default());
    /// assert_eq!(result.vectors[0], [1.0]);
    /// ```
    #[must_use]
    pub fn new(vectors: Vec<Vec<f32>>, usage: Usage) -> Self {
        Self { vectors, usage }
    }
}

/// The future an [`Embedder`] returns. Like [`EventStream`](super::EventStream), it keeps the trait
/// object-safe without `Pin<Box<..>>` in its signature.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use agent::provider::{EmbedFuture, Embeddings, Usage};
///
/// let future = EmbedFuture::new(async { Ok(Embeddings::new(vec![vec![0.5]], Usage::default())) });
/// assert_eq!(future.await?.vectors, [[0.5]]);
/// # Ok(()) }
/// ```
#[must_use = "futures do nothing unless awaited"]
pub struct EmbedFuture(Pin<Box<dyn Future<Output = Result<Embeddings, Error>> + Send>>);

impl EmbedFuture {
    /// Wraps the work of one call.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::{EmbedFuture, Embeddings};
    ///
    /// let future =
    ///     EmbedFuture::new(async { Ok(Embeddings::new(Vec::new(), Default::default())) });
    /// assert!(future.await?.vectors.is_empty());
    /// # Ok(()) }
    /// ```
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
