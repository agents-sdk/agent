//! Recorded bodies through the Gemini and the Messages cores with the Vertex AI quirks: SSE
//! decoding → event mapping → normalization → accumulation, for replies and for the requests they
//! become. Every body is also replayed split at random byte positions and at single byte
//! positions, stopped at each of them, and with Windows line endings.

use proptest::prelude::*;
use serde_json::json;

use super::{PROVIDER, claude_body, claude_quirks, gemini_quirks, status_error};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::ai::protocols::anthropic::{self, MessagesDecoder};
use crate::ai::protocols::google::{self, GeminiDecoder};
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, JsonSchema, Message, ModelId, ProviderState,
    Request, Role, StopReason, StreamEvent, ToolCall, ToolResult, ToolSpec, Unknown, Usage,
};

// Recorded on Vertex AI, as the service sent it.
const VERTEX_PARTIAL_ARGS: &str =
    include_str!("../../../../testdata/google_vertex/vertex_partial_args_nested.sse");

// The Gemini core's recordings: the chunks are the same wire format on Vertex AI.
const G_TEXT: &str = include_str!("../../../../testdata/google/text.sse");
const G_PARALLEL_TOOL_CALLS: &str =
    include_str!("../../../../testdata/google/parallel_tool_calls.sse");
const G_REASONING_THEN_TOOL_CALL: &str =
    include_str!("../../../../testdata/google/reasoning_then_tool_call.sse");
const G_TOOL_CALL_WITH_ID: &str = include_str!("../../../../testdata/google/tool_call_with_id.sse");
const G_CACHED_USAGE: &str = include_str!("../../../../testdata/google/cached_usage.sse");
const G_CODE_EXECUTION: &str = include_str!("../../../../testdata/google/code_execution.sse");
const G_IMAGE_USAGE: &str = include_str!("../../../../testdata/google/image_usage.sse");
const G_PARTIAL_ARGS: &str = include_str!("../../../../testdata/google/partial_args.sse");
const G_PARTIAL_ARGS_NO_ARGS: &str =
    include_str!("../../../../testdata/google/partial_args_no_args.sse");
const G_PARTIAL_ARGS_ARRAY: &str =
    include_str!("../../../../testdata/google/partial_args_array.sse");
const G_MAX_TOKENS: &str = include_str!("../../../../testdata/google/max_tokens.sse");
const G_EMPTY: &str = include_str!("../../../../testdata/google/empty.sse");
const G_BLOCKED_PROMPT: &str = include_str!("../../../../testdata/google/blocked_prompt.sse");
const G_SAFETY_FINISH: &str = include_str!("../../../../testdata/google/safety_finish.sse");
const G_MALFORMED_CALL: &str =
    include_str!("../../../../testdata/google/malformed_function_call.sse");
const G_ERROR_MIDSTREAM: &str = include_str!("../../../../testdata/google/error_midstream.sse");

// The Messages core's recordings: the events are the same wire format on Vertex AI.
const A_TEXT: &str = include_str!("../../../../testdata/anthropic/text.sse");
const A_TOOL_CALL: &str = include_str!("../../../../testdata/anthropic/tool_call.sse");
const A_PARALLEL_TOOL_CALLS: &str =
    include_str!("../../../../testdata/anthropic/parallel_tool_calls.sse");
const A_THINKING: &str = include_str!("../../../../testdata/anthropic/thinking.sse");
const A_REDACTED_THINKING: &str =
    include_str!("../../../../testdata/anthropic/redacted_thinking.sse");
const A_TOOL_CALL_CUT: &str =
    include_str!("../../../../testdata/anthropic/tool_call_cut_by_max_tokens.sse");
const A_MAX_TOKENS: &str = include_str!("../../../../testdata/anthropic/max_tokens.sse");
const A_STOP_SEQUENCE: &str = include_str!("../../../../testdata/anthropic/stop_sequence.sse");
const A_CITATIONS: &str = include_str!("../../../../testdata/anthropic/citations.sse");
const A_GATEWAY: &str = include_str!("../../../../testdata/anthropic/gateway_null_usage.sse");
const A_SERVER_TOOLS: &str = include_str!("../../../../testdata/anthropic/server_tools.sse");
const A_SERVER_TOOL_WHOLE_INPUT: &str =
    include_str!("../../../../testdata/anthropic/server_tool_whole_input.sse");
