use std::fmt;
use std::sync::Arc;

#[cfg(feature = "tokio")]
use super::middleware::Timeout;
use super::middleware::cache::Cached;
use super::middleware::{Budget, Cache, Fallback, Layered, Middleware, Retry};
use super::prompt::Prompt;
use super::response::ResponseStream;
use crate::provider::{EventStream, Level, Message, ModelId, ModelInfo, Provider, Request};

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
    /// The catalog's entry for the model, when it came from one.
    catalog: Option<ModelInfo>,
}

impl Model {
    /// A model served by `provider`.
    ///
    /// ```
    /// use agent::Model;
    /// use agent::provider::{EventStream, ModelId, Provider, Request};
    ///
    /// struct Offline;
    /// impl Provider for Offline {
    ///     fn stream(&self, _: Request) -> EventStream {
    ///         EventStream::from_events([])
    ///     }
    /// }
    ///
    /// let model = Model::new(Offline, ModelId::parse("offline/v1")?);
    /// assert_eq!(model.id().provider(), "offline");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn new(provider: impl Provider, id: ModelId) -> Self {
        Self::from_arc(Arc::new(provider), id)
    }

    pub(crate) fn from_arc(provider: Arc<dyn Provider>, id: ModelId) -> Self {
        Self::catalogued(provider, id, None)
    }

    /// A model with what the catalog knows about it.
    pub(crate) fn catalogued(
        provider: Arc<dyn Provider>,
        id: ModelId,
        catalog: Option<ModelInfo>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                provider,
                id,
                catalog,
            }),
        }
    }

    /// The model's ID.
    ///
    /// ```
    /// let model = agent::testing::Faux::new().model();
    /// assert_eq!(model.id().as_str(), "faux/scripted");
    /// ```
    #[must_use]
    pub fn id(&self) -> &ModelId {
        &self.inner.id
    }

    /// What is known about the model: what its provider reports
    /// ([`Provider::model_info`]), otherwise the built-in catalog's entry. `None` when neither
    /// knows it; the model still runs.
    ///
    /// ```
    /// # use agent::Model;
    /// # use agent::provider::{EventStream, ModelId, Provider, Request};
    /// # struct Echo;
    /// # impl Provider for Echo { fn stream(&self, _: Request) -> EventStream { EventStream::from_events([]) } }
    /// let model = Model::new(Echo, ModelId::parse("echo/v1")?);
    /// assert_eq!(model.info(), None);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn info(&self) -> Option<ModelInfo> {
        self.inner
            .provider
            .model_info(&self.inner.id)
            .or_else(|| self.inner.catalog.clone())
    }

    /// The capability level the provider reaches with this model ("spec v1 · L3"), from
    /// [`info`](Self::info). `None`: not rated.
    ///
    /// ```
    /// let model = agent::testing::Faux::new().model();
    /// assert_eq!(model.level(), None); // a test double is not rated
    /// ```
    #[must_use]
    pub fn level(&self) -> Option<Level> {
        self.info().and_then(|info| info.level)
    }

    /// Starts a single call. Await it for the [`Response`](super::Response), or call
    /// [`stream`](Prompt::stream) / [`text_stream`](Prompt::text_stream) to receive it as it is
    /// generated.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let model = Faux::new().say("Ownership moves values.").model();
    /// let reply = model.prompt("Explain ownership").await?;
    /// assert_eq!(reply.text(), "Ownership moves values.");
    /// # Ok(()) }
    /// ```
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
    ///
    /// ```
    /// use agent::ai::middleware;
    /// use agent::provider::Request;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// let model = faux
    ///     .model()
    ///     .with(middleware::from_fn(|req: Request, next| next.run(req.with_temperature(0.0))));
    /// model.prompt("hi").await?;
    /// assert_eq!(faux.requests()[0].temperature, Some(0.0));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn with(self, middleware: impl Middleware) -> Self {
        let provider: Arc<dyn Provider> = Arc::new(Layered {
            inner: Arc::clone(&self.inner.provider),
            middleware: Arc::new(middleware),
        });
        Self::catalogued(provider, self.inner.id.clone(), self.inner.catalog.clone())
    }

    /// Calls again after a failure that happened before any content arrived; see [`Retry`].
    ///
    /// ```
    /// use agent::ai::middleware::Retry;
    /// use agent::testing::Faux;
    /// use agent::{Error, ErrorKind};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let model = Faux::new()
    ///     .fail(Error::new(ErrorKind::Overloaded, "busy"))
    ///     .say("ok")
    ///     .model()
    ///     .retry(Retry::attempts(2));
    /// assert_eq!(model.prompt("hi").await?.text(), "ok");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn retry(self, retry: Retry) -> Self {
        self.with(retry)
    }

    /// Sends a request to `other` when this model fails before any content arrived. Chain it to
    /// try several models in order.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Error, ErrorKind};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let primary = Faux::new().fail(Error::new(ErrorKind::Overloaded, "busy")).model();
    /// let backup = Faux::new().say("from the backup").model();
    /// let model = primary.fallback(backup);
    /// assert_eq!(model.prompt("hi").await?.text(), "from the backup");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn fallback(self, other: Model) -> Self {
        self.with(Fallback(other))
    }

    /// Answers a request seen before from `cache`, and stores what new calls produce.
    ///
    /// ```
    /// use agent::ai::middleware::MemoryCache;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("42");
    /// let model = faux.model().cache(MemoryCache::new());
    /// assert_eq!(model.prompt("answer?").await?.text(), "42");
    /// assert_eq!(model.prompt("answer?").await?.text(), "42"); // from the cache
    /// assert_eq!(faux.requests().len(), 1);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn cache(self, cache: impl Cache) -> Self {
        self.with(Cached(Arc::new(cache)))
    }

    /// Refuses calls once `budget` is spent. Keep a clone of the budget to read what was spent.
    ///
    /// ```
    /// use agent::ErrorKind;
    /// use agent::ai::middleware::Budget;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let budget = Budget::tokens(0); // nothing left: no call starts
    /// let model = Faux::new().say("never sent").model().budget(budget.clone());
    /// let error = model.prompt("hi").await.unwrap_err();
    /// assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
    /// assert_eq!(budget.spent_tokens(), 0);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn budget(self, budget: Budget) -> Self {
        self.with(budget)
    }

    /// Fails a call that takes longer than `timeout` allows; see [`Timeout`].
    ///
    /// ```
    /// use std::time::Duration;
    /// use agent::ai::middleware::Timeout;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let model = Faux::new()
    ///     .say("fast enough")
    ///     .model()
    ///     .timeout(Timeout::new().total(Duration::from_secs(60)));
    /// assert_eq!(model.prompt("hi").await?.text(), "fast enough");
    /// # Ok(()) }
    /// ```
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

    /// The provider's events for a request sent as it is, its model included: the conformance
    /// suite asks for models the provider does not have.
    #[cfg(feature = "conformance")]
    pub(crate) fn raw_events(&self, request: Request) -> EventStream {
        self.inner.provider.stream(request)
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
