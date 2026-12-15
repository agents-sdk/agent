//! The requests the suite sends, one per scenario. Pure.

use serde_json::json;

use crate::provider::{
    Content, JsonSchema, Message, ModelId, Request, Role, ToolCall, ToolResult, ToolSpec,
};

/// What the suite asks a model, in the order it asks. The order is part of the suite: cassettes
/// record the scenarios in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Scenario {
    /// A plain question with a short answer.
    Text,
    /// A question only the weather tool can answer.
    Tool,
    /// A question that needs the weather tool twice.
    Parallel,
    /// A conversation that already holds a tool call and its result.
    ToolResult,
    /// A text request for a model the provider does not have.
    UnknownModel,
}

/// Every scenario, in the order the suite runs them.
pub(crate) const SCENARIOS: &[Scenario] = &[
    Scenario::Text,
    Scenario::Tool,
    Scenario::Parallel,
    Scenario::ToolResult,
    Scenario::UnknownModel,
];

/// The model name the unknown-model scenario asks for.
pub(crate) const NO_SUCH_MODEL: &str = "agent-conformance-no-such-model";

/// The tool the tool scenarios offer.
pub(crate) const WEATHER: &str = "get_weather";

impl Scenario {
    /// The request this scenario sends for `model`. The text is fixed: cassettes compare it.
    pub(crate) fn request(self, model: &ModelId) -> Request {
        match self {
            Scenario::Text => Request::new(model.clone())
                .with_message(Message::user("Reply with exactly this text: Hello!")),
            Scenario::Tool => Request::new(model.clone()).with_tool(weather()).with_message(
                Message::user("What is the weather in Paris? Use the get_weather tool."),
            ),
            Scenario::Parallel => Request::new(model.clone()).with_tool(weather()).with_message(
                Message::user(
                    "What is the weather in Paris and in Tokyo? Call get_weather once for each city, in parallel.",
                ),
            ),
            Scenario::ToolResult => Request::new(model.clone())
                .with_tool(weather())
                .with_messages(vec![
                    Message::user("What is the weather in Paris? Use the get_weather tool."),
                    Message::new(
                        Role::Assistant,
                        vec![Content::ToolCall(ToolCall::new(
                            "call_conformance_1",
                            WEATHER,
                            json!({ "city": "Paris" }),
                        ))],
                    ),
                    Message::new(
                        Role::Tool,
                        vec![Content::ToolResult(ToolResult::text(
                            "call_conformance_1",
                            "Sunny, 22°C",
                        ))],
                    ),
                ]),
            Scenario::UnknownModel => {
                let unknown = ModelId::parse(&format!("{}/{NO_SUCH_MODEL}", model.provider()))
                    .unwrap_or_else(|_| model.clone());
                Scenario::Text.request(&unknown)
            }
        }
    }
}

fn weather() -> ToolSpec {
    ToolSpec::new(
        WEATHER,
        "Get the current weather in a city.",
        JsonSchema::new(json!({
            "type": "object",
            "properties": { "city": { "type": "string", "description": "The city name" } },
            "required": ["city"]
        })),
    )
}
