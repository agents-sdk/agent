use std::fmt;
use std::time::Duration;

use super::Message;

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
    provider: Option<String>,
    model: Option<String>,
    request_id: Option<String>,
}

impl Error {
    /// An error of the given kind. Messages start lowercase and have no trailing period.
    ///
    /// ```
    /// use agent::{Error, ErrorKind};
    ///
    /// let error = Error::new(ErrorKind::RateLimited, "too many requests").with_provider("openai");
    /// assert_eq!(error.kind(), ErrorKind::RateLimited);
    /// assert_eq!(error.to_string(), "too many requests (provider: openai)");
    /// ```
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            inner: Box::new(Inner {
                kind,
                message: message.into(),
                retry_after: None,
                partial: None,
                provider: None,
                model: None,
                request_id: None,
            }),
        }
    }

    /// What kind of failure this is.
    ///
    /// ```
    /// use agent::{Error, ErrorKind};
    ///
    /// fn should_retry(error: &Error) -> bool {
    ///     matches!(
    ///         error.kind(),
    ///         ErrorKind::RateLimited | ErrorKind::Overloaded | ErrorKind::Network
    ///     )
    /// }
    /// assert!(should_retry(&Error::new(ErrorKind::Overloaded, "busy")));
    /// assert!(!should_retry(&Error::new(ErrorKind::Auth, "bad key")));
    /// ```
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.inner.kind
    }

    /// How long the provider asked to wait before retrying, if it said.
    ///
    /// ```
    /// use agent::{Error, ErrorKind};
    /// use std::time::Duration;
    ///
    /// let error = Error::new(ErrorKind::RateLimited, "slow down")
    ///     .with_retry_after(Duration::from_secs(2));
    /// assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
    /// ```
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        self.inner.retry_after
    }

    /// Content generated before the failure.
    ///
    /// ```
    /// use agent::{Error, ErrorKind, Message};
    ///
    /// // What the model wrote before the connection dropped is not lost.
    /// let error = Error::new(ErrorKind::Network, "connection reset")
    ///     .with_partial(Message::assistant("The answer is"));
    /// assert_eq!(error.partial().map(Message::text).as_deref(), Some("The answer is"));
    /// ```
    #[must_use]
    pub fn partial(&self) -> Option<&Message> {
        self.inner.partial.as_ref()
    }

    /// The provider involved.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::Auth, "bad key").with_provider("anthropic");
    /// assert_eq!(error.provider(), Some("anthropic"));
    /// ```
    #[must_use]
    pub fn provider(&self) -> Option<&str> {
        self.inner.provider.as_deref()
    }

    /// The model involved.
    ///
    /// ```
    /// let error =
    ///     agent::Error::new(agent::ErrorKind::Auth, "bad key").with_model("claude-opus-5-5");
    /// assert_eq!(error.model(), Some("claude-opus-5-5"));
    /// ```
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.inner.model.as_deref()
    }

    /// The provider's request ID, for support tickets.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::Provider, "oops").with_request_id("req_1");
    /// assert_eq!(error.request_id(), Some("req_1")); // quote it in a vendor support ticket
    /// ```
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        self.inner.request_id.as_deref()
    }

    /// Sets the retry delay.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::RateLimited, "slow down")
    ///     .with_retry_after(std::time::Duration::from_millis(500));
    /// assert!(error.retry_after().is_some());
    /// ```
    #[must_use]
    pub fn with_retry_after(mut self, delay: Duration) -> Self {
        self.inner.retry_after = Some(delay);
        self
    }

    /// Attaches content generated before the failure.
    ///
    /// ```
    /// use agent::{Error, ErrorKind, Message};
    ///
    /// let error = Error::new(ErrorKind::Timeout, "idle").with_partial(Message::assistant("Half"));
    /// assert!(error.partial().is_some());
    /// ```
    #[must_use]
    pub fn with_partial(mut self, partial: Message) -> Self {
        self.inner.partial = Some(partial);
        self
    }

    /// Sets the provider.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::Network, "reset").with_provider("openai");
    /// assert_eq!(error.to_string(), "reset (provider: openai)");
    /// ```
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.inner.provider = Some(provider.into());
        self
    }

    /// Sets the model.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::Network, "reset").with_model("gpt-5");
    /// assert_eq!(error.to_string(), "reset (model: gpt-5)");
    /// ```
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.inner.model = Some(model.into());
        self
    }

    /// Sets the provider's request ID.
    ///
    /// ```
    /// let error = agent::Error::new(agent::ErrorKind::Network, "reset").with_request_id("req_1");
    /// assert_eq!(error.to_string(), "reset (request: req_1)");
    /// ```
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
///
/// ```
/// use agent::{Error, ErrorKind};
///
/// let message = match Error::new(ErrorKind::ContextOverflow, "too long").kind() {
///     ErrorKind::ContextOverflow => "compact the history and try again",
///     ErrorKind::Auth => "check the API key",
///     _ => "try again later", // the enum is non-exhaustive
/// };
/// assert_eq!(message, "compact the history and try again");
/// ```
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
    /// A spending limit the application set (`Model::budget`) was reached; the call was not made.
    BudgetExceeded,
    /// A tool's own error (RFC 0007): what a tool function returned as `Err`. It never ends a run;
    /// the model sees it as the tool's result.
    Tool,
}
