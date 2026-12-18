//! `Request` → Perplexity Agent API request body. Pure.
//!
//! The conversation travels as `input`, a list of items, as the AI SDK sends them — the reference
//! that speaks this API: a system, user or assistant message, a function call under its `call_id`,
//! and the output of a call under the same id. Content the API cannot carry is handled by rule: a
//! reasoning block is not sent back (the API has no item for it), nor is a tool the provider ran
//! itself, nor a block this version does not know. A file that is not an image is an
//! `InvalidRequest` error, never a silent drop.
//!
//! A setting the wire has no field for is left out and reported (RFC 0010): the API selects tools
//! itself, so a tool choice other than "none" does not go out; "none" does, as `max_tool_calls: 0`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, json};

use super::Quirks;
use crate::provider::{
    Content, Effort, Error, ErrorKind, Executor, Json, Media, MediaSource, Request, Role, ToolCall,
    ToolChoice, ToolResult, Warning,
};

/// The names the API takes as presets: the model they name is chosen by the API, so one is asked
/// for with `preset`. Any other name is a model, asked for with `model`.
const PRESETS: &[&str] = &["fast", "low", "medium", "high", "xhigh"];

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// Builds the streaming request body.
///
/// Vendor options under `provider_options[<provider>]` are merged in last, so they override anything
/// above — but `tools`, which carries the API's own tools (a web search, a fetch): those are the
/// request's companions, sent before its function tools.
pub(crate) fn request_body(req: &Request, quirks: &Quirks) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(quirks.provider.clone())
            .with_model(req.model.model())
    };
    let input = conversation(req, &invalid)?;
    if input.is_empty() {
        return Err(invalid("at least one message is required".into()));
    }

    // "none" turns every tool off, a preset's own included: no `tools` go out, and no call may run.
    let tools_off = req.tool_choice == Some(ToolChoice::None);
    let functions: Vec<Json> = req
        .tools
        .iter()
        .filter(|_| !tools_off)
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters.as_json(),
            })
        })
        .collect();
    // The API's own tools (web search, a fetch, …) are given as an option, and stand beside the
    // request's: they go first, as the AI SDK sends them.
    let options = req
        .provider_options
        .get(&quirks.provider)
        .and_then(|options| options.as_object());
    let native: Vec<Json> = match (options, tools_off) {
        (Some(options), false) => options
            .get("tools")
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let tools: Vec<Json> = native.into_iter().chain(functions).collect();

    let mut body = Map::new();
    let model = req.model.model();
    if PRESETS.contains(&model) {
        body.insert("preset".into(), model.into());
    } else {
        body.insert("model".into(), model.into());
    }
    body.insert("input".into(), Json::Array(input));
    body.insert("stream".into(), true.into());
    if !tools.is_empty() {
        body.insert("tools".into(), Json::Array(tools));
    }
    if tools_off {
        body.insert("max_tool_calls".into(), 0.into());
    }
    if let Some(max) = req.max_output_tokens {
        body.insert("max_output_tokens".into(), max.into());
    }
    if let Some(temperature) = req.temperature {
        body.insert("temperature".into(), f32_to_json(temperature));
    }
    if let Some(top_p) = req.top_p {
        body.insert("top_p".into(), f32_to_json(top_p));
    }
    if let Some(effort) = req.reasoning {
        body.insert("reasoning".into(), json!({ "effort": effort_of(effort) }));
    }
    if let Some(schema) = &req.output_schema {
        body.insert(
            "response_format".into(),
            json!({
                "type": "json_schema",
                "json_schema": { "name": "output", "strict": true, "schema": schema.as_json() },
            }),
        );
    }

    // The other vendor options for this provider override anything above; options for others are
    // ignored. `tools` was read above.
    if let Some(Json::Object(options)) = req.provider_options.get(&quirks.provider) {
        body.extend(
            options
                .iter()
                .filter(|(key, _)| key.as_str() != "tools")
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    Ok(Json::Object(body))
}

/// The settings of `req` that `body` does not carry as asked: what the wire has no field for, what
/// was coerced, and what a `provider_options` entry removed by setting it to `null`.
pub(crate) fn warnings(req: &Request, body: &Json, quirks: &Quirks) -> Vec<Warning> {
    let absent = |setting: &str, key: &str| {
        body.get(key).is_none_or(Json::is_null).then(|| {
            Warning::unsupported(
                setting,
                format!(
                    "not sent to `{}`: removed by its provider options",
                    quirks.provider
                ),
            )
        })
    };
    let mut out = Vec::new();
    match &req.tool_choice {
        Some(ToolChoice::Required) => out.push(Warning::unsupported(
            "tool_choice",
            "`required` was asked, but the Agent API selects tools itself: sent without a tool choice",
        )),
        Some(ToolChoice::Tool(name)) => out.push(Warning::unsupported(
            "tool_choice",
            format!("a call to `{name}` was asked, but the Agent API selects tools itself: sent without a tool choice"),
        )),
        Some(ToolChoice::None | ToolChoice::Auto) | None => {}
    }
    for (setting, set, key) in [
        ("top_p", req.top_p.is_some(), "top_p"),
        ("reasoning", req.reasoning.is_some(), "reasoning"),
    ] {
        if set {
            out.extend(absent(setting, key));
        }
    }
    match req.reasoning {
        // Reasoning cannot be turned off: the least the API does is the closest to what was asked.
        Some(Effort::None) if body["reasoning"]["effort"] == "minimal" => {
            out.push(Warning::unsupported(
                "reasoning",
                "`none` was asked, but the Agent API cannot turn reasoning off: sent as `minimal`",
            ));
        }
        // `max` is not one of the API's efforts; the most it does is `xhigh`.
        Some(Effort::Max) if body["reasoning"]["effort"] == "xhigh" => {
            out.push(Warning::unsupported(
                "reasoning",
                "`max` was asked, which the Agent API does not take: sent as `xhigh`",
            ));
        }
        _ => {}
    }
    if !req.stop.is_empty() {
        out.push(Warning::unsupported(
            "stop",
            "the Agent API takes no stop sequences: not sent",
        ));
    }
    if req.seed.is_some() {
        out.push(Warning::unsupported(
            "seed",
            "the Agent API takes no seed: not sent",
        ));
    }
    out
}

/// The effort the API is asked for: its five are ours by name. Reasoning cannot be turned off, so
/// `none` asks for the least of it; `max` is not one of its efforts, so the most it does stands in.
fn effort_of(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "minimal",
        Effort::Minimal | Effort::Low | Effort::Medium | Effort::High => effort.name(),
        Effort::XHigh | Effort::Max => "xhigh",
    }
}

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// The conversation as the API takes it.
fn conversation(req: &Request, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    // The output of a call names the tool that was called, which a result does not keep: the call
    // does, when the conversation still holds it. A tool the provider ran itself is not the
    // client's to answer: its call is not sent, nor is the result of it.
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    let mut own: BTreeSet<&str> = BTreeSet::new();
    for call in req
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|content| match content {
            Content::ToolCall(call) => Some(call),
            _ => None,
        })
    {
        if call.executor == Executor::Client {
            names.insert(call.id.as_str(), call.name.as_str());
        } else {
            own.insert(call.id.as_str());
        }
    }
    let mut input = Vec::new();
    if let Some(system) = &req.system {
        input.push(json!({ "type": "message", "role": "system", "content": system }));
    }
    for message in &req.messages {
        // Each tool result is its own item, sent before the rest of the content.
        for content in &message.content {
            let Content::ToolResult(result) = content else {
                continue;
            };
            if own.contains(result.call_id.as_str()) {
                continue;
            }
            input.push(call_output(
                result,
                names.get(result.call_id.as_str()).copied(),
                invalid,
            )?);
        }
        let rest: Vec<&Content> = message
            .content
            .iter()
            .filter(|c| !matches!(c, Content::ToolResult(_)))
            .collect();
        let text = |role: &str| {
            let joined = joined_text(&rest);
            (!joined.is_empty())
                .then(|| json!({ "type": "message", "role": role, "content": joined }))
        };
        match message.role {
            Role::System => input.extend(text("system")),
            // A `Tool` message carries tool results, handled above; anything else in it is user input.
            Role::User | Role::Tool => {
                input.extend(user_content(&rest, invalid)?.map(
                    |content| json!({ "type": "message", "role": "user", "content": content }),
                ));
            }
            Role::Assistant => {
                input.extend(text("assistant"));
                input.extend(rest.iter().filter_map(|content| match content {
                    // A tool the provider ran itself is not sent: the provider already ran it.
                    Content::ToolCall(call) if call.executor == Executor::Client => {
                        Some(call_item(call))
                    }
                    _ => None,
                }));
            }
        }
    }
    Ok(input)
}

