use super::{Json, ToolCallId};

/// One message in a conversation.
///
/// Serializes to wire v1 (`{"v": 1, "role": .., "content": [..], "meta": {..}}`), which is read
/// leniently: unknown fields are ignored and unknown content types become [`Content::Unknown`].
///
/// ```
/// use agent::provider::{Content, Message, Role};
///
/// let msg = Message::user("hello");
/// assert_eq!(msg.role, Role::User);
/// assert_eq!(msg.text(), "hello");
/// assert!(matches!(&msg.content[..], [Content::Text(_)]));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Message {
    /// Who produced the message.
    pub role: Role,
    /// The content blocks, in order.
    pub content: Vec<Content>,
    /// Optional metadata about where the message came from.
    pub meta: Meta,
}

impl Message {
    /// A message with the given role and content and empty metadata.
    #[must_use]
    pub fn new(role: Role, content: Vec<Content>) -> Self {
        Self {
            role,
            content,
            meta: Meta::default(),
        }
    }

    /// A system message holding one text block.
    #[must_use]
    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Role::System, vec![Content::text(text)])
    }

    /// A user message holding one text block.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Role::User, vec![Content::text(text)])
    }

    /// An assistant message holding one text block.
    #[must_use]
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::new(Role::Assistant, vec![Content::text(text)])
    }

    /// Appends a content block.
    ///
    /// ```
    /// use agent::provider::{Content, Media, Message};
    ///
    /// let msg = Message::user("what is in this image?")
    ///     .with(Content::Image(Media::url("image/png", "https://example.com/a.png")));
    /// assert_eq!(msg.content.len(), 2);
    /// ```
    #[must_use]
    pub fn with(mut self, content: Content) -> Self {
        self.content.push(content);
        self
    }

    /// Replaces the metadata.
    #[must_use]
    pub fn with_meta(mut self, meta: Meta) -> Self {
        self.meta = meta;
        self
    }

    /// All text blocks concatenated, in order. Reasoning is not included.
    #[must_use]
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|c| match c {
                Content::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The tool calls in this message, in order.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(|c| match c {
            Content::ToolCall(call) => Some(call),
            _ => None,
        })
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self::user(text)
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::user(text)
    }
}

/// Who produced a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Role {
    /// Instructions for the model.
    System,
    /// The user.
    User,
    /// The model.
    Assistant,
    /// Results of client-executed tool calls.
    Tool,
}

/// Metadata about where a message came from. Every field is optional.
///
/// ```
/// use agent::provider::Meta;
///
/// let meta = Meta::default().with_provider("anthropic").with_model("claude-sonnet-4-5");
/// assert_eq!(meta.provider.as_deref(), Some("anthropic"));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Meta {
    /// The provider that produced the message.
    pub provider: Option<String>,
    /// The model that produced the message, without the provider prefix.
    pub model: Option<String>,
    /// The provider's response ID.
    pub response_id: Option<String>,
    /// The provider's ID for the HTTP request, from the response header its protocol names; what a
    /// provider's support asks for.
    pub request_id: Option<String>,
    /// An opaque continuation token; see [`ProviderState`].
    pub state: Option<ProviderState>,
}

impl Meta {
    /// Sets the provider.
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    /// Sets the model.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Sets the response ID.
    #[must_use]
    pub fn with_response_id(mut self, id: impl Into<String>) -> Self {
        self.response_id = Some(id.into());
        self
    }

    /// Sets the request ID.
    ///
    /// ```
    /// let meta = agent::provider::Meta::default().with_request_id("req_1");
    /// assert_eq!(meta.request_id.as_deref(), Some("req_1"));
    /// ```
    #[must_use]
    pub fn with_request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }

    /// Sets the continuation token.
    #[must_use]
    pub fn with_state(mut self, state: ProviderState) -> Self {
        self.state = Some(state);
        self
    }
}

