//! Channel C6 (`communication.md`): middleware around a model.
//!
//! A middleware receives the request and a [`Next`]; `next.run(request)` returns the downstream
//! [`EventStream`], already normalized to spec ordering. The middleware returns an `EventStream` of its
//! own: the downstream one, a transformed one, or one from [`EventStream::new`] when it needs to wait,
//! retry or call something else first. Adding middleware never changes the [`Model`](super::Model)
//! type.
//!
//! ```
//! use agent::ai::middleware;
//! use agent::provider::{EventStream, Meta, ModelId, Provider, Request, StopReason, StreamEvent};
//! use agent::Model;
//!
//! # struct Echo;
//! # impl Provider for Echo {
//! #     fn stream(&self, req: Request) -> EventStream {
//! #         let text = req.system.clone().unwrap_or_default();
//! #         EventStream::from_events([
//! #             Ok(StreamEvent::TextDelta { index: 0, text }),
//! #             Ok(StreamEvent::Stop { reason: StopReason::EndTurn, state: None }),
//! #         ])
//! #     }
//! # }
//! # fn main() -> Result<(), agent::Error> {
//! // Every request gets a house style, whatever the caller sent.
//! let model = Model::new(Echo, ModelId::parse("echo/v1")?)
//!     .with(middleware::from_fn(|req: Request, next| next.run(req.with_system("Be concise."))));
//! # let reply = block_on(model.prompt("hi"))?;
//! # assert_eq!(reply.text(), "Be concise.");
//! # Ok(())
//! # }
//! # fn block_on<F: std::future::IntoFuture>(f: F) -> F::Output {
//! #     let mut f = std::pin::pin!(f.into_future());
//! #     let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
//! #     loop { if let std::task::Poll::Ready(v) = std::future::Future::poll(f.as_mut(), &mut cx) { return v; } }
//! # }
//! ```

mod budget;
pub(crate) mod cache;
mod defaults;
mod fallback;
mod retry;
mod think_tags;
#[cfg(feature = "tokio")]
mod timeout;

pub use budget::Budget;
pub use cache::{Cache, MemoryCache};
pub use defaults::{Defaults, defaults};
pub use retry::Retry;
pub use think_tags::{ThinkTags, think_tags};
#[cfg(feature = "tokio")]
pub use timeout::Timeout;

pub(crate) use fallback::Fallback;

use std::fmt;
use std::sync::Arc;

use super::normalize::Normalizer;
use crate::provider::{
    Error, EventSender, EventStream, ModelId, ModelInfo, Provider, Request, StreamEvent,
};

/// Code that runs around every call of a model: rewriting requests, retrying, falling back, caching,
/// enforcing a budget, observing.
///
/// Each [`Model::with`](super::Model::with) wraps the model built so far, so the middleware added last
/// sees the request first.
///
/// ```
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// use agent::ai::middleware::{Middleware, Next};
/// use agent::provider::{EventStream, Request};
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// /// Counts the calls made through a model.
/// #[derive(Clone, Default)]
/// struct Counter(Arc<AtomicUsize>);
///
/// impl Middleware for Counter {
///     fn call(&self, request: Request, next: Next) -> EventStream {
///         self.0.fetch_add(1, Ordering::Relaxed);
///         next.run(request)
///     }
/// }
///
/// let counter = Counter::default();
/// let model = Faux::new().say("a").say("b").model().with(counter.clone());
/// model.prompt("1").await?;
/// model.prompt("2").await?;
/// assert_eq!(counter.0.load(Ordering::Relaxed), 2);
/// # Ok(()) }
/// ```
pub trait Middleware: Send + Sync + 'static {
    /// Handles one call. `next.run(request)` continues down the chain; it may be called zero, one
    /// or several times (a cache hit calls it zero times, a retry several).
    fn call(&self, request: Request, next: Next) -> EventStream;
}

