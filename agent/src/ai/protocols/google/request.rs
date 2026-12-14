//! `Request` → generateContent request body. Pure.
//!
//! The API takes the conversation as `contents` with the roles `user` and `model`, the system
//! prompt apart from it, and a tool result as a `functionResponse` in a `user` turn. Consecutive
//! messages with the same role stay as they are: the API reads them in order. What the wire cannot
//! carry in a role is an `InvalidRequest` error, never a silent drop.
//!
//! Which media types, token counts and tool shapes a model accepts is the model's rule, not this
//! module's: the request is sent as asked.

use serde_json::{Map, json};

use super::{Quirks, is_own_id};
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Media, MediaSource, Message, Request, Role,
    ToolCall, ToolCallId, ToolResult, Unknown,
};

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// Builds the streaming request body. The model is not in it: the request goes to the model's own
/// URL. Vendor options under the provider's namespace in `provider_options` are merged in last, so
/// they override anything above.
pub(crate) fn request_body(req: &Request, quirks: &Quirks) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(quirks.provider.clone())
            .with_model(req.model.model())
    };
    let (system, contents) = conversation(req, &quirks.provider, &invalid)?;
    let mut body = Map::new();
    body.insert("contents".into(), Json::Array(contents));
    if !system.is_empty() {
        body.insert("systemInstruction".into(), json!({ "parts": system }));
    }
    let config = generation_config(req);
    if !config.is_empty() {
        body.insert("generationConfig".into(), Json::Object(config));
    }
    if !req.tools.is_empty() {
        let declarations: Vec<Json> = req
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parametersJsonSchema": tool.parameters.as_json(),
                })
            })
            .collect();
        body.insert(
            "tools".into(),
            json!([{ "functionDeclarations": declarations }]),
        );
    }
    // Vendor options for this provider override anything above; options for others are ignored.
    if let Some(Json::Object(options)) = req.provider_options.get(&quirks.provider) {
        merge(&mut body, options);
    }
    Ok(Json::Object(body))
}

/// Everything the typed request fields map to directly.
fn generation_config(req: &Request) -> Map<String, Json> {
    let mut config = Map::new();
    if let Some(max) = req.max_output_tokens {
        config.insert("maxOutputTokens".into(), max.into());
    }
    if let Some(temperature) = req.temperature {
        config.insert("temperature".into(), f32_to_json(temperature));
    }
    if !req.stop.is_empty() {
        config.insert("stopSequences".into(), json!(req.stop));
    }
    if let Some(schema) = &req.output_schema {
        // The schema goes as written: this field takes JSON Schema, where `responseSchema` takes
        // the OpenAPI subset.
        config.insert("responseMimeType".into(), "application/json".into());
        config.insert("responseJsonSchema".into(), schema.as_json().clone());
    }
    config
}

/// `f32::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// Merges vendor options into the body: a key replaces what was built above, two objects merge key
/// by key, so `generationConfig` can set one field without restating the others.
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

/// The system instruction and the conversation.
fn conversation(
    req: &Request,
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<(Vec<Json>, Vec<Json>), Error> {
    // The API has one system instruction, outside the conversation, so system messages join it.
    let mut system: Vec<Json> = Vec::new();
    if let Some(text) = req.system.as_deref().filter(|text| !text.is_empty()) {
        system.push(json!({ "text": text }));
    }
    let mut contents = Vec::new();
    for message in &req.messages {
        let (role, parts) = match message.role {
            Role::System => {
                system.extend(system_parts(message, provider, invalid)?);
                continue;
            }
            Role::Assistant => ("model", model_parts(message, provider, invalid)?),
            Role::User | Role::Tool => ("user", user_parts(req, message, provider, invalid)?),
        };
        contents.push(json!({ "role": role, "parts": parts }));
    }
    Ok((system, contents))
}

fn system_parts(
    message: &Message,
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<Vec<Json>, Error> {
    let mut parts = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                parts.push(json!({ "text": text.text }));
            }
            Content::Unknown(unknown) if from_this_provider(unknown, provider) => {
                parts.push(unknown.raw.clone());
            }
            // Nothing is left of an empty text or a block another provider produced.
            Content::Text(_) | Content::Unknown(_) => {}
            Content::Image(media) | Content::Document(media) | Content::Audio(media) => {
                parts.push(media_part(media));
            }
            _ => {
                return Err(invalid(
                    "google takes only text and media in a system message".into(),
                ));
            }
        }
    }
    Ok(parts)
}

