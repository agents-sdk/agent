//! Recorded Azure OpenAI bodies through the OpenAI cores with the Azure quirks: SSE decoding →
//! event mapping → normalization → accumulation, for replies and for the requests they become.
//! Every body is also replayed split at random byte positions and at single byte positions, stopped
//! at each of them, and with Windows line endings.

use proptest::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

use super::{PROVIDER, chat_quirks, responses_quirks};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::ai::protocols::openai_chat::{self, StreamDecoder};
use crate::ai::protocols::openai_responses::{self, ResponsesDecoder};
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Message, ModelId, Reasoning, Request, Role,
    StopReason, StreamEvent, ToolResult, Usage,
};

// Recorded replies, as the API sent them.
const TEXT: &str = include_str!("../../../../testdata/azure_openai/text.sse");
const TOOL_CALL: &str = include_str!("../../../../testdata/azure_openai/tool_call.sse");
const REASONING: &str = include_str!("../../../../testdata/azure_openai/reasoning.sse");
const MODEL_ROUTER: &str = include_str!("../../../../testdata/azure_openai/model_router.sse");
// Written from recorded frames; see the README next to them.
const DEEPSEEK_REASONING: &str =
    include_str!("../../../../testdata/azure_openai/deepseek_reasoning.sse");
const CONTENT_FILTER: &str = include_str!("../../../../testdata/azure_openai/content_filter.sse");
const EMPTY: &str = include_str!("../../../../testdata/azure_openai/empty.sse");
const ERROR_MIDSTREAM: &str = include_str!("../../../../testdata/azure_openai/error_midstream.sse");

/// Which core decodes a body.
#[derive(Clone, Copy, Debug)]
enum Wire {
    Chat,
    Responses,
}

/// Every reply with the core that decodes it. The last one fails while it streams.
const BODIES: [(&str, Wire); 8] = [
    (TEXT, Wire::Responses),
    (TOOL_CALL, Wire::Responses),
    (REASONING, Wire::Responses),
    (MODEL_ROUTER, Wire::Chat),
    (DEEPSEEK_REASONING, Wire::Chat),
    (CONTENT_FILTER, Wire::Chat),
    (EMPTY, Wire::Chat),
    (ERROR_MIDSTREAM, Wire::Chat),
];

macro_rules! decode_with {
    ($new:expr, $chunks:expr) => {{
        let (decoder, mut out) =
            $chunks
                .iter()
                .fold(($new, Vec::new()), |(decoder, mut out), chunk| {
                    let (decoder, events) = decoder.feed(chunk);
                    out.extend(events);
                    (decoder, out)
                });
        out.extend(decoder.finish());
        out
    }};
}

/// Decodes a body delivered in network chunks.
fn decode(wire: Wire, chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    match wire {
        Wire::Chat => decode_with!(StreamDecoder::new(&chat_quirks()), chunks),
        Wire::Responses => decode_with!(ResponsesDecoder::new(&responses_quirks()), chunks),
    }
}

/// What a whole body decodes to.
fn replay(wire: Wire, body: &[u8]) -> (Vec<StreamEvent>, Option<Error>) {
    let mut events = Vec::new();
    let mut error = None;
    for item in decode(wire, &[body]) {
        match item {
            Ok(event) => events.push(event),
            Err(err) => error = Some(err),
        }
    }
    (events, error)
}

fn fold(events: &[StreamEvent]) -> Accumulator {
    events.iter().fold(Accumulator::new(), Accumulator::apply)
}

/// A body that ends in a complete reply: checked against the ordering rules and folded.
fn complete(wire: Wire, body: &str) -> Accumulator {
    let (events, error) = replay(wire, body.as_bytes());
    assert!(error.is_none(), "{error:?}");
    check_order(&events).unwrap();
    fold(&events)
}

/// The text blocks of a folded reply.
fn texts(acc: &Accumulator) -> Vec<String> {
    blocks(acc)
        .into_iter()
        .filter_map(|content| match content {
            Content::Text(text) => Some(text.text),
            _ => None,
        })
        .collect()
}

