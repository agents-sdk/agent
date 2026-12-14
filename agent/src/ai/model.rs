use std::fmt;
use std::sync::Arc;

use super::middleware::{Layered, Middleware};
use super::prompt::Prompt;
use super::response::ResponseStream;
use crate::provider::{Message, ModelId, Provider, Request};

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

    /// Streams an explicit request through this model and its middleware.
    ///
    /// The model handle supplies the model ID before middleware runs. The returned stream
    /// normalizes provider events for callers that own their conversation or run loop.
    ///
    /// ```
    /// # use agent::{Model, Result};
    /// use agent::provider::Request;
    ///
    /// # async fn demo(model: Model) -> Result<()> {
    /// let request = Request::new(model.id().clone()).with_message(agent::Message::user("Hello"));
    /// let mut events = model.stream(request);
    /// while let Some(event) = events.next().await {
    ///     let _ = event?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn stream(&self, mut request: Request) -> ResponseStream {
        request.model = self.inner.id.clone();
        ResponseStream::new(self.inner.provider.stream(request))
    }
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Model")
            .field(&self.inner.id.as_str())
            .finish()
    }
}
