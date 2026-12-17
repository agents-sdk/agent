//! Recorded generateContent bodies through the whole pure pipeline: SSE decoding → event mapping
//! → normalization → accumulation, for replies and for the requests a reply becomes. Every body is
//! also replayed split at random byte positions and at single byte positions, stopped at each of
//! them, and with Windows line endings, which is where stream parsers usually break.

use proptest::prelude::*;
use serde_json::{Map, json};

use super::{GeminiDecoder, PROVIDER, Quirks, request_body};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, JsonSchema, Media, Message, ModelId, Reasoning,
    Request, Role, StopReason, StreamEvent, ToolCall, ToolCallId, ToolResult, ToolSpec, Usage,
};

// Recorded replies, as the API sent them.
const TEXT: &str = include_str!("../../../../testdata/google/text.sse");
const PARALLEL_TOOL_CALLS: &str =
    include_str!("../../../../testdata/google/parallel_tool_calls.sse");
const REASONING_THEN_TOOL_CALL: &str =
    include_str!("../../../../testdata/google/reasoning_then_tool_call.sse");
const TOOL_CALL_WITH_ID: &str = include_str!("../../../../testdata/google/tool_call_with_id.sse");
const CACHED_USAGE: &str = include_str!("../../../../testdata/google/cached_usage.sse");
const CODE_EXECUTION: &str = include_str!("../../../../testdata/google/code_execution.sse");
const IMAGE_USAGE: &str = include_str!("../../../../testdata/google/image_usage.sse");
const PARTIAL_ARGS: &str = include_str!("../../../../testdata/google/partial_args.sse");
const PARTIAL_ARGS_NO_ARGS: &str =
    include_str!("../../../../testdata/google/partial_args_no_args.sse");
const PARTIAL_ARGS_ARRAY: &str = include_str!("../../../../testdata/google/partial_args_array.sse");
// A unary reply in one frame, and replies written from recorded frames; see the README next to them.
const MAX_TOKENS: &str = include_str!("../../../../testdata/google/max_tokens.sse");
const EMPTY: &str = include_str!("../../../../testdata/google/empty.sse");
const BLOCKED_PROMPT: &str = include_str!("../../../../testdata/google/blocked_prompt.sse");
const SAFETY_FINISH: &str = include_str!("../../../../testdata/google/safety_finish.sse");
const MALFORMED_CALL: &str =
    include_str!("../../../../testdata/google/malformed_function_call.sse");
const ERROR_MIDSTREAM: &str = include_str!("../../../../testdata/google/error_midstream.sse");

/// The replies that end in a complete response, for the properties that need one.
const COMPLETED: [&str; 15] = [
    TEXT,
    PARALLEL_TOOL_CALLS,
    REASONING_THEN_TOOL_CALL,
    TOOL_CALL_WITH_ID,
    CACHED_USAGE,
    CODE_EXECUTION,
    IMAGE_USAGE,
    PARTIAL_ARGS,
    PARTIAL_ARGS_NO_ARGS,
    PARTIAL_ARGS_ARRAY,
    MAX_TOKENS,
    EMPTY,
    BLOCKED_PROMPT,
    SAFETY_FINISH,
    MALFORMED_CALL,
];
/// Every reply, for the properties that must hold for all of them.
const BODIES: [&str; 16] = [
    TEXT,
    PARALLEL_TOOL_CALLS,
    REASONING_THEN_TOOL_CALL,
    TOOL_CALL_WITH_ID,
    CACHED_USAGE,
    CODE_EXECUTION,
    IMAGE_USAGE,
    PARTIAL_ARGS,
    PARTIAL_ARGS_NO_ARGS,
    PARTIAL_ARGS_ARRAY,
    MAX_TOKENS,
    EMPTY,
    BLOCKED_PROMPT,
    SAFETY_FINISH,
    MALFORMED_CALL,
    ERROR_MIDSTREAM,
];

// Recorded requests, for what a conversation must come back as.
const RECORDED_ROUND_TRIP: &str =
    include_str!("../../../../testdata/google/recorded_request_tool_round_trip.json");
const RECORDED_FAILED_RESULT: &str =
    include_str!("../../../../testdata/google/recorded_request_failed_result.json");
const RECORDED_IMAGE_RESULT: &str =
    include_str!("../../../../testdata/google/recorded_request_image_result.json");
const RECORDED_MULTIMODAL: &str =
    include_str!("../../../../testdata/google/recorded_request_multimodal.json");
const RECORDED_CROSS_PROVIDER: &str =
    include_str!("../../../../testdata/google/recorded_request_cross_provider.json");
const RECORDED_STRUCTURED_OUTPUT: &str =
    include_str!("../../../../testdata/google/recorded_request_structured_output.json");