/// The reasoning blocks of a folded reply.
fn thoughts(acc: &Accumulator) -> Vec<Reasoning> {
    blocks(acc)
        .into_iter()
        .filter_map(|content| match content {
            Content::Reasoning(reasoning) => Some(reasoning),
            _ => None,
        })
        .collect()
}

/// The content blocks of a folded reply.
fn blocks(acc: &Accumulator) -> Vec<Content> {
    acc.message().content
}

/// The calls a folded reply asks the client to run: id, name, arguments.
fn calls(acc: &Accumulator) -> Vec<(String, String, Json)> {
    acc.message()
        .tool_calls()
        .filter(|call| call.executor == Executor::Client)
        .map(|call| {
            (
                call.id.as_str().to_owned(),
                call.name.clone(),
                call.args.clone(),
            )
        })
        .collect()
}

fn stop(acc: &Accumulator) -> StopReason {
    acc.stop_reason().expect("the reply ended").clone()
}

/// The data frames of a body, as JSON; `[DONE]` is not one.
fn frames(body: &str) -> Vec<Json> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter(|data| data.trim() != "[DONE]")
        .map(|data| serde_json::from_str(data).expect("the frames are JSON"))
        .collect()
}

/// What the recorded Responses frames stream as text, or as reasoning, read straight from the JSON.
fn responses_streams(body: &str, kind: &str) -> String {
    frames(body)
        .into_iter()
        .filter(|event| event["type"] == format!("response.{kind}.delta"))
        .filter_map(|event| event["delta"].as_str().map(str::to_owned))
        .collect()
}

/// What the recorded Chat Completions frames stream as content, and as reasoning.
fn chat_text(body: &str) -> (String, String) {
    let (mut text, mut reasoning) = (String::new(), String::new());
    for chunk in frames(body) {
        for choice in chunk["choices"].as_array().into_iter().flatten() {
            if let Some(piece) = choice["delta"]["content"].as_str() {
                text.push_str(piece);
            }
            if let Some(piece) = choice["delta"]["reasoning_content"].as_str() {
                reasoning.push_str(piece);
            }
        }
    }
    (text, reasoning)
}

/// The calls the recorded Responses frames end with: call id, name, arguments.
fn recorded_calls(body: &str) -> Vec<(String, String, Json)> {
    frames(body)
        .into_iter()
        .filter(|event| event["type"] == "response.output_item.done")
        .filter_map(|event| {
            let item = &event["item"];
            (item["type"] == "function_call").then(|| {
                (
                    item["call_id"].as_str().unwrap_or_default().to_owned(),
                    item["name"].as_str().unwrap_or_default().to_owned(),
                    serde_json::from_str(item["arguments"].as_str().unwrap_or("{}"))
                        .unwrap_or(Json::Null),
                )
            })
        })
        .collect()
}

