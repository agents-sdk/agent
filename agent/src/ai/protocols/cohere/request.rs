//! `Request` → native chat API request body. Pure.
//!
//! The conversation travels as `messages`, in the shapes both references send: a system message's
//! text is a string; a user message is a string when it holds text alone, and a list of parts (a
//! text, an image by its URL) otherwise; a tool result is a `tool` message under its call's id; an
//! assistant turn carries its text and its thinking as content parts and the calls it made under
//! `tool_calls`, with the reasoning that preceded them as `tool_plan` — the chain of thought the
//! API streams before its calls. A tool the provider ran itself is not sent, nor is its result.
//! Content the API cannot carry is refused: an audio, a file that is not an image, a tool result
//! that is not text. A document for the answer to be grounded in is the API's own, given as a
//! provider option (`documents`).
//!
//! A setting the wire has no field for is reported (RFC 0010): thinking is on or off, or on with a
//! token budget, so an effort goes out as on — `none` as off.

use std::collections::BTreeSet;

use serde_json::{Map, json};

use super::Quirks;
use crate::provider::{
    Content, Effort, Error, ErrorKind, Executor, Json, Media, MediaSource, Request, Role, ToolCall,
    ToolChoice, ToolResult, Warning,
};

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// Builds the streaming request body.
///
/// Vendor options under `provider_options[<provider>]` are merged in last, so they override anything
/// above: the documents the API cites, the safety mode, a strict tool schema, a token budget for
/// thinking.
pub(crate) fn request_body(req: &Request, quirks: &Quirks) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(quirks.provider.clone())
            .with_model(req.model.model())
    };
    let messages = conversation(req, &invalid)?;
    if messages.is_empty() {
        return Err(invalid("at least one message is required".into()));
    }

    // Cohere cannot name the tool it must call: only the named tools are offered, and one of them
    // is required.
    let all: Vec<Json> = req
        .tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters.as_json(),
                },
            })
        })
        .collect();
    let (tools, choice): (Vec<Json>, Json) = match &req.tool_choice {
        None | Some(ToolChoice::Auto) => (all, Json::Null),
        Some(ToolChoice::None) => (all, json!("NONE")),
        Some(ToolChoice::Required) => (all, json!("REQUIRED")),
        Some(ToolChoice::Tool(name)) => {
            let only: Vec<Json> = all
                .iter()
                .filter(|tool| tool["function"]["name"] == *name)
                .cloned()
                .collect();
            if only.is_empty() {
                return Err(invalid(format!(
                    "the tool choice names `{name}`, which the request does not declare"
                )));
            }
            (only, json!("REQUIRED"))
        }
    };
    // A choice over no tool is not sent.
    let choice = choice.as_str().filter(|_| !tools.is_empty());

    let mut body = Map::new();
    body.insert("model".into(), req.model.model().into());
    body.insert("messages".into(), Json::Array(messages));
    body.insert("stream".into(), true.into());
    if !tools.is_empty() {
        body.insert("tools".into(), Json::Array(tools));
    }
    if let Some(choice) = choice {
        body.insert("tool_choice".into(), choice.into());
    }
    if let Some(max) = req.max_output_tokens {
        body.insert("max_tokens".into(), max.into());
    }
    if let Some(temperature) = req.temperature {
        body.insert("temperature".into(), f32_to_json(temperature));
    }
    if let Some(top_p) = req.top_p {
        body.insert("p".into(), f32_to_json(top_p));
    }
    if let Some(seed) = req.seed {
        body.insert("seed".into(), seed.into());
    }
    if !req.stop.is_empty() {
        body.insert("stop_sequences".into(), json!(req.stop));
    }
    if let Some(effort) = req.reasoning {
        body.insert(
            "thinking".into(),
            json!({ "type": if effort == Effort::None { "disabled" } else { "enabled" } }),
        );
    }
    if let Some(schema) = &req.output_schema {
        // The schema field is `json_schema`, as the API reference and the AI SDK state it; rig
        // sends the same object under `schema`.
        body.insert(
            "response_format".into(),
            json!({ "type": "json_object", "json_schema": schema.as_json() }),
        );
    }

    // The vendor options for this provider override anything above; those of others are ignored.
    if let Some(Json::Object(options)) = req.provider_options.get(&quirks.provider) {
        body.extend(
            options
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    Ok(Json::Object(body))
}

/// The settings of `req` that `body` does not carry as asked: what was coerced, and what a
/// `provider_options` entry removed by setting it to `null`.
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
    if let Some(effort) = req.reasoning {
        if body.get("thinking").is_none_or(Json::is_null) {
            out.extend(absent("reasoning", "thinking"));
        } else if !matches!(effort, Effort::None | Effort::High)
            && body["thinking"]["type"] == "enabled"
        {
            // Thinking is off or on, or on with a budget: the level asked for does not go out.
            out.push(Warning::unsupported(
                "reasoning",
                format!(
                    "`{}` was asked, but the API takes thinking off, on, or on with a token budget: \
                     sent as on",
                    effort.name()
                ),
            ));
        }
    }
    for (setting, set, key) in [
        ("top_p", req.top_p.is_some(), "p"),
        ("seed", req.seed.is_some(), "seed"),
        ("stop", !req.stop.is_empty(), "stop_sequences"),
        (
            "max_output_tokens",
            req.max_output_tokens.is_some(),
            "max_tokens",
        ),
        ("reasoning", req.reasoning.is_some(), "thinking"),
    ] {
        if set {
            out.extend(absent(setting, key));
        }
    }
    out
}

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// The conversation as the API takes it.
fn conversation(req: &Request, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    // The output of a call names the tool that was called, which a result does not keep. A tool
    // the provider ran itself is not the client's to answer: its call is not sent, nor its result.
    let mut own: BTreeSet<&str> = BTreeSet::new();
    for call in calls_of(req) {
        if call.executor != Executor::Client {
            own.insert(call.id.as_str());
        }
    }
    let mut out = Vec::new();
    if let Some(system) = &req.system {
        out.push(json!({ "role": "system", "content": system }));
    }
    for message in &req.messages {
        for content in &message.content {
            let Content::ToolResult(result) = content else {
                continue;
            };
            if own.contains(result.call_id.as_str()) {
                continue;
            }
            out.push(json!({
                "role": "tool",
                "tool_call_id": result.call_id.as_str(),
                "content": tool_output(result, invalid)?,
            }));
        }
        let rest: Vec<&Content> = message
            .content
            .iter()
            .filter(|content| !matches!(content, Content::ToolResult(_)))
            .collect();
        match message.role {
            Role::System => {
                let text = joined_text(&rest);
                if !text.is_empty() {
                    out.push(json!({ "role": "system", "content": text }));
                }
            }
            // A `Tool` message carries tool results, handled above; anything else in it is user input.
            Role::User | Role::Tool => out.extend(user_message(&rest, invalid)?),
            Role::Assistant => out.extend(assistant(&rest, invalid)?),
        }
    }
    Ok(out)
}

