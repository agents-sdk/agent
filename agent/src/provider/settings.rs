//! Portable request settings whose values are a closed scale: reasoning effort and tool choice.
//! Pure data (RFC 0010).

/// How much the model reasons before and while answering, on the scale pi and the AI SDK share.
/// Which values a model accepts is model-specific; [`ModelInfo::efforts`](super::ModelInfo::efforts)
/// lists them when the catalog knows. A protocol whose wire format cannot express a value reports
/// it with a [`Warning`](super::Warning) instead of sending something else.
///
/// ```
/// use agent::provider::{Effort, ModelId, Request};
///
/// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_reasoning(Effort::Low);
/// assert_eq!(request.reasoning, Some(Effort::Low));
/// assert_eq!(Effort::XHigh.name(), "xhigh");
/// # Ok::<(), agent::Error>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Effort {
    /// No reasoning.
    None,
    /// The least reasoning a model does when it reasons.
    Minimal,
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// Extra high.
    XHigh,
    /// The most the model can do.
    Max,
}

impl Effort {
    /// Every value, lowest first.
    ///
    /// ```
    /// assert_eq!(agent::provider::Effort::ALL.len(), 7);
    /// ```
    pub const ALL: [Effort; 7] = [
        Effort::None,
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];

    /// The value's name in wire formats and the catalog: `none`, `minimal`, `low`, `medium`,
    /// `high`, `xhigh`, `max`.
    ///
    /// ```
    /// assert_eq!(agent::provider::Effort::Medium.name(), "medium");
    /// ```
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Effort::None => "none",
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }

    /// The value with this name; `None` for any other string.
    ///
    /// ```
    /// use agent::provider::Effort;
    ///
    /// assert_eq!(Effort::from_name("max"), Some(Effort::Max));
    /// assert_eq!(Effort::from_name("adaptive"), None);
    /// ```
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|effort| effort.name() == name)
    }
}

/// Whether, and which, tools the model must call.
///
/// ```
/// use agent::provider::{ModelId, Request, ToolChoice};
///
/// // The last turn of a run: answer, no more tool calls.
/// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_tool_choice(ToolChoice::None);
/// assert_eq!(request.tool_choice, Some(ToolChoice::None));
/// # Ok::<(), agent::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToolChoice {
    /// The model decides.
    Auto,
    /// No tool calls.
    None,
    /// At least one tool call, any tool.
    Required,
    /// A call to this tool.
    Tool(String),
}

impl ToolChoice {
    /// A call to the tool `name`.
    ///
    /// ```
    /// use agent::provider::ToolChoice;
    ///
    /// assert_eq!(ToolChoice::tool("extract"), ToolChoice::Tool("extract".into()));
    /// ```
    #[must_use]
    pub fn tool(name: impl Into<String>) -> Self {
        ToolChoice::Tool(name.into())
    }
}
