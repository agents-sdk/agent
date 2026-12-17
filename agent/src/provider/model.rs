use super::{Effort, EventStream, ModelId, Request};

/// A source of model responses: a vendor, a gateway, a local engine, or a test double.
///
/// The only required method is [`stream`](Self::stream). Every method added later has a default
/// implementation, and new capabilities (embeddings, …) get new traits, so existing implementations
/// never break.
///
/// A provider only maps its wire events to [`StreamEvent`](super::StreamEvent)s. Accumulating them,
/// parsing partial tool-argument JSON, computing usage and cost, and handling cancellation are the
/// library's job.
///
/// ```
/// use agent::provider::{EventStream, Meta, Provider, Request, StopReason, StreamEvent};
///
/// struct Echo;
///
/// impl Provider for Echo {
///     fn stream(&self, req: Request) -> EventStream {
///         let text = req.messages.last().map(|m| m.text()).unwrap_or_default();
///         EventStream::from_events([
///             Ok(StreamEvent::Start { meta: Meta::default() }),
///             Ok(StreamEvent::TextDelta { index: 0, text }),
///             Ok(StreamEvent::Stop { reason: StopReason::EndTurn, state: None }),
///         ])
///     }
/// }
/// ```
pub trait Provider: Send + Sync + 'static {
    /// Starts one response. Cancelling it means dropping the returned stream.
    fn stream(&self, req: Request) -> EventStream;

    /// What this provider knows about a model, if anything. The model catalog is used otherwise.
    fn model_info(&self, model: &ModelId) -> Option<ModelInfo> {
        let _ = model;
        None
    }
}

/// What is known about a model.
///
/// ```
/// use agent::provider::{Level, ModelId, ModelInfo};
///
/// let info = ModelInfo::new(ModelId::parse("openai/gpt-5")?)
///     .with_context_window(400_000)
///     .with_max_output_tokens(128_000)
///     .with_level(Level::AgentReady);
/// assert_eq!(info.max_output_tokens, Some(128_000));
/// # Ok::<(), agent::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ModelInfo {
    /// The model.
    pub id: ModelId,
    /// The context window in tokens.
    pub context_window: Option<u32>,
    /// The maximum output tokens.
    pub max_output_tokens: Option<u32>,
    /// The capability level this provider reaches with this model, as the conformance suite rates
    /// it. `None`: not rated.
    pub level: Option<Level>,
    /// The reasoning efforts the model accepts, as the catalog lists them. `None`: not known;
    /// `Some(vec![])`: the model takes no effort setting. Information for applications: protocols
    /// send what the request asks either way.
    pub efforts: Option<Vec<Effort>>,
}

/// How much of the spec a provider reaches with a model, rated by the conformance suite and written
/// "spec v1 · L3". Each level includes the ones below it, so levels compare: `level >= Level::Tools`.
///
/// ```
/// use agent::provider::Level;
///
/// assert!(Level::AgentReady > Level::Tools);
/// assert_eq!(Level::AgentReady.number(), 3);
/// assert_eq!(Level::from_number(3), Some(Level::AgentReady));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Level {
    /// L1: streamed text, stop reasons, usage, error classification.
    Text,
    /// L2: tool calls and results, parallel tool calls.
    Tools,
    /// L3: streamed tool arguments, abort with partial results, long conversations, structured
    /// output.
    AgentReady,
    /// L4: thinking stream, signature replay, correct degradation on a cross-model switch.
    Reasoning,
    /// L5: image and document input, prompt caching, native JSON Schema mode.
    Complete,
}

impl Level {
    /// The level's number, 1 to 5: the `N` of "L`N`".
    ///
    /// ```
    /// assert_eq!(agent::provider::Level::Text.number(), 1);
    /// ```
    #[must_use]
    pub fn number(self) -> u8 {
        match self {
            Self::Text => 1,
            Self::Tools => 2,
            Self::AgentReady => 3,
            Self::Reasoning => 4,
            Self::Complete => 5,
        }
    }

    /// The level numbered `number`, if this version knows it.
    ///
    /// ```
    /// use agent::provider::Level;
    ///
    /// assert_eq!(Level::from_number(2), Some(Level::Tools));
    /// assert_eq!(Level::from_number(9), None);
    /// ```
    #[must_use]
    pub fn from_number(number: u8) -> Option<Self> {
        Some(match number {
            1 => Self::Text,
            2 => Self::Tools,
            3 => Self::AgentReady,
            4 => Self::Reasoning,
            5 => Self::Complete,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "L{}", self.number())
    }
}

impl ModelInfo {
    /// Information about `id` with nothing else known.
    ///
    /// ```
    /// use agent::provider::{ModelId, ModelInfo};
    ///
    /// // Nothing known: the model runs on protocol defaults.
    /// let info = ModelInfo::new(ModelId::parse("ollama/llama4")?);
    /// assert_eq!((info.context_window, info.level), (None, None));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn new(id: ModelId) -> Self {
        Self {
            id,
            context_window: None,
            max_output_tokens: None,
            level: None,
            efforts: None,
        }
    }

    /// Sets the context window.
    ///
    /// ```
    /// use agent::provider::{ModelId, ModelInfo};
    ///
    /// let info = ModelInfo::new(ModelId::parse("openai/gpt-5")?).with_context_window(400_000);
    /// assert_eq!(info.context_window, Some(400_000));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_context_window(mut self, tokens: u32) -> Self {
        self.context_window = Some(tokens);
        self
    }

    /// Sets the maximum output tokens.
    ///
    /// ```
    /// use agent::provider::{ModelId, ModelInfo};
    ///
    /// let info = ModelInfo::new(ModelId::parse("openai/gpt-5")?).with_max_output_tokens(128_000);
    /// assert_eq!(info.max_output_tokens, Some(128_000));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_max_output_tokens(mut self, tokens: u32) -> Self {
        self.max_output_tokens = Some(tokens);
        self
    }

    /// Sets the capability level.
    ///
    /// ```
    /// use agent::provider::{Level, ModelId, ModelInfo};
    ///
    /// let info = ModelInfo::new(ModelId::parse("openai/gpt-5")?).with_level(Level::Tools);
    /// assert!(info.level >= Some(Level::Tools));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_level(mut self, level: Level) -> Self {
        self.level = Some(level);
        self
    }

    /// Sets the reasoning efforts the model accepts.
    ///
    /// ```
    /// use agent::provider::{Effort, ModelId, ModelInfo};
    ///
    /// let info = ModelInfo::new(ModelId::parse("anthropic/claude-haiku-5-5")?)
    ///     .with_efforts(vec![Effort::Low, Effort::Medium, Effort::High]);
    /// assert!(info.efforts.is_some_and(|e| e.contains(&Effort::Low)));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_efforts(mut self, efforts: Vec<Effort>) -> Self {
        self.efforts = Some(efforts);
        self
    }
}
