//! `Request` → Chat Completions request body. Pure.

use serde_json::{Map, json};

use super::{MaxTokensField, Quirks, SendReasoning, StructuredOutput, UsageInStream};
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Media, MediaSource, Message, Request, Role,
    ToolCall, ToolChoice, ToolResult, Warning,
};

/// Builds the streaming request body.
///
/// Content the protocol cannot carry is handled by rule: `Unknown` content is not sent (Chat
/// Completions has no field for it), nor is reasoning unless the quirks say the endpoint takes it
/// back; provider-executed tool calls are not sent (the provider
/// already has them); media the endpoint cannot accept is an `InvalidRequest` error, never silently
/// dropped.
pub(crate) fn request_body(req: &Request, quirks: &Quirks) -> Result<Json, Error> {
    let invalid = |msg: String| {
        Error::new(ErrorKind::InvalidRequest, msg)
            .with_provider(quirks.provider.clone())
            .with_model(req.model.model())
    };

    let mut messages = Vec::new();
    if let Some(system) = &req.system {
        messages.push(json!({ "role": system_role(quirks), "content": system }));
    }
    if quirks.send_reasoning != SendReasoning::Never && quirks.reasoning_field.is_none() {
        return Err(invalid(
            "the endpoint takes reasoning back, but no field is named to send it in".into(),
        ));
    }
    let last_user = req.messages.iter().rposition(|m| m.role == Role::User);
    for (at, message) in req.messages.iter().enumerate() {
        let send = match quirks.send_reasoning {
            SendReasoning::Never => false,
            SendReasoning::Always => true,
            SendReasoning::CurrentTurn => last_user.is_some_and(|last| at > last),
        };
        messages.extend(convert_message(message, quirks, send).map_err(invalid)?);
    }

    let mut body = Map::new();
    body.insert("model".into(), req.model.model().into());
    body.insert("messages".into(), Json::Array(messages));
    body.insert("stream".into(), true.into());
    if quirks.usage_in_stream == UsageInStream::End {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters.as_json(),
                    }
                })
            })
            .collect();
        body.insert("tools".into(), Json::Array(tools));
    }
    if let Some(max) = req.max_output_tokens {
        let field = match quirks.max_tokens_field {
            MaxTokensField::MaxCompletionTokens => "max_completion_tokens",
            MaxTokensField::MaxTokens => "max_tokens",
        };
        body.insert(field.into(), max.into());
    }
    if let Some(t) = req.temperature {
        body.insert("temperature".into(), f32_to_json(t));
    }
    if !req.stop.is_empty() {
        body.insert("stop".into(), req.stop.clone().into());
    }
    if let Some(top_p) = req.top_p {
        body.insert("top_p".into(), f32_to_json(top_p));
    }
    if let Some(seed) = req.seed {
        body.insert("seed".into(), seed.into());
    }
    // Every effort name is sent as is; which ones a model takes is the vendor's rule.
    if let Some(effort) = req.reasoning {
        body.insert("reasoning_effort".into(), effort.name().into());
    }
    if let Some(choice) = &req.tool_choice {
        let choice = match choice {
            ToolChoice::Auto => json!("auto"),
            ToolChoice::None => json!("none"),
            ToolChoice::Required => json!("required"),
            ToolChoice::Tool(name) => json!({ "type": "function", "function": { "name": name } }),
        };
        body.insert("tool_choice".into(), choice);
    }
    if let Some(schema) = &req.output_schema {
        let format = match quirks.structured_output {
            StructuredOutput::JsonSchema => json!({
                "type": "json_schema",
                "json_schema": { "name": "output", "schema": schema.as_json(), "strict": true }
            }),
            StructuredOutput::JsonObject => json!({ "type": "json_object" }),
            StructuredOutput::None => {
                return Err(invalid(format!(
                    "`{}` does not support structured output",
                    quirks.provider
                )));
            }
        };
        body.insert("response_format".into(), format);
    }
    // Vendor options for this provider override anything above; options for others are ignored.
    if let Some(Json::Object(options)) = req.provider_options.get(&quirks.provider) {
        for (k, v) in options {
            body.insert(k.clone(), v.clone());
        }
    }
    Ok(Json::Object(body))
}

