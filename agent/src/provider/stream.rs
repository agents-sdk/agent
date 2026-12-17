//! Channel C1 (`communication.md`): the events of one model response, from a provider to the
//! library. A thin public face over the internal pipe; no async library appears in a signature, and
//! `futures_core::Stream` is offered as an implementation only.

use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context, Poll};

use super::pipe::{self, Receiver, Sender};
use super::{Error, StreamEvent};

/// The stream of events of one model response.
///
/// Dropping it cancels the response: the producer sees [`EventSender::is_closed`] and stops.
///
/// ```
/// use agent::provider::{EventStream, Meta, StopReason, StreamEvent};
///
/// # futures_executor_stub::block_on(async {
/// let (tx, mut stream) = EventStream::channel();
/// tx.send(StreamEvent::Start { meta: Meta::default() })?;
/// tx.send(StreamEvent::Stop { reason: StopReason::EndTurn, state: None })?;
/// drop(tx);
///
/// let mut n = 0;
/// while let Some(event) = stream.next().await {
///     event?;
///     n += 1;
/// }
/// assert_eq!(n, 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # }).unwrap();
/// # mod futures_executor_stub {
/// #     pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
/// #         let mut f = std::pin::pin!(f);
/// #         let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
/// #         loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } }
/// #     }
/// # }
/// ```
pub struct EventStream {
    rx: Receiver<Result<StreamEvent, Error>>,
}

/// The producing end of an [`EventStream`], used by provider implementations.
///
/// Dropping it ends the stream.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use agent::provider::{EventStream, Meta, StreamEvent};
///
/// let (tx, mut stream) = EventStream::channel();
/// tx.send(StreamEvent::Start { meta: Meta::default() })?;
/// drop(tx); // the stream ends when every sender is gone
/// assert!(stream.next().await.is_some());
/// assert!(stream.next().await.is_none());
/// # Ok(()) }
/// ```
pub struct EventSender {
    tx: Sender<Result<StreamEvent, Error>>,
}

/// Returned by [`EventSender`] when the consumer dropped the stream (the response was cancelled).
///
/// ```
/// use agent::provider::{EventStream, Meta, StreamEvent};
///
/// let (tx, stream) = EventStream::channel();
/// drop(stream); // the consumer cancelled
/// assert!(tx.send(StreamEvent::Start { meta: Meta::default() }).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StreamClosed;

impl fmt::Display for StreamClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("event stream closed by the consumer")
    }
}

impl std::error::Error for StreamClosed {}

impl EventStream {
    /// A stream fed by `produce`, an async function that sends events and returns when it is done.
    ///
    /// The future is polled whenever the consumer polls the stream, so nothing is spawned and any
    /// executor works. Dropping the stream drops the future, which cancels whatever it was waiting
    /// on (typically the HTTP request).
    ///
    /// ```
    /// use agent::provider::{EventStream, Meta, StopReason, StreamEvent};
    ///
    /// let stream = EventStream::new(|tx| async move {
    ///     // In a real provider: send the request, then map each wire event as it arrives.
    ///     let _ = tx.send(StreamEvent::Start { meta: Meta::default() });
    ///     let _ = tx.send(StreamEvent::Stop { reason: StopReason::EndTurn, state: None });
    /// });
    /// # drop(stream);
    /// ```
    #[must_use]
    pub fn new<F, Fut>(produce: F) -> Self
    where
        F: FnOnce(EventSender) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self {
            rx: pipe::produced(|tx| produce(EventSender { tx })),
        }
    }

    /// Creates a connected sender and stream.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::{EventStream, StopReason, StreamEvent};
    ///
    /// let (tx, mut stream) = EventStream::channel();
    /// tx.send(StreamEvent::Stop { reason: StopReason::EndTurn, state: None })?;
    /// drop(tx);
    /// assert!(matches!(stream.next().await, Some(Ok(StreamEvent::Stop { .. }))));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn channel() -> (EventSender, EventStream) {
        let (tx, rx) = pipe::pipe();
        (EventSender { tx }, EventStream { rx })
    }

    /// A stream that yields the given items and then ends. Useful for tests and for providers that
    /// receive the whole response at once.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::{EventStream, Meta, StopReason, StreamEvent};
    ///
    /// let mut stream = EventStream::from_events([
    ///     Ok(StreamEvent::Start { meta: Meta::default() }),
    ///     Ok(StreamEvent::Stop { reason: StopReason::EndTurn, state: None }),
    /// ]);
    /// let mut n = 0;
    /// while let Some(event) = stream.next().await {
    ///     event?;
    ///     n += 1;
    /// }
    /// assert_eq!(n, 2);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn from_events(events: impl IntoIterator<Item = Result<StreamEvent, Error>>) -> Self {
        Self {
            rx: pipe::from_items(events),
        }
    }

    /// The next event, or `None` when the stream has ended.
    ///
    /// Cancellation safe: dropping the returned future loses no event.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::{EventStream, StreamEvent};
    ///
    /// let mut stream = EventStream::from_events([Ok(StreamEvent::Usage(Default::default()))]);
    /// assert!(matches!(stream.next().await, Some(Ok(StreamEvent::Usage(_)))));
    /// assert!(stream.next().await.is_none());
    /// # Ok(()) }
    /// ```
    pub async fn next(&mut self) -> Option<Result<StreamEvent, Error>> {
        poll_fn(|cx| self.rx.poll_recv(cx)).await
    }
}