const A_DEFERRED_TOOL_INPUT: &str =
    include_str!("../../../../testdata/anthropic/deferred_tool_input.sse");
const A_REFUSAL: &str = include_str!("../../../../testdata/anthropic/refusal.sse");
const A_FALLBACK: &str = include_str!("../../../../testdata/anthropic/fallback_block.sse");
const A_ERROR_MIDSTREAM: &str = include_str!("../../../../testdata/anthropic/error_midstream.sse");
const A_CUT_OFF: &str = include_str!("../../../../testdata/anthropic/cut_off.sse");
const A_UNKNOWN_EVENTS: &str = include_str!("../../../../testdata/anthropic/unknown_events.sse");

// Recorded error bodies, in Google's envelope: what a failed request on Vertex AI looks like.
const G_ERROR_NOT_FOUND: &str = include_str!("../../../../testdata/google/error_not_found.json");
const G_ERROR_API_KEY: &str = include_str!("../../../../testdata/google/error_api_key.json");

/// Which core decodes a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wire {
    Gemini,
    Messages,
}

/// Every reply with the core that decodes it. Two of them fail while they stream, and one is cut off.
const BODIES: [(&str, Wire); 35] = [
    (VERTEX_PARTIAL_ARGS, Wire::Gemini),
    (G_TEXT, Wire::Gemini),
    (G_PARALLEL_TOOL_CALLS, Wire::Gemini),
    (G_REASONING_THEN_TOOL_CALL, Wire::Gemini),
    (G_TOOL_CALL_WITH_ID, Wire::Gemini),
    (G_CACHED_USAGE, Wire::Gemini),
    (G_CODE_EXECUTION, Wire::Gemini),
    (G_IMAGE_USAGE, Wire::Gemini),
    (G_PARTIAL_ARGS, Wire::Gemini),
    (G_PARTIAL_ARGS_NO_ARGS, Wire::Gemini),
    (G_PARTIAL_ARGS_ARRAY, Wire::Gemini),
    (G_MAX_TOKENS, Wire::Gemini),
    (G_EMPTY, Wire::Gemini),
    (G_BLOCKED_PROMPT, Wire::Gemini),
    (G_SAFETY_FINISH, Wire::Gemini),
    (G_MALFORMED_CALL, Wire::Gemini),
    (G_ERROR_MIDSTREAM, Wire::Gemini),
    (A_TEXT, Wire::Messages),
    (A_TOOL_CALL, Wire::Messages),
    (A_PARALLEL_TOOL_CALLS, Wire::Messages),
    (A_THINKING, Wire::Messages),
    (A_REDACTED_THINKING, Wire::Messages),
    (A_TOOL_CALL_CUT, Wire::Messages),
    (A_MAX_TOKENS, Wire::Messages),
    (A_STOP_SEQUENCE, Wire::Messages),
    (A_CITATIONS, Wire::Messages),
    (A_GATEWAY, Wire::Messages),
    (A_SERVER_TOOLS, Wire::Messages),
    (A_SERVER_TOOL_WHOLE_INPUT, Wire::Messages),
    (A_DEFERRED_TOOL_INPUT, Wire::Messages),
    (A_REFUSAL, Wire::Messages),
    (A_FALLBACK, Wire::Messages),
    (A_ERROR_MIDSTREAM, Wire::Messages),
    (A_CUT_OFF, Wire::Messages),
    (A_UNKNOWN_EVENTS, Wire::Messages),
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

/// Decodes a body as Vertex AI sends it: through its core, under its name.
fn decode(wire: Wire, chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    match wire {
        Wire::Gemini => decode_with!(GeminiDecoder::new(&gemini_quirks()), chunks),
        Wire::Messages => decode_with!(MessagesDecoder::new(&claude_quirks()), chunks),
    }
}

/// The same body through the same core, under the maker's own name.
fn as_the_maker(wire: Wire, chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    match wire {
        Wire::Gemini => decode_with!(GeminiDecoder::new(&google::Quirks::google()), chunks),
        Wire::Messages => decode_with!(
            MessagesDecoder::new(&anthropic::Quirks::anthropic()),
            chunks
        ),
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

/// The data frames of a body, as JSON. A frame is what follows a `data:` line.
fn frames(body: &str) -> Vec<Json> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| serde_json::from_str(data).expect("the frames are JSON"))
        .collect()
}

/// The usage of a Gemini chunk in the spec's accounting, read straight from the JSON: input
/// without what was read from the cache, output with the reasoning.
fn usage_of(chunk: &Json) -> Usage {
    let count = |key: &str| chunk["usageMetadata"][key].as_u64().unwrap_or(0);
    let cached = count("cachedContentTokenCount");
    let thoughts = count("thoughtsTokenCount");
    Usage::new(
        count("promptTokenCount") + count("toolUsePromptTokenCount") - cached,
        count("candidatesTokenCount") + thoughts,
    )
    .with_cache(cached, 0)
    .with_reasoning(thoughts)
}

/// The arguments the recorded chunks stream as `partialArgs`, put together here from their JSON
/// paths without the decoder: a string arrives in pieces, and each piece is added to what is there.
fn assembled(body: &str) -> Json {
    let mut args = Json::Null;
    for chunk in frames(body) {
        for part in chunk["candidates"][0]["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
        {
            for entry in part["functionCall"]["partialArgs"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let value = ["stringValue", "numberValue", "boolValue"]
                    .iter()
                    .find_map(|key| entry.get(*key))
                    .unwrap_or(&Json::Null);
                put(
                    &mut args,
                    entry["jsonPath"].as_str().unwrap_or_default(),
                    value,
                );
            }
        }
    }
    args
}

/// Sets the value at a JSON path such as `$.recipe.ingredients[0].amount`.
fn put(root: &mut Json, path: &str, piece: &Json) {
    let mut node = root;
    for step in path
        .trim_start_matches('$')
        .split('.')
        .filter(|step| !step.is_empty())
    {
        let (name, index) = match step.split_once('[') {
            Some((name, rest)) => (
                name,
                rest.strip_suffix(']')
                    .and_then(|at| at.parse::<usize>().ok()),
            ),
            None => (step, None),
        };
        if !name.is_empty() {
            if node.is_null() {
                *node = json!({});
            }
            node = &mut node[name];
        }
        if let Some(at) = index {
            if node.is_null() {
                *node = json!([]);
            }
            let slots = node.as_array_mut().expect("an array");
            while slots.len() <= at {
                slots.push(Json::Null);
            }
            node = &mut slots[at];
        }
    }
    if let (Some(there), Some(more)) = (node.as_str(), piece.as_str()) {
        *node = Json::String(format!("{there}{more}"));
    } else {
        *node = piece.clone();
    }
}

/// The events with the name of the provider replaced everywhere it appears, so that two decoders
/// which differ only in that name can be compared.
fn under_one_name(items: Vec<Result<StreamEvent, Error>>) -> Vec<Result<StreamEvent, Error>> {
    const NAME: &str = "the provider";
    items
        .into_iter()
        .map(|item| match item {
            Ok(event) => Ok(rename(event, NAME)),
            Err(err) => Err(err.with_provider(NAME)),
        })
        .collect()
}

fn rename(event: StreamEvent, name: &str) -> StreamEvent {
    let block = |content: Content| match content {
        Content::Unknown(unknown) => Content::Unknown(unknown.with_provider(name)),
        other => other,
    };
    match event {
        StreamEvent::Start { meta } => StreamEvent::Start {
            meta: meta.with_provider(name),
        },
        StreamEvent::Unknown(unknown) => StreamEvent::Unknown(unknown.with_provider(name)),
        StreamEvent::BlockDone { index, content } => StreamEvent::BlockDone {
            index,
            content: block(content),
        },
        StreamEvent::Stop { reason, state } => StreamEvent::Stop {
            reason,
            state: state.map(|state| ProviderState::new(name, state.data)),
        },
        other => other,
    }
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

/// The events of a reply before the ones that only end it: the `BlockDone` at its end and the
/// `Stop`. They are produced where the reply ends, so a reply stopped early has them earlier, or
/// not at all.
fn opening(events: &[StreamEvent]) -> &[StreamEvent] {
    let ends = |event: &StreamEvent| {
        matches!(
            event,
            StreamEvent::BlockDone { .. } | StreamEvent::Stop { .. }
        )
    };
    let start = events
        .iter()
        .rposition(|event| !ends(event))
        .map_or(0, |at| at + 1);
    &events[..start]
}

fn closing(events: &[StreamEvent]) -> &[StreamEvent] {
    &events[opening(events).len()..]
}

fn pretty(json: &Json) -> String {
    serde_json::to_string_pretty(json).unwrap()
}

// ---- Replies ----

#[test]
fn the_recorded_vertex_reply_is_the_call_its_chunks_stream() {
    let (events, error) = replay(Wire::Gemini, VERTEX_PARTIAL_ARGS.as_bytes());
    assert!(error.is_none(), "{error:?}");
    check_order(&events).unwrap();
    let acc = fold(&events);

    let chunks = frames(VERTEX_PARTIAL_ARGS);
    assert_eq!(chunks.len(), 76, "the recording has 76 chunks");
    let [StreamEvent::Start { meta }, ..] = &events[..] else {
        panic!("no Start")
    };
    assert_eq!(meta.provider.as_deref(), Some(PROVIDER));
    assert_eq!(meta.model.as_deref(), chunks[0]["modelVersion"].as_str());
    assert_eq!(
        meta.response_id.as_deref(),
        chunks[0]["responseId"].as_str()
    );
    assert_eq!(meta.model.as_deref(), Some("gemini-3.1-pro-preview"));

    // One call, whose arguments arrived over 74 chunks as values at JSON paths.
    let found = calls(&acc);
    let [(_, name, args)] = &found[..] else {
        panic!("one call in the reply, not {}", found.len())
    };
    assert_eq!(name.as_str(), "cookRecipe");
    assert_eq!(args, &assembled(VERTEX_PARTIAL_ARGS));
    assert_eq!(
        args,
        &json!({
            "recipe": {
                "name": "Lasagna",
                "ingredients": [
                    { "amount": "16 oz", "name": "Lasagna noodles" },
                    { "amount": "1 lb", "name": "Ground beef" },
                    { "amount": "15 oz", "name": "Ricotta cheese" },
                    { "amount": "3 cups", "name": "Mozzarella cheese" },
                    { "amount": "1/2 cup", "name": "Parmesan cheese" },
                    { "amount": "24 oz", "name": "Tomato sauce" },
                    { "amount": "1", "name": "Egg" },
                    { "amount": "2 cloves", "name": "Garlic" },
                    { "amount": "1 tsp", "name": "Salt" },
                    { "amount": "1/2 tsp", "name": "Pepper" }
                ],
                "steps": [
                    "Preheat oven to 375°F (190°C).",
                    "Cook lasagna noodles according to package directions, drain and set aside.",
                    "Brown ground beef with minced garlic in a skillet. Drain fat and stir in tomato sauce. Simmer for 10 minutes.",
                    "In a bowl, mix ricotta cheese, egg, salt, pepper, and Parmesan cheese.",
                    "In a 9x13 baking dish, spread a thin layer of meat sauce.",
                    "Layer noodles, ricotta mixture, mozzarella, and meat sauce. Repeat.",
                    "Top with remaining mozzarella cheese.",
                    "Cover with foil and bake for 25 minutes.",
                    "Remove foil and bake for another 25 minutes until golden.",
                    "Let stand for 15 minutes before serving."
                ]
            }
        })
    );

    // The usage of the last chunk: 31 in, 684 written and 1026 thought.
    assert_eq!(*acc.usage(), usage_of(chunks.last().expect("a last chunk")));
    assert_eq!(*acc.usage(), Usage::new(31, 1710).with_reasoning(1026));
    assert_eq!(acc.usage().cost, None);
    assert_eq!(stop(&acc), StopReason::ToolUse);

    // What the spec has no event for is kept as it came, under the provider's name: the signature
    // on the call's first part, and the ten parts that only say more is coming.
    let kept: Vec<&Unknown> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Unknown(unknown) => Some(unknown),
            _ => None,
        })
        .collect();
    assert_eq!(kept.len(), 11, "one signature and ten keep-alives");
    assert!(
        kept.iter()
            .all(|unknown| unknown.provider.as_deref() == Some(PROVIDER))
    );
    let signatures: Vec<&Unknown> = kept
        .iter()
        .copied()
        .filter(|unknown| unknown.kind == "thoughtSignature")
        .collect();
    let [signature] = &signatures[..] else {
        panic!("one signature in the reply, not {}", signatures.len())
    };
    assert_eq!(
        signature.raw["thoughtSignature"],
        chunks[0]["candidates"][0]["content"]["parts"][0]["thoughtSignature"]
    );
    let keep_alives: Vec<&Json> = kept
        .iter()
        .filter(|unknown| unknown.kind == "functionCall")
        .map(|unknown| &unknown.raw)
        .collect();
    assert_eq!(keep_alives.len(), 10);
    assert!(
        keep_alives
            .iter()
            .all(|raw| **raw == json!({ "functionCall": { "willContinue": true } }))
    );
}

#[test]
fn vertex_decodes_every_reply_as_the_maker_would_under_its_own_name() {
    // The hosted service maps nothing of its own: what differs is the name, nowhere else.
    for (body, wire) in BODIES {
        let bytes = body.as_bytes();
        assert_eq!(
            format!("{:?}", under_one_name(decode(wire, &[bytes]))),
            format!("{:?}", under_one_name(as_the_maker(wire, &[bytes]))),
            "{body:.60}"
        );
    }
}

#[test]
fn every_reply_names_vertex_once() {
    for (body, wire) in BODIES {
        let (events, _) = replay(wire, body.as_bytes());
        let Some(StreamEvent::Start { meta }) = events.first() else {
            panic!("no Start in {body}")
        };
        assert_eq!(meta.provider.as_deref(), Some(PROVIDER), "{body:.60}");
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
fn what_a_reply_keeps_is_named_vertex() {
    for (body, wire) in BODIES {
        let (events, _) = replay(wire, body.as_bytes());
        for event in &events {
            match event {
                StreamEvent::Unknown(unknown) => {
                    assert_eq!(unknown.provider.as_deref(), Some(PROVIDER), "{body:.60}");
                }
                StreamEvent::BlockDone {
                    content: Content::Unknown(unknown),
                    ..
                } => assert_eq!(unknown.provider.as_deref(), Some(PROVIDER), "{body:.60}"),
                _ => {}
            }
        }
    }
}

#[test]
fn the_usage_of_every_gemini_reply_matches_its_last_chunk() {
    for (body, wire) in BODIES {
        if wire != Wire::Gemini {
            continue;
        }
        let (events, error) = replay(wire, body.as_bytes());
        if error.is_some() {
            continue;
        }
        let acc = fold(&events);
        // A reply that was stopped before anything ran reports no usage.
        let Some(last) = frames(body)
            .into_iter()
            .filter_map(|chunk| chunk.get("usageMetadata").cloned())
            .next_back()
        else {
            continue;
        };
        assert_eq!(
            acc.usage(),
            &usage_of(&json!({ "usageMetadata": last })),
            "{body:.60}"
        );
        assert_eq!(acc.usage().cost, None);
    }
}

#[test]
fn a_claude_reply_with_a_tool_call_on_vertex() {
    let acc = complete(Wire::Messages, A_TOOL_CALL);
    let found = calls(&acc);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, "subtract");
    assert_eq!(stop(&acc), StopReason::ToolUse);
    // Encrypted reasoning and a refusal are the Messages core's to read.
    let redacted = complete(Wire::Messages, A_REDACTED_THINKING);
    assert!(
        redacted
            .message()
            .content
            .iter()
            .any(|content| matches!(content,
                Content::Reasoning(reasoning) if reasoning.encrypted.is_some()))
    );
    assert_eq!(
        stop(&complete(Wire::Messages, A_REFUSAL)),
        StopReason::ContentFilter
    );
}

#[test]
fn an_error_inside_a_stream_is_vertexs() {
    for (body, wire, kind) in [
        (G_ERROR_MIDSTREAM, Wire::Gemini, ErrorKind::RateLimited),
        (A_ERROR_MIDSTREAM, Wire::Messages, ErrorKind::Overloaded),
    ] {
        let (events, error) = replay(wire, body.as_bytes());
        let err = error.expect("the stream fails");
        assert_eq!(err.kind(), kind, "{body:.60}");
        assert_eq!(err.provider(), Some(PROVIDER), "{body:.60}");
        // What arrived before the failure is kept.
        assert!(!events.is_empty(), "{body:.60}");
    }
}

#[test]
fn a_stream_cut_off_is_a_network_failure_of_vertex() {
    for (body, wire) in [(G_TEXT, Wire::Gemini), (A_CUT_OFF, Wire::Messages)] {
        let bytes = body.as_bytes();
        let cut = &bytes[..bytes.len() / 2];
        let (events, error) = replay(wire, cut);
        let err = error.expect("a cut stream fails");
        assert_eq!(err.kind(), ErrorKind::Network, "{body:.60}: {err}");
        assert_eq!(err.provider(), Some(PROVIDER));
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, StreamEvent::Stop { .. })),
            "{body:.60}"
        );
    }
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
                "cut at {at} in {body:.60}"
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
            // A reply that ended itself ends the way the whole one does.
            assert!(
                opening(&whole).starts_with(opening(&events)),
                "stopped at {at} in {body:.60}"
            );
            if events
                .last()
                .is_some_and(|event| matches!(event, StreamEvent::Stop { .. }))
            {
                assert_eq!(
                    closing(&events),
                    closing(&whole),
                    "stopped at {at} in {body:.60}"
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
                        "stopped at {at} in {body:.60}: {err}"
                    );
                    assert_eq!(err.provider(), Some(PROVIDER), "{body:.60}");
                }
                (None, Some(_)) => panic!("stopped at {at} in {body:.60}: no error where it fails"),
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
            let now = (
                acc.usage().input + acc.usage().cache_read,
                acc.usage().output,
            );
            assert!(
                now.0 >= last.0 && now.1 >= last.1,
                "prefix {at} in {body:.60}: {last:?} → {now:?}"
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
            "{body:.60}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Network chunks end anywhere: inside a line, inside a frame, inside a multi-byte character.
    #[test]
    fn network_chunking_does_not_matter(sizes in prop::collection::vec(0usize..3000, 1..12)) {
        for (body, wire) in BODIES {
            let bytes = body.as_bytes();
            let expected = format!("{:?}", decode(wire, &[bytes]));
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let end = (at + sizes[at % sizes.len()]).clamp(at + 1, bytes.len());
                chunks.push(&bytes[at..end]);
                at = end;
            }
            prop_assert_eq!(format!("{:?}", decode(wire, &chunks)), expected, "{}", &body[..40.min(body.len())]);
        }
    }
}

