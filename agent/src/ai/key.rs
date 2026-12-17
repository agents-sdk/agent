//! [`ApiKey`] and where a profile's key comes from: a fixed value or a function called per request.
//!
//! Hides from users: when the key is read (each request, retries included) and how it travels (the
//! header the profile names, `Bearer` or not).

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        reason = "keys are sent by the HTTP shell, and fetched ones set through `Profile`, which need `reqwest`"
    )
)]

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::provider::Error;

/// An API key or token. Never printed: `Debug` shows `ApiKey(<redacted>)`, and there is no
/// `Display`.
///
/// ```
/// let key = agent::ApiKey::new("sk-secret");
/// assert_eq!(format!("{key:?}"), "ApiKey(<redacted>)");
/// ```
#[derive(Clone)]
pub struct ApiKey(Arc<str>);

impl ApiKey {
    /// Wraps a key.
    ///
    /// ```
    /// let key = agent::ApiKey::new(String::from("sk-secret"));
    /// # let _ = key;
    /// ```
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into().into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A function that fetches the key for one request.
pub(crate) type KeyFn = dyn Fn() -> BoxFuture<Result<ApiKey, Error>> + Send + Sync;

/// Where a request's key comes from.
#[derive(Clone)]
pub(crate) enum Credential {
    /// The same key for every request: set in code or read from the environment once.
    Fixed(ApiKey),
    /// Fetched for every request.
    Fetched(Arc<KeyFn>),
}

impl Credential {
    /// The key for one request.
    ///
    /// Cancellation safe: dropping the future drops the fetch.
    pub(crate) async fn key(&self) -> Result<ApiKey, Error> {
        match self {
            Self::Fixed(key) => Ok(key.clone()),
            Self::Fetched(fetch) => fetch().await,
        }
    }

    /// A key function from a closure.
    pub(crate) fn fetched<F, Fut>(fetch: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ApiKey, Error>> + Send + 'static,
    {
        Self::Fetched(Arc::new(move || -> BoxFuture<Result<ApiKey, Error>> {
            Box::pin(fetch())
        }))
    }

    #[cfg(all(test, feature = "openai"))]
    pub(crate) fn fixed(&self) -> Option<&str> {
        match self {
            Self::Fixed(key) => Some(key.expose()),
            Self::Fetched(_) => None,
        }
    }
}

impl From<&str> for Credential {
    fn from(key: &str) -> Self {
        Self::Fixed(ApiKey::new(key))
    }
}

impl From<String> for Credential {
    fn from(key: String) -> Self {
        Self::Fixed(ApiKey::new(key))
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(key) => key.fmt(f),
            Self::Fetched(_) => f.write_str("Fetched(<fn>)"),
        }
    }
}