fn calls_of(req: &Request) -> impl Iterator<Item = &ToolCall> {
    req.messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|content| match content {
            Content::ToolCall(call) => Some(call),
            _ => None,
        })
}

/// Text alone travels as one string; with an image, as an array of parts.
fn user_message(content: &[&Content], invalid: Invalid<'_>) -> Result<Option<Json>, Error> {
    let mut text = String::new();
    let mut parts: Vec<Json> = Vec::new();
    for content in content {
        match content {
            Content::Text(t) => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&t.text);
                parts.push(json!({ "type": "text", "text": t.text }));
            }
            Content::Image(media) => {
                parts
                    .push(json!({ "type": "image_url", "image_url": { "url": media_url(media) } }));
            }
            Content::Document(_) | Content::Audio(_) => {
                return Err(invalid(
                    "the native chat API takes no file but an image; a document for the answer to \
                     be grounded in is its own, sent as the provider option `documents`"
                        .into(),
                ));
            }
            // Not user input: reasoning, a call, and unknown content are never sent.
            _ => {}
        }
    }
    Ok(match parts.as_slice() {
        [] => None,
        _ if parts.iter().all(|part| part["type"] == "text") => {
            Some(json!({ "role": "user", "content": text }))
        }
        _ => Some(json!({ "role": "user", "content": parts })),
    })
}