/// An opaque continuation token, such as OpenAI Responses' `previous_response_id`.
///
/// Only the provider named in it reads it; every other provider ignores it. This is how stateful
/// sessions work without changing any other type.
///
/// ```
/// use agent::provider::ProviderState;
/// use serde_json::json;
///
/// let state = ProviderState::new("openai", json!({ "previous_response_id": "resp_1" }));
/// assert_eq!(state.provider, "openai");
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ProviderState {
    /// The provider that produced and can read this state.
    pub provider: String,
    /// Provider-defined data.
    pub data: Json,
}

impl ProviderState {
    /// Creates a continuation token owned by `provider`.
    #[must_use]
    pub fn new(provider: impl Into<String>, data: Json) -> Self {
        Self {
            provider: provider.into(),
            data,
        }
    }
}

/// One content block.
///
/// Content is shared by input and output; the direction comes from the message's [`Role`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Content {
    /// Text, possibly with citations.
    Text(Text),
    /// An image.
    Image(Media),
    /// A document such as a PDF.
    Document(Media),
    /// Audio.
    Audio(Media),
    /// Model reasoning, in plain text or as an encrypted block.
    Reasoning(Reasoning),
    /// A request to call a tool.
    ToolCall(ToolCall),
    /// The result of a tool call.
    ToolResult(ToolResult),
    /// Content this version does not recognize, kept unchanged so it can be sent back to the
    /// provider that produced it.
    Unknown(Unknown),
}

impl Content {
    /// A text block.
    ///
    /// ```
    /// use agent::provider::Content;
    ///
    /// assert!(matches!(Content::text("hi"), Content::Text(t) if t.text == "hi"));
    /// ```
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(Text::new(text))
    }
}

/// A text block.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Text {
    /// The text.
    pub text: String,
    /// Citations and other annotations on the text.
    pub annotations: Vec<Annotation>,
}

impl Text {
    /// Text without annotations.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            annotations: Vec::new(),
        }
    }
}

/// An annotation on a text block.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Annotation {
    /// A citation of a source.
    Citation {
        /// The source URL, if any.
        url: Option<String>,
        /// The source title, if any.
        title: Option<String>,
        /// The cited passage, if any.
        quote: Option<String>,
    },
    /// An annotation this version does not recognize.
    Unknown(Unknown),
}

/// Binary or remote media.
///
/// ```
/// use agent::provider::{Media, MediaSource};
///
/// let png = Media::base64("image/png", "iVBORw0KGgo=");
/// assert!(matches!(png.source, MediaSource::Base64(_)));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Media {
    /// The MIME type, such as `image/png` or `application/pdf`.
    pub mime: String,
    /// Where the bytes are.
    pub source: MediaSource,
}

impl Media {
    /// Media given as base64-encoded bytes.
    #[must_use]
    pub fn base64(mime: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            mime: mime.into(),
            source: MediaSource::Base64(data.into()),
        }
    }

    /// Media the provider fetches from a URL.
    #[must_use]
    pub fn url(mime: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            mime: mime.into(),
            source: MediaSource::Url(url.into()),
        }
    }
}

/// Where media bytes are.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MediaSource {
    /// Base64-encoded bytes.
    Base64(String),
    /// A URL the provider fetches.
    Url(String),
}

/// Model reasoning.
///
/// Providers that sign reasoning (to verify it when it is sent back) set `signature`; providers that
/// only return encrypted reasoning set `encrypted` and leave `text` empty. When a conversation moves to
/// another provider, signed and encrypted reasoning is degraded by rule.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Reasoning {
    /// The reasoning text; empty when only an encrypted form is available.
    pub text: String,
    /// The provider's signature over the reasoning.
    pub signature: Option<String>,
    /// The provider's encrypted reasoning block.
    pub encrypted: Option<String>,
}

impl Reasoning {
    /// Plain-text reasoning.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// Who executes a tool call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Executor {
    /// The client (the agent) runs the tool and sends back a [`ToolResult`].
    #[default]
    Client,
    /// The provider already ran the tool server-side (web search, code execution, …).
    Provider,
}

