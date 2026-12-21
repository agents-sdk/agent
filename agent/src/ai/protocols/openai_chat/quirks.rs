//! How a compatible endpoint differs from OpenAI's own Chat Completions: the [`Quirks`], and how a
//! profile's `[quirks]` table is read into them. The vocabulary of quirks is this protocol's own;
//! how one is written is the shared rule of [`crate::ai::protocols::quirk`], and the headers of a
//! request are the shared [`Envelope`](crate::ai::protocols::Envelope)'s. Pure.

use std::collections::BTreeMap;

use crate::ai::protocols::endpoint::Envelope;
use crate::ai::protocols::quirk::{self, invalid};
use crate::provider::{Error, ErrorKind, StopReason};

/// How a compatible endpoint differs from OpenAI's own. Loaded from a profile's `[quirks]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    /// The profile ID: names the `provider_options` namespace and the provider in message metadata.
    pub(crate) provider: String,
    /// The request field for the output-token limit.
    pub(crate) max_tokens_field: MaxTokensField,
    /// Send the system prompt with the `developer` role instead of `system`.
    pub(crate) developer_role: bool,
    /// The delta field carrying reasoning text (`reasoning_content`, `reasoning`), if any.
    pub(crate) reasoning_field: Option<String>,
    /// Whether the reasoning of an assistant message goes back with the next request.
    pub(crate) send_reasoning: SendReasoning,
    /// Whether the endpoint reports usage in the stream when asked to.
    pub(crate) usage_in_stream: UsageInStream,
    /// Which structured-output mode the endpoint supports.
    pub(crate) structured_output: StructuredOutput,
    /// The finish reasons the endpoint sends beyond the protocol's own (`stop`, `tool_calls`,
    /// `length`, `content_filter`), and what each one means here.
    pub(crate) finish_reasons: BTreeMap<String, StopReason>,
    /// The codes the endpoint's errors carry beyond the protocol's own, and what each one means
    /// here.
    pub(crate) error_codes: BTreeMap<String, ErrorKind>,
    /// The tag the endpoint's models write their reasoning in, inside the text (`think` for
    /// `<think>…</think>`): split out into reasoning blocks, as `middleware::think_tags` does.
    pub(crate) think_tags: Option<String>,
    /// The response starts inside the reasoning: the chat template wrote the opening tag.
    pub(crate) think_starts_inside: bool,
    /// The headers the profile asks for: with every request, by who initiated it, with an image.
    pub(crate) envelope: Envelope,
}

impl Quirks {
    /// The protocol as its reference implementation speaks it, under a profile's name: what a
    /// profile that declares no quirks gets.
    pub(crate) fn neutral(provider: &str) -> Self {
        Self {
            provider: provider.into(),
            ..Self::openai()
        }
    }

