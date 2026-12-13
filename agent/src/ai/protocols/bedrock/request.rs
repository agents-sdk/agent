//! `Request` → Converse request body. Pure.
//!
//! The API takes the conversation as `messages` with the roles `user` and `assistant`, the system
//! prompt apart from it, and a tool result as a `toolResult` block in a `user` message. Media goes
//! as bytes, or as a location in S3. What the wire cannot carry in a role is an `InvalidRequest`
//! error, never a silent drop.
//!
//! Which media types, token counts and tool shapes a model accepts is the model's rule, not this
//! module's: the request is sent as asked.

use serde_json::{Map, json};

use super::PROVIDER;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Media, MediaSource, Message, Reasoning, Request,
    Role, ToolResult, Unknown,
};

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// The path of a streamed request. The model is the id of the deployment or of the inference
/// profile; what a URI does not allow in a path is escaped.
pub(crate) fn stream_path(model: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut path = String::from("/model/");
    for byte in model.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            path.push(char::from(byte));
        } else {
            path.push('%');
            path.push(char::from(HEX[usize::from(byte >> 4)]));
            path.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
    path.push_str("/converse-stream");
    path
}

/// Builds the request body. The model is not in it: the request goes to the model's own path.
/// Vendor options under `provider_options["bedrock"]` are merged in last, so they override anything
/// above.
pub(crate) fn request_body(req: &Request) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(PROVIDER)
            .with_model(req.model.model())
    };
    let own = match req.provider_options.get(PROVIDER) {
        Some(Json::Object(options)) => Some(options),
        _ => None,
    };
    // How a model on Bedrock takes structured output is the model's own: through `outputConfig`,
    // or through the fields a request adds for it. Both come from the provider options; a schema
    // that arrives with neither would be dropped on the way.
    if req.output_schema.is_some()
        && own.is_none_or(|options| {
            !options.contains_key("outputConfig")
                && !options.contains_key("additionalModelRequestFields")
        })
    {
        return Err(invalid(
            "bedrock takes structured output per model: send `outputConfig` or `additionalModelRequestFields` in the provider options"
                .into(),
        ));
    }
    let (system, messages) = conversation(req, &invalid)?;
    let mut body = Map::new();
    body.insert("messages".into(), Json::Array(messages));
    if !system.is_empty() {
        body.insert("system".into(), Json::Array(system));
    }
    let config = inference_config(req);
    if !config.is_empty() {
        body.insert("inferenceConfig".into(), Json::Object(config));
    }
    if !req.tools.is_empty() {
        let tools: Vec<Json> = req
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "toolSpec": {
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": { "json": tool.parameters.as_json() },
                    }
                })
            })
            .collect();
        body.insert("toolConfig".into(), json!({ "tools": tools }));
    }
    // Vendor options for this provider override anything above; options for others are ignored.
    if let Some(options) = own {
        merge(&mut body, options);
    }
    Ok(Json::Object(body))
}

/// Everything the typed request fields map to directly.
fn inference_config(req: &Request) -> Map<String, Json> {
    let mut config = Map::new();
    if let Some(max) = req.max_output_tokens {
        config.insert("maxTokens".into(), max.into());
    }
    if let Some(temperature) = req.temperature {
        config.insert("temperature".into(), f32_to_json(temperature));
    }
    if !req.stop.is_empty() {
        config.insert("stopSequences".into(), json!(req.stop));
    }
    config
}

/// `f32::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// Merges vendor options into the body: a key replaces what was built above, two objects merge key
/// by key, so `toolConfig` can set the tool choice without restating the tools.
fn merge(body: &mut Map<String, Json>, options: &Map<String, Json>) {
    for (key, value) in options {
        match (body.get_mut(key), value) {
            (Some(Json::Object(current)), Json::Object(incoming)) => merge(current, incoming),
            _ => {
                body.insert(key.clone(), value.clone());
            }
        }
    }
}

