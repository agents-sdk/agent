use super::{Content, Executor, Meta, ProviderState, ToolCallId, Unknown};

/// One event in a model's response stream.
///
/// Ordering, asserted by the conformance suite:
///
/// - the first event is [`Start`](Self::Start) and the last is the single [`Stop`](Self::Stop);
/// - deltas for one `index` are contiguous and end with [`BlockDone`](Self::BlockDone);
/// - every [`ToolCallStart`](Self::ToolCallStart) has a matching [`ToolCallEnd`](Self::ToolCallEnd);
/// - [`Usage`](Self::Usage) may appear several times, never decreases, and the last value is final;
/// - after an abort the stream still ends with `Stop { reason: StopReason::Aborted, .. }`.
///
/// Providers only emit these; accumulating them into a [`Message`](super::Message) is the library's
/// job.
///
/// ```
/// use agent::provider::{Content, Meta, StopReason, StreamEvent};
///
/// // The smallest valid response: one text block.
/// let events = [
///     StreamEvent::Start { meta: Meta::default() },
///     StreamEvent::TextDelta { index: 0, text: "Hi".into() },
///     StreamEvent::BlockDone { index: 0, content: Content::text("Hi") },
///     StreamEvent::Stop { reason: StopReason::EndTurn, state: None },
/// ];
/// assert!(matches!(events.last(), Some(StreamEvent::Stop { .. })));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StreamEvent {
    /// The response started.
    Start {
        /// What is known about the response so far.
        meta: Meta,
    },
    /// A piece of text for the block at `index`.
    TextDelta {
        /// The content block index.
        index: u32,
        /// The new text.
        text: String,
    },
    /// A piece of reasoning for the block at `index`.
    ReasoningDelta {
        /// The content block index.
        index: u32,
        /// The new reasoning text.
        text: String,
    },
    /// A tool call started at `index`.
    ToolCallStart {
        /// The content block index.
        index: u32,
        /// The call ID.
        id: ToolCallId,
        /// The tool name.
        name: String,
        /// Who runs the tool.
        executor: Executor,
    },
    /// A fragment of a tool call's argument JSON.
    ToolCallDelta {
        /// The content block index.
        index: u32,
        /// The JSON fragment.
        json: String,
    },
    /// The tool call at `index` has all its arguments.
    ToolCallEnd {
        /// The content block index.
        index: u32,
    },
    /// The complete value of the block at `index`. When present it is authoritative over the
    /// accumulated deltas (it can carry signatures, annotations and media the deltas cannot).
    BlockDone {
        /// The content block index.
        index: u32,
        /// The complete block.
        content: Content,
    },
    /// Usage so far. Values never decrease; the last one is final.
    Usage(Usage),
    /// A setting of the request that did not take effect as asked (RFC 0010): the protocol could
    /// not express it, or had to leave it out. Comes after `Start` and before `Stop`; it belongs to
    /// no block and changes nothing that is accumulated.
    Warning(Warning),
    /// What the transport knows about the response: its HTTP status and headers. Sent right
    /// after `Start` (with the warnings) by transports that have it; never by a protocol's
    /// decoder.
    Transport(TransportInfo),
    /// The response ended.
    Stop {
        /// Why it ended.
        reason: StopReason,
        /// A continuation token, if the provider issues one.
        state: Option<ProviderState>,
    },
    /// An event this version does not recognize.
    Unknown(Unknown),
}

/// Why a response ended.
///
/// ```
/// use agent::provider::StopReason;
///
/// fn finished(reason: &StopReason) -> bool {
///     matches!(reason, StopReason::EndTurn | StopReason::StopSequence)
/// }
/// assert!(finished(&StopReason::EndTurn));
/// assert!(!finished(&StopReason::MaxTokens));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StopReason {
    /// The model finished its turn.
    EndTurn,
    /// The model is waiting for tool results.
    ToolUse,
    /// The output-token limit was reached.
    MaxTokens,
    /// A stop sequence was produced.
    StopSequence,
    /// The provider's content filter stopped the response.
    ContentFilter,
    /// The response was cancelled; the content is a prefix of what was streamed.
    Aborted,
    /// A reason this version does not recognize, as the provider wrote it.
    Unknown(String),
}

/// Token usage and cost.
///
/// Accounting (identical for every provider):
///
/// | field | meaning |
/// | --- | --- |
/// | `input` | input tokens, **excluding** cache reads and writes |
/// | `cache_read` / `cache_write` | input tokens read from / written to the prompt cache |
/// | `output` | output tokens, **including** reasoning tokens |
/// | `reasoning` | the part of `output` that is reasoning; informational, never billed twice |
/// | `cost` | US dollars from catalog prices; `None` when a price is unknown — never guessed |
///
/// Total input is `input + cache_read + cache_write`.
///
/// ```
/// use agent::provider::Usage;
///
/// let u = Usage::new(100, 20).with_cache(800, 0);
/// assert_eq!(u.total_input(), 900);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Usage {
    /// Input tokens, excluding cache reads and writes.
    pub input: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read: u64,
    /// Input tokens written to the prompt cache.
    pub cache_write: u64,
    /// Output tokens, including reasoning.
    pub output: u64,
    /// The part of `output` that is reasoning.
    pub reasoning: u64,
    /// Cost in US dollars, when the provider reports it or a pricing middleware sets it. The
    /// framework holds no prices.
    pub cost: Option<f64>,
}