fn model_parts(
    message: &Message,
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<Vec<Json>, Error> {
    let mut parts = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                parts.push(json!({ "text": text.text }));
            }
            // A thought goes back as one, with its signature when it has one. A thought without
            // text is sent only for the signature, which is what cannot be replayed without it.
            Content::Reasoning(reasoning) => {
                let signature = reasoning
                    .signature
                    .as_deref()
                    .filter(|signature| !signature.is_empty());
                if !reasoning.text.is_empty() || signature.is_some() {
                    let mut part = Map::new();
                    part.insert("text".into(), reasoning.text.clone().into());
                    part.insert("thought".into(), true.into());
                    if let Some(signature) = signature {
                        part.insert("thoughtSignature".into(), signature.into());
                    }
                    parts.push(Json::Object(part));
                }
            }
            // The client ran the tool. A tool the provider ran is represented by its original
            // block, the `Unknown` below.
            Content::ToolCall(call) if call.executor == Executor::Client => {
                parts.push(function_call(call));
            }
            Content::Unknown(unknown) if from_this_provider(unknown, provider) => {
                parts.push(unknown.raw.clone());
            }
            Content::Image(media) | Content::Document(media) | Content::Audio(media) => {
                parts.push(media_part(media));
            }
            Content::Text(_) | Content::ToolCall(_) | Content::Unknown(_) => {}
            Content::ToolResult(_) => {
                return Err(invalid(
                    "google takes a tool result only in a user message".into(),
                ));
            }
        }
    }
    Ok(parts)
}

fn user_parts(
    req: &Request,
    message: &Message,
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<Vec<Json>, Error> {
    let mut parts = Vec::new();
    for content in &message.content {
        match content {
            Content::Text(text) if !text.text.is_empty() => {
                parts.push(json!({ "text": text.text }));
            }
            Content::ToolResult(result) => parts.push(function_response(req, result, invalid)?),
            Content::Unknown(unknown) if from_this_provider(unknown, provider) => {
                parts.push(unknown.raw.clone());
            }
            Content::Image(media) | Content::Document(media) | Content::Audio(media) => {
                parts.push(media_part(media));
            }
            Content::Text(_) | Content::Unknown(_) => {}
            Content::ToolCall(_) => {
                return Err(invalid(
                    "google takes a tool call only in an assistant message".into(),
                ));
            }
            Content::Reasoning(_) => {
                return Err(invalid(
                    "google takes reasoning only in an assistant message".into(),
                ));
            }
        }
    }
    Ok(parts)
}

/// The call as the model sent it. Its own id goes back; one this module made because the model
/// sent none is left out, since a model that does not use ids may not read one.
fn function_call(call: &ToolCall) -> Json {
    let mut wire = Map::new();
    if let Some(id) = model_id(&call.id) {
        wire.insert("id".into(), id.into());
    }
    wire.insert("name".into(), call.name.clone().into());
    // Sent as it is: arguments the API cannot read come back as its own error message.
    wire.insert("args".into(), call.args.clone());
    json!({ "functionCall": wire })
}

/// A tool result. The API needs the name of the function that was called, so it is read from the
/// call, by id, among the calls already in the conversation. The outcome is a field of the
/// response: `result`, or `error` when the tool failed. Text is one string; media goes beside it.
fn function_response(
    req: &Request,
    result: &ToolResult,
    invalid: Invalid<'_>,
) -> Result<Json, Error> {
    let Some(name) = call_name(req, &result.call_id) else {
        return Err(invalid(format!(
            "tool result for unknown tool call `{}`",
            result.call_id.as_str()
        )));
    };
    let mut text = String::new();
    let mut media = Vec::new();
    for content in &result.content {
        match content {
            Content::Text(part) if !part.text.is_empty() => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&part.text);
            }
            Content::Image(part) | Content::Document(part) | Content::Audio(part) => {
                media.push(media_part(part));
            }
            _ => {}
        }
    }
    let mut response = Map::new();
    if !text.is_empty() {
        let outcome = if result.is_error { "error" } else { "result" };
        response.insert(outcome.into(), text.into());
    }
    let mut wire = Map::new();
    if let Some(id) = model_id(&result.call_id) {
        wire.insert("id".into(), id.into());
    }
    wire.insert("name".into(), name.into());
    wire.insert("response".into(), Json::Object(response));
    if !media.is_empty() {
        wire.insert("parts".into(), Json::Array(media));
    }
    Ok(json!({ "functionResponse": wire }))
}

/// The name of the function whose call has `id`, in the first assistant message that has it.
fn call_name<'a>(req: &'a Request, id: &ToolCallId) -> Option<&'a str> {
    req.messages
        .iter()
        .filter(|message| message.role == Role::Assistant)
        .flat_map(|message| message.content.iter())
        .find_map(|content| match content {
            Content::ToolCall(call) if call.id == *id => Some(call.name.as_str()),
            _ => None,
        })
}

/// The call's id as the model issued it, if it did.
fn model_id(id: &ToolCallId) -> Option<&str> {
    (!is_own_id(id)).then(|| id.as_str())
}