/// The usage of the last frame that reports one, in the spec's accounting: input without what was
/// read from the cache, output with the reasoning.
fn recorded_usage(wire: Wire, body: &str) -> Option<Usage> {
    let mut last = frames(body).into_iter().filter_map(|frame| {
        let usage = match wire {
            Wire::Chat => &frame["usage"],
            Wire::Responses => &frame["response"]["usage"],
        };
        usage.is_object().then(|| usage.clone())
    });
    let last = last.next_back()?;
    let count = |key: &str| last[key].as_u64().unwrap_or(0);
    Some(match wire {
        Wire::Chat => Usage::new(
            count("prompt_tokens")
                - last["prompt_tokens_details"]["cached_tokens"]
                    .as_u64()
                    .unwrap_or(0),
            count("completion_tokens"),
        )
        .with_cache(
            last["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0),
            0,
        )
        .with_reasoning(
            last["completion_tokens_details"]["reasoning_tokens"]
                .as_u64()
                .unwrap_or(0),
        ),
        Wire::Responses => Usage::new(
            count("input_tokens")
                - last["input_tokens_details"]["cached_tokens"]
                    .as_u64()
                    .unwrap_or(0),
            count("output_tokens"),
        )
        .with_cache(
            last["input_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0),
            0,
        )
        .with_reasoning(
            last["output_tokens_details"]["reasoning_tokens"]
                .as_u64()
                .unwrap_or(0),
        ),
    })
}

/// Byte positions to cut a body at: every one for a small body, about 128 spread over a large one.
fn cuts(body: &[u8]) -> Vec<usize> {
    let step = if body.len() <= 4096 {
        1
    } else {
        body.len() / 128 + 1
    };
    let mut at: Vec<usize> = (0..=body.len()).step_by(step).collect();
    if at.last() != Some(&body.len()) {
        at.push(body.len());
    }
    at
}

/// The events of a reply before the ones that only end it: the `BlockDone`s at its end and the
/// `Stop`. They are produced where the reply ends, so a reply stopped early has them earlier.
fn opening(events: &[StreamEvent]) -> &[StreamEvent] {
    let ends = |event: &StreamEvent| {
        matches!(
            event,
            StreamEvent::BlockDone { .. } | StreamEvent::Stop { .. }
        )
    };
    let end = events
        .iter()
        .rposition(|event| !ends(event))
        .map_or(0, |at| at + 1);
    &events[..end]
}

/// The events that end the reply.
fn closing(events: &[StreamEvent]) -> &[StreamEvent] {
    &events[opening(events).len()..]
}

// ---- Replies ----

#[test]
fn the_replies_are_the_text_of_their_frames() {
    for (body, wire) in BODIES {
        let (events, error) = replay(wire, body.as_bytes());
        let acc = fold(&events);
        let (text, reasoning) = match wire {
            Wire::Chat => chat_text(body),
            Wire::Responses => (
                responses_streams(body, "output_text"),
                responses_streams(body, "reasoning_summary_text"),
            ),
        };
        assert_eq!(texts(&acc).concat(), text, "{body:.40}");
        let expected: Vec<&str> = (!reasoning.is_empty())
            .then_some(reasoning.as_str())
            .into_iter()
            .collect();
        assert_eq!(
            thoughts(&acc)
                .iter()
                .map(|reasoning| reasoning.text.as_str())
                .collect::<Vec<_>>(),
            expected,
            "{body:.40}"
        );
        // Only the reply that fails while it streams ends without a stop.
        assert_eq!(error.is_some(), body == ERROR_MIDSTREAM, "{body:.40}");
    }
}

#[test]
fn the_usage_of_every_recorded_reply_matches_its_last_frame() {
    for (body, wire) in BODIES {
        let (events, _) = replay(wire, body.as_bytes());
        let acc = fold(&events);
        let recorded = recorded_usage(wire, body);
        // Only the replies that end before it is reported have none.
        assert_eq!(
            recorded.is_none(),
            matches!(body, EMPTY | ERROR_MIDSTREAM),
            "{body:.40}"
        );
        assert_eq!(
            acc.usage().clone(),
            recorded.unwrap_or_default(),
            "{body:.40}"
        );
        assert_eq!(acc.usage().cost, None);
    }
}

#[test]
fn the_replies_name_azure_once() {
    for (body, wire) in BODIES {
        let (events, _) = replay(wire, body.as_bytes());
        assert!(
            matches!(events.first(), Some(StreamEvent::Start { .. })),
            "no Start in {body}"
        );
        let Some(StreamEvent::Start { meta }) = events.first() else {
            unreachable!()
        };
        assert_eq!(meta.provider.as_deref(), Some(PROVIDER), "{body:.40}");
        assert!(
            events
                .iter()
                .skip(1)
                .all(|event| !matches!(event, StreamEvent::Start { .. })),
            "Start twice in {body}"
        );
    }
}

#[test]
fn the_replies_stop_where_the_recordings_do() {
    for (body, wire, expected) in [
        (TEXT, Wire::Responses, StopReason::EndTurn),
        (TOOL_CALL, Wire::Responses, StopReason::ToolUse),
        (REASONING, Wire::Responses, StopReason::ToolUse),
        (MODEL_ROUTER, Wire::Chat, StopReason::EndTurn),
        (DEEPSEEK_REASONING, Wire::Chat, StopReason::EndTurn),
        (CONTENT_FILTER, Wire::Chat, StopReason::ContentFilter),
        (EMPTY, Wire::Chat, StopReason::EndTurn),
    ] {
        assert_eq!(stop(&complete(wire, body)), expected, "{body:.40}");
    }
}

#[test]
fn a_tool_call_recorded_on_azure() {
    let acc = complete(Wire::Responses, TOOL_CALL);
    let found = calls(&acc);
    let [(id, name, args)] = found.as_slice() else {
        panic!("{found:?}")
    };
    assert_eq!(
        (id.as_str(), name.as_str(), args),
        (
            "call_H5DxLSFnsGhiROnUiDHmgyc8",
            "weather",
            &json!({ "location": "San Francisco" })
        )
    );
    assert_eq!(calls(&acc), recorded_calls(TOOL_CALL));
    assert_eq!(texts(&acc), [] as [String; 0]);
    assert_eq!(*acc.usage(), Usage::new(45, 24));
    assert_eq!(acc.message().meta.model.as_deref(), Some("gpt-5.1"));
}

#[test]
fn encrypted_reasoning_and_a_tool_call_recorded_on_azure() {
    let acc = complete(Wire::Responses, REASONING);
    let reasoning = thoughts(&acc);
    let [reasoning] = reasoning.as_slice() else {
        panic!("{reasoning:?}")
    };
    // The summary as it streamed, and what a later request needs to keep the reasoning: the item's
    // id and its encrypted content.
    assert_eq!(
        reasoning.text,
        responses_streams(REASONING, "reasoning_summary_text")
    );
    assert_ne!(reasoning.text, "");
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("rs_0ca3f598125653cf01693c1f22e2d08195b4275856d2c3bd9f")
    );
    assert!(
        reasoning
            .encrypted
            .as_deref()
            .is_some_and(|encrypted| encrypted.starts_with("gAAAA")),
        "{:?}",
        reasoning.encrypted
    );
    let found = calls(&acc);
    let [(id, name, args)] = found.as_slice() else {
        panic!("{found:?}")
    };
    assert_eq!(
        (id.as_str(), name.as_str(), args),
        (
            "call_UdvUeOElp5zdU0DKr6IoyhjE",
            "calculator",
            &json!({ "a": 12, "b": 7, "op": "add" })
        )
    );
    assert_eq!(stop(&acc), StopReason::ToolUse);
    assert_eq!(*acc.usage(), Usage::new(137, 28));
    assert_eq!(
        acc.message().meta.model.as_deref(),
        Some("gpt-5.1-codex-max")
    );
}

#[test]
fn the_filter_prelude_of_a_chat_stream_decodes_as_nothing() {
    // Azure starts a stream with a frame that holds the prompt's filter results and no choice.
    let first = frames(MODEL_ROUTER)[0].clone();
    assert_eq!(first["choices"], json!([]));
    assert!(first["prompt_filter_results"].is_array());
    let (events, error) = replay(Wire::Chat, MODEL_ROUTER.as_bytes());
    assert!(error.is_none(), "{error:?}");
    let [StreamEvent::Start { meta }, ..] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(meta.provider.as_deref(), Some(PROVIDER));
    // The prelude states neither: the reply starts with the frame after it, which does.
    assert_eq!(meta.model.as_deref(), Some("gpt-5-nano-2025-08-07"));
    assert_eq!(
        meta.response_id.as_deref(),
        Some("chatcmpl-CYPS1lijGoK8gd9lYzY3r9Sx50nbt")
    );
    // What follows is an ordinary reply: text, usage with the reasoning tokens.
    let acc = fold(&events);
    assert_eq!(texts(&acc).concat(), chat_text(MODEL_ROUTER).0);
    assert_eq!(*acc.usage(), Usage::new(15, 78).with_reasoning(64));
}

#[test]
fn reasoning_content_needs_the_azure_quirk() {
    // A model of another maker hosted on Azure reports its reasoning as `reasoning_content`.
    let acc = complete(Wire::Chat, DEEPSEEK_REASONING);
    let reasoning = thoughts(&acc);
    let [reasoning] = reasoning.as_slice() else {
        panic!("{reasoning:?}")
    };
    let (text, thought) = chat_text(DEEPSEEK_REASONING);
    assert_ne!(thought, "");
    assert_eq!(reasoning.text, thought);
    assert_eq!(texts(&acc).concat(), text);

    // With OpenAI's own quirks the same deltas are not reasoning: the field is not read.
    let events: Vec<StreamEvent> = decode_with!(
        StreamDecoder::new(&openai_chat::Quirks::openai()),
        [DEEPSEEK_REASONING.as_bytes()]
    )
    .into_iter()
    .map(|item| item.expect("the reply is complete"))
    .collect();
    let acc = fold(&events);
    assert_eq!(thoughts(&acc), []);
    assert_eq!(texts(&acc).concat(), text);
}

#[test]
fn an_empty_reply_has_no_block_and_stops_normally() {
    let acc = complete(Wire::Chat, EMPTY);
    assert_eq!(acc.message().content, []);
    assert_eq!(stop(&acc), StopReason::EndTurn);
    assert_eq!(*acc.usage(), Usage::default(), "nothing was reported");
}

#[test]
fn the_content_filter() {
    let acc = complete(Wire::Chat, CONTENT_FILTER);
    assert_eq!(stop(&acc), StopReason::ContentFilter);
    // The report itself (`content_filter_results`) is not kept; the stop reason is.
    assert_eq!(acc.unknown_events(), []);
}

#[test]
fn an_error_inside_a_chat_stream_states_the_status_as_its_code() {
    let (events, error) = replay(Wire::Chat, ERROR_MIDSTREAM.as_bytes());
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.provider(), Some(PROVIDER));
    assert!(
        error
            .to_string()
            .starts_with("requests to the ChatCompletions_Create Operation"),
        "{error}"
    );
    // What arrived before the error is still a reply, and it does not end.
    let acc = fold(&events);
    assert_eq!(texts(&acc).concat(), chat_text(ERROR_MIDSTREAM).0);
    assert_ne!(texts(&acc), [] as [String; 0]);
    assert_eq!(acc.stop_reason(), None);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, StreamEvent::Stop { .. }))
    );
}