/// A request from the model to call a tool.
///
/// ```
/// use agent::provider::{Executor, ToolCall};
/// use serde_json::json;
///
/// let call = ToolCall::new("call_1", "weather", json!({ "city": "Shanghai" }));
/// assert_eq!(call.executor, Executor::Client);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ToolCall {
    /// The call's ID; the matching [`ToolResult`] carries the same ID.
    pub id: ToolCallId,
    /// The tool name.
    pub name: String,
    /// The arguments. If the model produced invalid JSON, this is a JSON string holding the raw text.
    pub args: Json,
    /// Who runs the tool.
    pub executor: Executor,
}

impl ToolCall {
    /// A client-executed tool call.
    #[must_use]
    pub fn new(id: impl Into<ToolCallId>, name: impl Into<String>, args: Json) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            args,
            executor: Executor::Client,
        }
    }

    /// Sets who runs the tool.
    #[must_use]
    pub fn with_executor(mut self, executor: Executor) -> Self {
        self.executor = executor;
        self
    }
}

impl From<&str> for ToolCallId {
    fn from(id: &str) -> Self {
        Self::new(id)
    }
}

impl From<String> for ToolCallId {
    fn from(id: String) -> Self {
        Self::new(id)
    }
}

/// The result of a tool call.
///
/// ```
/// use agent::provider::ToolResult;
///
/// let ok = ToolResult::text("call_1", "Sunny, 22°C");
/// let err = ToolResult::error("call_2", "city not found");
/// assert!(!ok.is_error && err.is_error);
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ToolResult {
    /// The ID of the call this answers.
    pub call_id: ToolCallId,
    /// What the model sees.
    pub content: Vec<Content>,
    /// Whether the tool failed. The model sees the error and may correct itself.
    pub is_error: bool,
    /// Data for the application, never sent to a model: what a UI renders, a diff, structured
    /// output. Kept with the history and in wire v1.
    pub details: Option<Json>,
}

impl ToolResult {
    /// A successful result with the given content.
    #[must_use]
    pub fn new(call_id: impl Into<ToolCallId>, content: Vec<Content>) -> Self {
        Self {
            call_id: call_id.into(),
            content,
            is_error: false,
            details: None,
        }
    }

    /// A successful text result.
    #[must_use]
    pub fn text(call_id: impl Into<ToolCallId>, text: impl Into<String>) -> Self {
        Self::new(call_id, vec![Content::text(text)])
    }

    /// A failed result; `message` is shown to the model.
    #[must_use]
    pub fn error(call_id: impl Into<ToolCallId>, message: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(call_id, message)
        }
    }

    /// Attaches data for the application; models never see it.
    ///
    /// ```
    /// use agent::provider::ToolResult;
    /// use serde_json::json;
    ///
    /// let result = ToolResult::text("call_1", "Wrote 3 lines")
    ///     .with_details(json!({ "diff": "+a\n+b\n+c" }));
    /// assert_eq!(result.details.unwrap()["diff"], "+a\n+b\n+c");
    /// ```
    #[must_use]
    pub fn with_details(mut self, details: Json) -> Self {
        self.details = Some(details);
        self
    }

    /// The text parts of the result, joined, as `Message::text` joins a message's (RFC 0007).
    ///
    /// ```
    /// use agent::provider::ToolResult;
    ///
    /// assert_eq!(ToolResult::text("call_1", "Sunny").content_text(), "Sunny");
    /// ```
    #[must_use]
    pub fn content_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|c| match c {
                Content::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Data this version does not recognize, kept unchanged.
///
/// ```
/// use agent::provider::Unknown;
/// use serde_json::json;
///
/// let u = Unknown::new("server_tool_use", json!({ "type": "server_tool_use" }));
/// assert_eq!(u.kind, "server_tool_use");
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Unknown {
    /// The provider it came from, if known.
    pub provider: Option<String>,
    /// The type name as it appeared (the wire `type` field, or the vendor's event name).
    pub kind: String,
    /// The original JSON.
    pub raw: Json,
}

impl Unknown {
    /// Unrecognized data of the given kind.
    #[must_use]
    pub fn new(kind: impl Into<String>, raw: Json) -> Self {
        Self {
            provider: None,
            kind: kind.into(),
            raw,
        }
    }

    /// Records which provider produced it.
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }
}
