use super::{EventStream, ModelId, Request};

/// A source of model responses: a vendor, a gateway, a local engine, or a test double.
///
/// The only required method is [`stream`](Self::stream). Every method added later has a default
/// implementation, and new capabilities (embeddings, …) get new traits, so existing implementations
/// never break.
///
/// Implementors map wire events to [`StreamEvent`](super::StreamEvent)s and supply stable block
/// indices within the response. Deltas for different indices can interleave. The stream ends with
/// one stop event or an error. The SDK normalizes events and folds the response for callers.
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
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ModelInfo {
    /// The model.
    pub id: ModelId,
    /// The context window in tokens.
    pub context_window: Option<u32>,
    /// The maximum output tokens.
    pub max_output_tokens: Option<u32>,
}

impl ModelInfo {
    /// Information about `id` with nothing else known.
    #[must_use]
    pub fn new(id: ModelId) -> Self {
        Self {
            id,
            context_window: None,
            max_output_tokens: None,
        }
    }

    /// Sets the context window.
    #[must_use]
    pub fn with_context_window(mut self, tokens: u32) -> Self {
        self.context_window = Some(tokens);
        self
    }

    /// Sets the maximum output tokens.
    #[must_use]
    pub fn with_max_output_tokens(mut self, tokens: u32) -> Self {
        self.max_output_tokens = Some(tokens);
        self
    }
}
