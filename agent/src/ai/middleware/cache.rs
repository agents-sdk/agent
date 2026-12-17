//! `Cache`: answer a request seen before with what its call produced.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::{Middleware, Next};
use crate::provider::{EventStream, Request, StreamEvent};

/// Where [`Model::cache`](crate::Model::cache) keeps responses. The application chooses the store,
/// and so how much it keeps and for how long.
///
/// Only a call that ended cleanly is stored. The key identifies the request completely within one
/// process; it is not meant to be persisted across versions of this crate. A store that must wait
/// (a network cache) is a custom [`Middleware`] instead.
///
/// ```
/// use std::collections::HashMap;
/// use std::sync::Mutex;
/// use agent::ai::middleware::Cache;
/// use agent::provider::StreamEvent;
///
/// /// Keeps at most one response: enough for a demo, and the eviction policy is the application's.
/// #[derive(Default)]
/// struct LastOnly(Mutex<HashMap<String, Vec<StreamEvent>>>);
///
/// impl Cache for LastOnly {
///     fn get(&self, key: &str) -> Option<Vec<StreamEvent>> {
///         self.0.lock().ok()?.get(key).cloned()
///     }
///     fn put(&self, key: &str, events: Vec<StreamEvent>) {
///         if let Ok(mut map) = self.0.lock() {
///             map.clear();
///             map.insert(key.to_owned(), events);
///         }
///     }
/// }
///
/// let model = agent::testing::Faux::new().model().cache(LastOnly::default());
/// # let _ = model;
/// ```
pub trait Cache: Send + Sync + 'static {
    /// The events stored for `key`.
    fn get(&self, key: &str) -> Option<Vec<StreamEvent>>;
    /// Stores the events a call produced for `key`.
    fn put(&self, key: &str, events: Vec<StreamEvent>);
}

/// A [`Cache`] in this process's memory. Unbounded: it keeps everything until it is dropped, so
/// the application decides its lifetime. Clones share the store.
///
/// ```
/// use agent::ai::middleware::MemoryCache;
///
/// let cache = MemoryCache::new();
/// assert!(cache.is_empty());
/// ```
#[derive(Clone, Debug, Default)]
pub struct MemoryCache {
    entries: Arc<Mutex<HashMap<String, Vec<StreamEvent>>>>,
}

impl MemoryCache {
    /// An empty cache.
    ///
    /// ```
    /// let cache = agent::ai::middleware::MemoryCache::new();
    /// // Clones share the store.
    /// let model = agent::testing::Faux::new().model().cache(cache.clone());
    /// assert!(cache.is_empty());
    /// # let _ = model;
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether nothing is stored.
    ///
    /// ```
    /// use agent::ai::middleware::MemoryCache;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let cache = MemoryCache::new();
    /// let model = Faux::new().say("hi").model().cache(cache.clone());
    /// model.prompt("hello").await?;
    /// assert!(!cache.is_empty());
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }
}

impl Cache for MemoryCache {
    fn get(&self, key: &str) -> Option<Vec<StreamEvent>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    fn put(&self, key: &str, events: Vec<StreamEvent>) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), events);
    }
}

/// The middleware [`Model::cache`](crate::Model::cache) adds.
pub(crate) struct Cached<C>(pub(crate) Arc<C>);

impl<C: Cache> Middleware for Cached<C> {
    fn call(&self, request: Request, next: Next) -> EventStream {
        let key = format!("{request:?}");
        if let Some(events) = self.0.get(&key) {
            return EventStream::from_events(events.into_iter().map(Ok));
        }
        let cache = Arc::clone(&self.0);
        let mut stream = next.run(request);
        EventStream::new(move |tx| async move {
            let mut seen = Vec::new();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(event) => {
                        seen.push(event.clone());
                        if tx.send(event).is_err() {
                            return;
                        }
                    }
                    Err(err) => {
                        let _ = tx.fail(err);
                        return;
                    }
                }
            }
            cache.put(&key, seen);
        })
    }
}
