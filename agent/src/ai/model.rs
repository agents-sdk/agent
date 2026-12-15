use std::fmt;
use std::sync::Arc;

#[cfg(feature = "tokio")]
use super::middleware::Timeout;
use super::middleware::cache::Cached;
use super::middleware::{Budget, Cache, Fallback, Layered, Middleware, Retry};
use super::prompt::Prompt;
use super::response::ResponseStream;
use crate::provider::{EventStream, Message, ModelId, Provider, Request};

/// A model to call: a provider plus a model ID. A cheap, cloneable handle.
///
/// Usually created with [`agent::model`](crate::model). `Model::new` wraps any [`Provider`] —
/// a third-party crate, an in-house gateway, or a test double.
///
/// ```
/// use agent::Model;
/// use agent::provider::{EventStream, Meta, ModelId, Provider, Request, StopReason, StreamEvent};
///
/// struct Echo;
/// impl Provider for Echo {
///     fn stream(&self, req: Request) -> EventStream {
///         let text = req.messages.last().map(|m| m.text()).unwrap_or_default();
///         EventStream::from_events([
///             Ok(StreamEvent::TextDelta { index: 0, text }),
///             Ok(StreamEvent::Stop { reason: StopReason::EndTurn, state: None }),
///         ])
///     }
/// }
///
/// # async fn run() -> agent::Result<()> {
/// let model = Model::new(Echo, ModelId::parse("echo/v1")?);
/// let reply = model.prompt("hello").await?;
/// assert_eq!(reply.text(), "hello");
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Model {
    inner: Arc<Inner>,
}

struct Inner {
    provider: Arc<dyn Provider>,
    id: ModelId,
}

impl Model {
    /// A model served by `provider`.
    #[must_use]
    pub fn new(provider: impl Provider, id: ModelId) -> Self {
        Self::from_arc(Arc::new(provider), id)
    }

    pub(crate) fn from_arc(provider: Arc<dyn Provider>, id: ModelId) -> Self {
        Self {
            inner: Arc::new(Inner { provider, id }),
        }
    }

    /// The model's ID.
    #[must_use]
    pub fn id(&self) -> &ModelId {
        &self.inner.id
    }

    /// Starts a single call. Await it for the [`Response`](super::Response), or call
    /// [`stream`](Prompt::stream) / [`text_stream`](Prompt::text_stream) to receive it as it is
    /// generated.
    pub fn prompt(&self, input: impl Into<Message>) -> Prompt {
        Prompt::new(
            self.clone(),
            Request::new(self.inner.id.clone()).with_message(input.into()),
        )
    }

    /// This model with `middleware` around it. The model's type does not change; the middleware
    /// added last sees each request first.
    ///
    /// See [`middleware`](super::middleware) for an example.
    #[must_use]
    pub fn with(self, middleware: impl Middleware) -> Self {
        let provider: Arc<dyn Provider> = Arc::new(Layered {
            inner: Arc::clone(&self.inner.provider),
            middleware: Arc::new(middleware),
        });
        Self::from_arc(provider, self.inner.id.clone())
    }

    /// Calls again after a failure that happened before any content arrived; see [`Retry`].
    #[must_use]
    pub fn retry(self, retry: Retry) -> Self {
        self.with(retry)
    }

    /// Sends a request to `other` when this model fails before any content arrived. Chain it to
    /// try several models in order.
    #[must_use]
    pub fn fallback(self, other: Model) -> Self {
        self.with(Fallback(other))
    }

    /// Answers a request seen before from `cache`, and stores what new calls produce.
    #[must_use]
    pub fn cache(self, cache: impl Cache) -> Self {
        self.with(Cached(Arc::new(cache)))
    }

    /// Refuses calls once `budget` is spent. Keep a clone of the budget to read what was spent.
    #[must_use]
    pub fn budget(self, budget: Budget) -> Self {
        self.with(budget)
    }

    /// Fails a call that takes longer than `timeout` allows; see [`Timeout`].
    #[cfg(feature = "tokio")]
    #[must_use]
    pub fn timeout(self, timeout: Timeout) -> Self {
        self.with(timeout)
    }

    /// Sends a complete request. Used by the agent runtime; the request's model is replaced by this
    /// model's ID.
    pub(crate) fn send(&self, request: Request) -> ResponseStream {
        ResponseStream::new(self.events(request))
    }

    /// The provider's events for a complete request; its model is replaced by this model's ID.
    pub(crate) fn events(&self, mut request: Request) -> EventStream {
        request.model = self.inner.id.clone();
        self.inner.provider.stream(request)
    }
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Model")
            .field(&self.inner.id.as_str())
            .finish()
    }
}