/// The system prompt and the conversation.
fn conversation(req: &Request, invalid: Invalid<'_>) -> Result<(Vec<Json>, Vec<Json>), Error> {
    // The API has one system prompt, outside the conversation, so every system message joins it.
    let mut system: Vec<Json> = Vec::new();
    if let Some(text) = req.system.as_deref().filter(|text| !text.is_empty()) {
        system.push(json!({ "text": text }));
    }
    // The role of each turn, and its content blocks.
    let mut turns: Vec<(&str, Vec<Json>)> = Vec::new();
    let mut documents = 0usize;
    for message in &req.messages {
        match message.role {
            Role::System => system.extend(system_blocks(message, invalid)?),
            Role::Assistant => {
                let content = assistant_blocks(message, invalid)?;
                if !content.is_empty() {
                    turns.push(("assistant", content));
                }
            }
            // The API reads the roles in order and wants them to alternate, so everything the
            // user's side sends in a row — a text, the results of the tools — joins one turn.
            Role::User | Role::Tool => {
                let content = user_blocks(message, invalid, &mut documents)?;
                if content.is_empty() {
                    continue;
                }
                match turns.last_mut().filter(|(role, _)| *role == "user") {
                    Some((_, last)) => last.extend(content),
                    None => turns.push(("user", content)),
                }
            }
        }
    }
    let messages = turns
        .into_iter()
        .map(|(role, content)| json!({ "role": role, "content": content }))
        .collect();
    Ok((system, messages))
}

fn system_blocks(message: &Message, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    let mut blocks = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                blocks.push(json!({ "text": text.text }));
            }
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                blocks.push(unknown.raw.clone());
            }
            // Nothing is left of an empty text or a block another provider produced.
            Content::Text(_) | Content::Unknown(_) => {}
            _ => {
                return Err(invalid(
                    "bedrock takes only text in a system message".into(),
                ));
            }
        }
    }
    Ok(blocks)
}

fn assistant_blocks(message: &Message, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    let mut blocks = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                blocks.push(json!({ "text": text.text }));
            }
            Content::Reasoning(reasoning) => blocks.extend(reasoning_block(reasoning)),
            // The client ran the tool. A tool the provider ran is represented by its original
            // block, the `Unknown` below.
            Content::ToolCall(call) if call.executor == Executor::Client => {
                blocks.push(json!({
                    "toolUse": {
                        "toolUseId": call.id.as_str(),
                        "name": call.name,
                        "input": call.args,
                    }
                }));
            }
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                blocks.push(unknown.raw.clone());
            }
            Content::Text(_) | Content::ToolCall(_) | Content::Unknown(_) => {}
            Content::ToolResult(_) => {
                return Err(invalid(
                    "bedrock takes a tool result only in a user message".into(),
                ));
            }
            Content::Image(_) | Content::Document(_) | Content::Audio(_) => {
                return Err(invalid(
                    "bedrock takes only text, tool calls and reasoning in an assistant message"
                        .into(),
                ));
            }
        }
    }
    Ok(blocks)
}

fn user_blocks(
    message: &Message,
    invalid: Invalid<'_>,
    documents: &mut usize,
) -> Result<Vec<Json>, Error> {
    let mut blocks = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                blocks.push(json!({ "text": text.text }));
            }
            Content::ToolResult(result) => blocks.push(tool_result(result, invalid, documents)?),
            Content::Image(media) => blocks.push(json!({ "image": image(media, invalid)? })),
            Content::Document(media) => {
                blocks.push(json!({ "document": document(media, invalid, documents)? }));
            }
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                blocks.push(unknown.raw.clone());
            }
            Content::Text(_) | Content::Unknown(_) => {}
            Content::ToolCall(_) => {
                return Err(invalid(
                    "bedrock takes a tool call only in an assistant message".into(),
                ));
            }
            Content::Reasoning(_) => {
                return Err(invalid(
                    "bedrock takes reasoning only in an assistant message".into(),
                ));
            }
            Content::Audio(_) => {
                return Err(invalid("bedrock takes no audio".into()));
            }
        }
    }
    Ok(blocks)
}

