use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use super::accumulate::Accumulator;
use super::normalize::Normalizer;
use crate::provider::{Error, ErrorKind, EventStream, Message, StopReason, StreamEvent, Usage};

/// A complete model response.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Response {
    /// The assistant message.
    pub message: Message,
    /// Tokens used and cost.
    pub usage: Usage,
    /// Why the response ended.
    pub stop: StopReason,
}

impl Response {
    /// The message's text.
    #[must_use]
    pub fn text(&self) -> String {
        self.message.text()
    }
}

/// The events of a model response as they arrive.
///
/// Block indices can interleave. A successful stream begins with `Start` and closes every block
/// before its final `Stop`. A failure ends with an error carrying delivered content and reported
/// usage when available.
///
/// Dropping the stream cancels the call.
#[must_use = "a stream does nothing unless read"]
pub struct ResponseStream {
    events: Option<EventStream>,
    normalizer: Normalizer,
    acc: Accumulator,
    ready: VecDeque<Result<StreamEvent, Error>>,
}

impl ResponseStream {
    pub(crate) fn new(events: EventStream) -> Self {
        Self {
            events: Some(events),
            normalizer: Normalizer::new(),
            acc: Accumulator::new(),
            ready: VecDeque::new(),
        }
    }

    /// The next event, or `None` after `Stop` or an error.
    ///
    /// Cancellation safe.
    pub async fn next(&mut self) -> Option<Result<StreamEvent, Error>> {
        std::future::poll_fn(|cx| self.poll_event(cx)).await
    }

    /// The message received so far.
    #[must_use]
    pub fn message(&self) -> Message {
        self.acc.message()
    }

    /// The latest delivered usage, or zero values before usage is received.
    #[must_use]
    pub fn usage(&self) -> &Usage {
        self.acc.usage()
    }

    /// Cancels the call and returns what was delivered, with [`StopReason::Aborted`].
    /// If `Stop` has already been delivered, the result retains its reason.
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
        }
    }

    /// Reads to the end.
    pub(crate) async fn collect(mut self) -> Result<Response, Error> {
        while let Some(item) = self.next().await {
            if let StreamEvent::Stop { reason, .. } = item? {
                return Ok(Response {
                    message: self.acc.message(),
                    usage: self.acc.usage().clone(),
                    stop: reason,
                });
            }
        }
        Err(self.with_partial(missing_stop()))
    }

    pub(crate) fn poll_event(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<StreamEvent, Error>>> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Poll::Ready(Some(match item {
                    Ok(event) => {
                        self.acc = std::mem::take(&mut self.acc).apply(&event);
                        Ok(event)
                    }
                    Err(err) => Err(self.with_partial(err)),
                }));
            }
            let Some(events) = &mut self.events else {
                return Poll::Ready(None);
            };
            let item = match futures_core::Stream::poll_next(Pin::new(events), cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(item) => item,
            };
            match item {
                Some(Ok(event)) => {
                    let (normalizer, out) = std::mem::take(&mut self.normalizer).apply(event);
                    self.normalizer = normalizer;
                    self.ready.extend(out);
                    if self.normalizer.is_ended() {
                        self.events = None;
                    }
                }
                Some(Err(err)) => {
                    self.events = None;
                    return Poll::Ready(Some(Err(self.with_partial(err))));
                }
                None => {
                    self.events = None;
                    return Poll::Ready(Some(Err(self.with_partial(missing_stop()))));
                }
            }
        }
    }

    fn with_partial(&self, mut err: Error) -> Error {
        if err.partial_usage().is_none() {
            if let Some(usage) = self.acc.reported_usage() {
                err = err.with_partial_usage(usage.clone());
            }
        }
        if err.partial().is_none() {
            let partial = self.acc.message();
            if !partial.content.is_empty() {
                err = err.with_partial(partial);
            }
        }
        err
    }
}

fn missing_stop() -> Error {
    Error::new(
        ErrorKind::Provider,
        "the provider ended the stream without a stop event",
    )
}

impl futures_core::Stream for ResponseStream {
    type Item = Result<StreamEvent, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_event(cx)
    }
}

impl fmt::Debug for ResponseStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseStream")
            .field("ended", &(self.events.is_none() && self.ready.is_empty()))
            .finish_non_exhaustive()
    }
}

/// Text deltas of a model response in arrival order. Dropping it cancels the call.
///
/// Use [`ResponseStream`] for block indices and authoritative completed blocks.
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
    pub async fn next(&mut self) -> Option<Result<String, Error>> {
        std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut *self), cx)).await
    }

    /// Cancels the call and returns what was received.
    #[must_use]
    pub fn abort(self) -> Response {
        self.inner.abort()
    }
}

impl futures_core::Stream for TextStream {
    type Item = Result<String, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            match ready!(this.inner.poll_event(cx)) {
                Some(Ok(StreamEvent::TextDelta { text, .. })) => {
                    return Poll::Ready(Some(Ok(text)));
                }
                Some(Ok(_)) => {}
                Some(Err(err)) => return Poll::Ready(Some(Err(err))),
                None => return Poll::Ready(None),
            }
        }
    }
}

impl fmt::Debug for TextStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TextStream").field(&self.inner).finish()
    }
}
