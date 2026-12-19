//! The decoder every protocol shares: body bytes → frames → spec events → normalized events.
//!
//! A protocol writes only the middle step, a [`Mapper`] from its frames to `StreamEvent`s. How a
//! body is cut into frames ([`Framing`]: SSE, AWS event stream) is shared by the protocols that use
//! it, and everything else is here, written once: what an error ends, what a body cut short means,
//! what is released before the end, and putting the events in spec order (`Normalizer`). Pure.

use std::fmt::Debug;

use crate::ai::normalize::Normalizer;
#[cfg(any(
    feature = "openai",
    feature = "anthropic",
    feature = "google",
    feature = "perplexity",
    feature = "cohere"
))]
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, ErrorKind, StreamEvent};

/// Response body bytes in, spec-conformant events out. Pure apart from its own state.
pub(crate) trait Decoder: Send {
    /// Consumes one network chunk.
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<StreamEvent, Error>>;

    /// The body ended.
    fn finish(self: Box<Self>) -> Vec<Result<StreamEvent, Error>>;
}

/// How a response body is cut into frames.
pub(crate) trait Framing: Clone + Debug + Send + 'static {
    type Frame;

    /// Consumes one network chunk. A frame that cannot be read is an error, which ends the stream.
    fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<Self::Frame, Error>>);

    /// The body ended: the frames only its end completed (they may have been cut short), or an
    /// error when the body ended in the middle of a frame that cannot be read.
    fn finish(self) -> Result<Vec<Self::Frame>, Error>;
}

/// How one protocol's frames become spec events. The only part of decoding a protocol writes.
pub(crate) trait Mapper: Clone + Debug + Send + 'static {
    type Frame;

    /// The events one frame stands for. An error ends the stream.
    fn map(self, frame: &Self::Frame) -> (Self, Result<Vec<StreamEvent>, Error>);

    /// Events held back while waiting for later frames that belong to what already arrived
    /// (Chat Completions holds parallel tool calls behind the one being streamed). Released before
    /// an error and at the end of the body.
    fn release(&mut self) -> Vec<StreamEvent> {
        Vec::new()
    }

    /// The body ended: the events that closes, or an error when it ended too early.
    fn finish(self) -> Result<Vec<StreamEvent>, Error>;
}

/// Body bytes in, spec-conformant events out, for any framing and mapper.
#[derive(Clone, Debug)]
pub(crate) struct Pipeline<F, M> {
    framing: F,
    mapper: M,
    normalizer: Normalizer,
    failed: bool,
}

impl<F, M> Pipeline<F, M>
where
    F: Framing,
    M: Mapper<Frame = F::Frame>,
{
    /// A pipeline for a new body.
    pub(crate) fn of(framing: F, mapper: M) -> Self {
        Self {
            framing,
            mapper,
            normalizer: Normalizer::new(),
            failed: false,
        }
    }

    /// Consumes one network chunk. After an error or the final `Stop` nothing more comes out.
    pub(crate) fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let (framing, frames) = self.framing.clone().feed(chunk);
        let this = Self { framing, ..self };
        frames
            .into_iter()
            .fold((this, Vec::new()), |(this, mut out), frame| {
                let (this, items) = match frame {
                    Ok(frame) => this.step(&frame, false),
                    Err(err) => this.absorb(Err(err)),
                };
                out.extend(items);
                (this, out)
            })
    }

    /// The body ended.
    pub(crate) fn finish(self) -> Vec<Result<StreamEvent, Error>> {
        if !self.alive() {
            return Vec::new();
        }
        let (this, mut out) = match self.framing.clone().finish() {
            Err(err) => self.absorb(Err(err)),
            Ok(tail) => tail
                .iter()
                .fold((self, Vec::new()), |(this, mut out), frame| {
                    let (this, items) = this.step(frame, true);
                    out.extend(items);
                    (this, out)
                }),
        };
        if !this.alive() {
            return out;
        }
        let mut this = this;
        let held = this.mapper.release();
        let (this, items) = this.absorb(Ok(held));
        out.extend(items);
        if !this.alive() {
            return out;
        }
        let result = this.mapper.clone().finish();
        out.extend(this.absorb(result).1);
        out
    }

    /// Whether more events can still come out: nothing follows an error or the final `Stop`.
    fn alive(&self) -> bool {
        !self.failed && !self.normalizer.is_stopped()
    }

    /// Maps and normalizes one frame. A `tail` frame was completed only by the end of the body: if
    /// it does not read, the connection was cut, which is a network failure, not a bad response.
    fn step(self, frame: &F::Frame, tail: bool) -> (Self, Vec<Result<StreamEvent, Error>>) {
        if !self.alive() {
            return (self, Vec::new());
        }
        let (mapper, result) = self.mapper.clone().map(frame);
        let result = if tail {
            result.map_err(cut_off)
        } else {
            result
        };
        Self { mapper, ..self }.absorb(result)
    }

    /// Normalizes what the mapper produced. An error ends the stream, after what the mapper held.
    fn absorb(
        mut self,
        result: Result<Vec<StreamEvent>, Error>,
    ) -> (Self, Vec<Result<StreamEvent, Error>>) {
        let (events, failure) = match result {
            Ok(events) => (events, None),
            Err(err) => (self.mapper.release(), Some(err)),
        };
        let mut out = Vec::new();
        for event in events {
            let (normalizer, emitted) = self.normalizer.apply(event);
            self.normalizer = normalizer;
            out.extend(emitted.into_iter().map(Ok));
        }
        if let Some(err) = failure {
            self.failed = true;
            out.push(Err(err));
        }
        (self, out)
    }
}

