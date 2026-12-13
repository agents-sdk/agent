//! `Request` → Messages API request body. Pure.
//!
//! The Messages API takes alternating `user` and `assistant` turns, so consecutive messages with the
//! same role become one turn, and tool results lead the user turn that carries them. Content the API
//! cannot carry is handled by rule: thinking goes back only with its signature or encrypted, blocks
//! this version does not know go back to the provider that produced them, and media the API does not
//! accept is an `InvalidRequest` error, never a silent drop.
//!
//! Sampling modifiers go out only in the combinations the API honors: none next to thinking, and
//! `top_p` only without a `temperature`.

use serde_json::{Map, json};

use super::PROVIDER;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Media, MediaSource, Message, Reasoning, Request,
    Role, ToolCall, ToolResult, Unknown,
};

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// The lowest thinking budget the API takes.
const MIN_THINKING_BUDGET: u64 = 1024;

/// One wire message being assembled. Tool results lead the content of a user turn.
struct Turn {
    role: Role,
    results: Vec<Json>,
    rest: Vec<Json>,
}

/// Builds the streaming request body. Vendor options under `provider_options["anthropic"]` are merged
/// in last, so they override anything above.
pub(crate) fn request_body(req: &Request) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(PROVIDER)
            .with_model(req.model.model())
    };
    let (system, messages) = conversation(req, &invalid)?;
    let mut body = base_body(req, system, messages);
    // Vendor options for this provider override anything above; options for others are ignored.
    if let Some(Json::Object(options)) = req.provider_options.get(PROVIDER) {
        body.extend(
            options
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    if let Some(schema) = &req.output_schema {
        // Structured output lives beside the effort setting, which may have come from the options.
        let config = body.entry("output_config").or_insert_with(|| json!({}));
        if let Some(config) = config.as_object_mut() {
            config.insert(
                "format".into(),
                json!({ "type": "json_schema", "schema": schema.as_json() }),
            );
        }
    }
    // Thinking takes no sampling modifiers; without thinking, `top_p` yields to `temperature`.
    if thinking_on(&body) {
        for key in ["temperature", "top_p", "top_k"] {
            body.remove(key);
        }
    } else if body.contains_key("temperature") {
        body.remove("top_p");
    }
    // The API rejects a tool choice when there is no tool to choose from.
    let has_tools = body
        .get("tools")
        .and_then(Json::as_array)
        .is_some_and(|tools| !tools.is_empty());
    if !has_tools {
        body.remove("tool_choice");
    }
    check(&body, &invalid)?;
    Ok(Json::Object(body))
}

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// The conversation as the API takes it: one system prompt, and turns that alternate.
fn conversation(req: &Request, invalid: Invalid<'_>) -> Result<(Vec<String>, Vec<Json>), Error> {
    let mut turns: Vec<Turn> = Vec::new();
    // The API has one system prompt, outside the conversation, so system messages join it.
    let mut system: Vec<String> = req.system.iter().cloned().collect();
    for message in &req.messages {
        let (role, results, rest) = match message.role {
            Role::System => {
                system.extend(message.content.iter().filter_map(|content| match content {
                    Content::Text(text) if !text.text.is_empty() => Some(text.text.clone()),
                    _ => None,
                }));
                continue;
            }
            Role::Assistant => (
                Role::Assistant,
                Vec::new(),
                assistant_blocks(message, invalid)?,
            ),
            Role::User | Role::Tool => {
                let (results, rest) = user_blocks(message, invalid)?;
                (Role::User, results, rest)
            }
        };
        push(&mut turns, role, results, rest);
    }
    let messages = turns
        .into_iter()
        .filter_map(|turn| {
            let blocks: Vec<Json> = turn.results.into_iter().chain(turn.rest).collect();
            let role = if turn.role == Role::Assistant {
                "assistant"
            } else {
                "user"
            };
            (!blocks.is_empty()).then(|| json!({ "role": role, "content": content(blocks) }))
        })
        .collect();
    Ok((system, messages))
}

/// Everything the typed request fields map to directly.
fn base_body(req: &Request, system: Vec<String>, messages: Vec<Json>) -> Map<String, Json> {
    let mut body = Map::new();
    body.insert("model".into(), req.model.model().into());
    body.insert("messages".into(), Json::Array(messages));
    body.insert("stream".into(), true.into());
    if let Some(max) = req.max_output_tokens {
        body.insert("max_tokens".into(), max.into());
    }
    if !system.is_empty() {
        body.insert(
            "system".into(),
            Json::Array(
                system
                    .into_iter()
                    .map(|text| json!({ "type": "text", "text": text }))
                    .collect(),
            ),
        );
    }
    if !req.tools.is_empty() {
        body.insert(
            "tools".into(),
            Json::Array(
                req.tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool.name,
                            "description": tool.description,
                            "input_schema": tool.parameters.as_json(),
                        })
                    })
                    .collect(),
            ),
        );
    }
    if let Some(temperature) = req.temperature {
        body.insert("temperature".into(), f32_to_json(temperature));
    }
    if !req.stop.is_empty() {
        body.insert("stop_sequences".into(), json!(req.stop));
    }
    body
}

