//! A tiny runtime-agnostic channel. Our own type so that no async library appears in a public
//! signature; `futures_core::Stream` is offered as an implementation only.

use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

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
    shared: Arc<Shared>,
}

/// The producing end of an [`EventStream`], used by provider implementations.
///
/// Dropping it ends the stream.
pub struct EventSender {
    shared: Arc<Shared>,
}

/// Returned by [`EventSender`] when the consumer dropped the stream (the response was cancelled).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StreamClosed;

impl fmt::Display for StreamClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("event stream closed by the consumer")
    }
}

impl std::error::Error for StreamClosed {}

struct Shared {
    state: Mutex<State>,
}

struct State {
    queue: VecDeque<Result<StreamEvent, Error>>,
    sender_alive: bool,
    receiver_alive: bool,
    receiver_waker: Option<Waker>,
    sender_waker: Option<Waker>,
}

impl Shared {
    fn new(queue: VecDeque<Result<StreamEvent, Error>>, sender_alive: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                queue,
                sender_alive,
                receiver_alive: true,
                receiver_waker: None,
                sender_waker: None,
            }),
        })
    }

    // A panic while holding the lock cannot leave the queue half-updated (every critical section is a
    // single push, pop or flag change), so a poisoned lock is safe to keep using.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl EventStream {
    /// Creates a connected sender and stream.
    #[must_use]
    pub fn channel() -> (EventSender, EventStream) {
        let shared = Shared::new(VecDeque::new(), true);
        (
            EventSender {
                shared: Arc::clone(&shared),
            },
            EventStream { shared },
        )
    }

    /// A stream that yields the given items and then ends. Useful for tests and for providers that
    /// receive the whole response at once.
    #[must_use]
    pub fn from_events(events: impl IntoIterator<Item = Result<StreamEvent, Error>>) -> Self {
        Self {
            shared: Shared::new(events.into_iter().collect(), false),
        }
    }

    /// The next event, or `None` when the stream has ended.
    ///
    /// Cancellation safe: dropping the returned future loses no event.
    pub async fn next(&mut self) -> Option<Result<StreamEvent, Error>> {
        poll_fn(|cx| self.poll_next_event(cx)).await
    }

    fn poll_next_event(&self, cx: &mut Context<'_>) -> Poll<Option<Result<StreamEvent, Error>>> {
        let mut state = self.shared.lock();
        if let Some(item) = state.queue.pop_front() {
            return Poll::Ready(Some(item));
        }
        if !state.sender_alive {
            return Poll::Ready(None);
        }
        state.receiver_waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl futures_core::Stream for EventStream {
    type Item = Result<StreamEvent, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.poll_next_event(cx)
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            state.queue.clear();
            state.sender_waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.shared.lock();
        f.debug_struct("EventStream")
            .field("queued", &state.queue.len())
            .field("ended", &!state.sender_alive)
            .finish()
    }
}

impl EventSender {
    /// Sends an event.
    ///
    /// # Errors
    ///
    /// Returns [`StreamClosed`] if the consumer dropped the stream; the producer should stop.
    pub fn send(&self, event: StreamEvent) -> Result<(), StreamClosed> {
        self.push(Ok(event))
    }

    /// Sends an error. The stream yields it and the consumer decides whether to continue reading.
    ///
    /// # Errors
    ///
    /// Returns [`StreamClosed`] if the consumer dropped the stream.
    pub fn fail(&self, error: Error) -> Result<(), StreamClosed> {
        self.push(Err(error))
    }

    /// Whether the consumer dropped the stream.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        !self.shared.lock().receiver_alive
    }

    /// Completes when the consumer drops the stream. Use it to stop a producer that is waiting on
    /// the network.
    ///
    /// Cancellation safe.
    pub async fn closed(&self) {
        poll_fn(|cx| {
            let mut state = self.shared.lock();
            if state.receiver_alive {
                state.sender_waker = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
    }

    fn push(&self, item: Result<StreamEvent, Error>) -> Result<(), StreamClosed> {
        let waker = {
            let mut state = self.shared.lock();
            if !state.receiver_alive {
                return Err(StreamClosed);
            }
            state.queue.push_back(item);
            state.receiver_waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }
}

impl Drop for EventSender {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.shared.lock();
            state.sender_alive = false;
            state.receiver_waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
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
    use crate::provider::{Meta, StopReason};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::Wake;

    struct CountWake(AtomicUsize);
    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn start() -> StreamEvent {
        StreamEvent::Start {
            meta: Meta::default(),
        }
    }

    #[test]
    fn delivers_in_order_then_ends_when_sender_drops() {
        let (tx, stream) = EventStream::channel();
        let wake = Arc::new(CountWake(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);

        assert!(stream.poll_next_event(&mut cx).is_pending());
        tx.send(start()).unwrap();
        assert_eq!(wake.0.load(Ordering::SeqCst), 1);
        assert!(matches!(
            stream.poll_next_event(&mut cx),
            Poll::Ready(Some(Ok(StreamEvent::Start { .. })))
        ));
        tx.send(StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        })
        .unwrap();
        drop(tx);
        assert!(matches!(
            stream.poll_next_event(&mut cx),
            Poll::Ready(Some(Ok(StreamEvent::Stop { .. })))
        ));
        assert!(matches!(stream.poll_next_event(&mut cx), Poll::Ready(None)));
    }

    #[test]
    fn dropping_the_stream_cancels_the_producer() {
        let (tx, stream) = EventStream::channel();
        assert!(!tx.is_closed());
        drop(stream);
        assert!(tx.is_closed());
        assert_eq!(tx.send(start()), Err(StreamClosed));
    }

    #[test]
    fn closed_future_wakes_on_drop() {
        let (tx, stream) = EventStream::channel();
        let wake = Arc::new(CountWake(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        let mut closed = std::pin::pin!(tx.closed());
        assert!(closed.as_mut().poll(&mut cx).is_pending());
        drop(stream);
        assert_eq!(wake.0.load(Ordering::SeqCst), 1);
        assert!(closed.as_mut().poll(&mut cx).is_ready());
    }

    #[test]
    fn from_events_yields_all_then_ends() {
        let stream = EventStream::from_events([
            Ok(start()),
            Err(Error::new(crate::provider::ErrorKind::Network, "reset")),
        ]);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(matches!(
            stream.poll_next_event(&mut cx),
            Poll::Ready(Some(Ok(_)))
        ));
        assert!(matches!(
            stream.poll_next_event(&mut cx),
            Poll::Ready(Some(Err(_)))
        ));
        assert!(matches!(stream.poll_next_event(&mut cx), Poll::Ready(None)));
    }
}