/// A tool result. Text is one block; media goes beside it. The outcome is a field of the result,
/// and only a failed tool states it: the API reads a result without one as a success.
fn tool_result(
    result: &ToolResult,
    invalid: Invalid<'_>,
    documents: &mut usize,
) -> Result<Json, Error> {
    let mut content = Vec::new();
    for part in &result.content {
        match part {
            Content::Text(text) if !text.text.is_empty() => {
                content.push(json!({ "text": text.text }));
            }
            Content::Image(media) => content.push(json!({ "image": image(media, invalid)? })),
            Content::Document(media) => {
                content.push(json!({ "document": document(media, invalid, documents)? }));
            }
            Content::Unknown(unknown) if from_this_provider(unknown) => {
                content.push(unknown.raw.clone());
            }
            Content::Text(_) | Content::Unknown(_) => {}
            _ => {
                return Err(invalid(
                    "bedrock takes only text and media in a tool result".into(),
                ));
            }
        }
    }
    let mut wire = Map::new();
    wire.insert("toolUseId".into(), result.call_id.as_str().into());
    wire.insert("content".into(), Json::Array(content));
    if result.is_error {
        wire.insert("status".into(), "error".into());
    }
    Ok(json!({ "toolResult": wire }))
}

/// Reasoning goes back as it came: with its signature, encrypted as it was, or as the text when
/// the model sent neither. Nothing is left of reasoning that has none of the three.
fn reasoning_block(reasoning: &Reasoning) -> Option<Json> {
    let signature = reasoning
        .signature
        .as_deref()
        .filter(|signature| !signature.is_empty());
    let encrypted = reasoning
        .encrypted
        .as_deref()
        .filter(|encrypted| !encrypted.is_empty());
    if reasoning.text.is_empty() && signature.is_none() && encrypted.is_none() {
        return None;
    }
    let mut text = Map::new();
    text.insert("text".into(), reasoning.text.clone().into());
    if let Some(signature) = signature {
        text.insert("signature".into(), signature.into());
    }
    let reasoning = match encrypted {
        Some(encrypted) if reasoning.text.is_empty() && signature.is_none() => {
            json!({ "redactedContent": encrypted })
        }
        _ => json!({ "reasoningText": text }),
    };
    Some(json!({ "reasoningContent": reasoning }))
}

/// The media as the wire carries it: bytes, or a location in S3.
fn source(media: &Media, invalid: Invalid<'_>, what: &str) -> Result<Json, Error> {
    match &media.source {
        MediaSource::Base64(data) => Ok(json!({ "bytes": data })),
        MediaSource::Url(url) if url.starts_with("s3://") => {
            Ok(json!({ "s3Location": { "uri": url } }))
        }
        // The service fetches from S3 only; any other URL has no form here.
        MediaSource::Url(_) => Err(invalid(format!(
            "bedrock takes a {what} as bytes or from S3, not from a URL"
        ))),
    }
}

fn image(media: &Media, invalid: Invalid<'_>) -> Result<Json, Error> {
    let format = match media.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        other => {
            return Err(invalid(format!("bedrock takes no image of type {other}")));
        }
    };
    Ok(json!({ "format": format, "source": source(media, invalid, "n image")? }))
}

