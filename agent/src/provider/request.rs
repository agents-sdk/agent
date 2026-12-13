use super::{Json, Message, ModelId};

/// Everything a provider needs to produce one response.
///
/// Parameters that are not set are not sent, so the provider's defaults apply. Vendor-specific
/// parameters go in [`provider_options`](Self::provider_options), namespaced by provider
/// (`{"anthropic": {..}}`); typed option structs live in the protocol modules.
///
/// ```
/// use agent::provider::{Message, ModelId, Request};
/// use serde_json::json;
///
/// let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-5")?)
///     .with_system("be brief")
///     .with_message(Message::user("hello"))
///     .with_max_output_tokens(1024)
///     .with_provider_options("anthropic", json!({ "top_k": 40 }));
/// assert_eq!(req.messages.len(), 1);
/// assert_eq!(req.provider_options["anthropic"]["top_k"], 40);
/// # Ok::<(), agent::provider::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Request {
    /// The model to call.
    pub model: ModelId,
    /// The system prompt.
    pub system: Option<String>,
    /// The conversation so far.
    pub messages: Vec<Message>,
    /// Tools the model may call.
    pub tools: Vec<ToolSpec>,
    /// Maximum output tokens.
    pub max_output_tokens: Option<u32>,
    /// Sampling temperature.
    pub temperature: Option<f32>,
    /// Stop sequences.
    pub stop: Vec<String>,
    /// A JSON Schema the output must follow (structured output).
    pub output_schema: Option<JsonSchema>,
    /// Vendor-specific options: a JSON object keyed by provider name.
    pub provider_options: Json,
}

impl Request {
    /// A request for `model` with nothing else set.
    #[must_use]
    pub fn new(model: ModelId) -> Self {
        Self {
            model,
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            stop: Vec::new(),
            output_schema: None,
            provider_options: Json::Object(serde_json::Map::new()),
        }
    }

    /// Sets the system prompt.
    #[must_use]
    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    /// Appends a message.
    #[must_use]
    pub fn with_message(mut self, message: Message) -> Self {
        self.messages.push(message);
        self
    }

    /// Replaces the conversation.
    #[must_use]
    pub fn with_messages(mut self, messages: Vec<Message>) -> Self {
        self.messages = messages;
        self
    }

    /// Appends a tool.
    #[must_use]
    pub fn with_tool(mut self, tool: ToolSpec) -> Self {
        self.tools.push(tool);
        self
    }

    /// Sets the maximum output tokens.
    #[must_use]
    pub fn with_max_output_tokens(mut self, max: u32) -> Self {
        self.max_output_tokens = Some(max);
        self
    }

    /// Sets the sampling temperature.
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    /// Appends a stop sequence.
    #[must_use]
    pub fn with_stop(mut self, stop: impl Into<String>) -> Self {
        self.stop.push(stop.into());
        self
    }

    /// Requires the output to follow a JSON Schema.
    #[must_use]
    pub fn with_output_schema(mut self, schema: JsonSchema) -> Self {
        self.output_schema = Some(schema);
        self
    }

    /// Sets the options for one provider, replacing any earlier options for it.
    #[must_use]
    pub fn with_provider_options(mut self, provider: impl Into<String>, options: Json) -> Self {
        if !self.provider_options.is_object() {
            self.provider_options = Json::Object(serde_json::Map::new());
        }
        if let Json::Object(map) = &mut self.provider_options {
            map.insert(provider.into(), options);
        }
        self
    }
}

/// A tool declaration, in neutral form. The protocol layer converts it to each vendor's format.
///
/// ```
/// use agent::provider::{JsonSchema, ToolSpec};
/// use serde_json::json;
///
/// let spec = ToolSpec::new(
///     "weather",
///     "Look up the weather for a city",
///     JsonSchema::new(json!({
///         "type": "object",
///         "properties": { "city": { "type": "string" } },
///         "required": ["city"]
///     })),
/// );
/// assert_eq!(spec.name, "weather");
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ToolSpec {
    /// The tool name the model uses.
    pub name: String,
    /// What the tool does — a prompt for the model.
    pub description: String,
    /// The JSON Schema of the arguments.
    pub parameters: JsonSchema,
}

impl ToolSpec {
    /// A tool declaration.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: JsonSchema,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }
}

/// A JSON Schema document.
///
/// Our own type, so no schema library ever appears in a public signature.
#[derive(Clone, Debug, PartialEq)]
pub struct JsonSchema(Json);

impl JsonSchema {
    /// Wraps a JSON Schema document.
    #[must_use]
    pub fn new(schema: Json) -> Self {
        Self(schema)
    }

    /// The schema as JSON.
    #[must_use]
    pub fn as_json(&self) -> &Json {
        &self.0
    }

    /// Consumes the schema, returning its JSON.
    #[must_use]
    pub fn into_json(self) -> Json {
        self.0
    }
}