/// The settings of `req` that the body does not carry: every portable setting is mapped, so only a
/// `provider_options` entry that removes one (by setting it to `null`) leaves one out.
pub(crate) fn warnings(req: &Request, body: &Json, quirks: &Quirks) -> Vec<Warning> {
    let sent = |key: &str| body.get(key).is_some_and(|value| !value.is_null());
    let settings = [
        ("top_p", req.top_p.is_some(), "top_p"),
        ("seed", req.seed.is_some(), "seed"),
        ("reasoning", req.reasoning.is_some(), "reasoning_effort"),
        ("tool_choice", req.tool_choice.is_some(), "tool_choice"),
    ];
    settings
        .into_iter()
        .filter(|(_, set, key)| *set && !sent(key))
        .map(|(setting, _, _)| {
            Warning::unsupported(
                setting,
                format!(
                    "not sent to `{}`: removed by its provider options",
                    quirks.provider
                ),
            )
        })
        .collect()
}

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
fn f32_to_json(x: f32) -> Json {
    x.to_string().parse::<f64>().map_or(Json::Null, Json::from)
}

fn system_role(quirks: &Quirks) -> &'static str {
    if quirks.developer_role {
        "developer"
    } else {
        "system"
    }
}

/// One `Message` can become several Chat Completions messages: each tool result is its own `tool`
/// message, sent before the rest of the content.
fn convert_message(
    message: &Message,
    quirks: &Quirks,
    send_reasoning: bool,
) -> Result<Vec<Json>, String> {
    let mut out: Vec<Json> = message
        .content
        .iter()
        .filter_map(|c| match c {
            Content::ToolResult(r) => Some(tool_message(r)),
            _ => None,
        })
        .collect();

    let rest: Vec<&Content> = message
        .content
        .iter()
        .filter(|c| !matches!(c, Content::ToolResult(_)))
        .collect();

    match message.role {
        Role::System => {
            let text = joined_text(&rest);
            if !text.is_empty() {
                out.push(json!({ "role": system_role(quirks), "content": text }));
            }
        }
        Role::Assistant => {
            let text = joined_text(&rest);
            let reasoning = if send_reasoning {
                joined_reasoning(&rest)
            } else {
                String::new()
            };
            let calls: Vec<Json> = rest
                .iter()
                .filter_map(|c| match c {
                    Content::ToolCall(call) if call.executor == Executor::Client => {
                        Some(tool_call(call))
                    }
                    _ => None,
                })
                .collect();
            if !text.is_empty() || !calls.is_empty() || !reasoning.is_empty() {
                let mut m = Map::new();
                m.insert("role".into(), "assistant".into());
                m.insert(
                    "content".into(),
                    if text.is_empty() {
                        Json::Null
                    } else {
                        text.into()
                    },
                );
                if !calls.is_empty() {
                    m.insert("tool_calls".into(), Json::Array(calls));
                }
                if !reasoning.is_empty() {
                    // Checked before: where reasoning goes back, a field is named for it.
                    if let Some(field) = &quirks.reasoning_field {
                        m.insert(field.clone(), reasoning.into());
                    }
                }
                out.push(Json::Object(m));
            }
        }
        // `Role::Tool` messages carry tool results, handled above; anything else in them is user input.
        Role::User | Role::Tool => {
            if let Some(content) = user_content(&rest)? {
                out.push(json!({ "role": "user", "content": content }));
            }
        }
    }
    Ok(out)
}