fn assistant(content: &[&Content], invalid: Invalid<'_>) -> Result<Option<Json>, Error> {
    let mut text = String::new();
    let mut parts: Vec<Json> = Vec::new();
    let mut thinking = String::new();
    let mut calls: Vec<Json> = Vec::new();
    for content in content {
        match content {
            Content::Text(t) if t.text.is_empty() => {}
            Content::Text(t) => {
                text.push_str(&t.text);
                parts.push(json!({ "type": "text", "text": t.text }));
            }
            Content::Reasoning(r) if r.text.is_empty() => {}
            Content::Reasoning(r) => {
                thinking.push_str(&r.text);
                parts.push(json!({ "type": "thinking", "thinking": r.text }));
            }
            Content::ToolCall(call) if call.executor == Executor::Client => {
                calls.push(call_item(call));
            }
            Content::Image(_) | Content::Document(_) | Content::Audio(_) => {
                return Err(invalid(
                    "an assistant message carries text, thinking and tool calls only".into(),
                ));
            }
            // Not sent: a tool the provider ran itself (it already ran), content this version
            // does not read, a tool result inside an assistant turn.
            Content::ToolCall(_) | Content::Unknown(_) | Content::ToolResult(_) => {}
        }
    }
    let mut message = Map::new();
    message.insert("role".into(), "assistant".into());
    if calls.is_empty() {
        match parts.as_slice() {
            [] => {}
            // Text alone travels as one string.
            _ if thinking.is_empty() => {
                message.insert("content".into(), text.into());
            }
            _ => {
                message.insert("content".into(), Json::Array(parts));
            }
        }
    } else {
        message.insert("tool_calls".into(), Json::Array(calls));
        // The reasoning before the calls is the plan the API streamed for them.
        if !thinking.is_empty() {
            message.insert("tool_plan".into(), thinking.into());
        }
        // rig sends the text beside the calls; the AI SDK drops it.
        if !text.is_empty() {
            message.insert("content".into(), text.into());
        }
    }
    Ok((message.len() > 1).then_some(Json::Object(message)))
}

fn call_item(call: &ToolCall) -> Json {
    // Arguments go over the wire as a JSON-encoded string. Arguments kept as a raw string (the
    // model produced invalid JSON) are sent back exactly as the model wrote them.
    let arguments = match &call.args {
        Json::String(raw) => raw.clone(),
        args => args.to_string(),
    };
    json!({
        "id": call.id.as_str(),
        "type": "function",
        "function": { "name": call.name, "arguments": arguments },
    })
}

