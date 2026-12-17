use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};

use super::accumulate::Accumulator;
use super::normalize::Normalizer;
use crate::provider::{
    Error, ErrorKind, EventStream, Message, StopReason, StreamEvent, TransportInfo, Usage, Warning,
};

/// A complete model response.
///
/// ```
/// use agent::provider::StopReason;
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let reply = Faux::new().say("Paris").model().prompt("Capital of France?").await?;
/// assert_eq!(reply.stop, StopReason::EndTurn);
/// assert_eq!(reply.message.text(), "Paris");
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Response {
    /// The assistant message.
    pub message: Message,
    /// Tokens used and cost.
    pub usage: Usage,
    /// Why the response ended.
    pub stop: StopReason,
    /// Settings of the request that did not take effect as asked (RFC 0010).
    ///
    /// ```
    /// use agent::provider::{Meta, StopReason, StreamEvent, Warning};
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let model = Faux::new()
    ///     .events([
    ///         StreamEvent::Start { meta: Meta::default() },
    ///         StreamEvent::Warning(Warning::unsupported("seed", "not sent")),
    ///         StreamEvent::TextDelta { index: 0, text: "hi".into() },
    ///         StreamEvent::Stop { reason: StopReason::EndTurn, state: None },
    ///     ])
    ///     .model();
    /// let reply = model.prompt("hi").seed(1).await?;
    /// assert_eq!(reply.warnings[0].setting.as_deref(), Some("seed"));
    /// assert_eq!(reply.text(), "hi");
    /// # Ok(()) }
    /// ```
    pub warnings: Vec<Warning>,
    /// The response's HTTP status and headers, when the transport has them (RFC 0011).
    pub transport: Option<TransportInfo>,
}

impl Response {
    /// The message's text.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let reply = agent::testing::Faux::new().say("Paris").model().prompt("Capital?").await?;
    /// assert_eq!(reply.text(), "Paris");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn text(&self) -> String {
        self.message.text()
    }
}

/// The events of a model response as they arrive.
///
/// Every stream follows the spec's ordering rules whatever the provider sent: one `Start`, deltas
/// closed by `BlockDone`, one final `Stop`. An error ends the stream and carries the content received
/// so far in [`Error::partial`].
///
/// Dropping the stream cancels the call.
///
/// ```
/// use agent::provider::StreamEvent;
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let mut stream = Faux::new().say("Hello").model().prompt("hi").stream();
/// while let Some(event) = stream.next().await {
///     if let StreamEvent::TextDelta { text, .. } = event? {
///         print!("{text}");
///     }
/// }
/// assert_eq!(stream.message().text(), "Hello");
/// # Ok(()) }
/// ```
#[must_use = "a stream does nothing unless read"]
pub struct ResponseStream {
    events: EventStream,
    normalizer: Normalizer,
    acc: Accumulator,
    ready: VecDeque<StreamEvent>,
    ended: bool,
}

impl ResponseStream {
    pub(crate) fn new(events: EventStream) -> Self {
        Self {
            events,
            normalizer: Normalizer::new(),
            acc: Accumulator::new(),
            ready: VecDeque::new(),
            ended: false,
        }
    }

    /// The next event, or `None` after `Stop` or an error.
    ///
    /// Cancellation safe.
    ///
    /// ```
    /// use agent::provider::StreamEvent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut stream = Faux::new().say("Hi").model().prompt("hi").stream();
    /// assert!(matches!(stream.next().await, Some(Ok(StreamEvent::Start { .. }))));
    /// # Ok(()) }
    /// ```
    pub async fn next(&mut self) -> Option<Result<StreamEvent, Error>> {
        std::future::poll_fn(|cx| self.poll_event(cx)).await
    }