/// A body that ended in the middle of a frame was cut.
fn cut_off(err: Error) -> Error {
    if err.kind() != ErrorKind::Decode {
        return err;
    }
    Error::new(
        ErrorKind::Network,
        "the stream ended before the response finished",
    )
    .with_provider(err.provider().unwrap_or_default())
}

/// The pure pipeline behind the object-safe interface the shell drives; `None` only while a chunk
/// is being fed.
impl<F, M> Decoder for Option<Pipeline<F, M>>
where
    F: Framing,
    M: Mapper<Frame = F::Frame>,
{
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<StreamEvent, Error>> {
        match self.take() {
            Some(pipeline) => {
                let (pipeline, out) = pipeline.feed(chunk);
                *self = Some(pipeline);
                out
            }
            None => Vec::new(),
        }
    }

    fn finish(self: Box<Self>) -> Vec<Result<StreamEvent, Error>> {
        (*self).map(Pipeline::finish).unwrap_or_default()
    }
}

#[cfg(any(
    feature = "openai",
    feature = "anthropic",
    feature = "google",
    feature = "perplexity",
    feature = "cohere"
))]
impl Framing for SseDecoder {
    type Frame = SseEvent;

    fn feed(self, chunk: &[u8]) -> (Self, Vec<Result<SseEvent, Error>>) {
        let (this, events) = SseDecoder::feed(self, chunk);
        (this, events.into_iter().map(Ok).collect())
    }

    fn finish(self) -> Result<Vec<SseEvent>, Error> {
        Ok(SseDecoder::finish(self))
    }
}

#[cfg(test)]
mod tests {
    //! The pipeline is protocol-independent: a protocol made up here, with its own framing and
    //! mapper, gets the same guarantees as the real ones without writing any of them.

    use super::*;
    use crate::ai::normalize::check_order;
    use crate::provider::{Meta, StopReason};

    /// Frames are lines; a line that is not ended by `\n` is completed only by the end.
    #[derive(Clone, Debug, Default)]
    struct Lines(String);

    impl Framing for Lines {
        type Frame = String;

        fn feed(mut self, chunk: &[u8]) -> (Self, Vec<Result<String, Error>>) {
            self.0.push_str(&String::from_utf8_lossy(chunk));
            let mut frames = Vec::new();
            while let Some(at) = self.0.find('\n') {
                frames.push(Ok(self.0[..at].to_owned()));
                self.0.drain(..=at);
            }
            (self, frames)
        }

        fn finish(self) -> Result<Vec<String>, Error> {
            Ok(if self.0.is_empty() {
                Vec::new()
            } else {
                vec![self.0]
            })
        }
    }