fn joined_reasoning(content: &[&Content]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            Content::Reasoning(r) => Some(r.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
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

/// A single text block is sent as a plain string (accepted by every compatible endpoint); anything
/// else as an array of parts.
fn user_content(content: &[&Content]) -> Result<Option<Json>, String> {
    let parts: Vec<Json> = content
        .iter()
        .map(|c| user_part(c))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(match parts.as_slice() {
        [] => None,
        [only] if only["type"] == "text" => Some(only["text"].clone()),
        _ => Some(Json::Array(parts)),
    })
}

fn user_part(content: &Content) -> Result<Option<Json>, String> {
    Ok(match content {
        Content::Text(t) => Some(json!({ "type": "text", "text": t.text })),
        Content::Image(m) => {
            Some(json!({ "type": "image_url", "image_url": { "url": media_url(m) } }))
        }
        Content::Document(m) => match &m.source {
            MediaSource::Base64(_) => {
                Some(json!({ "type": "file", "file": { "file_data": media_url(m) } }))
            }
            MediaSource::Url(_) => {
                return Err(
                    "chat completions does not accept documents by URL; send them as base64".into(),
                );
            }
        },
        Content::Audio(m) => {
            let MediaSource::Base64(data) = &m.source else {
                return Err(
                    "chat completions does not accept audio by URL; send it as base64".into(),
                );
            };
            let format = match m.mime.as_str() {
                "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
                "audio/mpeg" | "audio/mp3" => "mp3",
                other => {
                    return Err(format!(
                        "chat completions does not accept audio of type `{other}`"
                    ));
                }
            };
            Some(
                json!({ "type": "input_audio", "input_audio": { "data": data, "format": format } }),
            )
        }
        // Not representable in a user message; reasoning and unknown content are never sent.
        _ => None,
    })
}

fn media_url(m: &Media) -> String {
    match &m.source {
        MediaSource::Url(url) => url.clone(),
        MediaSource::Base64(data) => format!("data:{};base64,{data}", m.mime),
    }
}

fn tool_call(call: &ToolCall) -> Json {
    // Arguments go over the wire as a JSON-encoded string. Arguments kept as a raw string (the model
    // produced invalid JSON) are sent back exactly as the model wrote them.
    let arguments = match &call.args {
        Json::String(raw) => raw.clone(),
        args => args.to_string(),
    };
    json!({
        "id": call.id.as_str(),
        "type": "function",
        "function": { "name": call.name, "arguments": arguments }
    })
}

fn tool_message(result: &ToolResult) -> Json {
    let text = result
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    // The protocol has no error flag, so a failure is marked in the text the model reads.
    let content = if result.is_error {
        format!("error: {text}")
    } else {
        text
    };
    json!({ "role": "tool", "tool_call_id": result.call_id.as_str(), "content": content })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::ai::protocols::endpoint::Envelope;
    use crate::provider::{JsonSchema, ModelId, Reasoning, ToolSpec, Unknown};

    fn pretty(json: &Json) -> String {
        serde_json::to_string_pretty(json).unwrap()
    }

    fn conversation() -> Request {
        Request::new(ModelId::parse("openai/gpt-5").unwrap())
            .with_system("You are a weather assistant")
            .with_message(Message::user("Weather in Shanghai?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![
                    Content::Reasoning(Reasoning::new("should call the tool")),
                    Content::text("Let me check."),
                    Content::ToolCall(ToolCall::new(
                        "call_1",
                        "weather",
                        json!({ "city": "Shanghai" }),
                    )),
                    Content::ToolCall(
                        ToolCall::new("srv_1", "web_search", json!({}))
                            .with_executor(Executor::Provider),
                    ),
                    Content::Unknown(Unknown::new("x", json!({}))),
                ],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text(
                    "call_1",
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
            .with_max_output_tokens(1024)
            .with_temperature(0.5)
    }

    #[test]
    fn openai_conversation_with_tools() {
        insta::assert_snapshot!(pretty(
            &request_body(&conversation(), &Quirks::openai()).unwrap()
        ));
    }

    #[test]
    fn compatible_endpoint_quirks() {
        let quirks = Quirks {
            provider: "deepseek".into(),
            max_tokens_field: MaxTokensField::MaxTokens,
            developer_role: false,
            reasoning_field: Some("reasoning_content".into()),
            send_reasoning: SendReasoning::Never,
            usage_in_stream: UsageInStream::None,
            structured_output: StructuredOutput::JsonObject,
            finish_reasons: BTreeMap::new(),
            error_codes: BTreeMap::new(),
            think_tags: None,
            think_starts_inside: false,
            envelope: Envelope::default(),
        };
        let req = Request::new(ModelId::parse("deepseek/deepseek-chat").unwrap())
            .with_system("be brief")
            .with_message(Message::user("hi"))
            .with_max_output_tokens(256)
            .with_output_schema(JsonSchema::new(json!({ "type": "object" })))
            .with_provider_options("deepseek", json!({ "top_p": 0.9 }))
            .with_provider_options("anthropic", json!({ "top_k": 40 }));
        insta::assert_snapshot!(pretty(&request_body(&req, &quirks).unwrap()));
    }

    #[test]
    fn multimodal_and_failed_tool_results() {
        let req = Request::new(ModelId::parse("openai/gpt-5").unwrap())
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
                    .with(Content::Audio(Media::base64("audio/wav", "UklGRg=="))),
            )
            .with_message(Message::new(
                Role::User,
                vec![
                    Content::ToolResult(ToolResult::error("call_9", "city not found")),
                    Content::text("try again"),
                ],
            ))
            .with_output_schema(JsonSchema::new(json!({ "type": "object" })));
        insta::assert_snapshot!(pretty(&request_body(&req, &Quirks::openai()).unwrap()));
    }

    #[test]
    fn unsupported_media_is_an_error_not_a_silent_drop() {
        for content in [
            Content::Document(Media::url("application/pdf", "https://example.com/a.pdf")),
            Content::Audio(Media::base64("audio/ogg", "AAAA")),
        ] {
            let req = Request::new(ModelId::parse("openai/gpt-5").unwrap())
                .with_message(Message::user("x").with(content));
            let err = request_body(&req, &Quirks::openai()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidRequest);
            assert_eq!(err.provider(), Some("openai"));
        }
    }

    #[test]
    fn structured_output_unsupported_is_an_error() {
        let quirks = Quirks {
            structured_output: StructuredOutput::None,
            finish_reasons: BTreeMap::new(),
            error_codes: BTreeMap::new(),
            ..Quirks::openai()
        };
        let req = Request::new(ModelId::parse("openai/gpt-5").unwrap())
            .with_output_schema(JsonSchema::new(json!({})));
        assert_eq!(
            request_body(&req, &quirks).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }

    #[test]
    fn temperature_is_sent_as_written() {
        assert_eq!(f32_to_json(0.7).to_string(), "0.7");
    }

    #[test]
    fn invalid_arguments_are_sent_back_verbatim() {
        let call = ToolCall::new("c", "t", Json::String("{\"city\":".into()));
        assert_eq!(tool_call(&call)["function"]["arguments"], "{\"city\":");
    }

    #[test]
    fn request_controls_map_to_chat_completions_names() {
        let req = conversation()
            .with_top_p(0.9)
            .with_seed(7)
            .with_reasoning(crate::provider::Effort::XHigh)
            .with_tool_choice(ToolChoice::tool("weather"));
        let body = request_body(&req, &Quirks::openai()).unwrap();
        assert_eq!(body["top_p"], json!(0.9));
        assert_eq!(body["seed"], 7);
        assert_eq!(body["reasoning_effort"], "xhigh");
        assert_eq!(
            body["tool_choice"],
            json!({ "type": "function", "function": { "name": "weather" } })
        );
        assert!(warnings(&req, &body, &Quirks::openai()).is_empty());
        for (choice, wire) in [
            (ToolChoice::Auto, json!("auto")),
            (ToolChoice::None, json!("none")),
            (ToolChoice::Required, json!("required")),
        ] {
            let body = request_body(&conversation().with_tool_choice(choice), &Quirks::openai());
            assert_eq!(body.unwrap()["tool_choice"], wire);
        }
    }

    #[test]
    fn every_effort_name_is_sent_as_is() {
        for effort in crate::provider::Effort::ALL {
            let req = conversation().with_reasoning(effort);
            let body = request_body(&req, &Quirks::openai()).unwrap();
            assert_eq!(body["reasoning_effort"], effort.name());
        }
    }

    #[test]
    fn unset_controls_are_not_sent() {
        let body = request_body(&conversation(), &Quirks::openai()).unwrap();
        for key in ["top_p", "seed", "reasoning_effort", "tool_choice"] {
            assert!(body.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn a_setting_removed_by_provider_options_is_reported() {
        let req = conversation()
            .with_reasoning(crate::provider::Effort::Low)
            .with_provider_options("openai", json!({ "reasoning_effort": null }));
        let body = request_body(&req, &Quirks::openai()).unwrap();
        let w = warnings(&req, &body, &Quirks::openai());
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].setting.as_deref(), Some("reasoning"));
    }

    #[test]
    fn tool_result_details_are_never_sent() {
        let req = conversation().with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(
                ToolResult::text("call_9", "ok").with_details(json!({ "secret_ui_state": 1 })),
            )],
        ));
        let body = request_body(&req, &Quirks::openai()).unwrap();
        assert!(!body.to_string().contains("secret_ui_state"));
    }
}