impl Usage {
    /// Usage with the given input and output tokens.
    ///
    /// ```
    /// let usage = agent::provider::Usage::new(1200, 300);
    /// assert_eq!((usage.input, usage.output, usage.cost), (1200, 300, None));
    /// ```
    #[must_use]
    pub fn new(input: u64, output: u64) -> Self {
        Self {
            input,
            output,
            ..Self::default()
        }
    }

    /// Sets cache reads and writes.
    ///
    /// ```
    /// let usage = agent::provider::Usage::new(200, 50).with_cache(1000, 0);
    /// assert_eq!(usage.cache_read, 1000);
    /// ```
    #[must_use]
    pub fn with_cache(mut self, read: u64, write: u64) -> Self {
        self.cache_read = read;
        self.cache_write = write;
        self
    }

    /// Sets the reasoning part of the output.
    ///
    /// ```
    /// let usage = agent::provider::Usage::new(100, 500).with_reasoning(400);
    /// assert!(usage.reasoning <= usage.output); // output includes reasoning
    /// ```
    #[must_use]
    pub fn with_reasoning(mut self, reasoning: u64) -> Self {
        self.reasoning = reasoning;
        self
    }

    /// Sets the cost in US dollars.
    ///
    /// ```
    /// let usage = agent::provider::Usage::new(100, 50).with_cost(0.0012);
    /// assert_eq!(usage.cost, Some(0.0012));
    /// ```
    #[must_use]
    pub fn with_cost(mut self, usd: f64) -> Self {
        self.cost = Some(usd);
        self
    }

    /// `input + cache_read + cache_write`.
    ///
    /// ```
    /// let usage = agent::provider::Usage::new(200, 50).with_cache(1000, 30);
    /// assert_eq!(usage.total_input(), 1230);
    /// ```
    #[must_use]
    pub fn total_input(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

impl std::ops::Add for Usage {
    type Output = Usage;

    /// Sums two usages, as when adding up the turns of a run. The cost is known only if both are.
    ///
    /// ```
    /// use agent::provider::Usage;
    ///
    /// let a = Usage::new(10, 5).with_cost(0.01);
    /// let b = Usage::new(20, 5);
    /// assert_eq!((a.clone() + a.clone()).cost, Some(0.02));
    /// assert_eq!((a + b).cost, None);
    /// ```
    fn add(self, other: Usage) -> Usage {
        Usage {
            input: self.input + other.input,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
            output: self.output + other.output,
            reasoning: self.reasoning + other.reasoning,
            cost: self.cost.zip(other.cost).map(|(a, b)| a + b),
        }
    }
}

/// A setting of a request that did not take effect as asked: sent in the stream, after `Start`,
/// instead of failing the request or dropping the setting silently (RFC 0010).
///
/// ```
/// use agent::provider::Warning;
///
/// let warning = Warning::unsupported("seed", "anthropic-messages has no seed; not sent");
/// assert_eq!(warning.setting.as_deref(), Some("seed"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Warning {
    /// The request setting it is about (`"seed"`, `"reasoning"`), if it is about one.
    pub setting: Option<String>,
    /// What happened, for people.
    pub message: String,
}

impl Warning {
    /// A warning about the request setting `setting`.
    ///
    /// ```
    /// let warning = agent::provider::Warning::unsupported("top_p", "ignored with thinking on");
    /// assert_eq!(warning.message, "ignored with thinking on");
    /// ```
    #[must_use]
    pub fn unsupported(setting: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            setting: Some(setting.into()),
            message: message.into(),
        }
    }

    /// A warning about nothing in particular.
    ///
    /// ```
    /// let warning = agent::provider::Warning::new("the response model differs from the request");
    /// assert!(warning.setting.is_none());
    /// ```
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            setting: None,
            message: message.into(),
        }
    }
}

/// What the transport knows about a response: its status and headers, for observability (rate
/// limits, request IDs, caching). Header names are lowercase; `set-cookie` is never kept.
///
/// ```
/// use agent::provider::TransportInfo;
///
/// let info = TransportInfo::new(200).with_header("X-RateLimit-Remaining", "42");
/// assert_eq!(info.header("x-ratelimit-remaining"), Some("42"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TransportInfo {
    /// The HTTP status.
    pub status: u16,
    /// The response headers, names lowercase, in the order received.
    pub headers: Vec<(String, String)>,
}

impl TransportInfo {
    /// A response with `status` and no headers.
    ///
    /// ```
    /// assert!(agent::provider::TransportInfo::new(200).headers.is_empty());
    /// ```
    #[must_use]
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
        }
    }

    /// Adds a header; the name is lowercased, and `set-cookie` is dropped.
    ///
    /// ```
    /// let info = agent::provider::TransportInfo::new(200).with_header("Set-Cookie", "session=1");
    /// assert!(info.headers.is_empty());
    /// ```
    #[must_use]
    pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        let name = name.to_ascii_lowercase();
        if name != "set-cookie" {
            self.headers.push((name, value.into()));
        }
        self
    }

    /// The first header named `name` (any case).
    ///
    /// ```
    /// let info = agent::provider::TransportInfo::new(200).with_header("request-id", "req_1");
    /// assert_eq!(info.header("Request-Id"), Some("req_1"));
    /// ```
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}