// ---- Properties ----

#[test]
fn every_cut_decodes_the_same() {
    for (body, wire) in BODIES {
        let bytes = body.as_bytes();
        let expected = format!("{:?}", decode(wire, &[bytes]));
        for at in cuts(bytes) {
            assert_eq!(
                format!("{:?}", decode(wire, &[&bytes[..at], &bytes[at..]])),
                expected,
                "cut at {at} in {body:.40}"
            );
        }
    }
}

#[test]
fn stopping_at_any_point_leaves_a_prefix_of_the_reply() {
    for (body, wire) in BODIES {
        let bytes = body.as_bytes();
        let (whole, whole_error) = replay(wire, bytes);
        for at in cuts(bytes) {
            let (events, error) = replay(wire, &bytes[..at]);
            // What was reported before the reply ended is in the whole reply, in the same order.
            // A reply that ended itself ends the way the whole one does; it only lacks what arrives
            // after its finish reason (the usage of a Chat Completions stream).
            assert!(
                opening(&whole).starts_with(opening(&events)),
                "stopped at {at} in {body:.40}"
            );
            if events
                .last()
                .is_some_and(|event| matches!(event, StreamEvent::Stop { .. }))
            {
                assert_eq!(
                    closing(&events),
                    closing(&whole),
                    "stopped at {at} in {body:.40}"
                );
            }
            // A cut is a network failure; the reply's own error is reported once it is reached.
            match (&error, &whole_error) {
                (None, None) => {}
                (Some(err), Some(expected)) if err.kind() == expected.kind() => {}
                (Some(err), _) => {
                    assert_eq!(
                        err.kind(),
                        ErrorKind::Network,
                        "stopped at {at} in {body:.40}: {err}"
                    );
                }
                (None, Some(_)) => panic!("stopped at {at} in {body:.40}: no error where it fails"),
            }
        }
    }
}