impl futures_core::Stream for EventStream {
    type Item = Result<StreamEvent, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().rx.poll_recv(cx)
    }
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("queued", &self.rx.queued())
            .field("ended", &self.rx.is_ended())
            .finish_non_exhaustive()
    }
}

impl EventSender {
    /// Sends an event.
    ///
    /// # Errors
    ///
    /// Returns [`StreamClosed`] if the consumer dropped the stream; the producer should stop.
    ///
    /// ```
    /// use agent::provider::{EventStream, Meta, StreamEvent};
    ///
    /// let (tx, _stream) = EventStream::channel();
    /// tx.send(StreamEvent::Start { meta: Meta::default() })?;
    /// # Ok::<(), agent::provider::StreamClosed>(())
    /// ```
    pub fn send(&self, event: StreamEvent) -> Result<(), StreamClosed> {
        self.tx.send(Ok(event)).map_err(|_| StreamClosed)
    }

    /// Sends an error. The stream yields it and the consumer decides whether to continue reading.
    ///
    /// # Errors
    ///
    /// Returns [`StreamClosed`] if the consumer dropped the stream.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::EventStream;
    /// use agent::{Error, ErrorKind};
    ///
    /// let (tx, mut stream) = EventStream::channel();
    /// tx.fail(Error::new(ErrorKind::Network, "connection reset"))?;
    /// drop(tx);
    /// let error = stream.next().await.and_then(Result::err).map(|e| e.kind());
    /// assert_eq!(error, Some(ErrorKind::Network));
    /// # Ok(()) }
    /// ```
    pub fn fail(&self, error: Error) -> Result<(), StreamClosed> {
        self.tx.send(Err(error)).map_err(|_| StreamClosed)
    }

    /// Whether the consumer dropped the stream.
    ///
    /// ```
    /// use agent::provider::EventStream;
    ///
    /// let (tx, stream) = EventStream::channel();
    /// assert!(!tx.is_closed());
    /// drop(stream);
    /// assert!(tx.is_closed()); // stop reading from the vendor
    /// ```
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// Completes when the consumer drops the stream. Use it to stop a producer that is waiting on
    /// the network.
    ///
    /// Cancellation safe.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use agent::provider::EventStream;
    ///
    /// let (tx, stream) = EventStream::channel();
    /// drop(stream);
    /// tx.closed().await; // returns at once: nobody is listening
    /// # Ok(()) }
    /// ```
    pub async fn closed(&self) {
        self.tx.closed().await;
    }
}

impl fmt::Debug for EventSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventSender")
            .field("closed", &self.is_closed())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ErrorKind, Meta};
    use std::task::Waker;

    fn start() -> StreamEvent {
        StreamEvent::Start {
            meta: Meta::default(),
        }
    }

    fn poll(stream: &mut EventStream) -> Poll<Option<Result<StreamEvent, Error>>> {
        stream.rx.poll_recv(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn channel_delivers_in_order_then_ends_when_the_sender_drops() {
        let (tx, mut stream) = EventStream::channel();
        assert!(poll(&mut stream).is_pending());
        tx.send(start()).unwrap();
        tx.fail(Error::new(ErrorKind::Network, "reset")).unwrap();
        drop(tx);
        assert!(matches!(
            poll(&mut stream),
            Poll::Ready(Some(Ok(StreamEvent::Start { .. })))
        ));
        assert!(matches!(poll(&mut stream), Poll::Ready(Some(Err(_)))));
        assert!(matches!(poll(&mut stream), Poll::Ready(None)));
    }

    #[test]
    fn dropping_the_stream_cancels_the_producer() {
        let (side_tx, side_rx) = std::sync::mpsc::channel();
        let mut stream = EventStream::new(move |tx| async move {
            let _ = tx.send(start());
            side_tx.send(()).unwrap();
            tx.closed().await;
        });
        assert!(matches!(poll(&mut stream), Poll::Ready(Some(Ok(_)))));
        side_rx.recv().unwrap();
        drop(stream);
    }

    #[test]
    fn from_events_yields_all_then_ends() {
        let mut stream = EventStream::from_events([Ok(start())]);
        assert!(matches!(poll(&mut stream), Poll::Ready(Some(Ok(_)))));
        assert!(matches!(poll(&mut stream), Poll::Ready(None)));
    }

    #[test]
    fn sender_sees_the_consumer_go_away() {
        let (tx, stream) = EventStream::channel();
        drop(stream);
        assert!(tx.is_closed());
        assert_eq!(tx.send(start()), Err(StreamClosed));
    }
}