/// What the API refuses and this version can already tell.
fn check(body: &Map<String, Json>, invalid: Invalid<'_>) -> Result<(), Error> {
    let Some(limit) = body.get("max_tokens").and_then(Json::as_u64) else {
        return Err(invalid(
            "the Messages API requires a token limit; set `max_output_tokens` or \
             `provider_options.anthropic.max_tokens`"
                .into(),
        ));
    };
    let no_messages = body
        .get("messages")
        .and_then(Json::as_array)
        .is_none_or(Vec::is_empty);
    if no_messages {
        return Err(invalid("at least one message is required".into()));
    }
    // A thinking budget is paid out of the token limit, and must leave room for the answer.
    if let Some(thinking) = body
        .get("thinking")
        .filter(|thinking| thinking["type"] == "enabled")
    {
        match thinking["budget_tokens"].as_u64() {
            None => {
                return Err(invalid(
                    "thinking on a budget needs `thinking.budget_tokens`".into(),
                ));
            }
            Some(budget) if budget < MIN_THINKING_BUDGET => {
                return Err(invalid(format!(
                    "a thinking budget must be at least {MIN_THINKING_BUDGET} tokens"
                )));
            }
            Some(budget) if budget >= limit => {
                return Err(invalid(
                    "a thinking budget must be below `max_tokens`".into(),
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Whether the body asks for thinking, in any of the kinds the API has.
fn thinking_on(body: &Map<String, Json>) -> bool {
    matches!(
        body.get("thinking")
            .and_then(|thinking| thinking.get("type"))
            .and_then(Json::as_str),
        Some("enabled" | "adaptive" | "between_tools")
    )
}

/// Same-role messages share a turn. A late tool result is still a result, so the results of the
/// merged turn all come before its other content.
fn push(turns: &mut Vec<Turn>, role: Role, results: Vec<Json>, rest: Vec<Json>) {
    if let Some(last) = turns.last_mut().filter(|last| last.role == role) {
        last.results.extend(results);
        last.rest.extend(rest);
    } else {
        turns.push(Turn {
            role,
            results,
            rest,
        });
    }
}

/// One text block is sent as a plain string; anything else as an array of blocks.
fn content(blocks: Vec<Json>) -> Json {
    match blocks.as_slice() {
        [only] if only["type"] == "text" => only["text"].clone(),
        _ => Json::Array(blocks),
    }
}

/// Blocks of a user or tool message: its tool results, then everything else.
fn user_blocks(message: &Message, invalid: Invalid<'_>) -> Result<(Vec<Json>, Vec<Json>), Error> {
    let mut results = Vec::new();
    let mut rest = Vec::new();
    // The API takes text only inside a failed tool result; the rest of its content follows
    // every result of the turn.
    let mut failed_media = Vec::new();
    for content in &message.content {
        match content {
            Content::ToolResult(result) => {
                let (block, media) = tool_result(result, invalid)?;
                results.push(block);
                failed_media.extend(media);
            }
            Content::Text(text) if !text.text.is_empty() => {
                rest.push(json!({ "type": "text", "text": text.text }));
            }
            Content::Image(media) => rest.push(image(media, invalid)?),
            Content::Document(media) => rest.push(document(media, invalid)?),
            Content::Audio(_) => return Err(invalid("anthropic does not accept audio".into())),
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                rest.push(unknown.raw.clone());
            }
            _ => {}
        }
    }
    rest.splice(0..0, failed_media);
    Ok((results, rest))
}

/// A tool result, and the non-text content of a failed one, which the API takes only outside the
/// block.
fn tool_result(result: &ToolResult, invalid: Invalid<'_>) -> Result<(Json, Vec<Json>), Error> {
    let mut blocks = Vec::new();
    for content in &result.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                blocks.push(json!({ "type": "text", "text": text.text }));
            }
            Content::Image(media) => blocks.push(image(media, invalid)?),
            Content::Document(media) => blocks.push(document(media, invalid)?),
            _ => {}
        }
    }
    let mut block = Map::new();
    block.insert("type".into(), "tool_result".into());
    block.insert("tool_use_id".into(), result.call_id.as_str().into());
    let media = if result.is_error {
        let (texts, media): (Vec<Json>, Vec<Json>) = blocks
            .into_iter()
            .partition(|block| block["type"] == "text");
        blocks = texts;
        block.insert("is_error".into(), true.into());
        media
    } else {
        // A result of images alone says so; the model is told an image came, not only shown one.
        let has_text = blocks.iter().any(|block| block["type"] == "text");
        if !has_text && blocks.iter().any(|block| block["type"] == "image") {
            blocks.insert(0, json!({ "type": "text", "text": "(see attached image)" }));
        }
        Vec::new()
    };
    block.insert(
        "content".into(),
        match blocks.as_slice() {
            [] => Json::String(String::new()),
            _ => content(blocks),
        },
    );
    Ok((Json::Object(block), media))
}

fn assistant_blocks(message: &Message, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    let mut blocks = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                blocks.push(json!({ "type": "text", "text": text.text }));
            }
            // Thinking goes back only as the API can verify it: signed, or encrypted.
            Content::Reasoning(reasoning) => blocks.extend(thinking(reasoning)),
            Content::ToolCall(call) if call.executor == Executor::Client => {
                blocks.push(tool_use(call));
            }
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                blocks.push(unknown.raw.clone());
            }
            Content::Image(_) | Content::Document(_) | Content::Audio(_) => {
                return Err(invalid(
                    "anthropic does not accept media in an assistant message".into(),
                ));
            }
            // A tool the provider ran is represented by its original block, the `Unknown` above.
            _ => {}
        }
    }
    Ok(blocks)
}