// ---- Requests ----

#[test]
fn gemini_bodies_are_the_gemini_apis_under_the_vertex_name() {
    let req = Request::new(ModelId::parse("google-vertex/gemini-2.5-flash").unwrap())
        .with_system("You are a calculator")
        .with_message(Message::user("Calculate 2 - 5."))
        .with_message(Message::new(
            Role::Assistant,
            vec![Content::ToolCall(ToolCall::new(
                "tooluse_1",
                "subtract",
                json!({ "x": 2, "y": 5 }),
            ))],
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
            json!({
                "labels": { "team": "payments" },
                "safetySettings": [{ "category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_ONLY_HIGH" }],
                "toolConfig": { "functionCallingConfig": { "mode": "ANY" } }
            }),
        )
        // Options under the maker's own name are not read: Vertex AI has a namespace of its own.
        .with_provider_options(
            "google",
            json!({ "labels": { "team": "someone-else" }, "cachedContent": "cachedContents/1" }),
        );
    let body = google::request_body(&req, &gemini_quirks()).unwrap();
    insta::assert_snapshot!("gemini_request", pretty(&body));
    assert_eq!(body["labels"], json!({ "team": "payments" }));
    assert_eq!(body.get("cachedContent"), None);
}

#[test]
fn claude_bodies_are_the_messages_apis_with_the_version_and_no_model() {
    let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
        .with_system("You are a calculator")
        .with_message(Message::user("Calculate 2 - 5."))
        .with_message(Message::new(
            Role::Assistant,
            vec![Content::ToolCall(ToolCall::new(
                "tooluse_1",
                "subtract",
                json!({ "x": 2, "y": 5 }),
            ))],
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
        .with_provider_options(
            PROVIDER,
            json!({ "thinking": { "type": "enabled", "budget_tokens": 512 } }),
        )
        .with_provider_options("anthropic", json!({ "top_k": 40 }));
    let body = claude_body(&req).unwrap();
    insta::assert_snapshot!("claude_request", pretty(&body));
    assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
    assert_eq!(body.get("model"), None);
    assert_eq!(body["stream"], true);
    assert_eq!(body["thinking"]["budget_tokens"], 512);
    assert_eq!(body.get("top_k"), None);
}

#[test]
fn the_reply_to_the_recorded_vertex_stream_goes_back_in_the_next_request() {
    let acc = complete(Wire::Gemini, VERTEX_PARTIAL_ARGS);
    let found = calls(&acc);
    let [(id, ..)] = &found[..] else {
        panic!("one call in the reply")
    };
    let req = Request::new(ModelId::parse("google-vertex/gemini-3.1-pro-preview").unwrap())
        .with_message(Message::user("A lasagna recipe, please"))
        .with_message(acc.message().clone())
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(id.as_str(), "Cooked"))],
        ))
        .with_tool(ToolSpec::new(
            "cookRecipe",
            "Cook a recipe",
            JsonSchema::new(json!({ "type": "object" })),
        ));
    let body = google::request_body(&req, &gemini_quirks()).unwrap();
    insta::assert_snapshot!("gemini_round_trip", pretty(&body));
    let back = &body["contents"][1]["parts"][0]["functionCall"];
    assert_eq!(back["name"], "cookRecipe");
    assert_eq!(back["args"], assembled(VERTEX_PARTIAL_ARGS));
}