/// The rest of the chain below a middleware.
///
/// ```
/// use agent::ai::middleware::{self, Next};
/// use agent::provider::Request;
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// // A cache hit would not call `next` at all; this middleware always does, once.
/// let model = Faux::new().say("ok").model().with(middleware::from_fn(|req: Request, next: Next| {
///     next.run(req.with_system("House style"))
/// }));
/// assert_eq!(model.prompt("hi").await?.text(), "ok");
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Next {
    provider: Arc<dyn Provider>,
}

impl Next {
    /// Sends the request down the chain and returns its events, normalized to spec ordering.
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
    ///     .with(middleware::from_fn(|req: Request, next| next.run(req.with_stop("END"))));
    /// model.prompt("hi").await?;
    /// assert_eq!(faux.requests()[0].stop, ["END"]);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn run(&self, request: Request) -> EventStream {
        normalized(self.provider.stream(request))
    }
}

impl fmt::Debug for Next {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Next")
    }
}

/// A middleware from a closure.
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
///     .with(middleware::from_fn(|req: Request, next| next.run(req.with_max_output_tokens(512))));
/// model.prompt("hi").await?;
/// assert_eq!(faux.requests()[0].max_output_tokens, Some(512));
/// # Ok(()) }
/// ```
pub fn from_fn<F>(f: F) -> impl Middleware
where
    F: Fn(Request, Next) -> EventStream + Send + Sync + 'static,
{
    FromFn(f)
}

struct FromFn<F>(F);

impl<F> Middleware for FromFn<F>
where
    F: Fn(Request, Next) -> EventStream + Send + Sync + 'static,
{
    fn call(&self, request: Request, next: Next) -> EventStream {
        (self.0)(request, next)
    }
}

/// A provider with one middleware in front of it.
pub(crate) struct Layered {
    pub(crate) inner: Arc<dyn Provider>,
    pub(crate) middleware: Arc<dyn Middleware>,
}

impl Provider for Layered {
    fn stream(&self, request: Request) -> EventStream {
        self.middleware.call(
            request,
            Next {
                provider: Arc::clone(&self.inner),
            },
        )
    }

    // Middleware changes how a model is called, not what the model is.
    fn model_info(&self, model: &ModelId) -> Option<ModelInfo> {
        self.inner.model_info(model)
    }
}

/// What a call produced before it either reached content or ended.
enum Opening {
    /// Content arrived, or the call ended cleanly: these events came first; the rest follows in the
    /// stream.
    Open(Vec<StreamEvent>),
    /// The call failed before any content: nothing of it reached the caller, so it can be made
    /// again.
    Failed(Error),
}

/// Reads `stream` until its first content (`TextDelta`, `ReasoningDelta`, `ToolCallStart`) or its
/// end. Up to that point a failed call can be replaced by another one; after it, it cannot.
async fn opening(stream: &mut EventStream) -> Opening {
    let mut held = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(event) => {
                let content = matches!(
                    event,
                    StreamEvent::TextDelta { .. }
                        | StreamEvent::ReasoningDelta { .. }
                        | StreamEvent::ToolCallStart { .. }
                );
                held.push(event);
                if content {
                    return Opening::Open(held);
                }
            }
            Err(err) => return Opening::Failed(err),
        }
    }
    Opening::Open(held)
}

/// Sends `held`, then everything left in `stream`. Stops when the receiver is gone.
async fn forward(tx: &EventSender, held: Vec<StreamEvent>, mut stream: EventStream) {
    for event in held {
        if tx.send(event).is_err() {
            return;
        }
    }
    while let Some(item) = stream.next().await {
        let sent = match item {
            Ok(event) => tx.send(event),
            Err(err) => tx.fail(err),
        };
        if sent.is_err() {
            return;
        }
    }
}

/// `stream` passed through the normalizer. Normalizing is idempotent, so applying it again at the
/// model layer changes nothing.
fn normalized(mut stream: EventStream) -> EventStream {
    EventStream::new(|tx| async move {
        let mut normalizer = Normalizer::new();
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => {
                    let (next, out) = normalizer.apply(event);
                    normalizer = next;
                    for event in out {
                        if tx.send(event).is_err() {
                            return;
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.fail(err);
                    return;
                }
            }
        }
    })
}