    /// The message received so far.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut stream = agent::testing::Faux::new().say("Hi").model().prompt("hi").stream();
    /// assert_eq!(stream.message().text(), ""); // nothing received yet
    /// while let Some(event) = stream.next().await {
    ///     event?;
    /// }
    /// assert_eq!(stream.message().text(), "Hi");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn message(&self) -> Message {
        self.acc.message()
    }

    /// The latest usage reported.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut stream = agent::testing::Faux::new().say("Hi").model().prompt("hi").stream();
    /// while let Some(event) = stream.next().await {
    ///     event?;
    /// }
    /// assert_eq!(stream.usage().output, 0); // Faux reports no usage
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn usage(&self) -> &Usage {
        self.acc.usage()
    }

    /// Cancels the call and returns what was received, with [`StopReason::Aborted`].
    ///
    /// ```
    /// use agent::provider::StopReason;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut stream = Faux::new().say("A long answer").model().prompt("hi").stream();
    /// stream.next().await; // `Start`
    /// let response = stream.abort(); // the user pressed stop
    /// assert_eq!(response.stop, StopReason::Aborted);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn abort(self) -> Response {
        let stop = self
            .acc
            .stop_reason()
            .cloned()
            .unwrap_or(StopReason::Aborted);
        Response {
            message: self.acc.message(),
            usage: self.acc.usage().clone(),
            stop,
            warnings: self.acc.warnings().to_vec(),
            transport: self.acc.transport().cloned(),
        }
    }

    /// Reads to the end.
    pub(crate) async fn collect(mut self) -> Result<Response, Error> {
        while let Some(event) = self.next().await {
            event?;
        }
        Ok(Response {
            message: self.acc.message(),
            usage: self.acc.usage().clone(),
            stop: self
                .acc
                .stop_reason()
                .cloned()
                .unwrap_or(StopReason::EndTurn),
            warnings: self.acc.warnings().to_vec(),
            transport: self.acc.transport().cloned(),
        })
    }

    pub(crate) fn poll_event(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<StreamEvent, Error>>> {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Poll::Ready(Some(Ok(event)));
            }
            if self.ended {
                return Poll::Ready(None);
            }
            let item = match futures_core::Stream::poll_next(Pin::new(&mut self.events), cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(item) => item,
            };
            match item {
                Some(Ok(event)) => {
                    let (normalizer, out) = std::mem::take(&mut self.normalizer).apply(event);
                    self.normalizer = normalizer;
                    for event in &out {
                        self.acc = std::mem::take(&mut self.acc).apply(event);
                    }
                    self.ready.extend(out);
                    if self.normalizer.is_stopped() {
                        self.ended = true;
                    }
                }
                Some(Err(err)) => {
                    self.ended = true;
                    return Poll::Ready(Some(Err(self.with_partial(err))));
                }
                None => {
                    self.ended = true;
                    let err = Error::new(
                        ErrorKind::Provider,
                        "the provider ended the stream without a stop event",
                    );
                    return Poll::Ready(Some(Err(self.with_partial(err))));
                }
            }
        }
    }

    fn with_partial(&self, err: Error) -> Error {
        if err.partial().is_some() {
            return err;
        }
        let partial = self.acc.message();
        if partial.content.is_empty() {
            err
        } else {
            err.with_partial(partial)
        }
    }
}

impl fmt::Debug for ResponseStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseStream")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

/// Only the text of a model response, as it arrives. Dropping it cancels the call.
///
/// ```
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let mut text = Faux::new().say("Hello").model().prompt("hi").text_stream();
/// let mut all = String::new();
/// while let Some(piece) = text.next().await {
///     all.push_str(&piece?);
/// }
/// assert_eq!(all, "Hello");
/// # Ok(()) }
/// ```
#[must_use = "a stream does nothing unless read"]
pub struct TextStream {
    inner: ResponseStream,
}

impl TextStream {
    pub(crate) fn new(inner: ResponseStream) -> Self {
        Self { inner }
    }

    /// The next piece of text, or `None` at the end.
    ///
    /// Cancellation safe.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut text = agent::testing::Faux::new().say("Hi").model().prompt("hi").text_stream();
    /// assert_eq!(text.next().await.transpose()?.as_deref(), Some("Hi"));
    /// assert!(text.next().await.is_none());
    /// # Ok(()) }
    /// ```
    pub async fn next(&mut self) -> Option<Result<String, Error>> {
        loop {
            match self.inner.next().await? {
                Ok(StreamEvent::TextDelta { text, .. }) => return Some(Ok(text)),
                Ok(_) => {}
                Err(err) => return Some(Err(err)),
            }
        }
    }

    /// Cancels the call and returns what was received.
    ///
    /// ```
    /// use agent::provider::StopReason;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let text = Faux::new().say("A long answer").model().prompt("hi").text_stream();
    /// assert_eq!(text.abort().stop, StopReason::Aborted);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn abort(self) -> Response {
        self.inner.abort()
    }
}

impl fmt::Debug for TextStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TextStream").field(&self.inner).finish()
    }
}