#[test]
fn usage_never_decreases_in_any_prefix_of_any_recording() {
    for (body, wire) in BODIES {
        let bytes = body.as_bytes();
        let mut last = (0, 0);
        for at in cuts(bytes) {
            let (events, _) = replay(wire, &bytes[..at]);
            let acc = fold(&events);
            let now = (acc.usage().total_input(), acc.usage().output);
            assert!(
                now.0 >= last.0 && now.1 >= last.1,
                "prefix {at} in {body:.40}: {last:?} → {now:?}"
            );
            last = now;
        }
    }
}

#[test]
fn windows_line_endings_decode_the_same() {
    for (body, wire) in BODIES {
        // The recordings themselves may be checked out with either ending.
        let lf = body.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(
            format!("{:?}", replay(wire, crlf.as_bytes())),
            format!("{:?}", replay(wire, lf.as_bytes())),
            "{body:.40}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Network chunks end anywhere: inside a line, inside a frame, inside a multi-byte character.
    #[test]
    fn network_chunking_does_not_matter(sizes in prop::collection::vec(0usize..3000, 1..12)) {
        for (body, wire) in BODIES {
            let expected = format!("{:?}", decode(wire, &[body.as_bytes()]));
            let bytes = body.as_bytes();
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let end = (at + sizes[at % sizes.len()]).clamp(at + 1, bytes.len());
                chunks.push(&bytes[at..end]);
                at = end;
            }
            prop_assert_eq!(format!("{:?}", decode(wire, &chunks)), expected);
        }
    }
}

// ---- Requests: the OpenAI bodies, with the deployment as the model ----

fn pretty(json: &Json) -> String {
    serde_json::to_string_pretty(json).unwrap()
}

#[test]
fn the_bodies_are_openais_with_the_deployment_as_the_model() {
    let req = Request::new(ModelId::parse("azure-openai/gpt-5.1").unwrap())
        .with_system("You are a weather assistant")
        .with_message(Message::user("Weather in Shanghai?"))
        .with_max_output_tokens(1024)
        .with_provider_options(PROVIDER, json!({ "reasoning_effort": "low", "seed": 7 }))
        // Options of another provider are not read: Azure has a namespace of its own.
        .with_provider_options("openai", json!({ "parallel_tool_calls": false }));
    insta::assert_snapshot!(
        "chat_request",
        pretty(&openai_chat::request_body(&req, &chat_quirks()).unwrap())
    );
    insta::assert_snapshot!(
        "responses_request",
        pretty(&openai_responses::request_body(&req, &responses_quirks()).unwrap())
    );
}

#[test]
fn a_recorded_reply_and_its_tool_result_go_back_in_the_next_request() {
    for (body, name) in [
        (TOOL_CALL, "tool_round_trip"),
        (REASONING, "reasoning_round_trip"),
    ] {
        let acc = complete(Wire::Responses, body);
        let found = calls(&acc);
        let [(id, ..)] = found.as_slice() else {
            panic!("{body:.40}")
        };
        let req = Request::new(ModelId::parse("azure-openai/gpt-5.1").unwrap())
            .with_system("You are a helpful assistant")
            .with_message(Message::user("Look up what I asked for"))
            // The reply as it was decoded from the recording, then the tool's result.
            .with_message(acc.message())
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::text(
                    id.as_str(),
                    "Sunny, 17°C",
                ))],
            ));
        insta::assert_snapshot!(
            name,
            pretty(&openai_responses::request_body(&req, &responses_quirks()).unwrap())
        );
    }
}

