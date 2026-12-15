//! The one channel mechanism every communication channel is built from (`communication.md`):
//! many senders, one receiver, an optional producer future driven by the receiver's polling, and
//! drop-to-cancel.
//!
//! Shell code: it holds a mutex and wakers. Nothing here decides anything about the items.

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

type Producer = Pin<Box<dyn Future<Output = ()> + Send>>;

struct Shared<T> {
    state: Mutex<State<T>>,
}

struct State<T> {
    queue: VecDeque<T>,
    senders: usize,
    receiver_alive: bool,
    receiver_waker: Option<Waker>,
    /// Senders waiting in `closed()`.
    closed_wakers: Vec<Waker>,
}

impl<T> Shared<T> {
    // A panic while holding the lock cannot leave the state half-updated (every critical section is
    // a single push, pop or flag change), so a poisoned lock is safe to keep using.
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The sending end. Cloning adds a sender; the receiver ends when every sender (and the producer,
/// which owns one) is gone.
pub(crate) struct Sender<T> {
    shared: Arc<Shared<T>>,
}

/// The receiving end. Owns the producer; dropping it cancels the producer and closes the pipe.
pub(crate) struct Receiver<T> {
    shared: Arc<Shared<T>>,
    producer: Option<Producer>,
}

/// The receiver is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Closed;

pub(crate) fn pipe<T>() -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::new(),
            senders: 1,
            receiver_alive: true,
            receiver_waker: None,
            closed_wakers: Vec::new(),
        }),
    });
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Receiver {
            shared,
            producer: None,
        },
    )
}

/// A receiver fed by `produce`, which gets the only sender.
pub(crate) fn produced<T, F, Fut>(produce: F) -> Receiver<T>
where
    F: FnOnce(Sender<T>) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (tx, mut rx) = pipe();
    rx.producer = Some(Box::pin(produce(tx)));
    rx
}

/// A receiver that yields `items` and ends.
pub(crate) fn from_items<T>(items: impl IntoIterator<Item = T>) -> Receiver<T> {
    let (tx, rx) = pipe();
    rx.shared.lock().queue.extend(items);
    drop(tx);
    rx
}

impl<T> Sender<T> {
    pub(crate) fn send(&self, item: T) -> Result<(), Closed> {
        let waker = {
            let mut state = self.shared.lock();
            if !state.receiver_alive {
                return Err(Closed);
            }
            state.queue.push_back(item);
            state.receiver_waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }

    pub(crate) fn is_closed(&self) -> bool {
        !self.shared.lock().receiver_alive
    }

    /// Copies of the items sent and not yet received, oldest first.
    #[cfg_attr(
        not(feature = "core"),
        allow(dead_code, reason = "read by `Agent::snapshot`, which needs `core`")
    )]
    pub(crate) fn pending(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.shared.lock().queue.iter().cloned().collect()
    }

    /// Completes when the receiver is dropped. Cancellation safe.
    pub(crate) async fn closed(&self) {
        poll_fn(|cx| {
            let mut state = self.shared.lock();
            if state.receiver_alive {
                state.closed_wakers.push(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.shared.lock().senders += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.shared.lock();
            state.senders -= 1;
            if state.senders == 0 {
                state.receiver_waker.take()
            } else {
                None
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Receiver<T> {
    /// The next item, `None` once every sender is gone and the queue is empty.
    pub(crate) fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        // Drive the producer first, outside the lock (it locks to send). When it finishes, the
        // sender it owned is dropped.
        if let Some(producer) = &mut self.producer {
            if producer.as_mut().poll(cx).is_ready() {
                self.producer = None;
            }
        }
        let mut state = self.shared.lock();
        if let Some(item) = state.queue.pop_front() {
            return Poll::Ready(Some(item));
        }
        if state.senders == 0 {
            return Poll::Ready(None);
        }
        state.receiver_waker = Some(cx.waker().clone());
        Poll::Pending
    }

    /// Items waiting to be received.
    pub(crate) fn queued(&self) -> usize {
        self.shared.lock().queue.len()
    }

    /// Whether every sender is gone.
    pub(crate) fn is_ended(&self) -> bool {
        self.shared.lock().senders == 0
    }

    #[cfg_attr(
        not(any(feature = "core", test)),
        expect(dead_code, reason = "a run closes its mailbox; runs need `core`")
    )]
    /// Stops receiving and hands back what was queued. Every send after this fails, so an item is
    /// either in the returned queue or refused to its sender, never lost in between.
    pub(crate) fn close(&mut self) -> Vec<T> {
        let (queued, wakers) = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            (
                state.queue.drain(..).collect(),
                std::mem::take(&mut state.closed_wakers),
            )
        };
        for waker in wakers {
            waker.wake();
        }
        queued
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        // Drop the producer first so the work it owns stops before senders are told.
        self.producer = None;
        let wakers = {
            let mut state = self.shared.lock();
            state.receiver_alive = false;
            state.queue.clear();
            std::mem::take(&mut state.closed_wakers)
        };
        for waker in wakers {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn cx() -> Context<'static> {
        Context::from_waker(Waker::noop())
    }

    #[test]
    fn ends_only_when_every_sender_is_gone() {
        let (tx, mut rx) = pipe::<u32>();
        let tx2 = tx.clone();
        tx.send(1).unwrap();
        drop(tx);
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(Some(1)));
        assert!(rx.poll_recv(&mut cx()).is_pending());
        tx2.send(2).unwrap();
        drop(tx2);
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(Some(2)));
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(None));
    }

    #[test]
    fn closing_hands_back_the_queue_and_refuses_what_follows() {
        let (tx, mut rx) = pipe();
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        assert_eq!(rx.close(), [1, 2]);
        assert!(tx.is_closed());
        assert!(tx.send(3).is_err());
        assert_eq!(rx.close(), Vec::<i32>::new());
    }

    #[test]
    fn dropping_the_receiver_drops_the_producer_and_closes_senders() {
        struct Guard(Arc<AtomicUsize>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let guard = Guard(Arc::clone(&dropped));
        let (side_tx, side_rx) = std::sync::mpsc::channel();
        let mut rx = produced::<u32, _, _>(move |tx| async move {
            let _guard = guard;
            side_tx.send(tx.clone()).unwrap();
            let _ = tx.send(7);
            std::future::pending::<()>().await;
        });
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(Some(7)));
        let other = side_rx.recv().unwrap();
        assert!(!other.is_closed());
        drop(rx);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert!(other.is_closed());
        assert_eq!(other.send(8), Err(Closed));
    }

    #[test]
    fn producer_runs_only_when_polled() {
        let polled = Arc::new(AtomicUsize::new(0));
        let p = Arc::clone(&polled);
        let rx = produced::<u32, _, _>(move |_tx| async move {
            p.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(polled.load(Ordering::SeqCst), 0);
        drop(rx);
        assert_eq!(polled.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn closed_wakes_every_waiting_sender() {
        let (tx, rx) = pipe::<u32>();
        let tx2 = tx.clone();
        let mut a = std::pin::pin!(tx.closed());
        let mut b = std::pin::pin!(tx2.closed());
        assert!(a.as_mut().poll(&mut cx()).is_pending());
        assert!(b.as_mut().poll(&mut cx()).is_pending());
        drop(rx);
        assert!(a.as_mut().poll(&mut cx()).is_ready());
        assert!(b.as_mut().poll(&mut cx()).is_ready());
    }

    #[test]
    fn from_items_yields_and_ends() {
        let mut rx = from_items([1, 2]);
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(Some(1)));
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(Some(2)));
        assert_eq!(rx.poll_recv(&mut cx()), Poll::Ready(None));
    }
}
