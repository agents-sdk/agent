use std::fmt;
use std::time::Duration;

use super::{Message, Usage};

/// The one error type of the crate.
///
/// Opaque on purpose: match on [`kind`](Self::kind), never on the message text. Whatever was
/// generated before the failure is available from [`partial`](Self::partial).
///
/// ```
/// use agent::provider::{Error, ErrorKind};
/// use std::time::Duration;
///
/// let err = Error::new(ErrorKind::RateLimited, "too many requests")
///     .with_provider("anthropic")
///     .with_retry_after(Duration::from_secs(3));
/// assert_eq!(err.kind(), ErrorKind::RateLimited);
/// assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
/// assert_eq!(err.to_string(), "too many requests (provider: anthropic)");
/// ```
#[derive(Clone, Debug)]
pub struct Error {
    inner: Box<Inner>,
}

#[derive(Clone, Debug)]
struct Inner {
    kind: ErrorKind,
    message: String,
    retry_after: Option<Duration>,
    partial: Option<Message>,
    partial_usage: Option<Usage>,
    provider: Option<String>,
    model: Option<String>,
    request_id: Option<String>,
}

impl Error {
    /// An error of the given kind. Messages start lowercase and have no trailing period.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            inner: Box::new(Inner {
                kind,
                message: message.into(),
                retry_after: None,
                partial: None,
                partial_usage: None,
                provider: None,
                model: None,
                request_id: None,
            }),
        }
    }

    /// What kind of failure this is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.inner.kind
    }

    /// How long the provider asked to wait before retrying, if it said.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        self.inner.retry_after
    }

    /// Content generated before the failure.
    #[must_use]
    pub fn partial(&self) -> Option<&Message> {
        self.inner.partial.as_ref()
    }

    /// The usage reported before the failure, when the provider supplied it.
    #[must_use]
    pub fn partial_usage(&self) -> Option<&Usage> {
        self.inner.partial_usage.as_ref()
    }

    /// The provider involved.
    #[must_use]
    pub fn provider(&self) -> Option<&str> {
        self.inner.provider.as_deref()
    }

    /// The model involved.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.inner.model.as_deref()
    }

    /// The provider's request ID, for support tickets.
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        self.inner.request_id.as_deref()
    }

    /// Sets the retry delay.
    #[must_use]
    pub fn with_retry_after(mut self, delay: Duration) -> Self {
        self.inner.retry_after = Some(delay);
        self
    }

    /// Attaches content generated before the failure.
    #[must_use]
    pub fn with_partial(mut self, partial: Message) -> Self {
        self.inner.partial = Some(partial);
        self
    }

    /// Attaches usage reported before the failure.
    #[must_use]
    pub fn with_partial_usage(mut self, usage: Usage) -> Self {
        self.inner.partial_usage = Some(usage);
        self
    }

    /// Sets the provider.
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.inner.provider = Some(provider.into());
        self
    }

    /// Sets the model.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.inner.model = Some(model.into());
        self
    }

    /// Sets the provider's request ID.
    #[must_use]
    pub fn with_request_id(mut self, id: impl Into<String>) -> Self {
        self.inner.request_id = Some(id.into());
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let i = &self.inner;
        f.write_str(&i.message)?;
        let context: Vec<String> = [
            i.provider.as_ref().map(|p| format!("provider: {p}")),
            i.model.as_ref().map(|m| format!("model: {m}")),
            i.request_id.as_ref().map(|r| format!("request: {r}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !context.is_empty() {
            write!(f, " ({})", context.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// What kind of failure an [`Error`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The provider rejected the request for rate limits; see [`Error::retry_after`].
    RateLimited,
    /// The provider is temporarily overloaded.
    Overloaded,
    /// The credentials are missing or rejected.
    Auth,
    /// The request is invalid (unknown model, bad parameters, malformed input).
    InvalidRequest,
    /// The conversation does not fit the model's context window.
    ContextOverflow,
    /// The provider's content filter refused the request.
    ContentFilter,
    /// The connection failed.
    Network,
    /// No response or no event arrived in time.
    Timeout,
    /// The provider's response could not be decoded.
    Decode,
    /// Any other provider-side failure.
    Provider,
}