// ---- Errors ----

#[test]
fn azure_error_bodies() {
    // Written for the test, in the shapes the reference projects handle: no project keeps a
    // recording of an Azure error. The service states the status as the code, as text or as a
    // number, and names a few failures.
    for (status, body, expected) in [
        (
            404,
            r#"{"error":{"code":"DeploymentNotFound","message":"The API deployment for this resource does not exist."}}"#,
            ErrorKind::InvalidRequest,
        ),
        (
            429,
            r#"{"error":{"code":"429","message":"Requests to the ChatCompletions_Create Operation have exceeded the call rate limit. Please retry after 36 seconds."}}"#,
            ErrorKind::RateLimited,
        ),
        (
            400,
            r#"{"error":{"code":"content_filter","message":"The response was filtered."}}"#,
            ErrorKind::ContentFilter,
        ),
        (
            400,
            r#"{"error":{"code":"context_length_exceeded","message":"This model's maximum context length is 128000 tokens."}}"#,
            ErrorKind::ContextOverflow,
        ),
        (
            401,
            r#"{"error":{"code":"401","message":"The access token is invalid."}}"#,
            ErrorKind::Auth,
        ),
        (
            408,
            r#"{"error":{"code":408,"message":"Request timed out."}}"#,
            ErrorKind::Timeout,
        ),
        (
            503,
            r#"{"error":{"code":"503","message":"The service is temporarily unavailable."}}"#,
            ErrorKind::Overloaded,
        ),
        // The status that came with the body decides when the two disagree.
        (
            500,
            r#"{"error":{"code":"400","message":"Inconsistent."}}"#,
            ErrorKind::Overloaded,
        ),
    ] {
        let err =
            openai_chat::status_error(status, body, None, &openai_chat::Quirks::neutral(PROVIDER));
        assert_eq!(err.kind(), expected, "{status} {body}");
        assert_eq!(err.provider(), Some(PROVIDER));
        assert!(
            !err.to_string().ends_with(". (provider: azure-openai)"),
            "{err}"
        );
    }
    let err = openai_chat::status_error(
        429,
        r#"{"error":{"code":"429","message":"Please retry after 36 seconds."}}"#,
        Some(Duration::from_secs(36)),
        &openai_chat::Quirks::neutral(PROVIDER),
    );
    assert_eq!(err.retry_after(), Some(Duration::from_secs(36)));
}

#[test]
fn an_error_chunk_reads_the_status_from_its_code() {
    for (code, expected) in [
        (json!("429"), ErrorKind::RateLimited),
        (json!(429), ErrorKind::RateLimited),
        (json!("401"), ErrorKind::Auth),
        (json!("404"), ErrorKind::InvalidRequest),
        (json!("500"), ErrorKind::Overloaded),
        (json!(408), ErrorKind::Timeout),
        (json!("content_filter"), ErrorKind::ContentFilter),
        (json!("context_length_exceeded"), ErrorKind::ContextOverflow),
    ] {
        let err = openai_chat::error_object(
            &json!({ "code": code, "message": "Something happened." }),
            PROVIDER,
            &BTreeMap::new(),
        );
        assert_eq!(err.kind(), expected, "{code}");
    }
    // A name this version does not know is neither guessed nor lost.
    let err = openai_chat::error_object(
        &json!({ "code": "DeploymentNotFound", "message": "The API deployment does not exist." }),
        PROVIDER,
        &BTreeMap::new(),
    );
    assert_eq!(err.kind(), ErrorKind::Provider);
    assert_eq!(
        err.to_string(),
        "the API deployment does not exist (provider: azure-openai)"
    );
}