    /// OpenAI's own endpoint.
    pub(crate) fn openai() -> Self {
        Self {
            provider: "openai".into(),
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            developer_role: false,
            reasoning_field: None,
            send_reasoning: SendReasoning::Never,
            usage_in_stream: UsageInStream::End,
            structured_output: StructuredOutput::JsonSchema,
            finish_reasons: BTreeMap::new(),
            error_codes: BTreeMap::new(),
            think_tags: None,
            think_starts_inside: false,
            envelope: Envelope::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaxTokensField {
    MaxCompletionTokens,
    MaxTokens,
}

/// Whether an assistant message's reasoning goes back to the endpoint with the next request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendReasoning {
    /// Never: Chat Completions has no field for it, and OpenAI's own endpoint drops it.
    Never,
    /// The reasoning of the current turn — the assistant messages after the last user
    /// message — goes back in the reasoning field. A thinking model that calls tools needs
    /// it there to go on where it left off.
    CurrentTurn,
    /// The reasoning of every assistant message goes back in the reasoning field, closed turns
    /// included: the endpoint reads what it sent, under the field it sent it in.
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsageInStream {
    /// Usage arrives in a final chunk when `stream_options.include_usage` is set.
    End,
    /// The endpoint never reports usage while streaming.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StructuredOutput {
    JsonSchema,
    JsonObject,
    None,
}

/// Reads a profile's `[quirks]` table (`None` when it has none) into the protocol's quirks.
///
/// A quirk this protocol does not know is left out and reported in `warnings`, unless it is marked
/// `required`, which refuses the profile: what it asks for would not be done. The three quirks of
/// the request's headers are every protocol's to read the same way ([`Envelope::read`]).
pub(crate) fn read(
    id: &str,
    table: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Quirks, Error> {
    let mut quirks = Quirks::neutral(id);
    let mut table = table.unwrap_or_default();
    quirks.envelope = Envelope::read(id, &mut table)?;
    for (key, value) in table {
        match key.as_str() {
            "max_tokens_field" => {
                quirks.max_tokens_field = quirk::one_of(
                    &quirk::value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("max_completion_tokens", MaxTokensField::MaxCompletionTokens),
                        ("max_tokens", MaxTokensField::MaxTokens),
                    ],
                )?;
            }
            "developer_role" => {
                quirks.developer_role = quirk::flag(&quirk::value_of(value, &key, id)?, &key, id)?;
            }
            "reasoning_field" => {
                quirks.reasoning_field =
                    Some(quirk::text(&quirk::value_of(value, &key, id)?, &key, id)?);
            }
            "usage_in_stream" => {
                quirks.usage_in_stream = quirk::one_of(
                    &quirk::value_of(value, &key, id)?,
                    &key,
                    id,
                    &[("end", UsageInStream::End), ("none", UsageInStream::None)],
                )?;
            }
            "structured_output" => {
                quirks.structured_output = quirk::one_of(
                    &quirk::value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("json_schema", StructuredOutput::JsonSchema),
                        ("json_object", StructuredOutput::JsonObject),
                        ("none", StructuredOutput::None),
                    ],
                )?;
            }
            "send_reasoning" => {
                quirks.send_reasoning = quirk::one_of(
                    &quirk::value_of(value, &key, id)?,
                    &key,
                    id,
                    &[
                        ("never", SendReasoning::Never),
                        ("current_turn", SendReasoning::CurrentTurn),
                        ("always", SendReasoning::Always),
                    ],
                )?;
            }
            "think_tags" => {
                quirks.think_tags =
                    Some(quirk::text(&quirk::value_of(value, &key, id)?, &key, id)?);
            }
            "think_starts_inside" => {
                quirks.think_starts_inside =
                    quirk::flag(&quirk::value_of(value, &key, id)?, &key, id)?;
            }
            "finish_reasons" | "error_codes" => read_vocabulary(&mut quirks, &key, value, id)?,
            _ => quirk::unknown(id, &key, &value, warnings)?,
        }
    }
    // Reasoning can go back only where a field is named for it.
    let sends = match quirks.send_reasoning {
        SendReasoning::Never => None,
        SendReasoning::CurrentTurn => Some("current_turn"),
        SendReasoning::Always => Some("always"),
    };
    if let Some(written) = sends.filter(|_| quirks.reasoning_field.is_none()) {
        return Err(invalid(
            id,
            format!(
                "quirk `send_reasoning` is `{written}`, which needs `reasoning_field`, the field the reasoning goes back in"
            ),
        ));
    }
    if quirks.think_starts_inside && quirks.think_tags.is_none() {
        return Err(invalid(
            id,
            "quirk `think_starts_inside` needs `think_tags`, the tag the reasoning ends with",
        ));
    }
    Ok(quirks)
}

/// The two quirks that are tables of the endpoint's own words: what a finish reason or an error
/// code means here when the protocol has no word for it.
fn read_vocabulary(
    quirks: &mut Quirks,
    key: &str,
    value: toml::Value,
    id: &str,
) -> Result<(), Error> {
    match key {
        "finish_reasons" => {
            quirks.finish_reasons = quirk::vocabulary(
                value,
                key,
                id,
                &[
                    ("end_turn", StopReason::EndTurn),
                    ("tool_use", StopReason::ToolUse),
                    ("max_tokens", StopReason::MaxTokens),
                    ("stop_sequence", StopReason::StopSequence),
                    ("content_filter", StopReason::ContentFilter),
                ],
                &[
                    "stop",
                    "tool_calls",
                    "function_call",
                    "length",
                    "content_filter",
                ],
            )?;
        }
        _ => {
            quirks.error_codes = quirk::vocabulary(
                value,
                key,
                id,
                &[
                    ("rate_limited", ErrorKind::RateLimited),
                    ("overloaded", ErrorKind::Overloaded),
                    ("auth", ErrorKind::Auth),
                    ("invalid_request", ErrorKind::InvalidRequest),
                    ("context_overflow", ErrorKind::ContextOverflow),
                    ("content_filter", ErrorKind::ContentFilter),
                    ("timeout", ErrorKind::Timeout),
                ],
                SHARED_ERROR_CODES,
            )?;
        }
    }
    Ok(())
}

/// The codes every Chat Completions endpoint's errors are read by; a profile's `error_codes` is
/// for the others.
const SHARED_ERROR_CODES: &[&str] = &[
    "context_length_exceeded",
    "rate_limit_exceeded",
    "insufficient_quota",
    "content_filter",
    "content_policy_violation",
    "server_overloaded",
    "invalid_api_key",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::openai_chat::request_body;
    use crate::provider::{
        Content, JsonSchema, Message, ModelId, Reasoning, Request, Role, ToolCall, ToolResult,
    };

    /// The quirks of provider `id` read from the body of a `[quirks]` table.
    fn read_as(id: &str, table: &str) -> Result<(Quirks, Vec<String>), Error> {
        let table: toml::Table = toml::from_str(table).unwrap();
        let mut warnings = Vec::new();
        let quirks = read(id, Some(table), &mut warnings)?;
        Ok((quirks, warnings))
    }

    fn quirks_of(table: &str) -> Quirks {
        read_as("x", table).unwrap().0
    }

    fn refusal(table: &str) -> String {
        read_as("x", table).unwrap_err().to_string()
    }

    fn pretty(value: &serde_json::Value) -> String {
        serde_json::to_string_pretty(value).unwrap()
    }

    #[test]
    fn the_quirks_of_the_design_documents_example() {
        let (quirks, warnings) = read_as(
            "deepseek",
            r#"
max_tokens_field    = "max_tokens"
developer_role      = false
reasoning_field     = "reasoning_content"
tool_args_streaming = true
parallel_tool_calls = true
usage_in_stream     = "end"
structured_output   = "json_object"
"#,
        )
        .unwrap();
        assert_eq!(
            warnings,
            [
                "profile `deepseek`: unknown quirk `parallel_tool_calls` left out",
                "profile `deepseek`: unknown quirk `tool_args_streaming` left out",
            ]
        );
        assert_eq!(quirks.provider, "deepseek");
        assert_eq!(quirks.max_tokens_field, MaxTokensField::MaxTokens);
        assert!(!quirks.developer_role);
        assert_eq!(quirks.reasoning_field.as_deref(), Some("reasoning_content"));
        assert_eq!(quirks.usage_in_stream, UsageInStream::End);
        assert_eq!(quirks.structured_output, StructuredOutput::JsonObject);
    }

    #[test]
    fn no_quirks_is_the_protocol_as_openai_speaks_it() {
        let mut warnings = Vec::new();
        let quirks = read("gateway", None, &mut warnings).unwrap();
        assert_eq!(
            quirks,
            Quirks {
                provider: "gateway".into(),
                ..Quirks::openai()
            }
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn an_unknown_quirk_is_left_out_and_reported() {
        let (quirks, warnings) = read_as(
            "x",
            "max_tokens_field = \"max_tokens\"\nprice_per_token = 0.5\n",
        )
        .unwrap();
        assert_eq!(
            warnings,
            ["profile `x`: unknown quirk `price_per_token` left out"]
        );
        assert_eq!(quirks.max_tokens_field, MaxTokensField::MaxTokens);
    }

    #[test]
    fn the_headers_a_profile_asks_for_are_read_with_its_quirks() {
        let (quirks, warnings) = read_as(
            "gateway",
            r#"
max_tokens_field = "max_tokens"
initiator_header = "X-Initiator"

[request_headers]
"X-Title" = "agent"
"#,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(quirks.max_tokens_field, MaxTokensField::MaxTokens);
        assert_eq!(quirks.envelope.initiator.as_deref(), Some("X-Initiator"));
        assert_eq!(
            quirks.envelope.every,
            [("X-Title".to_owned(), "agent".to_owned())]
        );
        assert!(quirks.envelope.with_image.is_empty());
        // A profile that asks for none sends none.
        assert_eq!(quirks_of("").envelope, Envelope::default());
    }

    #[test]
    fn an_unknown_quirk_marked_required_refuses_the_profile() {
        for table in [
            "tool_args_streaming = { value = true, required = true }\n",
            "tool_args_streaming = { required = true }\n",
        ] {
            let err = read_as("x", table).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidRequest);
            assert_eq!(
                err.to_string(),
                "invalid profile `x`: quirk `tool_args_streaming` is marked required, and this version does not know it (provider: x)"
            );
            assert_eq!(err.provider(), Some("x"));
        }
        let (_, warnings) = read_as(
            "x",
            "tool_args_streaming = { value = true, required = false }\n",
        )
        .unwrap();
        assert_eq!(
            warnings,
            ["profile `x`: unknown quirk `tool_args_streaming` left out"]
        );
    }

    #[test]
    fn a_known_quirk_with_a_value_this_version_does_not_read_is_refused() {
        let (marked, warnings) = read_as(
            "x",
            "max_tokens_field = { value = \"max_tokens\", required = true }\n",
        )
        .unwrap();
        assert_eq!(marked.max_tokens_field, MaxTokensField::MaxTokens);
        assert!(warnings.is_empty());
        for (table, message) in [
            (
                "max_tokens_field = \"max_output_tokens\"\n",
                "quirk `max_tokens_field` is `max_output_tokens`; one of max_completion_tokens, max_tokens",
            ),
            (
                "usage_in_stream = \"start\"\n",
                "quirk `usage_in_stream` is `start`; one of end, none",
            ),
            (
                "structured_output = \"json_mode\"\n",
                "quirk `structured_output` is `json_mode`; one of json_schema, json_object, none",
            ),
            (
                "developer_role = \"yes\"\n",
                "quirk `developer_role` must be a boolean",
            ),
            (
                "reasoning_field = 7\n",
                "quirk `reasoning_field` must be a string",
            ),
            (
                "max_tokens_field = { required = true }\n",
                "quirk `max_tokens_field` is a table without `value`",
            ),
            (
                "max_tokens_field = { value = \"max_tokens\", required = \"yes\" }\n",
                "quirk `max_tokens_field`: `required` must be a boolean",
            ),
            (
                "max_tokens_field = { value = \"max_tokens\", default = true }\n",
                "quirk `max_tokens_field`: unknown keys in its table: default",
            ),
            (
                "finish_reasons = { stop = \"end_turn\" }\n",
                "quirk `finish_reasons.stop`: the protocol already reads `stop`",
            ),
            (
                "error_codes = { \"1261\" = \"too_long\" }\n",
                "quirk `error_codes.1261` is `too_long`; one of rate_limited, overloaded, auth, invalid_request, context_overflow, content_filter, timeout",
            ),
        ] {
            assert_eq!(
                refusal(table),
                format!("invalid profile `x`: {message} (provider: x)"),
                "{table}"
            );
        }
    }

    #[test]
    fn reasoning_goes_back_only_where_a_field_is_named_for_it() {
        for written in ["current_turn", "always"] {
            assert_eq!(
                refusal(&format!("send_reasoning = \"{written}\"\n")),
                format!(
                    "invalid profile `x`: quirk `send_reasoning` is `{written}`, which needs `reasoning_field`, the field the reasoning goes back in (provider: x)"
                )
            );
        }
        assert_eq!(
            quirks_of("send_reasoning = \"current_turn\"\nreasoning_field = \"reasoning\"\n")
                .send_reasoning,
            SendReasoning::CurrentTurn
        );
        assert_eq!(
            quirks_of("send_reasoning = \"always\"\nreasoning_field = \"reasoning\"\n")
                .send_reasoning,
            SendReasoning::Always
        );
        assert_eq!(
            refusal("send_reasoning = \"sometimes\"\n"),
            "invalid profile `x`: quirk `send_reasoning` is `sometimes`; one of never, current_turn, always (provider: x)"
        );
    }

    fn id(s: &str) -> ModelId {
        ModelId::parse(s).unwrap()
    }

    /// A request on which every quirk that reaches a request leaves a trace.
    fn request() -> Request {
        Request::new(id("x/m"))
            .with_system("be brief")
            .with_message(Message::user("hi"))
            .with_max_output_tokens(256)
            .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })))
    }