/// The media as the wire carries it. Which media types the model accepts is its own rule.
fn media_part(media: &Media) -> Json {
    match &media.source {
        MediaSource::Url(url) => json!({ "fileData": { "mimeType": media.mime, "fileUri": url } }),
        MediaSource::Base64(data) => {
            json!({ "inlineData": { "mimeType": media.mime, "data": data } })
        }
    }
}

/// Blocks this version does not know go back unchanged to the provider that produced them.
fn from_this_provider(unknown: &Unknown, provider: &str) -> bool {
    unknown.raw.is_object()
        && unknown
            .provider
            .as_deref()
            .is_none_or(|origin| origin == provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::google::PROVIDER;
    use crate::provider::{JsonSchema, ModelId, Reasoning, ToolSpec};

    fn pretty(json: &Json) -> String {
        serde_json::to_string_pretty(json).unwrap()
    }

    fn body(req: &Request) -> Json {
        request_body(req, &Quirks::google()).unwrap()
    }

    fn request() -> Request {
        Request::new(ModelId::parse("google/gemini-3-flash-preview").unwrap())
            .with_message(Message::user("hi"))
    }

    fn weather_call(id: &str) -> Content {
        Content::ToolCall(ToolCall::new(id, "weather", json!({ "city": "Shanghai" })))
    }

    fn thought(text: &str, signature: Option<&str>) -> Content {
        Content::Reasoning(Reasoning {
            text: text.into(),
            signature: signature.map(str::to_owned),
            encrypted: None,
        })
    }

    #[test]
    fn temperature_is_sent_as_written() {
        assert_eq!(f32_to_json(0.7).to_string(), "0.7");
    }

    #[test]
    fn plain_text() {
        insta::assert_snapshot!(pretty(&body(&request())));
    }

    #[test]
    fn plain_text_with_every_typed_option() {
        let req = request()
            .with_system("You are a weather assistant")
            .with_max_output_tokens(1024)
            .with_temperature(0.5)
            .with_stop("END")
            .with_stop("STOP");
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn gemini_conversation_with_tools() {
        let req = Request::new(ModelId::parse("google/gemini-3-flash-preview").unwrap())
            .with_system("You are a weather assistant")
            .with_message(Message::user("Weather in Shanghai?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    thought("the user wants the weather", Some("sig_1")),
                    thought("unsigned thought", None),
                    Content::text("Let me check."),
                    weather_call("call_922115"),
                    // A call the model sent no id for.
                    weather_call("call:5"),
                    Content::Unknown(
                        Unknown::new(
                            "executableCode",
                            json!({ "executableCode": { "language": "PYTHON", "code": "print(1)" } }),
                        )
                        .with_provider(PROVIDER),
                    ),
                    Content::Unknown(
                        Unknown::new("computer_call", json!({ "type": "computer_call" }))
                            .with_provider("openai"),
                    ),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult(ToolResult::text("call_922115", "Sunny, 22°C")),
                    Content::ToolResult(ToolResult::error("call:5", "city not found")),
                ],
            ))
            .with_message(Message::user("And in Beijing?"))
            .with_tool(ToolSpec::new(
                "weather",
                "Look up the weather for a city",
                JsonSchema::new(json!({
                    "type": "object",
                    "properties": { "city": { "type": "string" } },
                    "required": ["city"]
                })),
            ))
            .with_temperature(0.5);
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn empty_and_signed_thoughts_are_replayed_as_they_can_be_verified() {
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![
                thought("", Some("sig_of_an_empty_thought")),
                thought("", None),
                Content::text("OK"),
            ],
        ));
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn multimodal_input_and_media_in_a_tool_result() {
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
                    .with(Content::Audio(Media::base64("audio/wav", "UklGR"))),
            )
            .with_message(Message::assistant("Let me look").with(weather_call("call_1")))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::new(
                    "call_1",
                    vec![
                        Content::text("first line"),
                        Content::text("second line"),
                        Content::Image(Media::base64("image/png", "iVBORw0KGgo=")),
                        Content::Document(Media::url(
                            "application/pdf",
                            "https://example.com/a.pdf",
                        )),
                    ],
                ))],
            ));
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn a_tool_result_without_content_and_arguments_that_are_not_an_object() {
        let req = request()
            .with_message(Message::assistant("").with(Content::ToolCall(ToolCall::new(
                "call_1",
                "ping",
                json!(["not", "an object"]),
            ))))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::new("call_1", Vec::new()))],
            ));
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn provider_options_are_merged_last_and_only_for_this_provider() {
        let req = request()
            .with_temperature(0.2)
            .with_max_output_tokens(100)
            .with_provider_options(
                "google",
                json!({
                    "generationConfig": { "temperature": 0.9, "topK": 40, "thinkingConfig": { "thinkingLevel": "low" } },
                    "toolConfig": { "functionCallingConfig": { "mode": "ANY" } },
                    "cachedContent": "cachedContents/123",
                    "safetySettings": [{ "category": "HARM_CATEGORY_HATE_SPEECH", "threshold": "BLOCK_ONLY_HIGH" }],
                    "labels": { "env": "test" },
                }),
            )
            .with_provider_options(
                "openai",
                json!({ "parallel_tool_calls": false, "max_completion_tokens": 7 }),
            );
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn options_can_add_beside_what_the_typed_fields_built() {
        let req = request()
            .with_tool(ToolSpec::new("ping", "Ping", JsonSchema::new(json!({ "type": "object" }))))
            .with_provider_options(
                "google",
                json!({ "tools": [{ "functionDeclarations": [{ "name": "ping", "description": "Ping", "parametersJsonSchema": { "type": "object" } }], "googleSearch": {} }] }),
            );
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn options_that_are_not_an_object_are_ignored() {
        let req = request().with_provider_options("google", json!("generateContent"));
        assert_eq!(body(&req), body(&request()));
    }

    #[test]
    fn structured_output() {
        let req = request()
            .with_output_schema(JsonSchema::new(json!({
                "type": "object",
                "properties": { "city": { "type": "string" }, "days": { "type": "array", "items": { "type": "integer" } } },
                "required": ["city"]
            })))
            .with_max_output_tokens(64);
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn every_system_message_joins_the_system_instruction() {
        let req = request()
            .with_system("First")
            .with_message(Message::system("Second"))
            .with_message(Message::user("hello"))
            .with_message(
                Message::system("Third")
                    .with(Content::Image(Media::url(
                        "image/png",
                        "https://example.com/a.png",
                    )))
                    .with(Content::Unknown(
                        Unknown::new(
                            "inlineData",
                            json!({ "inlineData": { "mimeType": "image/png", "data": "AA" } }),
                        )
                        .with_provider(PROVIDER),
                    ))
                    .with(Content::text(""))
                    .with(Content::Unknown(
                        Unknown::new("x", json!({ "x": 1 })).with_provider("anthropic"),
                    )),
            )
            .with_message(Message::assistant("hi"));
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn media_in_an_assistant_message_is_sent_as_asked() {
        let req = request().with_message(
            Message::assistant("Here it is")
                .with(Content::Image(Media::base64("image/png", "iVBORw0KGgo="))),
        );
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn an_empty_conversation_is_sent_as_asked() {
        let req = Request::new(ModelId::parse("google/gemini-3-flash-preview").unwrap())
            .with_message(Message::user(""));
        insta::assert_snapshot!(pretty(&body(&req)));
    }

    #[test]
    fn what_a_role_cannot_carry_is_refused() {
        let call = || weather_call("call_1");
        let result = || Content::ToolResult(ToolResult::text("call_1", "y"));
        let thought = || thought("thinking", None);
        for (message, refused) in [
            (
                Message::user("x").with(call()),
                "a tool call only in an assistant message",
            ),
            (
                Message::new(Role::Tool, vec![call()]),
                "a tool call only in an assistant message",
            ),
            (
                Message::user("x").with(thought()),
                "reasoning only in an assistant message",
            ),
            (
                Message::new(Role::Tool, vec![thought()]),
                "reasoning only in an assistant message",
            ),
            (
                Message::system("x").with(call()),
                "only text and media in a system message",
            ),
            (
                Message::system("x").with(result()),
                "only text and media in a system message",
            ),
            (
                Message::system("x").with(thought()),
                "only text and media in a system message",
            ),
            (
                Message::assistant("x").with(result()),
                "a tool result only in a user message",
            ),
        ] {
            let err =
                request_body(&request().with_message(message), &Quirks::google()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidRequest, "{err}");
            assert_eq!(err.provider(), Some(PROVIDER));
            assert_eq!(err.model(), Some("gemini-3-flash-preview"));
            assert!(
                err.to_string().contains(&format!("google takes {refused}")),
                "{err}"
            );
        }
    }

    #[test]
    fn a_tool_result_for_an_unknown_call_is_refused() {
        let req = request().with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                "call_never_made",
                "x",
            ))],
        ));
        let err = request_body(&req, &Quirks::google()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "tool result for unknown tool call `call_never_made` (provider: google, model: \
             gemini-3-flash-preview)"
        );

        // A call this module gave an id is found by that id; only the wire leaves it out.
        let req = request()
            .with_message(Message::assistant("").with(weather_call("call:0")))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text("call:0", "pong"))],
            ));
        insta::assert_snapshot!(pretty(&body(&req)));
    }
}
