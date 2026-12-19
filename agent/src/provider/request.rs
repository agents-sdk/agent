use super::{Effort, Json, Message, ModelId, ToolChoice};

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
    /// Nucleus sampling: the probability mass to sample from.
    pub top_p: Option<f32>,
    /// A seed for sampling, for providers that offer repeatable sampling.
    pub seed: Option<u64>,
    /// Stop sequences.
    pub stop: Vec<String>,
    /// How much the model reasons (RFC 0010).
    pub reasoning: Option<Effort>,
    /// Whether, and which, tools the model must call.
    pub tool_choice: Option<ToolChoice>,
    /// Extra HTTP headers for this request, sent after the protocol's own and the key's; one with
    /// the same name (case-insensitive) as an earlier header replaces it. Providers that are not
    /// HTTP ignore them.
    pub headers: Vec<(String, String)>,
    /// A JSON Schema the output must follow (structured output).
    pub output_schema: Option<JsonSchema>,
    /// Vendor-specific options: a JSON object keyed by provider name.
    pub provider_options: Json,
}

impl Request {
    /// A request for `model` with nothing else set.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?);
    /// assert!(request.messages.is_empty() && request.tools.is_empty());
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn new(model: ModelId) -> Self {
        Self {
            model,
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            seed: None,
            stop: Vec::new(),
            reasoning: None,
            tool_choice: None,
            headers: Vec::new(),
            output_schema: None,
            provider_options: Json::Object(serde_json::Map::new()),
        }
    }