fn tool_output(result: &ToolResult, invalid: Invalid<'_>) -> Result<String, Error> {
    let text = result
        .content
        .iter()
        .map(|content| match content {
            Content::Text(text) => Ok(text.text.as_str()),
            _ => Err("the native chat API takes the output of a tool as text only".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(invalid)?
        .join("\n");
    // The message has no error flag, so a failure is marked in the text the model reads.
    Ok(if result.is_error {
        format!("error: {text}")
    } else {
        text
    })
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
        Quirks::new("cohere")
    }

    /// The body, pretty, and what was refused or reported, in one snapshot.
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
    fn plain_text_with_a_system_prompt() {
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_system("you are a friendly bot!");
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn the_settings_the_api_takes() {
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_max_output_tokens(64)
            .with_temperature(0.3)
            .with_top_p(0.9)
            .with_seed(7)
            .with_stop("END")
            .with_stop("STOP")
            .with_reasoning(Effort::None)
            .with_output_schema(JsonSchema::new(json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            })));
        insta::assert_snapshot!(shown(&req));
        // An effort is thinking on; the level is not the API's to take.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_reasoning(Effort::Low);
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn the_body_is_the_one_the_references_send() {
        // The AI SDK's own test, "should pass tools": a tool choice of none keeps the tools
        // (vercel-ai@94bffe07 `cohere-chat-language-model.test.ts`).
        let req = Request::new(ModelId::parse("cohere/command-r-plus-08-2024").unwrap())
            .with_message(Message::user("Hello"))
            .with_system("you are a friendly bot!")
            .with_tool(ToolSpec::new(
                "test-tool",
                "",
                JsonSchema::new(json!({
                    "$schema": "http://json-schema.org/draft-07/schema#",
                    "type": "object",
                    "properties": { "value": { "type": "string" } },
                    "required": ["value"],
                    "additionalProperties": false
                })),
            ))
            .with_tool_choice(ToolChoice::None);
        let body = request_body(&req, &quirks()).unwrap();
        assert_eq!(body["tool_choice"], "NONE");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "test-tool");
        assert_eq!(
            body["tools"][0]["function"]["parameters"],
            json!({
                "$schema": "http://json-schema.org/draft-07/schema#",
                "additionalProperties": false,
                "properties": { "value": { "type": "string" } },
                "required": ["value"],
                "type": "object",
            })
        );
        assert_eq!(
            body["messages"],
            json!([
                { "role": "system", "content": "you are a friendly bot!" },
                { "role": "user", "content": "Hello" },
            ])
        );
        assert_eq!(body["model"], "command-r-plus-08-2024");

        // The second request of rig's recorded tool round trip on the native route
        // (rig@6099c374c9 `…/cassettes/cohere/native/a_streamed_tool_plan_and_call_replay_natively.yaml`):
        // an assistant turn replays with its plan and its call, a result as a `tool` message.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_system("You are a calculator. Use the provided tools before answering arithmetic questions.")
            .with_message(Message::user("Calculate 2 - 5."))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new(
                        "I will use the subtract tool to calculate 2 - 5.",
                    )),
                    call("subtract_d41p5xnhmncp", "subtract", json!({ "x": 2, "y": 5 })),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("subtract_d41p5xnhmncp", "-3"))],
            ))
            .with_tool(ToolSpec::new(
                "subtract",
                "Subtract y from x (i.e.: x - y)",
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": {
                        "x": { "type": "integer" },
                        "y": { "type": "integer" }
                    },
                    "required": ["x", "y"]
                })),
            ));
        let body = request_body(&req, &quirks()).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(
            Json::Array(messages[1..].to_vec()),
            json!([
                { "role": "user", "content": "Calculate 2 - 5." },
                {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "subtract_d41p5xnhmncp",
                        "type": "function",
                        "function": { "name": "subtract", "arguments": "{\"x\":2,\"y\":5}" }
                    }],
                    "tool_plan": "I will use the subtract tool to calculate 2 - 5."
                },
                { "role": "tool", "tool_call_id": "subtract_d41p5xnhmncp", "content": "-3" }
            ])
        );
        assert_eq!(
            body["tools"][0]["function"]["parameters"]["properties"]["x"]["type"],
            "integer"
        );
    }

    #[test]
    fn a_conversation_with_tools() {
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_system("You are a weather assistant")
            .with_messages(vec![
                Message::user("Weather in Paris?"),
                Message::new(
                    Role::Assistant,
                    vec![
                        Content::Reasoning(Reasoning::new("Paris first")),
                        Content::text("Let me check."),
                        call("call_1", "weather", json!({ "city": "Paris" })),
                        call("call_2", "weather", json!({ "city": "Lyon" })),
                        Content::ToolCall(
                            ToolCall::new("srv_1", "search", json!({ "q": "Paris weather" }))
                                .with_executor(Executor::Provider),
                        ),
                        Content::Unknown(Unknown::new("opaque", json!({ "a": [] }))),
                    ],
                ),
                Message::new(
                    Role::Tool,
                    vec![
                        Content::ToolResult(ToolResult::text("call_1", "15°C")),
                        Content::ToolResult(ToolResult::error("call_2", "no result")),
                        Content::ToolResult(ToolResult::text("srv_1", "not sent")),
                    ],
                ),
                Message::user("And in Shanghai?"),
            ])
            .with_tool(tool())
            .with_reasoning(Effort::High);
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn a_turn_with_thinking_and_text() {
        let req = Request::new(ModelId::parse("cohere/command-a-reasoning-08-2025").unwrap())
            .with_messages(vec![
                Message::user("What is 2 + 2?"),
                Message::new(
                    Role::Assistant,
                    vec![
                        Content::Reasoning(Reasoning::new("2 + 2 is 4")),
                        Content::text("4"),
                    ],
                ),
                Message::user("And 3 + 3?"),
            ])
            .with_system("Answer in one word")
            .with_message(Message::new(Role::System, vec![Content::text("Be brief")]));
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn tool_choices() {
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool(tool())
            .with_tool_choice(ToolChoice::Required);
        insta::assert_snapshot!(shown(&req));
        // A tool named: only it is offered, and one is required.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool(tool())
            .with_tool(ToolSpec::new(
                "clock",
                "Tell the time",
                JsonSchema::new(json!({ "type": "object" })),
            ))
            .with_tool_choice(ToolChoice::Tool("clock".into()));
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool_choice(ToolChoice::Tool("clock".into()));
        insta::assert_snapshot!(shown(&req));
        // A choice over no tool is not sent.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Hello"))
            .with_tool_choice(ToolChoice::None);
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn images_structured_output_and_provider_options() {
        let req = Request::new(ModelId::parse("cohere/command-a-vision-07-2025").unwrap())
            .with_message(
                Message::user("What is in these?")
                    .with(Content::text("Two images"))
                    .with(Content::Image(Media::url(
                        "image/png",
                        "https://example.com/a.png",
                    )))
                    .with(Content::Image(Media::base64("image/jpeg", "AAAA"))),
            );
        insta::assert_snapshot!(shown(&req));
        // The API's own options: documents to ground the answer, a safety mode, strict tools, a
        // token budget for thinking; an option of another provider is ignored.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
            .with_message(Message::user("Which dock?"))
            .with_tool(tool())
            .with_provider_options(
                "cohere",
                json!({
                    "documents": [
                        { "id": "harbor-record-1", "data": { "text": "Beacon code amber-73 is assigned to Dock Seven.", "title": "harbor" } }
                    ],
                    "citation_options": { "mode": "FAST" },
                    "safety_mode": "STRICT",
                    "strict_tools": true,
                    "k": 0,
                    "frequency_penalty": 0.2,
                    "priority": 3
                }),
            )
            .with_provider_options("openai", json!({ "store": true }));
        insta::assert_snapshot!(shown(&req));
        // Thinking with a token budget, and the effort it replaces; a setting removed by an option.
        let req = Request::new(ModelId::parse("cohere/command-a-reasoning-08-2025").unwrap())
            .with_message(Message::user("Why?"))
            .with_reasoning(Effort::Max)
            .with_top_p(0.9)
            .with_provider_options(
                "cohere",
                json!({ "thinking": { "type": "enabled", "token_budget": 2000 }, "p": null }),
            );
        insta::assert_snapshot!(shown(&req));
    }

    #[test]
    fn what_is_refused() {
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap()).with_message(
            Message::user("Read this")
                .with(Content::Document(Media::base64("text/plain", "SGVsbG8="))),
        );
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap()).with_message(
            Message::user("Listen")
                .with(Content::Audio(Media::url("audio/wav", "https://e/x.wav"))),
        );
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap()).with_message(
            Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::new(
                    "call_1",
                    vec![Content::Image(Media::url("image/png", "https://e/a.png"))],
                ))],
            ),
        );
        insta::assert_snapshot!(shown(&req));
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap()).with_message(
            Message::new(Role::Assistant, vec![Content::text("hi")])
                .with(Content::Image(Media::url("image/png", "https://e/a.png"))),
        );
        insta::assert_snapshot!(shown(&req));
        // A message with nothing to send is refused as an empty conversation is.
        let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap());
        insta::assert_snapshot!(shown(&req));
    }
}