    fn body_of(table: &str) -> serde_json::Value {
        request_body(&request(), &quirks_of(table)).unwrap()
    }

    #[test]
    fn the_quirk_for_the_output_limit_names_the_field() {
        insta::assert_snapshot!(pretty(&body_of("max_tokens_field = \"max_tokens\"\n")));
        insta::assert_snapshot!(pretty(&body_of(
            "max_tokens_field = \"max_completion_tokens\"\n"
        )));
        assert_eq!(
            body_of("max_tokens_field = { value = \"max_tokens\", required = true }\n"),
            body_of("max_tokens_field = \"max_tokens\"\n")
        );
    }

    #[test]
    fn the_quirk_for_the_system_role_names_the_role() {
        assert_eq!(
            body_of("developer_role = true\n")["messages"][0]["role"],
            "developer"
        );
        assert_eq!(
            body_of("developer_role = false\n")["messages"][0]["role"],
            "system"
        );
    }

    #[test]
    fn the_quirk_for_usage_in_the_stream_asks_or_does_not() {
        assert_eq!(
            body_of("usage_in_stream = \"end\"\n")["stream_options"],
            serde_json::json!({ "include_usage": true })
        );
        assert_eq!(
            body_of("usage_in_stream = \"none\"\n").get("stream_options"),
            None
        );
    }