fn call_item(call: &ToolCall) -> Json {
    // Arguments go over the wire as a JSON-encoded string. Arguments kept as a raw string (the
    // model produced invalid JSON) are sent back exactly as the model wrote them.
    let arguments = match &call.args {
        Json::String(raw) => raw.clone(),
        args => args.to_string(),
    };
    json!({
        "type": "function_call",
        "call_id": call.id.as_str(),
        "name": call.name,
        "arguments": arguments,
    })
}

fn call_output(
    result: &ToolResult,
    name: Option<&str>,
    invalid: Invalid<'_>,
) -> Result<Json, Error> {
    let text = result
        .content
        .iter()
        .map(|content| match content {
            Content::Text(text) => Ok(text.text.as_str()),
            _ => Err("the Agent API takes the output of a tool as text only".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(invalid)?
        .join("\n");
    // The item has no error flag, so a failure is marked in the text the model reads.
    let output = if result.is_error {
        format!("error: {text}")
    } else {
        text
    };
    let mut item = json!({
        "type": "function_call_output",
        "call_id": result.call_id.as_str(),
        "output": output,
    });
    if let Some(name) = name {
        item["name"] = name.into();
    }
    Ok(item)
}

fn joined_text(content: &[&Content]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text alone travels as one string; with an image, as an array of parts.
fn user_content(content: &[&Content], invalid: Invalid<'_>) -> Result<Option<Json>, Error> {
    let mut text = String::new();
    let mut parts: Vec<Json> = Vec::new();
    for content in content {
        match content {
            Content::Text(t) => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&t.text);
                parts.push(json!({ "type": "input_text", "text": t.text }));
            }
            Content::Image(media) => {
                parts.push(json!({ "type": "input_image", "image_url": media_url(media) }));
            }
            Content::Document(_) | Content::Audio(_) => {
                return Err(invalid("the Agent API takes no file but an image".into()));
            }
            // Not representable in a user message; reasoning and unknown content are never sent.
            _ => {}
        }
    }
    Ok(match parts.as_slice() {
        [] => None,
        _ if parts.iter().all(|part| part["type"] == "input_text") => Some(text.into()),
        _ => Some(Json::Array(parts)),
    })
}

fn media_url(media: &Media) -> String {
    match &media.source {
        MediaSource::Url(url) => url.clone(),
        MediaSource::Base64(data) => format!("data:{};base64,{data}", media.mime),
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::provider::{JsonSchema, Message, ModelId, Reasoning, ToolSpec, Unknown};

    fn quirks() -> Quirks {
        Quirks::new("perplexity")
    }

    /// The body, pretty, and what was refused, in one snapshot.
    fn shown(req: &Request) -> String {
        let mut out = String::new();
        match request_body(req, &quirks()) {
            Ok(body) => writeln!(out, "{}", serde_json::to_string_pretty(&body).unwrap()).unwrap(),
            Err(err) => writeln!(out, "refused: {err}").unwrap(),
        }
        let body = request_body(req, &quirks()).unwrap_or(Json::Null);
        for warning in warnings(req, &body, &quirks()) {
            writeln!(out, "warning: {:?}: {}", warning.setting, warning.message).unwrap();
        }
        out
    }

    fn tool() -> ToolSpec {
        ToolSpec::new(
            "weather",
            "Look up the weather for a city",
            JsonSchema::new(json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"]
            })),
        )
    }

    fn call(id: &str, name: &str, args: Json) -> Content {
        Content::ToolCall(ToolCall::new(id, name, args))
    }

    #[test]
    fn a_preset_and_a_model() {
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(Message::user("Hello"));
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("perplexity/openai/gpt-5.1").unwrap())
            .with_message(Message::user("Hello"));
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn a_conversation_with_tools() {
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_system("You are a weather assistant")
            .with_messages(vec![
                Message::user("Weather in Paris?"),
                Message::new(
                    Role::Assistant,
                    vec![
                        Content::Reasoning(Reasoning::new("Paris first")),
                        Content::text("Let me check."),
                        call("call_1", "weather", json!({ "city": "Paris" })),
                        Content::ToolCall(
                            ToolCall::new("srv_1", "search_web", json!({ "q": "Paris weather" }))
                                .with_executor(Executor::Provider),
                        ),
                        Content::Unknown(Unknown::new("finance_results", json!({ "tickers": [] }))),
                    ],
                ),
                Message::new(
                    Role::Tool,
                    vec![
                        Content::ToolResult(ToolResult::text("call_1", "15°C")),
                        Content::ToolResult(ToolResult::error("srv_1", "no result")),
                    ],
                ),
                Message::user("And in Shanghai?"),
            ])
            .with_tool(tool())
            .with_max_output_tokens(1024)
            .with_temperature(0.5)
            .with_top_p(0.9)
            .with_reasoning(Effort::High);
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn settings_the_wire_cannot_carry() {
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool(tool())
            .with_tool_choice(ToolChoice::Required)
            .with_reasoning(Effort::Max)
            .with_seed(7)
            .with_stop("END");
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool(tool())
            .with_tool_choice(ToolChoice::None)
            .with_reasoning(Effort::None)
            .with_provider_options(
                "perplexity",
                json!({ "tools": [{ "type": "web_search" }], "top_p": 0.5 }),
            );
        insta::assert_snapshot!(shown(&req));
        // A tool named, a top_p removed by the options, and the options of another provider ignored.
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool(tool())
            .with_tool_choice(ToolChoice::Tool("weather".into()))
            .with_top_p(0.9)
            .with_provider_options("perplexity", json!({ "top_p": null }))
            .with_provider_options("openai", json!({ "max_tool_calls": 3 }));
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn images_structured_output_and_what_is_refused() {
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(
                Message::user("What is in these?")
                    .with(Content::Image(Media::url(
                        "image/png",
                        "https://example.com/a.png",
                    )))
                    .with(Content::Image(Media::base64("image/jpeg", "AAAA"))),
            )
            .with_output_schema(JsonSchema::new(json!({ "type": "object" })));
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("perplexity/low").unwrap()).with_message(
            Message::user("Read this").with(Content::Document(Media::base64(
                "application/pdf",
                "JVBERi0=",
            ))),
        );
        insta::assert_snapshot!(shown(&req));
        let req =
            Request::new(ModelId::parse("perplexity/low").unwrap()).with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::new(
                    "call_1",
                    vec![
                        Content::text("15°C"),
                        Content::Image(Media::url("image/png", "https://example.com/a.png")),
                    ],
                ))],
            ));
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("perplexity/low").unwrap());
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn the_body_matches_the_one_the_ai_sdk_sends() {
        // The request of the AI SDK's test "passes Agent API provider options and AI SDK function
        // tools", field for field.
        let req = Request::new(ModelId::parse("perplexity/low").unwrap())
            .with_message(Message::user("Hello"))
            .with_max_output_tokens(200)
            .with_temperature(0.4)
            .with_top_p(0.9)
            .with_reasoning(Effort::High)
            .with_tool(ToolSpec::new(
                "weather",
                "Get the weather",
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_output_schema(JsonSchema::new(json!({
                "type": "object",
                "properties": { "answer": { "type": "string" } },
                "required": ["answer"]
            })))
            .with_provider_options(
                "perplexity",
                json!({
                    "max_steps": 4,
                    "previous_response_id": "resp-previous",
                    "store": false,
                    "tools": [{ "type": "web_search", "search_context_size": "low" }],
                    "future_option": { "enabled": true }
                }),
            );
        let body = request_body(&req, &quirks()).unwrap();
        assert_eq!(
            body,
            json!({
                "preset": "low",
                "input": [{ "type": "message", "role": "user", "content": "Hello" }],
                "stream": true,
                "max_output_tokens": 200,
                "temperature": 0.4,
                "top_p": 0.9,
                "reasoning": { "effort": "high" },
                "response_format": {
                    "type": "json_schema",
                    "json_schema": {
                        "name": "output",
                        "strict": true,
                        "schema": {
                            "type": "object",
                            "properties": { "answer": { "type": "string" } },
                            "required": ["answer"]
                        }
                    }
                },
                "max_steps": 4,
                "previous_response_id": "resp-previous",
                "store": false,
                "tools": [
                    { "type": "web_search", "search_context_size": "low" },
                    {
                        "type": "function",
                        "name": "weather",
                        "description": "Get the weather",
                        "parameters": {
                            "type": "object",
                            "properties": { "city": { "type": "string" } },
                            "required": ["city"]
                        }
                    }
                ],
                "future_option": { "enabled": true }
            })
        );
        // The AI SDK sends `strict: true` on the tool as it was given; a tool of ours carries no
        // such flag, so the API's default stands. Everything else is the same.
        assert_eq!(warnings(&req, &body, &quirks()).len(), 0);
    }
}