#[test]
fn a_claude_reply_and_its_tool_result_go_back_in_the_next_request() {
    let acc = complete(Wire::Messages, A_TOOL_CALL);
    let found = calls(&acc);
    let [(id, ..)] = &found[..] else {
        panic!("one call in the reply")
    };
    let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
        .with_message(Message::user("Weather in Shanghai?"))
        .with_message(acc.message().clone())
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                id.as_str(),
                "Sunny, 17°C",
            ))],
        ));
    let body = claude_body(&req).unwrap();
    insta::assert_snapshot!("claude_round_trip", pretty(&body));
    assert_eq!(body.get("model"), None);
    assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
}

#[test]
fn what_vertex_kept_goes_back_to_vertex_alone() {
    let block = |origin: &str| {
        Content::Unknown(
            Unknown::new("cachePoint", json!({ "cachePoint": { "type": "default" } }))
                .with_provider(origin),
        )
    };
    for (origin, kept) in [(PROVIDER, true), ("google", false), ("anthropic", false)] {
        let req = Request::new(ModelId::parse("google-vertex/gemini-2.5-flash").unwrap())
            .with_message(Message::new(Role::User, vec![block(origin)]))
            .with_message(Message::user("hi"));
        let body = google::request_body(&req, &gemini_quirks()).unwrap();
        assert_eq!(
            body["contents"][0]["parts"][0]["cachePoint"].is_object(),
            kept,
            "{origin}"
        );

        let req = Request::new(ModelId::parse("google-vertex/claude-sonnet-4-6").unwrap())
            .with_max_output_tokens(64)
            .with_message(Message::new(Role::User, vec![block(origin)]))
            .with_message(Message::user("hi"));
        let body = claude_body(&req).unwrap();
        assert_eq!(body.to_string().contains("cachePoint"), kept, "{origin}");
    }
}

// ---- Errors ----

#[test]
fn a_failed_request_is_read_in_google_envelope_under_the_vertex_name() {
    let err = status_error(404, G_ERROR_NOT_FOUND, None, None);
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(err.provider(), Some(PROVIDER));
    // A bad key arrives as a 400; its detail is what makes it an authentication failure.
    let err = status_error(400, G_ERROR_API_KEY, None, None);
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert_eq!(err.provider(), Some(PROVIDER));
    assert_eq!(
        err.to_string(),
        "API key not valid. Please pass a valid API key (provider: google-vertex)"
    );
}