const RECORDED_CACHED_CONTENT: &str =
    include_str!("../../../../testdata/google/recorded_request_cached_content.json");

/// Decodes a body delivered in network chunks.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (decoder, mut out) = chunks.iter().fold(
        (GeminiDecoder::new(&Quirks::google()), Vec::new()),
        |(decoder, mut out), chunk| {
            let (decoder, events) = decoder.feed(chunk);
            out.extend(events);
            (decoder, out)
        },
    );
    out.extend(decoder.finish());
    out
}

/// What a whole body decodes to.
fn replay(body: &[u8]) -> (Vec<StreamEvent>, Option<Error>) {
    let mut events = Vec::new();
    let mut error = None;
    for item in decode(&[body]) {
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

/// A body that ends in a complete response: checked against the ordering rules and folded.
fn complete(body: &str) -> Accumulator {
    let (events, error) = replay(body.as_bytes());
    assert!(error.is_none(), "{error:?}");
    check_order(&events).unwrap();
    fold(&events)
}

/// The content blocks of a folded reply.
fn blocks(reply: &Message) -> &[Content] {
    &reply.content
}

/// The text of a folded reply.
fn reply_text(acc: &Accumulator) -> String {
    acc.message().text()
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

/// The last usage of a folded reply.
fn usage(acc: &Accumulator) -> Usage {
    acc.usage().clone()
}

/// The event stream as one short line per event, for snapshots that stay readable.
fn shape(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| match event {
            StreamEvent::Start { meta } => {
                format!("Start({:?}, {:?})", meta.model, meta.response_id)
            }
            StreamEvent::TextDelta { index, text } => format!("Text({index}) {text:?}"),
            StreamEvent::ReasoningDelta { index, text } => format!("Reasoning({index}) {text:?}"),
            StreamEvent::ToolCallStart {
                index,
                id,
                name,
                executor,
            } => format!("Call({index}, {}, {name}, {executor:?})", id.as_str()),
            StreamEvent::ToolCallDelta { index, json } => format!("Args({index}) {json}"),
            StreamEvent::ToolCallEnd { index } => format!("CallEnd({index})"),
            StreamEvent::BlockDone { index, content } => match content {
                Content::Text(t) => {
                    format!("Done({index}, Text, {} chars)", t.text.chars().count())
                }
                Content::Reasoning(r) => format!(
                    "Done({index}, Reasoning, {} chars, signature {:?})",
                    r.text.chars().count(),
                    r.signature.as_deref().map(|s| s.get(..12).unwrap_or(s))
                ),
                Content::ToolCall(c) => format!(
                    "Done({index}, ToolCall, {}, {}, {}, {:?})",
                    c.id.as_str(),
                    c.name,
                    c.args,
                    c.executor
                ),
                other => format!("Done({index}, {other:?})"),
            },
            StreamEvent::Warning(w) => format!("Warning({:?}) {}", w.setting, w.message),
            StreamEvent::Usage(u) => format!(
                "Usage(in {}, cache {}, out {}, reasoning {})",
                u.input, u.cache_read, u.output, u.reasoning
            ),
            StreamEvent::Stop { reason, state } => format!(
                "Stop({reason:?}, state {})",
                state
                    .as_ref()
                    .map(|state| state.data.to_string())
                    .unwrap_or_default()
            ),
            StreamEvent::Unknown(unknown) => format!("Unknown({})", unknown.kind),
            StreamEvent::Transport(t) => format!("Transport({})", t.status),
        })
        .collect()
}

/// The text blocks the recorded frames hold, read straight from the JSON to compare the
/// pipeline's answer with: a run of text parts that no other part interrupts.
fn recorded_text_blocks(body: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut text = String::new();
    for part in parts(body) {
        let is_text = part["thought"] != true && part.get("text").is_some_and(Json::is_string);
        if is_text {
            text.push_str(part["text"].as_str().unwrap_or_default());
        } else if !text.is_empty() {
            blocks.push(std::mem::take(&mut text));
        }
    }
    if !text.is_empty() {
        blocks.push(text);
    }
    blocks
}

/// The parts of every recorded frame, of the candidate that is read.
fn parts(body: &str) -> impl Iterator<Item = Json> + '_ {
    frames(body).into_iter().flat_map(|chunk| {
        chunk["candidates"][0]["content"]["parts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    })
}

/// The text blocks of a folded reply.
fn answer_texts(acc: &Accumulator) -> Vec<String> {
    acc.message()
        .content
        .iter()
        .filter_map(|content| match content {
            Content::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

/// The data frames of a body, as JSON. A frame is what follows a `data:` line, whichever line
/// ending the file was checked out with.
fn frames(body: &str) -> Vec<Json> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| serde_json::from_str(data).expect("the frames are JSON"))
        .collect()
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

// ---- Replies ----

#[test]
fn text() {
    let acc = complete(TEXT);
    let reply = acc.message();
    assert!(reply_text(&acc).starts_with("Rust originated as a personal project"));
    assert_eq!(blocks(&reply).len(), 1);
    assert!(reply_text(&acc).len() > 500);
    assert_eq!(answer_texts(&acc), recorded_text_blocks(TEXT));
    // Thoughts are output; the prompt is small and nothing was cached.
    assert_eq!(usage(&acc), Usage::new(23, 516).with_reasoning(136));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    let meta = reply.meta.clone();
    assert_eq!(meta.provider.as_deref(), Some(PROVIDER));
    assert_eq!(meta.model.as_deref(), Some("gemini-2.5-flash"));
    assert_eq!(meta.response_id.as_deref(), Some("m3izarKfMouUmtkP9ezVmAU"));
    assert_eq!(meta.state, None);
    insta::assert_debug_snapshot!(shape(&replay(TEXT.as_bytes()).0));
}

#[test]
fn every_recorded_answer_is_the_text_of_its_frames() {
    for body in [TEXT, CODE_EXECUTION, IMAGE_USAGE, MAX_TOKENS] {
        assert_eq!(
            answer_texts(&complete(body)),
            recorded_text_blocks(body),
            "{}",
            shape(&replay(body.as_bytes()).0)[0]
        );
    }
}

#[test]
fn parallel_tool_calls_without_arguments() {
    let acc = complete(PARALLEL_TOOL_CALLS);
    assert_eq!(
        calls(&acc),
        [
            ("call:0".into(), "lookup_harbor_label".into(), json!({})),
            ("call:1".into(), "lookup_orchard_label".into(), json!({}))
        ]
    );
    assert_eq!(usage(&acc), Usage::new(170, 26));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(shape(&replay(PARALLEL_TOOL_CALLS.as_bytes()).0));
}

#[test]
fn reasoning_then_a_tool_call() {
    let acc = complete(REASONING_THEN_TOOL_CALL);
    let reply = acc.message();
    let [Content::Reasoning(thought), _] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    // Two thought parts, one block.
    assert!(
        thought
            .text
            .starts_with("**Initiating Record Lookup**\n\nI'm now tasked with"),
        "{}",
        thought.text
    );
    assert!(thought.text.contains("**Beginning Alpha Processing**"));
    // Gemini 2.5 signs its calls, not its thoughts.
    assert_eq!(thought.signature, None);
    assert_eq!(
        calls(&acc),
        [(
            "call:1".into(),
            "lookup_record".into(),
            json!({ "record": "alpha" })
        )]
    );
    assert_eq!(usage(&acc), Usage::new(159, 99).with_reasoning(86));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    // The call's signature has no field in the spec; it is kept as it came.
    let kept: Vec<&Json> = acc
        .unknown_events()
        .iter()
        .map(|unknown| &unknown.raw["thoughtSignature"])
        .collect();
    assert_eq!(kept.len(), 1);
    assert!(
        kept[0]
            .as_str()
            .is_some_and(|s| s.starts_with("CiQBaRR9Ew"))
    );
    insta::assert_debug_snapshot!(shape(&replay(REASONING_THEN_TOOL_CALL.as_bytes()).0));
}

#[test]
fn a_call_the_model_gave_an_id() {
    let acc = complete(TOOL_CALL_WITH_ID);
    let calls = calls(&acc);
    let [(id, name, args)] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    assert_eq!(id, "call_922115");
    assert_eq!(name, "lookup");
    assert!(
        args["q"]
            .as_str()
            .is_some_and(|q| q.starts_with("The bustling harb")),
        "{args}"
    );
    assert_eq!(usage(&acc), Usage::new(56, 59));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(shape(&replay(TOOL_CALL_WITH_ID.as_bytes()).0));
}

#[test]
fn usage_with_cache_reads() {
    let acc = complete(CACHED_USAGE);
    let usage = usage(&acc);
    // `promptTokenCount` includes what was read from the cache; the spec's input does not.
    assert_eq!(
        (usage.input, usage.cache_read, usage.cache_write),
        (9, 1497, 0)
    );
    assert_eq!(usage.total_input(), 1506);
    assert_eq!(usage.output, 20);
    assert_eq!(usage.cost, None);
    assert_eq!(
        acc.message().meta.model.as_deref(),
        Some("gemini-3.8-flash")
    );
}

#[test]
fn the_usage_of_every_recorded_reply_matches_its_last_frame() {
    for body in COMPLETED {
        let Some(last) = frames(body)
            .into_iter()
            .filter_map(|chunk| chunk.get("usageMetadata").cloned())
            .next_back()
        else {
            continue;
        };
        let count = |key: &str| last[key].as_u64().unwrap_or(0);
        let prompt = count("promptTokenCount") + count("toolUsePromptTokenCount");
        let expected = Usage::new(
            prompt - count("cachedContentTokenCount"),
            count("candidatesTokenCount") + count("thoughtsTokenCount"),
        )
        .with_cache(count("cachedContentTokenCount"), 0)
        .with_reasoning(count("thoughtsTokenCount"));
        assert_eq!(
            usage(&complete(body)),
            expected,
            "{}",
            &body[..40.min(body.len())]
        );
    }
}

#[test]
fn a_tool_the_provider_ran_is_kept_whole() {
    let acc = complete(CODE_EXECUTION);
    let reply = acc.message();
    let kinds: Vec<String> = blocks(&reply)
        .iter()
        .map(|content| match content {
            Content::Text(_) => "text".to_owned(),
            Content::Reasoning(_) => "reasoning".to_owned(),
            Content::Unknown(unknown) => unknown.kind.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "reasoning",
            "text",
            "executableCode",
            "codeExecutionResult",
            "text"
        ]
    );
    // The tokens of the code the model ran are part of the prompt.
    assert_eq!(usage(&acc), Usage::new(643, 592).with_reasoning(315));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    assert_eq!(calls(&acc), []);
    let unknowns: Vec<&Json> = acc
        .unknown_events()
        .iter()
        .map(|unknown| &unknown.raw)
        .collect();
    assert!(unknowns.is_empty(), "{unknowns:?}");
    insta::assert_debug_snapshot!(shape(&replay(CODE_EXECUTION.as_bytes()).0));
}

#[test]
fn the_signature_of_an_answer_is_kept_as_an_event() {
    let acc = complete(IMAGE_USAGE);
    assert_eq!(
        reply_text(&acc),
        "The dominant non-background color is red."
    );
    assert_eq!(usage(&acc), Usage::new(1115, 62).with_reasoning(53));
    assert_eq!(acc.unknown_events().len(), 1);
    assert_eq!(acc.unknown_events()[0].kind, "thoughtSignature");
    assert_eq!(acc.unknown_events()[0].provider.as_deref(), Some(PROVIDER));
}

#[test]
fn arguments_that_stream_as_json_paths() {
    // vercel-ai `google-stream-tool-call-arguments.chunks.txt`: two calls in a row, each a string
    // in pieces and then the empty part that ends it.
    let acc = complete(PARTIAL_ARGS);
    assert_eq!(
        calls(&acc),
        [
            (
                "call:0".into(),
                "getWeather".into(),
                json!({ "location": "Boston" })
            ),
            (
                "call:1".into(),
                "getWeather".into(),
                json!({ "location": "San Francisco" })
            )
        ]
    );
    assert_eq!(usage(&acc), Usage::new(26, 155).with_reasoning(132));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(
        "partial_arguments",
        shape(&replay(PARTIAL_ARGS.as_bytes()).0)
    );

    // `google-stream-no-args-tool-call.chunks.txt`: a call without arguments beside a streamed one.
    let acc = complete(PARTIAL_ARGS_NO_ARGS);
    assert_eq!(
        calls(&acc),
        [
            ("call:1".into(), "read_theme".into(), json!({})),
            ("call:2".into(), "read_screen".into(), json!({ "id": "A" })),
            ("call:3".into(), "read_screen".into(), json!({ "id": "B" })),
            ("call:4".into(), "read_screen".into(), json!({ "id": "C" }))
        ]
    );

    // `google-stream-tool-call-array-arguments-missing-terminal-function-call.chunks.txt`: an
    // array of objects, and no empty part at the end: the body ending closes the call.
    let acc = complete(PARTIAL_ARGS_ARRAY);
    assert_eq!(
        calls(&acc),
        [(
            "call:0".into(),
            "writeItems".into(),
            json!({ "operations": [
                { "action": "add", "description": "Fresh red apple", "itemid": "apple_001", "price": 0.5 },
                { "action": "add", "description": "Ripe yellow banana", "itemid": "banana_001", "price": 0.3 }
            ] })
        )]
    );
    insta::assert_debug_snapshot!(
        "partial_arguments_array",
        shape(&replay(PARTIAL_ARGS_ARRAY.as_bytes()).0)
    );
}

#[test]
fn the_token_limit() {
    let acc = complete(MAX_TOKENS);
    assert_eq!(acc.stop_reason(), Some(&StopReason::MaxTokens));
    assert!(
        reply_text(&acc).starts_with("Order C-13 was refunded on May 1, 2026."),
        "{}",
        reply_text(&acc)
    );
    assert_eq!(usage(&acc).input, 11182 - 8994);
    assert_eq!(usage(&acc).cache_read, 8994);
    assert_eq!(usage(&acc).output, 29 + 767);
}

#[test]
fn an_empty_reply() {
    let acc = complete(EMPTY);
    assert_eq!(acc.message().content, []);
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_debug_snapshot!(shape(&replay(EMPTY.as_bytes()).0));
}

#[test]
fn the_content_filter() {
    // The prompt was blocked before anything ran.
    let acc = complete(BLOCKED_PROMPT);
    assert_eq!(acc.message().content, []);
    assert_eq!(acc.stop_reason(), Some(&StopReason::ContentFilter));
    assert_eq!(acc.unknown_events()[0].kind, "promptFeedback");
    // The model stopped on safety grounds after it began.
    let acc = complete(SAFETY_FINISH);
    assert_eq!(acc.message().content, []);
    assert_eq!(acc.stop_reason(), Some(&StopReason::ContentFilter));
}

#[test]
fn a_malformed_call_keeps_its_reason_and_the_call() {
    let acc = complete(MALFORMED_CALL);
    assert_eq!(
        acc.stop_reason(),
        Some(&StopReason::Unknown("MALFORMED_FUNCTION_CALL".into()))
    );
    assert_eq!(calls(&acc).len(), 1);
}

#[test]
fn an_error_inside_a_stream_fails_it_once_and_keeps_what_arrived() {
    let (events, error) = replay(ERROR_MIDSTREAM.as_bytes());
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(
        error.to_string(),
        "you exceeded your current quota, please check your plan (provider: google)"
    );
    // The recorded body says how long to wait.
    assert_eq!(
        error.retry_after(),
        Some(std::time::Duration::from_millis(34_400))
    );
    let acc = fold(&events);
    assert_eq!(answer_texts(&acc), recorded_text_blocks(ERROR_MIDSTREAM));
    assert_eq!(
        blocks(&acc.message()),
        [Content::text(
            recorded_text_blocks(ERROR_MIDSTREAM)[0].clone()
        )]
    );
    assert_eq!(acc.stop_reason(), None);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, StreamEvent::Stop { .. }))
            .count(),
        0
    );
    insta::assert_debug_snapshot!(shape(&events));
}

#[test]
fn a_malformed_chunk_fails_the_stream_as_a_decode_error() {
    // Not at the end of a body, so it was not cut: the provider sent something that is not a chunk.
    let (events, error) = replay(b"data: {not json\n\ndata: {}\n\n");
    assert!(events.is_empty(), "{events:?}");
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::Decode);
    assert!(
        error.to_string().starts_with("invalid stream chunk"),
        "{error}"
    );
}

#[test]
fn the_last_finish_reason_wins() {
    // The stream has no final frame: what comes before the body ends is the reply.
    let late = format!("{TEXT}data: {{\"candidates\":[{{\"finishReason\":\"MAX_TOKENS\"}}]}}\n\n");
    let acc = complete(&late);
    assert_eq!(acc.stop_reason(), Some(&StopReason::MaxTokens));
    assert_eq!(answer_texts(&acc), recorded_text_blocks(TEXT));
}

#[test]
fn every_reply_names_its_provider_once() {
    for body in BODIES {
        let (events, _) = replay(body.as_bytes());
        let Some(StreamEvent::Start { meta }) = events.first() else {
            panic!("no Start in {body}")
        };
        assert_eq!(meta.provider.as_deref(), Some(PROVIDER));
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
fn the_frames_of_a_recording_are_read_with_either_line_ending() {
    for body in BODIES {
        let crlf = body.replace("\r\n", "\n").replace('\n', "\r\n");
        assert_eq!(
            format!("{:?}", frames(&crlf)),
            format!("{:?}", frames(body)),
            "{}",
            &body[..40.min(body.len())]
        );
    }
}

#[test]
fn windows_line_endings_decode_the_same() {
    for body in BODIES {
        // The recordings themselves may be checked out with either ending.
        let lf = body.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(
            format!("{:?}", replay(crlf.as_bytes())),
            format!("{:?}", replay(lf.as_bytes())),
            "{}",
            lf.lines().next().unwrap_or_default()
        );
    }
}

#[test]
fn every_cut_decodes_the_same() {
    for body in BODIES {
        let bytes = body.as_bytes();
        let expected = format!("{:?}", decode(&[bytes]));
        for at in cuts(bytes) {
            assert_eq!(
                format!("{:?}", decode(&[&bytes[..at], &bytes[at..]])),
                expected,
                "cut at {at}"
            );
        }
    }
}

#[test]
fn stopping_at_any_point_leaves_a_prefix_of_the_reply() {
    for body in BODIES {
        let bytes = body.as_bytes();
        let (whole, whole_error) = replay(bytes);
        for at in cuts(bytes) {
            let (events, error) = replay(&bytes[..at]);
            assert!(whole.starts_with(&events), "stopped at {at}");
            // A cut is a network failure; the reply's own error is reported once it is reached.
            match (&error, &whole_error) {
                (None, None) => {}
                (Some(err), Some(expected)) if err.kind() == expected.kind() => {}
                (Some(err), _) => {
                    assert_eq!(err.kind(), ErrorKind::Network, "stopped at {at}: {err}");
                    assert_eq!(err.provider(), Some(PROVIDER));
                }
                (None, Some(_)) => panic!("stopped at {at}: no error where the reply fails"),
            }
            // No reply ends twice: a cut never holds the final `Stop`.
            if error.is_some() {
                assert!(
                    events
                        .iter()
                        .all(|event| !matches!(event, StreamEvent::Stop { .. })),
                    "a cut stream has no Stop: {events:?}"
                );
            }
        }
    }
}

#[test]
fn usage_never_decreases_in_any_prefix_of_any_recording() {
    for body in COMPLETED {
        let bytes = body.as_bytes();
        let mut last = (0, 0);
        for at in cuts(bytes) {
            let (events, _) = replay(&bytes[..at]);
            let usage = fold(&events);
            let now = (usage.usage().total_input(), usage.usage().output);
            assert!(
                now.0 >= last.0 && now.1 >= last.1,
                "prefix {at}: {last:?} → {now:?}"
            );
            last = now;
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Network chunks end anywhere: inside a line, inside a frame, inside a multi-byte character.
    #[test]
    fn network_chunking_does_not_matter(sizes in prop::collection::vec(0usize..3000, 1..12)) {
        for body in BODIES {
            let expected = format!("{:?}", decode(&[body.as_bytes()]));
            let bytes = body.as_bytes();
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let end = (at + sizes[at % sizes.len()]).clamp(at + 1, bytes.len());
                chunks.push(&bytes[at..end]);
                at = end;
            }
            prop_assert_eq!(format!("{:?}", decode(&chunks)), expected);
        }
    }
}

// ---- Requests: what a conversation must come back as ----

/// The conversation a recorded request carries, as this crate holds it. Calls the model sent no
/// id for get the id this module makes, so that the request built from it leaves the id out again.
fn request_from_recorded(recorded: &Json) -> Request {
    let mut req = Request::new(ModelId::parse("google/gemini-3-flash-preview").unwrap());
    let mut config = Map::new();
    for (key, value) in recorded["generationConfig"]
        .as_object()
        .into_iter()
        .flatten()
    {
        match key.as_str() {
            "maxOutputTokens" => {
                req = req.with_max_output_tokens(u32::try_from(value.as_u64().unwrap()).unwrap());
            }
            "temperature" => req = req.with_temperature(value.to_string().parse::<f32>().unwrap()),
            // Structured output has a typed field, which sends the MIME type along.
            "responseJsonSchema" => {
                req = req.with_output_schema(JsonSchema::new(value.clone()));
            }
            "responseMimeType" => {}
            _ => {
                config.insert(key.clone(), value.clone());
            }
        }
    }
    let mut options = Map::new();
    if !config.is_empty() {
        options.insert("generationConfig".into(), Json::Object(config));
    }
    if let Some(cached) = recorded.get("cachedContent") {
        options.insert("cachedContent".into(), cached.clone());
    }
    if !options.is_empty() {
        req = req.with_provider_options(PROVIDER, Json::Object(options));
    }
    for tool in recorded["tools"][0]["functionDeclarations"]
        .as_array()
        .into_iter()
        .flatten()
    {
        req = req.with_tool(ToolSpec::new(
            tool["name"].as_str().unwrap(),
            tool["description"].as_str().unwrap(),
            JsonSchema::new(tool["parametersJsonSchema"].clone()),
        ));
    }
    for (at, part) in recorded["systemInstruction"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let text = part["text"].as_str().unwrap();
        req = if at == 0 {
            req.with_system(text)
        } else {
            req.with_message(Message::system(text))
        };
    }
    // A result the model's call carries no id for is told from the calls by name and order.
    let mut unnamed: Vec<(String, String)> = Vec::new();
    let mut own = 0;
    for content in recorded["contents"].as_array().into_iter().flatten() {
        let model = content["role"] == "model";
        let blocks: Vec<Content> = content["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|part| block(part, &mut unnamed, &mut own))
            .collect();
        let result = blocks
            .iter()
            .any(|block| matches!(block, Content::ToolResult(_)));
        let role = match (model, result) {
            (true, _) => Role::Assistant,
            (false, true) => Role::Tool,
            (false, false) => Role::User,
        };
        req = req.with_message(Message::new(role, blocks));
    }
    req
}

/// One recorded part as the content block this crate makes of it.
fn block(part: &Json, unnamed: &mut Vec<(String, String)>, own: &mut u32) -> Content {
    if let Some(text) = part["text"].as_str() {
        return if part["thought"] == true {
            Content::Reasoning(Reasoning::new(text))
        } else {
            Content::text(text)
        };
    }
    if let Some(call) = part.get("functionCall") {
        let name = call["name"].as_str().unwrap();
        let id = if let Some(id) = call["id"].as_str() {
            id.to_owned()
        } else {
            let id = format!("call:{own}");
            *own += 1;
            id
        };
        unnamed.push((name.to_owned(), id.clone()));
        return Content::ToolCall(ToolCall::new(id, name, call["args"].clone()));
    }
    if let Some(response) = part.get("functionResponse") {
        let name = response["name"].as_str().unwrap();
        let id = response["id"].as_str().map_or_else(
            || {
                let at = unnamed
                    .iter()
                    .position(|(call, _)| call == name)
                    .expect("the call was recorded before its result");
                unnamed.remove(at).1
            },
            str::to_owned,
        );
        let outcome = &response["response"];
        // A tool that answered with a value holds it here as its JSON text.
        let text = match &outcome["result"] {
            Json::String(text) => text.clone(),
            value => value.to_string(),
        };
        let mut content = vec![Content::text(text)];
        for media in response["parts"].as_array().into_iter().flatten() {
            if let Some(data) = media.get("inlineData") {
                content.push(Content::Image(Media::base64(
                    data["mimeType"].as_str().unwrap(),
                    data["data"].as_str().unwrap(),
                )));
            }
        }
        if outcome.get("error").is_some() {
            return Content::ToolResult(ToolResult::error(id, outcome["error"].as_str().unwrap()));
        }
        return Content::ToolResult(ToolResult::new(ToolCallId::new(id), content));
    }
    if let Some(data) = part.get("inlineData") {
        return Content::Image(Media::base64(
            data["mimeType"].as_str().unwrap(),
            data["data"].as_str().unwrap(),
        ));
    }
    panic!("part {part}")
}

/// What this module builds, spelled the way Rig recorded it: the fields Rig sends that mean
/// nothing to the API are added back.
fn as_rig_sent_it(body: &Json) -> Json {
    let mut body = body.clone();
    let in_parts = |parts: &mut Vec<Json>| {
        for part in parts {
            part.as_object_mut()
                .expect("a part is an object")
                .entry("thought")
                .or_insert(json!(false));
        }
    };
    for content in body["contents"].as_array_mut().into_iter().flatten() {
        in_parts(
            content["parts"]
                .as_array_mut()
                .expect("the parts are an array"),
        );
    }
    if let Some(system) = body["systemInstruction"].as_object_mut() {
        system.insert("role".into(), json!("model"));
        if let Some(Json::Array(parts)) = system.get_mut("parts") {
            in_parts(parts);
        }
    }
    let fields = body.as_object_mut().expect("the body is an object");
    for key in ["safetySettings", "toolConfig"] {
        fields.entry(key).or_insert(json!(null));
    }
    for tool in body["tools"].as_array_mut().into_iter().flatten() {
        tool.as_object_mut()
            .expect("a tool is an object")
            .entry("codeExecution")
            .or_insert(json!(null));
    }
    body
}

/// The recorded request without what the spec cannot carry: the signature of a call.
fn without_call_signatures(recorded: &Json) -> Json {
    let mut recorded = recorded.clone();
    for content in recorded["contents"].as_array_mut().into_iter().flatten() {
        for part in content["parts"].as_array_mut().into_iter().flatten() {
            if part.get("functionCall").is_some() {
                part.as_object_mut()
                    .expect("a part is an object")
                    .remove("thoughtSignature");
            }
        }
    }
    recorded
}

fn recorded_requests() -> Vec<(&'static str, Json)> {
    [
        ("recorded_request_tool_round_trip.json", RECORDED_ROUND_TRIP),
        (
            "recorded_request_failed_result.json",
            RECORDED_FAILED_RESULT,
        ),
        ("recorded_request_image_result.json", RECORDED_IMAGE_RESULT),
        ("recorded_request_multimodal.json", RECORDED_MULTIMODAL),
        (
            "recorded_request_cross_provider.json",
            RECORDED_CROSS_PROVIDER,
        ),
        (
            "recorded_request_structured_output.json",
            RECORDED_STRUCTURED_OUTPUT,
        ),
        (
            "recorded_request_cached_content.json",
            RECORDED_CACHED_CONTENT,
        ),
    ]
    .into_iter()
    .map(|(name, body)| (name, serde_json::from_str(body).unwrap()))
    .collect()
}

/// The recorded request without what the spec cannot carry: the signature of a call, and the
/// shape of a tool that answered with a value rather than text.
fn as_this_crate_holds_it(recorded: &Json) -> Json {
    let mut recorded = without_call_signatures(recorded);
    for content in recorded["contents"].as_array_mut().into_iter().flatten() {
        for part in content["parts"].as_array_mut().into_iter().flatten() {
            let Some(Json::Object(result)) = part
                .get_mut("functionResponse")
                .and_then(|response| response.get_mut("response"))
            else {
                continue;
            };
            if let Some(value @ (Json::Object(_) | Json::Array(_))) = result.get_mut("result") {
                *value = Json::String(value.to_string());
            }
        }
    }
    recorded
}

#[test]
fn recorded_requests_are_rebuilt_as_rig_sent_them() {
    for (name, recorded) in recorded_requests() {
        let req = request_from_recorded(&recorded);
        let built = request_body(&req, &Quirks::google()).unwrap();
        let expected = as_rig_sent_it(&as_this_crate_holds_it(&recorded));
        assert_eq!(
            as_rig_sent_it(&built),
            expected,
            "{name}\nOURS {}\nRIG {}",
            serde_json::to_string_pretty(&as_rig_sent_it(&built)).unwrap(),
            serde_json::to_string_pretty(&expected).unwrap()
        );
    }
}

#[test]
fn a_conversation_captured_from_another_provider_keeps_its_call_id() {
    let recorded: Json = serde_json::from_str(RECORDED_CROSS_PROVIDER).unwrap();
    let built = request_body(&request_from_recorded(&recorded), &Quirks::google()).unwrap();
    let contents = built["contents"].as_array().unwrap();
    // Messages with the same role stay apart, as they were sent.
    assert_eq!(
        contents
            .iter()
            .map(|content| content["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "model", "user", "user", "model", "user"]
    );
    assert_eq!(built["systemInstruction"], Json::Null);
    assert_eq!(
        contents[1]["parts"][2]["functionCall"]["id"],
        "toolu_01Ff8SvRFsSFtzWxi9QsBM4W"
    );
    assert_eq!(
        contents[2]["parts"][0]["functionResponse"]["id"],
        "toolu_01Ff8SvRFsSFtzWxi9QsBM4W"
    );
    // Rig's own marker for a call without a signature is not sent.
    assert_eq!(
        contents[1]["parts"][2]["functionCall"]["thoughtSignature"],
        Json::Null
    );
}

#[test]
fn a_failed_tool_result_and_one_with_an_image() {
    let recorded: Json = serde_json::from_str(RECORDED_FAILED_RESULT).unwrap();
    let built = request_body(&request_from_recorded(&recorded), &Quirks::google()).unwrap();
    assert_eq!(
        built["contents"][2]["parts"][0],
        json!({ "functionResponse": { "id": "call_1370204", "name": "add", "response": { "error": "the adder is broken" } } })
    );

    let recorded: Json = serde_json::from_str(RECORDED_IMAGE_RESULT).unwrap();
    let built = request_body(&request_from_recorded(&recorded), &Quirks::google()).unwrap();
    let result = &built["contents"][2]["parts"][0]["functionResponse"];
    assert_eq!(result["name"], "reference_snapshot");
    assert!(
        result["response"]["result"]
            .as_str()
            .is_some_and(|t| t.len() > 10)
    );
    assert_eq!(result["parts"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["parts"][0]["inlineData"]["mimeType"], "image/png");
    // Parallel calls keep their ids, so each result names its own.
    assert_eq!(
        built["contents"][1]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part["functionCall"]["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["call_1058684", "call_1058685", "call_1058686"]
    );
}

#[test]
fn the_reply_of_a_recording_becomes_the_request_sent_after_it() {
    // The reply Rig recorded, through the pipeline, and the request it sent next.
    let recorded: Json = serde_json::from_str(RECORDED_ROUND_TRIP).unwrap();
    let mut req = request_from_recorded(&recorded);
    // Only what was sent before the reply: the first message, with the system prompt and the tools.
    req.messages.truncate(1);
    let acc = complete(REASONING_THEN_TOOL_CALL);
    req = req
        .with_message(acc.message().clone())
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                "call:1",
                "record alpha: code alpha-code-7431",
            ))],
        ));
    let built = request_body(&req, &Quirks::google()).unwrap();
    assert_eq!(
        as_rig_sent_it(&built),
        as_rig_sent_it(&without_call_signatures(&recorded))
    );
}