fn thinking(reasoning: &Reasoning) -> Option<Json> {
    if let Some(data) = reasoning
        .encrypted
        .as_deref()
        .filter(|data| !data.is_empty())
    {
        return Some(json!({ "type": "redacted_thinking", "data": data }));
    }
    reasoning
        .signature
        .as_deref()
        .filter(|signature| !signature.is_empty())
        .map(|signature| {
            json!({ "type": "thinking", "thinking": reasoning.text, "signature": signature })
        })
}

/// The API takes an object. Arguments that are not one (the model produced invalid JSON, or another
/// provider answered with a bare value) are wrapped rather than refused or lost.
fn tool_use(call: &ToolCall) -> Json {
    let input = match &call.args {
        Json::Object(_) => call.args.clone(),
        Json::String(raw) => serde_json::from_str::<Json>(raw)
            .ok()
            .filter(Json::is_object)
            .unwrap_or_else(|| json!({ "rawInvalidInput": raw })),
        other => json!({ "rawInvalidInput": other }),
    };
    json!({ "type": "tool_use", "id": call.id.as_str(), "name": call.name, "input": input })
}

fn image(media: &Media, invalid: Invalid<'_>) -> Result<Json, Error> {
    let source = match &media.source {
        MediaSource::Url(url) => json!({ "type": "url", "url": url }),
        MediaSource::Base64(data) => {
            if !matches!(
                media.mime.as_str(),
                "image/jpeg" | "image/png" | "image/gif" | "image/webp"
            ) {
                return Err(invalid(format!(
                    "anthropic does not accept images of type `{}`",
                    media.mime
                )));
            }
            json!({ "type": "base64", "media_type": media.mime, "data": data })
        }
    };
    Ok(json!({ "type": "image", "source": source }))
}