    /// Sets the system prompt.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_system("Be brief");
    /// assert_eq!(request.system.as_deref(), Some("Be brief"));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    /// Appends a message.
    ///
    /// ```
    /// use agent::provider::{Message, ModelId, Request};
    ///
    /// let request =
    ///     Request::new(ModelId::parse("openai/gpt-5")?).with_message(Message::user("hi"));
    /// assert_eq!(request.messages.len(), 1);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_message(mut self, message: Message) -> Self {
        self.messages.push(message);
        self
    }

    /// Replaces the conversation.
    ///
    /// ```
    /// use agent::provider::{Message, ModelId, Request};
    ///
    /// let history = vec![Message::user("hi"), Message::assistant("hello"), Message::user("bye")];
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_messages(history);
    /// assert_eq!(request.messages.len(), 3);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_messages(mut self, messages: Vec<Message>) -> Self {
        self.messages = messages;
        self
    }

    /// Appends a tool.
    ///
    /// ```
    /// use agent::provider::{JsonSchema, ModelId, Request, ToolSpec};
    /// use serde_json::json;
    ///
    /// let weather = ToolSpec::new(
    ///     "weather",
    ///     "Look up the weather for a city",
    ///     JsonSchema::new(
    ///         json!({ "type": "object", "properties": { "city": { "type": "string" } } }),
    ///     ),
    /// );
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_tool(weather);
    /// assert_eq!(request.tools[0].name, "weather");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_tool(mut self, tool: ToolSpec) -> Self {
        self.tools.push(tool);
        self
    }

    /// Sets the maximum output tokens.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_max_output_tokens(1024);
    /// assert_eq!(request.max_output_tokens, Some(1024));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_max_output_tokens(mut self, max: u32) -> Self {
        self.max_output_tokens = Some(max);
        self
    }

    /// Sets the sampling temperature.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_temperature(0.2);
    /// assert_eq!(request.temperature, Some(0.2));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    /// Sets nucleus sampling.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_top_p(0.9);
    /// assert_eq!(request.top_p, Some(0.9));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_top_p(mut self, top_p: f32) -> Self {
        self.top_p = Some(top_p);
        self
    }

    /// Sets the sampling seed.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_seed(7);
    /// assert_eq!(request.seed, Some(7));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = Some(seed);
        self
    }

    /// Sets the reasoning effort.
    ///
    /// ```
    /// use agent::provider::{Effort, ModelId, Request};
    ///
    /// let request =
    ///     Request::new(ModelId::parse("anthropic/claude-opus-5-5")?).with_reasoning(Effort::High);
    /// assert_eq!(request.reasoning, Some(Effort::High));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_reasoning(mut self, effort: Effort) -> Self {
        self.reasoning = Some(effort);
        self
    }

    /// Sets whether, and which, tools the model must call.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request, ToolChoice};
    ///
    /// let request =
    ///     Request::new(ModelId::parse("openai/gpt-5")?).with_tool_choice(ToolChoice::Required);
    /// assert_eq!(request.tool_choice, Some(ToolChoice::Required));
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_tool_choice(mut self, choice: ToolChoice) -> Self {
        self.tool_choice = Some(choice);
        self
    }

    /// Adds an HTTP header to this request.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request =
    ///     Request::new(ModelId::parse("openai/gpt-5")?).with_header("x-trace-id", "abc123");
    /// assert_eq!(
    ///     request.headers,
    ///     [("x-trace-id".to_owned(), "abc123".to_owned())]
    /// );
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    /// Appends a stop sequence.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    ///
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?)
    ///     .with_stop("END")
    ///     .with_stop("STOP");
    /// assert_eq!(request.stop, ["END", "STOP"]);
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_stop(mut self, stop: impl Into<String>) -> Self {
        self.stop.push(stop.into());
        self
    }

    /// Requires the output to follow a JSON Schema.
    ///
    /// ```
    /// use agent::provider::{JsonSchema, ModelId, Request};
    /// use serde_json::json;
    ///
    /// let schema = JsonSchema::new(
    ///     json!({ "type": "object", "properties": { "answer": { "type": "integer" } } }),
    /// );
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?).with_output_schema(schema);
    /// assert!(request.output_schema.is_some());
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn with_output_schema(mut self, schema: JsonSchema) -> Self {
        self.output_schema = Some(schema);
        self
    }

    /// Sets the options for one provider, replacing any earlier options for it.
    ///
    /// ```
    /// use agent::provider::{ModelId, Request};
    /// use serde_json::json;
    ///
    /// // Only the `openai` protocol reads the `openai` entry; others ignore it.
    /// let request = Request::new(ModelId::parse("openai/gpt-5")?)
    ///     .with_provider_options("openai", json!({ "reasoning_effort": "low" }));
    /// assert_eq!(request.provider_options["openai"]["reasoning_effort"], "low");
    /// # Ok::<(), agent::Error>(())
    /// ```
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
    ///
    /// ```
    /// use agent::provider::{JsonSchema, ToolSpec};
    ///
    /// let spec = ToolSpec::new(
    ///     "now",
    ///     "The current time",
    ///     JsonSchema::new(serde_json::json!({ "type": "object" })),
    /// );
    /// assert_eq!(spec.description, "The current time");
    /// ```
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
///
/// ```
/// use agent::provider::JsonSchema;
///
/// let schema = JsonSchema::new(serde_json::json!({ "type": "string" }));
/// assert_eq!(schema.as_json()["type"], "string");
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct JsonSchema(Json);

impl JsonSchema {
    /// Wraps a JSON Schema document.
    ///
    /// ```
    /// let schema = agent::provider::JsonSchema::new(serde_json::json!({ "type": "object" }));
    /// assert!(schema.as_json().is_object());
    /// ```
    #[must_use]
    pub fn new(schema: Json) -> Self {
        Self(schema)
    }

    /// The schema as JSON.
    ///
    /// ```
    /// let schema = agent::provider::JsonSchema::new(serde_json::json!({ "type": "integer" }));
    /// assert_eq!(schema.as_json()["type"], "integer");
    /// ```
    #[must_use]
    pub fn as_json(&self) -> &Json {
        &self.0
    }

    /// Consumes the schema, returning its JSON.
    ///
    /// ```
    /// let schema = agent::provider::JsonSchema::new(serde_json::json!({ "type": "integer" }));
    /// assert_eq!(schema.into_json(), serde_json::json!({ "type": "integer" }));
    /// ```
    #[must_use]
    pub fn into_json(self) -> Json {
        self.0
    }
}
