//! What the `prepare` hook sees before a model call and what it may change. Pure data.

use super::context::RunContext;
use crate::ai::Model;
use crate::provider::{Effort, Json, Message, ModelId, ToolChoice};

/// The model call about to be made. Given to [`Hooks::prepare`](super::Hooks::prepare).
///
/// ```
/// use agent::core::{Prepared, Upcoming};
/// use agent::provider::ToolChoice;
///
/// // On the fifth call, ask for an answer instead of more tool calls.
/// fn last_call(upcoming: &Upcoming) -> Option<Prepared> {
///     (upcoming.turn == 5).then(|| Prepared::new().with_tool_choice(ToolChoice::None))
/// }
/// # let _ = last_call;
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Upcoming<M = Message> {
    /// The number the turn will have, from 1.
    pub turn: u32,
    /// The history the request will be built from.
    pub history: Vec<M>,
    /// The agent's model.
    pub model: ModelId,
    /// The names of the agent's tools, in registration order.
    pub tools: Vec<String>,
    /// The run's context.
    pub context: RunContext,
}

impl<M> Upcoming<M> {
    /// The first call of a run on `history`, with no tools: for tests of a `prepare` hook.
    ///
    /// ```
    /// use agent::core::Upcoming;
    /// use agent::provider::ModelId;
    ///
    /// let upcoming = Upcoming::new(
    ///     ModelId::parse("openai/gpt-5")?,
    ///     vec![agent::Message::user("hi")],
    /// );
    /// assert_eq!(upcoming.turn, 1);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn new(model: ModelId, history: Vec<M>) -> Self {
        Self {
            turn: 1,
            history,
            model,
            tools: Vec::new(),
            context: RunContext::new(),
        }
    }
}

/// What the `prepare` hook changes. Everything unset stays as the agent has it.
///
/// `history` replaces the run's history from then on (as `compact` does) and is emitted as
/// `Event::Compacted`; every other field applies to this one model call only, so a hook that wants
/// a change to last returns it on every call.
///
/// ```
/// use agent::core::Prepared;
/// use agent::provider::{Effort, ToolChoice};
///
/// let changes: Prepared = Prepared::new()
///     .with_system("Answer in one sentence.")
///     .with_tools(["search"])
///     .with_reasoning(Effort::Low)
///     .with_tool_choice(ToolChoice::Required);
/// assert_eq!(changes.tools.as_deref(), Some(&["search".to_owned()][..]));
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Prepared<M = Message> {
    /// The history to continue with; checked first (a call cut from its result is refused).
    pub history: Option<Vec<M>>,
    /// Another model for this call.
    pub model: Option<Model>,
    /// Another system prompt for this call.
    pub system: Option<String>,
    /// The registered tools offered in this call, by name; unknown names are reported as warnings.
    pub tools: Option<Vec<String>>,
    /// The reasoning effort of this call.
    pub reasoning: Option<Effort>,
    /// The tool choice of this call.
    pub tool_choice: Option<ToolChoice>,
    /// The provider options of this call, replacing the agent's (it has none of its own yet).
    pub provider_options: Option<Json>,
}

impl<M> Default for Prepared<M> {
    fn default() -> Self {
        Self {
            history: None,
            model: None,
            system: None,
            tools: None,
            reasoning: None,
            tool_choice: None,
            provider_options: None,
        }
    }
}

impl<M: Clone> Upcoming<M> {
    /// The call as it will be once `changes` apply: what the next `prepare` layer sees.
    pub(crate) fn apply(&mut self, changes: &Prepared<M>) {
        if let Some(history) = &changes.history {
            self.history.clone_from(history);
        }
        if let Some(model) = &changes.model {
            self.model = model.id().clone();
        }
        if let Some(tools) = &changes.tools {
            self.tools.clone_from(tools);
        }
    }
}

impl<M> Prepared<M> {
    /// No changes.
    ///
    /// ```
    /// let none: agent::core::Prepared = agent::core::Prepared::new();
    /// assert!(none.model.is_none() && none.history.is_none());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the history from now on.
    ///
    /// ```
    /// use agent::Message;
    /// use agent::core::Prepared;
    ///
    /// let changes =
    ///     Prepared::new().with_history(vec![Message::user("summary of the work so far")]);
    /// assert_eq!(changes.history.map(|h| h.len()), Some(1));
    /// ```
    #[must_use]
    pub fn with_history(mut self, history: Vec<M>) -> Self {
        self.history = Some(history);
        self
    }

    /// Uses another model for this call.
    ///
    /// ```
    /// use agent::core::Prepared;
    ///
    /// let cheap = agent::testing::Faux::new().model();
    /// let changes: Prepared = Prepared::new().with_model(cheap);
    /// assert!(changes.model.is_some());
    /// ```
    #[must_use]
    pub fn with_model(mut self, model: Model) -> Self {
        self.model = Some(model);
        self
    }

    /// Uses another system prompt for this call.
    ///
    /// ```
    /// let changes: agent::core::Prepared = agent::core::Prepared::new().with_system("Be brief.");
    /// assert_eq!(changes.system.as_deref(), Some("Be brief."));
    /// ```
    #[must_use]
    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    /// Offers only these registered tools in this call.
    ///
    /// ```
    /// let changes: agent::core::Prepared =
    ///     agent::core::Prepared::new().with_tools(["read", "search"]);
    /// assert_eq!(changes.tools.map(|t| t.len()), Some(2));
    /// ```
    #[must_use]
    pub fn with_tools<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tools = Some(names.into_iter().map(Into::into).collect());
        self
    }

    /// Sets the reasoning effort of this call.
    ///
    /// ```
    /// use agent::provider::Effort;
    ///
    /// let changes: agent::core::Prepared =
    ///     agent::core::Prepared::new().with_reasoning(Effort::High);
    /// assert_eq!(changes.reasoning, Some(Effort::High));
    /// ```
    #[must_use]
    pub fn with_reasoning(mut self, effort: Effort) -> Self {
        self.reasoning = Some(effort);
        self
    }

    /// Sets the tool choice of this call.
    ///
    /// ```
    /// use agent::provider::ToolChoice;
    ///
    /// let changes: agent::core::Prepared =
    ///     agent::core::Prepared::new().with_tool_choice(ToolChoice::None);
    /// assert_eq!(changes.tool_choice, Some(ToolChoice::None));
    /// ```
    #[must_use]
    pub fn with_tool_choice(mut self, choice: ToolChoice) -> Self {
        self.tool_choice = Some(choice);
        self
    }

    /// Sets the provider options of this call (keyed by provider, as `Request::provider_options`).
    ///
    /// ```
    /// use serde_json::json;
    ///
    /// let changes: agent::core::Prepared = agent::core::Prepared::new()
    ///     .with_provider_options(json!({ "anthropic": { "top_k": 20 } }));
    /// assert!(changes.provider_options.is_some());
    /// ```
    #[must_use]
    pub fn with_provider_options(mut self, options: Json) -> Self {
        self.provider_options = Some(options);
        self
    }

    /// `other`'s changes over these: a field `other` sets wins.
    pub(crate) fn then(self, other: Self) -> Self {
        Self {
            history: other.history.or(self.history),
            model: other.model.or(self.model),
            system: other.system.or(self.system),
            tools: other.tools.or(self.tools),
            reasoning: other.reasoning.or(self.reasoning),
            tool_choice: other.tool_choice.or(self.tool_choice),
            provider_options: other.provider_options.or(self.provider_options),
        }
    }
}