    #[test]
    fn the_quirk_for_structured_output_names_the_format() {
        insta::assert_snapshot!(pretty(&body_of("structured_output = \"json_schema\"\n")));
        insta::assert_snapshot!(pretty(&body_of("structured_output = \"json_object\"\n")));
        let err =
            request_body(&request(), &quirks_of("structured_output = \"none\"\n")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some("x"));
        assert_eq!(err.model(), Some("m"));
        assert_eq!(
            err.to_string(),
            "`x` does not support structured output (provider: x, model: m)"
        );
    }

    #[test]
    fn only_the_providers_own_options_reach_its_request() {
        let req = Request::new(id("x/m"))
            .with_message(Message::user("hi"))
            .with_provider_options("x", serde_json::json!({ "top_p": 0.9 }))
            .with_provider_options("openai", serde_json::json!({ "store": true }));
        let body = request_body(&req, &quirks_of("")).unwrap();
        assert_eq!(body["top_p"], serde_json::json!(0.9));
        assert_eq!(body.get("store"), None);
    }

    /// Two turns of tool calls with reasoning in every assistant message.
    fn two_turns() -> Request {
        let weather = |city: &str| {
            ToolCall::new(
                format!("call_{city}"),
                "weather",
                serde_json::json!({ "city": city }),
            )
        };
        let assistant = |reasoning: &str, then: Content| {
            Message::new(
                Role::Assistant,
                vec![Content::Reasoning(Reasoning::new(reasoning)), then],
            )
        };
        let result = |id: &str, text: &str| {
            Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text(id, text))],
            )
        };
        Request::new(id("x/m"))
            .with_message(Message::user("Weather in Paris?"))
            .with_message(assistant(
                "Paris first",
                Content::ToolCall(weather("Paris")),
            ))
            .with_message(result("call_Paris", "15°C"))
            .with_message(Message::user("And in Shanghai?"))
            .with_message(assistant(
                "look up Shanghai",
                Content::ToolCall(weather("Shanghai")),
            ))
            .with_message(result("call_Shanghai", "22°C"))
            .with_message(assistant(
                "the answer is in hand",
                Content::text("Shanghai is at 22°C."),
            ))
    }

    /// The reasoning each assistant message carries back, in order; empty where none does.
    fn reasoning_sent(send: &str) -> Vec<String> {
        let quirks = quirks_of(&format!(
            "reasoning_field = \"reasoning_content\"\nsend_reasoning = \"{send}\"\n"
        ));
        let body = request_body(&two_turns(), &quirks).unwrap();
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "assistant")
            .map(|m| m["reasoning_content"].as_str().unwrap_or("").to_owned())
            .collect()
    }

    #[test]
    fn which_reasoning_goes_back_is_the_quirks_to_say() {
        assert_eq!(reasoning_sent("never"), ["", "", ""]);
        // The turn a user message closed keeps its reasoning; the current one sends it.
        assert_eq!(
            reasoning_sent("current_turn"),
            ["", "look up Shanghai", "the answer is in hand"]
        );
        assert_eq!(
            reasoning_sent("always"),
            ["Paris first", "look up Shanghai", "the answer is in hand"]
        );
        let never = request_body(&two_turns(), &quirks_of("")).unwrap();
        assert!(!never.to_string().contains("reasoning"), "{never}");
    }
}
