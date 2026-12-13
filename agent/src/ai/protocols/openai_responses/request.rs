//! `Request` → Responses API request body. Pure.
//!
//! The conversation travels as a list of items. Content the API cannot carry is handled by rule:
//! a tool call goes back under its `call_id`; reasoning goes back only with the item id and the
//! encrypted content the API needs to accept it again; blocks this version does not know go back to
//! the provider that produced them; and what the API does not take at all — stop sequences, audio —
//! is an `InvalidRequest` error, never a silent drop.
//!
//! Requests are stateless unless `store` is turned on through the provider options: the conversation
//! lives here, so nothing is kept at the provider. Reasoning then comes back encrypted, which is
//! what lets it be sent again.

use serde_json::{Map, json};

use super::Quirks;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Media, MediaSource, Message, Reasoning, Request,
    Role, ToolCall, ToolResult, Unknown,
};

/// Asks for the encrypted form of reasoning items, so a stateless conversation can send them back.
const ENCRYPTED_REASONING: &str = "reasoning.encrypted_content";

/// An `InvalidRequest` error that already names the provider and the model.
type Invalid<'a> = &'a dyn Fn(String) -> Error;

/// Builds the streaming request body.
///
/// Vendor options under `provider_options[<provider>]` are merged in last, so they override anything
/// above.
pub(crate) fn request_body(req: &Request, quirks: &Quirks) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(quirks.provider.clone())
            .with_model(req.model.model())
    };
    if !req.stop.is_empty() {
        return Err(invalid(
            "the Responses API takes no stop sequences; leave `stop` empty".into(),
        ));
    }
    let (instructions, input) = conversation(req, &quirks.provider, &invalid)?;
    if input.is_empty() {
        return Err(invalid("at least one message is required".into()));
    }

    let tools: Vec<Json> = req
        .tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters.as_json(),
            })
        })
        .collect();
    let mut body = Map::new();
    body.insert("model".into(), req.model.model().into());
    body.insert("input".into(), Json::Array(input));
    body.insert("stream".into(), true.into());
    if let Some(instructions) = instructions {
        body.insert("instructions".into(), instructions.into());
    }
    if !tools.is_empty() {
        body.insert("tools".into(), Json::Array(tools));
    }
    if let Some(max) = req.max_output_tokens {
        body.insert("max_output_tokens".into(), max.into());
    }
    if let Some(temperature) = req.temperature {
        body.insert("temperature".into(), f32_to_json(temperature));
    }
    // Stateless by default; `include` follows once the options have had their say on `store`.
    body.insert("store".into(), false.into());

    // Vendor options for this provider override anything above; options for others are ignored.
    if let Some(Json::Object(options)) = req.provider_options.get(&quirks.provider) {
        body.extend(
            options
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    // Stored responses keep their reasoning at the provider; a stateless conversation needs the
    // encrypted form to send it back. A caller's `include` that is not a list is sent as it is.
    if body.get("store").and_then(Json::as_bool) != Some(true) {
        if let Some(list) = body
            .entry("include")
            .or_insert_with(|| json!([]))
            .as_array_mut()
        {
            if !list.iter().any(|item| item == ENCRYPTED_REASONING) {
                list.push(json!(ENCRYPTED_REASONING));
            }
        }
    }
    if let Some(schema) = &req.output_schema {
        let text = body.entry("text").or_insert_with(|| json!({}));
        if let Some(text) = text.as_object_mut() {
            text.insert(
                "format".into(),
                json!({
                    "type": "json_schema",
                    "name": "output",
                    "strict": true,
                    "schema": schema.as_json(),
                }),
            );
        }
    }
    // The API rejects a tool choice when there is no tool to choose from.
    if body.contains_key("tool_choice") && req.tools.is_empty() {
        return Err(invalid(
            "`tool_choice` was set, but the request declares no tool".into(),
        ));
    }
    Ok(Json::Object(body))
}

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

/// The conversation as the API takes it: the system prompt, and the items that follow it.
///
/// System messages that lead the conversation join the system prompt, as the top-level
/// `instructions`; any later one stays where it is, because the API takes a system message between
/// the other items.
fn conversation(
    req: &Request,
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<(Option<String>, Vec<Json>), Error> {
    let mut instructions: Vec<String> = req.system.iter().cloned().collect();
    let mut input = Vec::new();
    let mut leading = true;
    for message in &req.messages {
        if leading && message.role == Role::System {
            let text = joined_text(&message.content);
            if !text.is_empty() {
                instructions.push(text);
            }
            continue;
        }
        leading = false;
        input.extend(items(message, provider, invalid)?);
    }
    Ok((
        (!instructions.is_empty()).then(|| instructions.join("\n\n")),
        input,
    ))
}

/// One `Message` → the items it becomes, in the order the API expects: a tool result comes before
/// the rest of what the same message carries.
fn items(message: &Message, provider: &str, invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    let (results, rest): (Vec<&Content>, Vec<&Content>) = message
        .content
        .iter()
        .partition(|content| matches!(content, Content::ToolResult(_)));
    let mut out = Vec::new();
    for content in &results {
        if let Content::ToolResult(result) = content {
            out.push(tool_result(result, invalid)?);
        }
    }
    match message.role {
        // Recorded as an input item with `input_text` parts, like a user message.
        Role::System => {
            let parts = user_parts(&rest, invalid)?;
            if !parts.is_empty() {
                out.push(json!({ "type": "message", "role": "system", "content": parts }));
            }
        }
        Role::Assistant => out.extend(assistant_items(&rest, provider, invalid)?),
        // `Role::Tool` messages carry tool results, handled above; anything else in them is user input.
        Role::User | Role::Tool => {
            let parts = user_parts(&rest, invalid)?;
            if !parts.is_empty() {
                out.push(json!({ "type": "message", "role": "user", "content": parts }));
            }
        }
    }
    Ok(out)
}

/// The blocks of an assistant message. Text blocks that follow each other share one message.
fn assistant_items(
    content: &[&Content],
    provider: &str,
    invalid: Invalid<'_>,
) -> Result<Vec<Json>, Error> {
    let mut out = Vec::new();
    let mut text: Option<String> = None;
    for content in content {
        match content {
            Content::Text(part) if !part.text.is_empty() => {
                text = Some(match text {
                    Some(joined) => format!("{joined}\n{}", part.text),
                    None => part.text.clone(),
                });
            }
            Content::Reasoning(reasoning) => {
                // Only reasoning the API can verify goes back: an item id with encrypted content.
                if let Some(item) = reasoning_item(reasoning) {
                    flush_text(&mut out, &mut text);
                    out.push(item);
                }
            }
            Content::ToolCall(call) if call.executor == Executor::Client => {
                flush_text(&mut out, &mut text);
                out.push(function_call(call));
            }
            Content::Unknown(unknown) if from_this_provider(unknown, provider) => {
                flush_text(&mut out, &mut text);
                out.push(unknown.raw.clone());
            }
            Content::Image(_) | Content::Document(_) | Content::Audio(_) => {
                return Err(invalid(
                    "the Responses API takes no media in an assistant message".into(),
                ));
            }
            // Empty text, a tool the provider ran (its block above carries it), another
            // provider's blocks: nothing is sent for them.
            _ => {}
        }
    }
    flush_text(&mut out, &mut text);
    Ok(out)
}

fn flush_text(out: &mut Vec<Json>, text: &mut Option<String>) {
    if let Some(text) = text.take() {
        out.push(json!({ "type": "message", "role": "assistant", "content": text }));
    }
}

fn joined_text<'a>(content: impl IntoIterator<Item = &'a Content>) -> String {
    content
        .into_iter()
        .filter_map(|content| match content {
            Content::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn user_parts(content: &[&Content], invalid: Invalid<'_>) -> Result<Vec<Json>, Error> {
    content
        .iter()
        .filter_map(|content| match content {
            Content::Text(text) if !text.text.is_empty() => {
                Some(Ok(json!({ "type": "input_text", "text": text.text })))
            }
            Content::Image(media) => Some(Ok(
                json!({ "type": "input_image", "image_url": media_url(media) }),
            )),
            Content::Document(media) => Some(document_part(media, invalid)),
            Content::Audio(_) => Some(Err(invalid(
                "the Responses API takes no audio in this version".into(),
            ))),
            // Reasoning is never sent back as user input; unknown content belongs to the
            // assistant turn it came from.
            _ => None,
        })
        .collect()
}

/// The API takes one file per part, by URL or as base64 with a name. Base64 is read as a document
/// only for PDF; text belongs in an `input_text` part.
fn document_part(media: &Media, invalid: Invalid<'_>) -> Result<Json, Error> {
    match &media.source {
        MediaSource::Url(url) => Ok(json!({ "type": "input_file", "file_url": url })),
        MediaSource::Base64(data) if media.mime == "application/pdf" => Ok(json!({
            "type": "input_file",
            "filename": "file.pdf",
            "file_data": format!("data:{};base64,{data}", media.mime),
        })),
        MediaSource::Base64(_) => Err(invalid(format!(
            "the Responses API reads base64 files only as PDF, not `{}`; send the file by URL, \
             or its text as text",
            media.mime
        ))),
    }
}

fn media_url(media: &Media) -> String {
    match &media.source {
        MediaSource::Url(url) => url.clone(),
        MediaSource::Base64(data) => format!("data:{};base64,{data}", media.mime),
    }
}

/// A tool result. The protocol has no error flag, so a failure is marked in the text the model
/// reads. Output with media in it travels as a list of parts, text first.
fn tool_result(result: &ToolResult, invalid: Invalid<'_>) -> Result<Json, Error> {
    let mut parts: Vec<Json> = Vec::new();
    let mut text = String::new();
    for content in &result.content {
        match content {
            Content::Text(part) if !part.text.is_empty() => {
                text = if text.is_empty() {
                    part.text.clone()
                } else {
                    format!("{text}\n{}", part.text)
                };
            }
            Content::Image(media) => {
                parts.push(json!({ "type": "input_image", "image_url": media_url(media) }));
            }
            Content::Document(media) => parts.push(document_part(media, invalid)?),
            _ => {}
        }
    }
    let text = if !result.is_error {
        text
    } else if text.is_empty() {
        "error: the tool returned nothing".into()
    } else {
        format!("error: {text}")
    };
    let output = if parts.is_empty() {
        text.into()
    } else {
        if !text.is_empty() {
            parts.insert(0, json!({ "type": "input_text", "text": text }));
        }
        Json::Array(parts)
    };
    Ok(
        json!({ "type": "function_call_output", "call_id": result.call_id.as_str(), "output": output }),
    )
}

/// The arguments go over the wire as a JSON-encoded string. Arguments kept as a raw string (the
/// model produced invalid JSON) are sent back exactly as the model wrote them.
fn function_call(call: &ToolCall) -> Json {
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

/// A reasoning item, when the API can take it back: it needs the item's id and the encrypted
/// content it gave with it. Anything else is not sent.
fn reasoning_item(reasoning: &Reasoning) -> Option<Json> {
    let id = reasoning.signature.as_deref().filter(|id| !id.is_empty())?;
    let encrypted = reasoning
        .encrypted
        .as_deref()
        .filter(|encrypted| !encrypted.is_empty())?;
    let summary = if reasoning.text.is_empty() {
        Vec::new()
    } else {
        vec![json!({ "type": "summary_text", "text": reasoning.text })]
    };
    Some(json!({
        "type": "reasoning",
        "id": id,
        "summary": summary,
        "encrypted_content": encrypted,
    }))
}

/// Blocks this version does not know go back unchanged to the provider that produced them.
fn from_this_provider(unknown: &Unknown, provider: &str) -> bool {
    unknown.raw.is_object()
        && unknown
            .provider
            .as_deref()
            .is_none_or(|owner| owner == provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{JsonSchema, Media, ModelId, ToolResult, ToolSpec};
    use serde_json::json;

    fn pretty(json: &Json) -> String {
        serde_json::to_string_pretty(json).unwrap()
    }

    fn request() -> Request {
        Request::new(ModelId::parse("openai/gpt-5").unwrap()).with_message(Message::user("hi"))
    }

    /// A reasoning block as the decoder makes it from a reasoning item.
    fn encrypted(text: &str, id: &str) -> Content {
        Content::Reasoning(Reasoning {
            text: text.into(),
            signature: Some(id.into()),
            encrypted: Some("gAAAA ciphertext".into()),
        })
    }

    fn weather() -> ToolSpec {
        ToolSpec::new(
            "weather",
            "Weather by city",
            JsonSchema::new(json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"]
            })),
        )
    }

    #[test]
    fn temperature_is_sent_as_written() {
        assert_eq!(f32_to_json(0.7).to_string(), "0.7");
    }

    #[test]
    fn plain_text() {
        insta::assert_snapshot!(pretty(
            &request_body(&request(), &Quirks::openai()).unwrap()
        ));
    }

    #[test]
    fn system_and_a_tool_conversation() {
        // Two calls in one turn; one tool answers, the other fails.
        let mut failed = ToolResult::new("call_2", Vec::new());
        failed.is_error = true;
        let req = request()
            .with_tool(weather())
            .with_system("You are a terse forecaster.")
            .with_max_output_tokens(600)
            .with_temperature(0.2)
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::text("Checking both."),
                    Content::ToolCall(ToolCall::new(
                        "call_1",
                        "weather",
                        json!({ "city": "Paris" }),
                    )),
                    Content::ToolCall(ToolCall::new(
                        "call_2",
                        "weather",
                        json!({ "city": "Atlantis" }),
                    )),
                ],
            ))
            .with_message(Message::new(
                Role::User,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "18 °C, clear")),
                    // A failed tool with nothing to say still tells the model that it failed.
                    Content::ToolResult(failed),
                ],
            ))
            .with_message(Message::user("and tomorrow?"));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn parallel_tool_calls_stay_in_order() {
        let req = request()
            .with_tool(weather())
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::text("Checking both."),
                    Content::ToolCall(ToolCall::new(
                        "call_1",
                        "weather",
                        json!({ "city": "Paris" }),
                    )),
                    Content::ToolCall(ToolCall::new(
                        "call_2",
                        "weather",
                        json!({ "city": "Rome" }),
                    )),
                ],
            ))
            .with_message(Message::new(
                Role::User,
                vec![
                    Content::ToolResult(ToolResult::text("call_1", "18 °C")),
                    Content::ToolResult(ToolResult::text("call_2", "21 °C")),
                ],
            ));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn multimodal_input() {
        let req = request().with_message(Message::new(
            Role::User,
            vec![
                Content::text("What is in these?"),
                Content::Image(Media::base64("image/png", "iVBORw0KGgo=")),
                Content::Image(Media::url("image/jpeg", "https://example.org/cats.jpg")),
                Content::Document(Media::url(
                    "application/pdf",
                    "https://example.org/report.pdf",
                )),
                Content::Document(Media::base64("application/pdf", "JVBERi0xLjQK")),
            ],
        ));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn a_tool_result_with_an_image_is_a_list_of_parts() {
        let req = request().with_message(Message::new(
            Role::User,
            vec![Content::ToolResult(ToolResult::new(
                "call_1",
                vec![
                    Content::text("one red pixel"),
                    Content::Image(Media::base64("image/png", "iVBORw0KGgo=")),
                ],
            ))],
        ));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn provider_options_are_passed_through() {
        let req = request().with_provider_options(
            "openai",
            json!({
                "store": true,
                "include": ["file_search_call.results"],
                "reasoning": { "effort": "high", "summary": "detailed" },
                "text": { "verbosity": "low" },
                "parallel_tool_calls": true,
                "previous_response_id": "resp_1",
                "prompt_cache_key": "session-7",
                "service_tier": "flex"
            }),
        );
        // Options for another provider are not ours to send.
        let req = req.with_provider_options("anthropic", json!({ "store": false }));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn a_compatible_endpoint_reads_only_its_own_options() {
        let req = request()
            .with_provider_options("openai", json!({ "store": true }))
            .with_provider_options("azure", json!({ "reasoning": { "effort": "low" } }));
        let quirks = Quirks {
            provider: "azure".into(),
        };
        insta::assert_snapshot!(pretty(&request_body(&req, &quirks).unwrap()));
    }

    #[test]
    fn structured_output_becomes_the_text_format() {
        let req = request().with_output_schema(JsonSchema::new(json!({
            "type": "object",
            "properties": { "city": { "type": "string" }, "celsius": { "type": "number" } },
            "required": ["city", "celsius"],
            "additionalProperties": false
        })));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn leading_system_messages_are_the_instructions_and_later_ones_stay_in_place() {
        let req = request()
            .with_system("Be brief.")
            .with_message(Message::system("Answer in French."))
            .with_message(Message::assistant("Bonjour !"))
            .with_message(Message::system("From now on, answer in German."));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn decoded_reasoning_and_unknown_blocks_go_back() {
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![
                encrypted("The user greets.", "rs_1"),
                Content::text("Hello!"),
                Content::Unknown(
                    Unknown::new(
                        "web_search_call",
                        json!({ "type": "web_search_call", "id": "ws_1" }),
                    )
                    .with_provider("openai"),
                ),
                Content::ToolCall(ToolCall::new(
                    "call_1",
                    "weather",
                    json!({ "city": "Paris" }),
                )),
            ],
        ));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn reasoning_without_its_encrypted_content_is_not_sent() {
        // The API cannot verify it, so it would reject the request; nothing else is lost.
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![
                Content::Reasoning(Reasoning::new("Just thinking.")),
                encrypted("Verifiable.", "rs_1"),
                Content::text("Hello!"),
            ],
        ));
        let body = request_body(&req, &Quirks::openai()).unwrap();
        assert_eq!(body["input"].as_array().unwrap().len(), 3);
        assert_eq!(body["input"][1]["id"], "rs_1");
        assert_eq!(
            body["input"][2],
            json!({ "type": "message", "role": "assistant", "content": "Hello!" })
        );
    }

    #[test]
    fn invalid_tool_arguments_go_back_as_the_model_wrote_them() {
        let req = request().with_message(Message::new(
            Role::Assistant,
            vec![Content::ToolCall(ToolCall::new(
                "call_1",
                "weather",
                Json::String("{\"city\": \"Par".into()),
            ))],
        ));
        let body = request_body(&req, &Quirks::openai()).unwrap();
        assert_eq!(body["input"][1]["arguments"], "{\"city\": \"Par");
    }

    fn refused(req: &Request) -> Error {
        let err = request_body(req, &Quirks::openai()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some("openai"));
        assert_eq!(err.model(), Some("gpt-5"));
        err
    }

    #[test]
    fn stop_sequences_are_refused() {
        // The API has no stop sequences; dropping them would change what the model does.
        let err = refused(&request().with_stop("END"));
        assert_eq!(
            err.to_string(),
            "the Responses API takes no stop sequences; leave `stop` empty (provider: openai, model: gpt-5)"
        );
    }

    #[test]
    fn input_the_api_takes_nothing_like_is_refused() {
        let audio = || Content::Audio(Media::base64("audio/wav", "UklGR"));
        refused(&request().with_message(Message::user("listen").with(audio())));
        refused(&request().with_message(Message::new(
            Role::User,
            vec![Content::Document(Media::base64("text/plain", "aGVsbG8="))],
        )));
        refused(&request().with_message(Message::assistant("see this").with(audio())));
    }

    #[test]
    fn an_empty_conversation_is_refused() {
        let err = refused(
            &Request::new(ModelId::parse("openai/gpt-5").unwrap()).with_system("Be brief."),
        );
        assert_eq!(
            err.to_string(),
            "at least one message is required (provider: openai, model: gpt-5)"
        );
    }

    #[test]
    fn a_tool_choice_without_a_tool_is_refused() {
        let req = request().with_provider_options("openai", json!({ "tool_choice": "required" }));
        refused(&req);
        // With a tool declared, the choice goes over as written.
        let body = request_body(&req.with_tool(weather()), &Quirks::openai()).unwrap();
        assert_eq!(body["tool_choice"], "required");
    }
}