fn document(media: &Media, invalid: Invalid<'_>) -> Result<Json, Error> {
    if media.mime != "application/pdf" {
        return Err(invalid(format!(
            "anthropic accepts documents as PDF, not `{}`",
            media.mime
        )));
    }
    let source = match &media.source {
        MediaSource::Url(url) => json!({ "type": "url", "url": url }),
        MediaSource::Base64(data) => {
            json!({ "type": "base64", "media_type": "application/pdf", "data": data })
        }
    };
    Ok(json!({ "type": "document", "source": source }))
}

/// Blocks this version does not know go back unchanged to the provider that produced them.
fn from_this_provider(unknown: &Unknown) -> bool {
    unknown.raw.is_object()
        && unknown
            .provider
            .as_deref()
            .is_none_or(|provider| provider == PROVIDER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{JsonSchema, ModelId, ToolSpec};

    fn pretty(json: &Json) -> String {
        serde_json::to_string_pretty(json).unwrap()
    }

    #[test]
    fn temperature_is_sent_as_written() {
        assert_eq!(f32_to_json(0.7).to_string(), "0.7");
    }

    fn request() -> Request {
        Request::new(ModelId::parse("anthropic/claude-sonnet-4-5").unwrap())
            .with_max_output_tokens(1024)
            .with_message(Message::user("hi"))
    }

    fn signed(text: &str, signature: &str) -> Content {
        Content::Reasoning(Reasoning {
            text: text.into(),
            signature: Some(signature.into()),
            encrypted: None,
        })
    }

    #[test]
    fn anthropic_conversation_with_tools() {
        let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-5").unwrap())
            .with_system("You are a weather assistant")
            .with_max_output_tokens(1024)
            .with_message(Message::user("Weather in Shanghai?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    signed("should call the tool", "sig_1"),
                    Content::text("Let me check."),
                    Content::ToolCall(ToolCall::new(
                        "toolu_1",
                        "weather",
                        json!({ "city": "Shanghai" }),
                    )),
                    Content::ToolCall(
                        ToolCall::new("srv_1", "web_search", json!({}))
                            .with_executor(Executor::Provider),
                    ),
                    Content::Reasoning(Reasoning::new("unsigned")),
                    Content::Unknown(
                        Unknown::new("thinking", json!({ "type": "thinking", "thinking": "x" }))
                            .with_provider("openai"),
                    ),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text(
                    "toolu_1",
                    "Sunny, 22°C",
                ))],
            ))
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_temperature(0.5)
            .with_stop("END");
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn signed_and_redacted_thinking_are_replayed() {
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![
                Content::Reasoning(Reasoning {
                    text: String::new(),
                    signature: None,
                    encrypted: Some("EvcBCpIBCBIYAipAAAq97Z7w0".into()),
                }),
                signed("signed but empty", "sig"),
                signed("blank signature", ""),
                Content::text("OK"),
            ],
        ));
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn multimodal_and_failed_tool_results() {
        let req = request()
            .with_message(
                Message::user("Compare these")
                    .with(Content::Image(Media::url(
                        "image/png",
                        "https://example.com/a.png",
                    )))
                    .with(Content::Image(Media::base64("image/jpeg", "AAAA")))
                    .with(Content::Document(Media::base64(
                        "application/pdf",
                        "JVBERi0=",
                    )))
                    .with(Content::Document(Media::url(
                        "application/pdf",
                        "https://example.com/a.pdf",
                    ))),
            )
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::new(
                        "toolu_a",
                        vec![
                            Content::text("found it"),
                            Content::Image(Media::base64("image/png", "BBBB")),
                        ],
                    )),
                    Content::ToolResult(ToolResult::new(
                        "toolu_b",
                        vec![Content::Image(Media::base64("image/png", "CCCC"))],
                    )),
                    Content::ToolResult(ToolResult {
                        is_error: true,
                        ..ToolResult::new(
                            "toolu_c",
                            vec![
                                Content::text("Script error"),
                                Content::Image(Media::base64("image/png", "DDDD")),
                            ],
                        )
                    }),
                    // A result with no text at all is shown a document without a placeholder.
                    Content::ToolResult(ToolResult::new(
                        "toolu_d",
                        vec![Content::Document(Media::base64(
                            "application/pdf",
                            "RVBERi0=",
                        ))],
                    )),
                    // A text that follows an image is enough of an announcement.
                    Content::ToolResult(ToolResult::new(
                        "toolu_e",
                        vec![
                            Content::Image(Media::base64("image/png", "EEEE")),
                            Content::text("after the image"),
                        ],
                    )),
                ],
            ))
            .with_message(Message::user("try again"));
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn server_tool_blocks_go_back_where_they_came() {
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![
                Content::Unknown(
                    Unknown::new(
                        "server_tool_use",
                        json!({ "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": { "query": "x" } }),
                    )
                    .with_provider(PROVIDER),
                ),
                Content::Unknown(
                    Unknown::new(
                        "web_search_tool_result",
                        json!({ "type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": [] }),
                    )
                    .with_provider(PROVIDER),
                ),
                Content::text("Found it."),
            ],
        ));
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn provider_options_override_and_complete_the_body() {
        let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-5").unwrap())
            .with_system("be brief")
            .with_message(Message::user("hi"))
            .with_temperature(0.5)
            .with_provider_options(
                PROVIDER,
                json!({
                    "top_k": 40,
                    "metadata": { "user_id": "u1" },
                    "max_tokens": 64,
                    "tool_choice": { "type": "auto" }
                }),
            )
            .with_provider_options("openai", json!({ "top_p": 0.9 }));
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn top_p_yields_to_temperature() {
        let typed = request()
            .with_temperature(0.5)
            .with_provider_options(PROVIDER, json!({ "top_p": 0.9, "top_k": 40 }));
        let raw = request().with_provider_options(
            PROVIDER,
            json!({ "temperature": 0.5, "top_p": 0.9, "top_k": 40 }),
        );
        // Wherever the temperature comes from, `top_p` gives way and `top_k` stays.
        for req in [&typed, &raw] {
            let body = request_body(req).unwrap();
            assert_eq!(body["temperature"], json!(0.5));
            assert_eq!(
                (body.get("top_p"), body.get("top_k")),
                (None, Some(&json!(40)))
            );
        }
        // Alone, `top_p` goes out as written.
        let body =
            request_body(&request().with_provider_options(PROVIDER, json!({ "top_p": 0.9 })))
                .unwrap();
        assert_eq!(
            (body.get("temperature"), body.get("top_p")),
            (None, Some(&json!(0.9)))
        );
    }

    #[test]
    fn thinking_takes_no_sampling_modifiers() {
        for kind in ["enabled", "adaptive", "between_tools"] {
            let thinking = if kind == "enabled" {
                json!({ "type": kind, "budget_tokens": 2048 })
            } else {
                json!({ "type": kind })
            };
            let req = request()
                .with_max_output_tokens(4096)
                .with_temperature(0.5)
                .with_provider_options(
                    PROVIDER,
                    json!({ "thinking": thinking, "top_p": 0.9, "top_k": 40 }),
                );
            let body = request_body(&req).unwrap();
            assert_eq!(body["thinking"]["type"], kind);
            for key in ["temperature", "top_p", "top_k"] {
                assert!(body.get(key).is_none(), "{kind} thinking with `{key}`");
            }
            if kind == "enabled" {
                insta::assert_snapshot!(pretty(&body));
            }
        }
    }

    #[test]
    fn a_thinking_budget_must_leave_room_for_the_answer() {
        let on_budget = |budget: Option<u64>| {
            let mut thinking = json!({ "type": "enabled" });
            if let Some(budget) = budget {
                thinking["budget_tokens"] = json!(budget);
            }
            request()
                .with_max_output_tokens(4096)
                .with_provider_options(PROVIDER, json!({ "thinking": thinking }))
        };
        let outcome =
            |req: &Request| request_body(req).map_or_else(|err| err.to_string(), |_| String::new());
        let context = " (provider: anthropic, model: claude-sonnet-4-5)";
        assert_eq!(
            outcome(&on_budget(None)),
            format!("thinking on a budget needs `thinking.budget_tokens`{context}")
        );
        assert_eq!(
            outcome(&on_budget(Some(1023))),
            format!("a thinking budget must be at least 1024 tokens{context}")
        );
        assert_eq!(
            outcome(&on_budget(Some(4096))),
            format!("a thinking budget must be below `max_tokens`{context}")
        );
        assert_eq!(outcome(&on_budget(Some(4095))), "");
    }

    #[test]
    fn structured_output_goes_to_output_config() {
        let req = request()
            .with_output_schema(JsonSchema::new(json!({ "type": "object" })))
            .with_provider_options(PROVIDER, json!({ "output_config": { "effort": "high" } }));
        insta::assert_snapshot!(pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn system_messages_join_the_system_prompt() {
        let req = request()
            .with_message(Message::system("Second thought"))
            .with_message(Message::user("and this"));
        let body = request_body(&req).unwrap();
        assert_eq!(
            body["system"],
            json!([{ "type": "text", "text": "Second thought" }])
        );
        // Hoisting the system message out leaves two user messages in a row: one turn.
        assert_eq!(
            body["messages"],
            json!([{ "role": "user", "content": [
                { "type": "text", "text": "hi" },
                { "type": "text", "text": "and this" }
            ] }])
        );
    }

    #[test]
    fn a_token_limit_is_required() {
        let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-5").unwrap())
            .with_message(Message::user("hi"));
        let err = request_body(&req).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some(PROVIDER));
        assert_eq!(err.model(), Some("claude-sonnet-4-5"));
        assert_eq!(
            err.to_string(),
            "the Messages API requires a token limit; set `max_output_tokens` or \
             `provider_options.anthropic.max_tokens` (provider: anthropic, model: claude-sonnet-4-5)"
        );
    }

    #[test]
    fn a_message_is_required() {
        let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-5").unwrap())
            .with_max_output_tokens(16);
        assert_eq!(
            request_body(&req).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn unsupported_media_is_an_error_not_a_silent_drop() {
        for content in [
            Content::Image(Media::base64("image/svg+xml", "AAAA")),
            Content::Document(Media::base64("text/plain", "aGVsbG8=")),
            Content::Audio(Media::base64("audio/wav", "UklGRg==")),
        ] {
            let req = request().with_message(Message::user("x").with(content));
            assert_eq!(
                request_body(&req).unwrap_err().kind(),
                ErrorKind::InvalidRequest
            );
        }
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![Content::Image(Media::base64("image/png", "AAAA"))],
        ));
        assert_eq!(
            request_body(&req).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn tool_arguments_that_are_not_an_object_are_wrapped() {
        for (args, input) in [
            (json!({ "city": "Shanghai" }), json!({ "city": "Shanghai" })),
            (
                json!("{\"city\":\"Shanghai\"}"),
                json!({ "city": "Shanghai" }),
            ),
            (
                json!("{\"city\":"),
                json!({ "rawInvalidInput": "{\"city\":" }),
            ),
            (json!(42), json!({ "rawInvalidInput": 42 })),
        ] {
            assert_eq!(tool_use(&ToolCall::new("c", "t", args))["input"], input);
        }
    }
}