    /// `t:<text>` is text, `stop` stops, `hold:<text>` is text held back until released, anything
    /// else does not decode.
    #[derive(Clone, Debug, Default)]
    struct Toy {
        held: Vec<String>,
    }

    impl Mapper for Toy {
        type Frame = String;

        fn map(mut self, frame: &String) -> (Self, Result<Vec<StreamEvent>, Error>) {
            let text = |text: &str| StreamEvent::TextDelta {
                index: 0,
                text: text.into(),
            };
            let result = if let Some(t) = frame.strip_prefix("t:") {
                Ok(vec![text(t)])
            } else if let Some(t) = frame.strip_prefix("hold:") {
                self.held.push(t.to_owned());
                Ok(Vec::new())
            } else if frame == "stop" {
                let mut events: Vec<_> = self.release();
                events.push(StreamEvent::Stop {
                    reason: StopReason::EndTurn,
                    state: None,
                });
                Ok(events)
            } else {
                Err(Error::new(ErrorKind::Decode, "unreadable frame").with_provider("toy"))
            };
            (self, result)
        }

        fn release(&mut self) -> Vec<StreamEvent> {
            self.held
                .drain(..)
                .map(|t| StreamEvent::TextDelta { index: 0, text: t })
                .collect()
        }

        fn finish(self) -> Result<Vec<StreamEvent>, Error> {
            Err(Error::new(ErrorKind::Network, "no stop").with_provider("toy"))
        }
    }

    fn decode(body: &str, sizes: &[usize]) -> (Vec<StreamEvent>, Option<(ErrorKind, String)>) {
        let mut pipeline = Pipeline::of(Lines::default(), Toy::default());
        let mut items = Vec::new();
        let mut at = 0;
        for size in sizes.iter().copied().chain([body.len()]) {
            let end = (at + size).min(body.len());
            let (next, out) = pipeline.feed(&body.as_bytes()[at..end]);
            pipeline = next;
            items.extend(out);
            at = end;
        }
        items.extend(pipeline.finish());
        let mut events = Vec::new();
        let mut failure = None;
        for item in items {
            match item {
                Ok(event) => events.push(event),
                Err(err) => {
                    assert!(failure.is_none(), "nothing follows an error");
                    failure = Some((err.kind(), err.to_string()));
                }
            }
        }
        (events, failure)
    }

    fn text(events: &[StreamEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_made_up_protocol_comes_out_in_spec_order() {
        let (events, failure) = decode("t:Hel\nt:lo\nstop\n", &[]);
        assert_eq!(failure, None);
        check_order(&events).unwrap();
        assert!(matches!(
            events[0],
            StreamEvent::Start { meta: Meta { .. } }
        ));
        assert_eq!(text(&events), "Hello");
    }

    #[test]
    fn the_result_does_not_depend_on_how_the_body_is_split() {
        let body = "t:a\nhold:b\nt:c\nstop\nt:after the stop\n";
        let whole = decode(body, &[]);
        for at in 0..body.len() {
            assert_eq!(decode(body, &[at]), whole, "split at {at}");
        }
        assert_eq!(decode(body, &vec![1; body.len()]), whole);
        // Nothing comes out after the stop.
        assert_eq!(text(&whole.0), "acb");
    }

    #[test]
    fn an_error_ends_the_stream_after_what_was_held() {
        let (events, failure) = decode("t:a\nhold:b\n???\nt:never\nstop\n", &[]);
        assert_eq!(text(&events), "ab");
        assert_eq!(failure.unwrap().0, ErrorKind::Decode);
    }

    #[test]
    fn a_frame_cut_short_by_the_end_of_the_body_is_a_network_failure() {
        let (events, failure) = decode("t:a\n???", &[]);
        assert_eq!(text(&events), "a");
        assert_eq!(
            failure,
            Some((
                ErrorKind::Network,
                "the stream ended before the response finished (provider: toy)".into()
            ))
        );
    }

    #[test]
    fn a_body_that_ends_without_a_stop_releases_then_asks_the_mapper() {
        let (events, failure) = decode("t:a\nhold:b\n", &[]);
        assert_eq!(text(&events), "ab");
        assert_eq!(failure.unwrap().0, ErrorKind::Network);
    }
}