fn document(media: &Media, invalid: Invalid<'_>, documents: &mut usize) -> Result<Json, Error> {
    let format = match media.mime.as_str() {
        "application/pdf" => "pdf",
        "text/csv" => "csv",
        "text/html" => "html",
        "text/markdown" => "md",
        "text/plain" => "txt",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        other => {
            return Err(invalid(format!(
                "bedrock takes no document of type {other}"
            )));
        }
    };
    // The wire names every document, and two of a request cannot share a name. The request has
    // none to give, so each document takes its number in the request.
    *documents += 1;
    Ok(json!({
        "format": format,
        "name": format!("document-{documents}"),
        "source": source(media, invalid, " document")?,
    }))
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
    use crate::provider::{JsonSchema, ModelId, Reasoning, ToolCall, ToolSpec};

    fn pretty(json: &Json) -> String {
        serde_json::to_string_pretty(json).unwrap()
    }

    fn conversation() -> Request {
        Request::new(ModelId::parse("bedrock/amazon.nova-lite-v1:0").unwrap())
            .with_system("You are a calculator")
            .with_message(Message::user("Calculate 2 - 5."))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("I should subtract.")),
                    Content::text("Let me subtract."),
                    Content::ToolCall(ToolCall::new(
                        "tooluse_1",
                        "subtract",
                        json!({ "x": 2, "y": 5 }),
                    )),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("tooluse_1", "-3"))],
            ))
            .with_tool(ToolSpec::new(
                "subtract",
                "Subtract y from x",
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": { "x": { "type": "number" }, "y": { "type": "number" } },
                    "required": ["x", "y"]
                })),
            ))
            .with_max_output_tokens(1024)
            .with_temperature(0.0)
            .with_provider_options(
                PROVIDER,
                json!({ "toolConfig": { "toolChoice": { "any": {} } } }),
            )
            .with_provider_options("anthropic", json!({ "top_k": 40 }))
    }

    #[test]
    fn a_tool_round_trip() {
        insta::assert_snapshot!(pretty(&request_body(&conversation()).unwrap()));
    }

    #[test]
    fn text_and_media() {
        // Media goes as bytes, or as a location in S3. Which media types a model reads is its rule.
        let req = Request::new(ModelId::parse("bedrock/amazon.nova-lite-v1:0").unwrap())
            .with_message(
                Message::user("What is in these?")
                    .with(Content::Image(Media::base64("image/png", "iVBORw0KGgo=")))
                    .with(Content::Document(Media::base64("application/pdf", "JVBERi0=")))
                    .with(Content::Image(Media::url("image/jpeg", "s3://bucket/a.jpg")))
                    .with(Content::Document(Media::url("text/csv", "s3://bucket/a.csv"))),
            )
            .with_stop("STOP")
            .with_provider_options(
                PROVIDER,
                json!({
                    "additionalModelRequestFields": { "anthropic_beta": ["output-128k-2025-02-19"] },
                    "toolConfig": { "toolChoice": { "auto": {} } },
                }),
            );
        insta::assert_snapshot!("text_and_media", pretty(&request_body(&req).unwrap()));
    }

    #[test]
    fn the_model_is_escaped_in_the_path() {
        assert_eq!(
            stream_path("amazon.nova-lite-v1:0"),
            "/model/amazon.nova-lite-v1%3A0/converse-stream"
        );
        assert_eq!(
            stream_path("arn:aws:bedrock:us-east-1:123456789012:inference-profile/us.foo"),
            "/model/arn%3Aaws%3Abedrock%3Aus-east-1%3A123456789012%3Ainference-profile%2Fus.foo/converse-stream"
        );
    }

    #[test]
    fn nothing_is_dropped_silently() {
        let invalid = |req: &Request| request_body(req).unwrap_err().kind();
        let with = |content: Vec<Content>, role: Role| {
            let mut req = Request::new(ModelId::parse("bedrock/m").unwrap());
            req = req.with_message(Message::new(role, content));
            req
        };
        assert_eq!(
            invalid(&with(
                vec![Content::Audio(Media::base64("audio/wav", "UklG"))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::Image(Media::url(
                    "image/png",
                    "https://example.com/a.png"
                ))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::Image(Media::base64("image/bmp", "AAAA"))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::Document(Media::base64("application/zip", "AAAA"))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::ToolResult(ToolResult::text("c", "x"))],
                Role::Assistant
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::ToolCall(ToolCall::new("c", "t", json!({})))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::Reasoning(Reasoning::new("hm"))],
                Role::User
            )),
            ErrorKind::InvalidRequest
        );
        assert_eq!(
            invalid(&with(
                vec![Content::Image(Media::base64("image/png", "AAAA"))],
                Role::Assistant
            )),
            ErrorKind::InvalidRequest
        );
        // Structured output is the model's own on Bedrock.
        let mut req = Request::new(ModelId::parse("bedrock/m").unwrap());
        req = req.with_output_schema(JsonSchema::new(json!({ "type": "object" })));
        assert_eq!(
            request_body(&req).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
        let req = req.with_provider_options(
            PROVIDER,
            json!({ "outputConfig": { "textFormat": { "type": "json_schema" } } }),
        );
        assert!(request_body(&req).is_ok());
    }

    #[test]
    fn what_is_left_out_on_purpose() {
        // Empty text, a block another provider produced and a tool the provider ran.
        let mut req = Request::new(ModelId::parse("bedrock/m").unwrap());
        req = req.with_message(Message::new(
            Role::Assistant,
            vec![
                Content::text(""),
                Content::Unknown(Unknown::new("x", json!({ "a": 1 })).with_provider("anthropic")),
                Content::ToolCall(
                    ToolCall::new("srv_1", "search", json!({})).with_executor(Executor::Provider),
                ),
                Content::Reasoning(Reasoning::default()),
                Content::Unknown(
                    Unknown::new("cachePoint", json!({ "cachePoint": { "type": "default" } }))
                        .with_provider(PROVIDER),
                ),
            ],
        ));
        assert_eq!(
            request_body(&req).unwrap(),
            json!({
                "messages": [{
                    "role": "assistant",
                    "content": [{ "cachePoint": { "type": "default" } }]
                }]
            })
        );
    }

    #[test]
    fn the_user_side_joins_one_turn() {
        let req = Request::new(ModelId::parse("bedrock/m").unwrap())
            .with_message(Message::new(Role::System, vec![Content::text("Be brief.")]))
            .with_message(Message::user("hi"))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("a", "1"))],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::error("b", "failed"))],
            ))
            .with_message(Message::user("and now?"));
        assert_eq!(
            request_body(&req).unwrap(),
            json!({
                "system": [{ "text": "Be brief." }],
                "messages": [{
                    "role": "user",
                    "content": [
                        { "text": "hi" },
                        { "toolResult": { "toolUseId": "a", "content": [{ "text": "1" }] } },
                        { "toolResult": { "toolUseId": "b", "content": [{ "text": "failed" }], "status": "error" } },
                        { "text": "and now?" }
                    ]
                }]
            })
        );
    }

    #[test]
    fn reasoning_goes_back_as_it_came() {
        let req = Request::new(ModelId::parse("bedrock/m").unwrap());
        let reasoning = |reasoning: Reasoning| {
            request_body(&req.clone().with_message(Message::new(
                Role::Assistant,
                vec![Content::Reasoning(reasoning)],
            )))
            .unwrap()
        };
        assert_eq!(
            reasoning(Reasoning::new("thoughts")),
            json!({ "messages": [{ "role": "assistant", "content": [{
                "reasoningContent": { "reasoningText": { "text": "thoughts" } }
            }] }] })
        );
        assert_eq!(
            reasoning(Reasoning {
                signature: Some("sig".into()),
                ..Reasoning::new("thoughts")
            }),
            json!({ "messages": [{ "role": "assistant", "content": [{
                "reasoningContent": { "reasoningText": { "text": "thoughts", "signature": "sig" } }
            }] }] })
        );
        assert_eq!(
            reasoning(Reasoning {
                encrypted: Some("AAAA".into()),
                ..Reasoning::default()
            }),
            json!({ "messages": [{ "role": "assistant", "content": [{
                "reasoningContent": { "redactedContent": "AAAA" }
            }] }] })
        );
    }
}
