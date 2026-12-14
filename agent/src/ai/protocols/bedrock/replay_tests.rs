//! Recorded Bedrock replies through the Converse decoder: event stream decoding → event mapping →
//! normalization → accumulation, for the replies and for the requests they become. Every reply is
//! also replayed split at random byte positions, and stopped at every byte position it can be cut
//! at.

use std::collections::BTreeMap;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::json;

use super::{ConverseDecoder, PROVIDER, request_body, status_error};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, JsonSchema, Message, ModelId, Reasoning, Request,
    Role, StopReason, StreamEvent, ToolCall, ToolResult, ToolSpec, Usage,
};

// Recorded replies, as the API sent them: Rig keeps the binary event stream.
const TEXT: &[u8] = include_bytes!("../../../../testdata/bedrock/text.bin");
const THINKING_THEN_TOOL_CALL: &[u8] =
    include_bytes!("../../../../testdata/bedrock/thinking_then_tool_call.bin");
const TEXT_AFTER_TOOL_RESULT: &[u8] =
    include_bytes!("../../../../testdata/bedrock/text_after_tool_result.bin");
const TOOL_CALL_NO_ARGS: &[u8] =
    include_bytes!("../../../../testdata/bedrock/tool_call_no_args.bin");
const TOOL_CALL_CHOSEN: &[u8] = include_bytes!("../../../../testdata/bedrock/tool_call_chosen.bin");
// Recorded replies whose events the AI SDK keeps decoded, one JSON line each.
const REASONING_WITH_SIGNATURE: &str =
    include_str!("../../../../testdata/bedrock/reasoning_with_signature.jsonl");
const TEXT_SDK: &str = include_str!("../../../../testdata/bedrock/text_sdk.jsonl");
// The requests Rig sent, and replies to the request that does not stream.
const REQUEST_TEXT: &str = include_str!("../../../../testdata/bedrock/recorded_request_text.json");
const REQUEST_THINKING_THEN_TOOL_CALL: &str =
    include_str!("../../../../testdata/bedrock/recorded_request_thinking_then_tool_call.json");
const REQUEST_TEXT_AFTER_TOOL_RESULT: &str =
    include_str!("../../../../testdata/bedrock/recorded_request_text_after_tool_result.json");
const REQUEST_TOOL_CALL_NO_ARGS: &str =
    include_str!("../../../../testdata/bedrock/recorded_request_tool_call_no_args.json");
const REQUEST_TOOL_CALL_CHOSEN: &str =
    include_str!("../../../../testdata/bedrock/recorded_request_tool_call_chosen.json");
const CACHED_USAGE: &str = include_str!("../../../../testdata/bedrock/cached_usage.json");
const ERROR_VALIDATION: &str = include_str!("../../../../testdata/bedrock/error_validation.json");
const ERROR_NOT_FOUND: &str = include_str!("../../../../testdata/bedrock/error_not_found.json");

// ---- Building what the wire carries ----

/// One frame as the service writes them: string headers, no padding, a checksum at the end.
pub(super) fn frame_with(headers: &[(&str, &str)], payload: &str) -> Vec<u8> {
    let mut head = Vec::new();
    for (name, value) in headers {
        head.push(u8::try_from(name.len()).unwrap());
        head.extend_from_slice(name.as_bytes());
        head.push(7);
        head.extend_from_slice(&u16::try_from(value.len()).unwrap().to_be_bytes());
        head.extend_from_slice(value.as_bytes());
    }
    // The prelude states both lengths, and its checksum covers them; the checksum at the end
    // covers everything before it.
    let total = u32::try_from(12 + head.len() + payload.len() + 4).unwrap();
    let mut frame = Vec::with_capacity(total as usize);
    frame.extend_from_slice(&total.to_be_bytes());
    frame.extend_from_slice(&u32::try_from(head.len()).unwrap().to_be_bytes());
    let checksum = crc32(&frame);
    frame.extend_from_slice(&checksum.to_be_bytes());
    frame.extend_from_slice(&head);
    frame.extend_from_slice(payload.as_bytes());
    let checksum = crc32(&frame);
    frame.extend_from_slice(&checksum.to_be_bytes());
    frame
}

/// A frame that carries an event.
pub(super) fn frame_of(event: &str, payload: &str) -> Vec<u8> {
    frame_with(
        &[
            (":event-type", event),
            (":content-type", "application/json"),
            (":message-type", "event"),
        ],
        payload,
    )
}

/// A frame that carries an exception: the service says which in a header of its own.
fn exception_of(name: &str, payload: &str) -> Vec<u8> {
    frame_with(
        &[
            (":message-type", "exception"),
            (":exception-type", name),
            (":content-type", "application/json"),
        ],
        payload,
    )
}

/// The stream of `events`, each the type of an event and the JSON it carries.
fn stream_of(events: &[(&str, &str)]) -> Vec<u8> {
    events
        .iter()
        .flat_map(|(event, payload)| frame_of(event, payload))
        .collect()
}

/// CRC-32 as zlib computes it, for the frames the tests write.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc = (crc >> 8) ^ TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

static TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    let mut byte = 0u32;
    while index < 256 {
        let (mut value, mut bit) = (byte, 0);
        while bit < 8 {
            value = if value & 1 == 0 {
                value >> 1
            } else {
                0xEDB8_8320 ^ (value >> 1)
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
        byte += 1;
    }
    table
};

/// The events of the AI SDK's recordings, put back into frames the way the wire carries them: its
/// files hold one decoded event per line, with the event's type as the only key.
fn framed(lines: &str) -> Vec<u8> {
    lines
        .lines()
        .filter(|line| !line.trim().is_empty())
        .flat_map(|line| {
            let event: Json = serde_json::from_str(line).expect("the lines are JSON");
            let (kind, data) = event
                .as_object()
                .map(|object| (object.keys().next(), object.values().next()))
                .expect("one key");
            frame_of(kind.expect("a key"), &data.expect("a value").to_string())
        })
        .collect()
}

macro_rules! decode_with {
    ($chunks:expr) => {{
        let (decoder, mut out) = $chunks.iter().fold(
            (ConverseDecoder::new(), Vec::new()),
            |(decoder, mut out), chunk| {
                let (decoder, events) = decoder.feed(chunk);
                out.extend(events);
                (decoder, out)
            },
        );
        out.extend(decoder.finish());
        out
    }};
}

/// Decodes a body delivered in network chunks.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    decode_with!(chunks)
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

/// A body that ends in a complete reply: checked against the ordering rules and folded.
fn complete(body: &[u8]) -> Accumulator {
    let (events, error) = replay(body);
    assert!(error.is_none(), "{error:?}");
    check_order(&events).unwrap();
    fold(&events)
}

/// Every recorded reply with a name.
fn bodies() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("text", TEXT.to_vec()),
        ("thinking_then_tool_call", THINKING_THEN_TOOL_CALL.to_vec()),
        ("text_after_tool_result", TEXT_AFTER_TOOL_RESULT.to_vec()),
        ("tool_call_no_args", TOOL_CALL_NO_ARGS.to_vec()),
        ("tool_call_chosen", TOOL_CALL_CHOSEN.to_vec()),
        ("reasoning_with_signature", framed(REASONING_WITH_SIGNATURE)),
        ("text_sdk", framed(TEXT_SDK)),
    ]
}

// ---- Reading the recordings straight from the bytes ----

/// The events of a body as they were recorded: every frame of a binary stream, every line of the
/// AI SDK's files. The type of the event and the JSON it carries.
fn recorded_events(body: &[u8]) -> Vec<(String, Json)> {
    let text = String::from_utf8_lossy(body);
    if text.starts_with('{') {
        return text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let event: Json = serde_json::from_str(line).expect("the lines are JSON");
                let object = event.as_object().expect("an object");
                let kind = object.keys().next().expect("one key").clone();
                (kind, object.values().next().expect("one value").clone())
            })
            .collect();
    }
    let u32_at =
        |at: usize| u32::from_be_bytes(body[at..at + 4].try_into().expect("four bytes")) as usize;
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let (total, headers) = (u32_at(at), u32_at(at + 4));
        let (head, payload) = body[at + 12..at + total - 4].split_at(headers);
        // The first header is `:event-type`: its length, its name, the type `7`, the length of its
        // value, its value.
        let name = head[1 + usize::from(head[0])];
        assert_eq!(name, 7, "a string header");
        let len = u16::from_be_bytes([head[13], head[14]]);
        let kind = String::from_utf8_lossy(&head[15..15 + usize::from(len)]).into_owned();
        out.push((
            kind,
            serde_json::from_slice(payload).expect("the payload is JSON"),
        ));
        at += total;
    }
    out
}

fn text_of(events: &[(String, Json)]) -> String {
    events
        .iter()
        .filter(|(kind, _)| kind == "contentBlockDelta")
        .filter_map(|(_, data)| data["delta"]["text"].as_str())
        .collect()
}

fn reasoning_of(events: &[(String, Json)]) -> String {
    events
        .iter()
        .filter(|(kind, _)| kind == "contentBlockDelta")
        .filter_map(|(_, data)| data["delta"]["reasoningContent"]["text"].as_str())
        .collect()
}

fn signatures_of(events: &[(String, Json)]) -> String {
    events
        .iter()
        .filter(|(kind, _)| kind == "contentBlockDelta")
        .filter_map(|(_, data)| data["delta"]["reasoningContent"]["signature"].as_str())
        .collect()
}

/// The calls the recorded events announce and stream: id, name, arguments.
fn calls_of(events: &[(String, Json)]) -> Vec<(String, String, Json)> {
    let mut calls: BTreeMap<u64, (String, String, String)> = BTreeMap::new();
    for (kind, data) in events {
        let index = data["contentBlockIndex"].as_u64().unwrap_or(0);
        if kind == "contentBlockStart" {
            if let Some(tool) = data["start"]["toolUse"].as_object() {
                calls.insert(
                    index,
                    (
                        tool["toolUseId"].as_str().unwrap_or_default().to_owned(),
                        tool["name"].as_str().unwrap_or_default().to_owned(),
                        String::new(),
                    ),
                );
            }
        }
        if let Some(piece) = data["delta"]["toolUse"]["input"].as_str() {
            calls.entry(index).or_default().2.push_str(piece);
        }
    }
    calls
        .into_values()
        .map(|(id, name, json)| {
            (
                id,
                name,
                serde_json::from_str(&json).expect("the arguments are JSON"),
            )
        })
        .collect()
}

/// The usage of the `metadata` event, in the spec's accounting: the prompt as reported, without
/// what was read from or written to the cache, and the output as reported.
fn usage_of(events: &[(String, Json)]) -> Option<Usage> {
    let usage = &events.iter().find(|(kind, _)| kind == "metadata")?.1["usage"];
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    Some(
        Usage::new(count("inputTokens"), count("outputTokens")).with_cache(
            usage["cacheReadInputTokens"]
                .as_u64()
                .or_else(|| usage["cacheReadInputTokenCount"].as_u64())
                .unwrap_or(0),
            usage["cacheWriteInputTokens"]
                .as_u64()
                .or_else(|| usage["cacheWriteInputTokenCount"].as_u64())
                .unwrap_or(0),
        ),
    )
}

fn stop_of(events: &[(String, Json)]) -> Option<String> {
    events.iter().find(|(kind, _)| kind == "messageStop")?.1["stopReason"]
        .as_str()
        .map(str::to_owned)
}

/// The stop reason as this version reads it.
fn stop_reason(recorded: &str) -> StopReason {
    match recorded {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "content_filtered" | "guardrail_intervened" => StopReason::ContentFilter,
        other => StopReason::Unknown(other.to_owned()),
    }
}

// ---- What a folded reply holds ----

fn blocks(acc: &Accumulator) -> Vec<Content> {
    acc.message().content
}

fn texts(acc: &Accumulator) -> String {
    blocks(acc)
        .into_iter()
        .filter_map(|content| match content {
            Content::Text(text) => Some(text.text),
            _ => None,
        })
        .collect()
}

fn thoughts(acc: &Accumulator) -> Vec<Reasoning> {
    blocks(acc)
        .into_iter()
        .filter_map(|content| match content {
            Content::Reasoning(reasoning) => Some(reasoning),
            _ => None,
        })
        .collect()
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

// ---- Replies ----

#[test]
fn the_replies_are_the_text_of_their_frames() {
    for (name, body) in bodies() {
        let recorded = recorded_events(&body);
        let acc = complete(&body);
        let thought = reasoning_of(&recorded);
        let thought = (!thought.is_empty()).then_some(thought);
        assert_eq!(texts(&acc), text_of(&recorded), "{name}");
        assert_eq!(
            thoughts(&acc)
                .iter()
                .map(|reasoning| reasoning.text.as_str())
                .collect::<Vec<_>>(),
            thought.as_deref().into_iter().collect::<Vec<_>>(),
            "{name}"
        );
    }
}

#[test]
fn the_tool_calls_are_the_ones_the_frames_announce() {
    for (name, body) in bodies() {
        let acc = complete(&body);
        assert_eq!(calls(&acc), calls_of(&recorded_events(&body)), "{name}");
    }
}

#[test]
fn the_usage_of_every_recorded_reply_matches_its_metadata() {
    for (name, body) in bodies() {
        let acc = complete(&body);
        assert_eq!(
            acc.usage().clone(),
            usage_of(&recorded_events(&body)).expect("every reply reports usage"),
            "{name}"
        );
        assert_eq!(acc.usage().cost, None, "{name}");
    }
}

#[test]
fn the_replies_stop_where_the_recordings_do() {
    for (name, body) in bodies() {
        let acc = complete(&body);
        assert_eq!(
            stop(&acc),
            stop_reason(
                stop_of(&recorded_events(&body))
                    .expect("a stop reason")
                    .as_str()
            ),
            "{name}"
        );
    }
}

#[test]
fn the_replies_name_bedrock_once() {
    for (name, body) in bodies() {
        let (events, _) = replay(&body);
        let [StreamEvent::Start { meta }, ..] = &events[..] else {
            panic!("no Start in {name}")
        };
        assert_eq!(meta.provider.as_deref(), Some(PROVIDER), "{name}");
        assert!(
            events
                .iter()
                .skip(1)
                .all(|event| !matches!(event, StreamEvent::Start { .. })),
            "Start twice in {name}"
        );
    }
}

#[test]
fn a_reasoning_signature_goes_back_on_its_block() {
    // The reasoning streams as text, its signature as one piece after the last text, and the
    // complete block carries both: the signature is what makes the reasoning replayable.
    let acc = complete(&framed(REASONING_WITH_SIGNATURE));
    let blocks = blocks(&acc);
    let [reasoning, answer] = &blocks[..] else {
        panic!("{blocks:?}")
    };
    let Content::Reasoning(reasoning) = reasoning else {
        panic!("{reasoning:?}")
    };
    let recorded = recorded_events(&framed(REASONING_WITH_SIGNATURE));
    assert_eq!(reasoning.text, reasoning_of(&recorded));
    assert_eq!(
        reasoning.signature.as_deref(),
        Some(signatures_of(&recorded).as_str())
    );
    assert_eq!(reasoning.encrypted, None);
    let Content::Text(answer) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(answer.text, text_of(&recorded));
}

#[test]
fn a_tool_call_with_no_arguments() {
    let acc = complete(TOOL_CALL_NO_ARGS);
    assert_eq!(
        calls(&acc),
        [(
            "tooluse_REDACTED_1".to_owned(),
            "ping".to_owned(),
            json!({})
        )]
    );
    assert_eq!(texts(&acc), "");
    assert_eq!(stop(&acc), StopReason::ToolUse);
    assert_eq!(*acc.usage(), Usage::new(402, 11));
}

#[test]
fn thinking_text_then_a_tool_call() {
    // Nova's reply to a calculation: the reasoning as a text block, then the call.
    let acc = complete(THINKING_THEN_TOOL_CALL);
    let blocks = blocks(&acc);
    let [thinking, call] = &blocks[..] else {
        panic!("{blocks:?}")
    };
    let Content::Text(thinking) = thinking else {
        panic!("{thinking:?}")
    };
    assert!(
        thinking.text.starts_with("<thinking>To calculate 2 - 5"),
        "{}",
        thinking.text
    );
    assert_eq!(
        calls(&acc),
        [(
            "tooluse_REDACTED_1".to_owned(),
            "subtract".to_owned(),
            json!({ "x": 2, "y": 5 })
        )]
    );
    assert!(matches!(call, Content::ToolCall(_)), "{call:?}");
    assert_eq!(stop(&acc), StopReason::ToolUse);
    assert_eq!(*acc.usage(), Usage::new(447, 59));
}

#[test]
fn two_calls_in_one_reply() {
    // No recording holds parallel calls; the API sends them as two blocks, each announced and
    // closed in turn.
    let body = stream_of(&[
        START,
        (
            "contentBlockStart",
            r#"{"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"t1","name":"add"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"x\":1,"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"\"y\":2}"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        (
            "contentBlockStart",
            r#"{"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"t2","name":"subtract"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":1,"delta":{"toolUse":{"input":"{\"x\":3,\"y\":1}"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":1}"#),
        ("messageStop", r#"{"stopReason":"tool_use"}"#),
        METADATA,
    ]);
    let acc = complete(&body);
    assert_eq!(
        calls(&acc),
        [
            ("t1".to_owned(), "add".to_owned(), json!({ "x": 1, "y": 2 })),
            (
                "t2".to_owned(),
                "subtract".to_owned(),
                json!({ "x": 3, "y": 1 })
            )
        ]
    );
    assert_eq!(stop(&acc), StopReason::ToolUse);
}

#[test]
fn the_answer_to_a_tool_result() {
    let acc = complete(TEXT_AFTER_TOOL_RESULT);
    assert!(texts(&acc).contains("The result of 2 - 5 is -3."));
    assert_eq!(calls(&acc).len(), 0);
    assert_eq!(stop(&acc), StopReason::EndTurn);
}

#[test]
fn empty_text_fragments_carry_nothing() {
    // The recording holds `""` fragments between the words; they are not text events.
    let acc = complete(TEXT);
    assert_eq!(texts(&acc), "cedar\nmaple");
    let (_, error) = replay(TEXT);
    assert!(error.is_none(), "{error:?}");
}

// ---- Requests ----

/// A request as Rig sent it, read from the recording: its system prompt, its turns, its tools and
/// what it asked of the inference, rebuilt as a `Request`. Anything that is not a typed field of
/// the request, the tool choice here, goes where the user sends it: the provider options.
fn request_of(recorded: &str) -> Request {
    let body: Json = serde_json::from_str(recorded).expect("the recording is JSON");
    let mut req = Request::new(ModelId::parse("bedrock/amazon.nova-lite-v1:0").unwrap());
    if let Some(system) = body["system"][0]["text"].as_str() {
        req = req.with_system(system);
    }
    for message in body["messages"].as_array().expect("messages") {
        let role = match message["role"].as_str() {
            Some("assistant") => Role::Assistant,
            _ => Role::User,
        };
        let content = message["content"]
            .as_array()
            .expect("content")
            .iter()
            .map(|block| {
                if let Some(text) = block["text"].as_str() {
                    return Content::text(text);
                }
                if let Some(tool) = block["toolUse"].as_object() {
                    return Content::ToolCall(ToolCall::new(
                        tool["toolUseId"].as_str().unwrap(),
                        tool["name"].as_str().unwrap(),
                        tool["input"].clone(),
                    ));
                }
                let result = &block["toolResult"];
                let parts = result["content"]
                    .as_array()
                    .expect("content")
                    .iter()
                    .map(|part| match part.get("json") {
                        // Rig sends a tool's JSON value as a `json` block; a result here holds it
                        // as its text.
                        Some(value) => Content::text(value.to_string()),
                        None => Content::text(part["text"].as_str().unwrap()),
                    })
                    .collect();
                Content::ToolResult(ToolResult::new(
                    result["toolUseId"].as_str().unwrap(),
                    parts,
                ))
            })
            .collect();
        req = req.with_message(Message::new(role, content));
    }
    for tool in body["toolConfig"]["tools"].as_array().into_iter().flatten() {
        req = req.with_tool(ToolSpec::new(
            tool["toolSpec"]["name"].as_str().unwrap(),
            tool["toolSpec"]["description"].as_str().unwrap(),
            JsonSchema::new(tool["toolSpec"]["inputSchema"]["json"].clone()),
        ));
    }
    if let Some(max) = body["inferenceConfig"]["maxTokens"].as_u64() {
        req = req.with_max_output_tokens(u32::try_from(max).unwrap());
    }
    if let Some(temperature) = body["inferenceConfig"]["temperature"].as_f64() {
        // The recordings hold a temperature of 0; no other one is rebuilt here.
        assert!(temperature == 0.0, "unexpected temperature {temperature}");
        req = req.with_temperature(0.0);
    }
    if let Some(choice) = body["toolConfig"].get("toolChoice") {
        req =
            req.with_provider_options(PROVIDER, json!({ "toolConfig": { "toolChoice": choice } }));
    }
    req
}

/// The recorded body with the two things this module sends differently: it leaves an empty
/// `inferenceConfig` out, and a tool's JSON value is the text of a result.
fn as_sent(recorded: &str) -> Json {
    let mut body: Json = serde_json::from_str(recorded).expect("the recording is JSON");
    let fields = body.as_object_mut().expect("an object");
    if fields.get("inferenceConfig") == Some(&json!({})) {
        fields.remove("inferenceConfig");
    }
    for message in body["messages"].as_array_mut().expect("messages") {
        for block in message["content"].as_array_mut().expect("content") {
            let parts = block
                .get_mut("toolResult")
                .and_then(|result| result.get_mut("content"))
                .and_then(Json::as_array_mut);
            for part in parts.into_iter().flatten() {
                let value = part.as_object_mut().and_then(|part| part.remove("json"));
                if let Some(value) = value {
                    *part = json!({ "text": value.to_string() });
                }
            }
        }
    }
    body
}

#[test]
fn the_recorded_requests_are_rebuilt() {
    for (name, recorded) in [
        ("text", REQUEST_TEXT),
        ("thinking_then_tool_call", REQUEST_THINKING_THEN_TOOL_CALL),
        ("text_after_tool_result", REQUEST_TEXT_AFTER_TOOL_RESULT),
        ("tool_call_no_args", REQUEST_TOOL_CALL_NO_ARGS),
        ("tool_call_chosen", REQUEST_TOOL_CALL_CHOSEN),
    ] {
        assert_eq!(
            request_body(&request_of(recorded)).unwrap(),
            as_sent(recorded),
            "{name}"
        );
    }
}

#[test]
fn the_reply_becomes_the_next_recorded_request() {
    // Rig's second exchange is the first one with the reply to it and the tool's result.
    let reply = complete(THINKING_THEN_TOOL_CALL).message();
    let req = request_of(REQUEST_THINKING_THEN_TOOL_CALL)
        .with_message(reply)
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                "tooluse_REDACTED_1",
                r#"{"result":-3}"#,
            ))],
        ));
    assert_eq!(
        request_body(&req).unwrap(),
        as_sent(REQUEST_TEXT_AFTER_TOOL_RESULT)
    );
}

#[test]
fn the_usage_of_a_recorded_unary_reply() {
    // Rig's reply to the request that does not stream states the cache under both spellings, and
    // a prompt that was read from the cache in full.
    let reply: Json = serde_json::from_str(CACHED_USAGE).expect("the recording is JSON");
    let usage = json!({ "usage": reply["usage"] }).to_string();
    let stream = stream_of(&[START, ("metadata", usage.as_str()), STOPPED]);
    assert_eq!(
        complete(&stream).usage().clone(),
        Usage::new(0, 48).with_cache(27, 0)
    );
    // The older spelling alone says the same.
    let mut older = reply["usage"].clone();
    let fields = older.as_object_mut().expect("an object");
    fields.remove("cacheReadInputTokens");
    fields.remove("cacheWriteInputTokens");
    let older = json!({ "usage": older }).to_string();
    let stream = stream_of(&[START, ("metadata", older.as_str()), STOPPED]);
    assert_eq!(
        complete(&stream).usage().clone(),
        Usage::new(0, 48).with_cache(27, 0)
    );
}

// ---- Errors ----

#[test]
fn recorded_error_responses() {
    // The name of the exception travels in the `x-amzn-errortype` header; the cassette keeps the
    // header next to the body.
    let err = status_error(
        400,
        ERROR_VALIDATION,
        Some("ValidationException:http://internal.amazon.com/coral/com.amazon.bedrock/"),
        None,
        Some("req-1"),
    );
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(err.provider(), Some(PROVIDER));
    assert!(
        err.to_string().starts_with(
            "invocation of model ID deepseek.r1-v1:0 with on-demand throughput isn’t supported"
        ),
        "{err}"
    );
    let err = status_error(
        404,
        ERROR_NOT_FOUND,
        Some("ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock/"),
        None,
        None,
    );
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(
        err.to_string(),
        "this model version has reached the end of its life. Please refer to the AWS documentation for more details (provider: bedrock)"
    );
}

#[test]
fn retry_hints_are_kept() {
    let err = status_error(
        429,
        r#"{"message":"Too many requests."}"#,
        Some("ThrottlingException"),
        Some(Duration::from_secs(3)),
        None,
    );
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    // A body that is not JSON still classifies by status and name.
    let err = status_error(403, "", Some("AccessDeniedException"), None, None);
    assert_eq!(err.kind(), ErrorKind::Auth);
}

// ---- Failures and edge cases inside a stream ----

const START: (&str, &str) = ("messageStart", r#"{"p":"x","role":"assistant"}"#);
const HEL: (&str, &str) = (
    "contentBlockDelta",
    r#"{"contentBlockIndex":0,"delta":{"text":"Hel"},"p":"x"}"#,
);
const STOPPED: (&str, &str) = ("messageStop", r#"{"stopReason":"end_turn","p":"x"}"#);
const METADATA: (&str, &str) = (
    "metadata",
    r#"{"usage":{"inputTokens":3,"outputTokens":2,"totalTokens":5},"metrics":{"latencyMs":12},"p":"x"}"#,
);

#[test]
fn an_exception_frame_ends_the_stream_with_what_arrived_before_it() {
    let mut body = stream_of(&[START, HEL]);
    body.extend(exception_of(
        "throttlingException",
        r#"{"message":"Too many requests, please try again."}"#,
    ));
    let (events, error) = replay(&body);
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.provider(), Some(PROVIDER));
    assert_eq!(
        error.to_string(),
        "too many requests, please try again (provider: bedrock)"
    );
    let acc = fold(&events);
    assert_eq!(texts(&acc), "Hel");
    assert_eq!(acc.stop_reason(), None);
    // Nothing after the exception is read.
    let mut after = body.clone();
    after.extend(stream_of(&[METADATA]));
    assert_eq!(format!("{:?}", replay(&after).0), format!("{events:?}"));
}

#[test]
fn a_failure_the_service_reports_as_an_event() {
    for (name, kind) in [
        ("internalServerException", ErrorKind::Overloaded),
        ("serviceUnavailableException", ErrorKind::Overloaded),
        ("modelStreamErrorException", ErrorKind::Overloaded),
        ("throttlingException", ErrorKind::RateLimited),
        ("validationException", ErrorKind::InvalidRequest),
        ("modelTimeoutException", ErrorKind::Timeout),
    ] {
        let body = stream_of(&[START, (name, r#"{"message":"Something happened."}"#)]);
        let (_, error) = replay(&body);
        assert_eq!(error.expect("the stream fails").kind(), kind, "{name}");
    }
}

#[test]
fn an_exception_this_version_does_not_know_keeps_its_message() {
    let mut body = stream_of(&[START]);
    body.extend(exception_of(
        "somethingNewException",
        r#"{"message":"No one knows yet."}"#,
    ));
    let (_, error) = replay(&body);
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::Provider);
    assert_eq!(error.to_string(), "no one knows yet (provider: bedrock)");
    // A frame with nothing to say still fails the stream.
    let mut body = stream_of(&[START]);
    body.extend(exception_of("modelErrorException", "{}"));
    assert_eq!(replay(&body).1.expect("fails").kind(), ErrorKind::Provider);
}

#[test]
fn an_error_the_service_did_not_model() {
    // `:message-type: error`: the code and the message are headers; the payload is anything.
    let mut body = stream_of(&[START, HEL]);
    body.extend(frame_with(
        &[
            (":message-type", "error"),
            (":error-code", "throttlingException"),
            (":error-message", "Slow down."),
        ],
        "not json",
    ));
    let (events, error) = replay(&body);
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.to_string(), "slow down (provider: bedrock)");
    assert_eq!(texts(&fold(&events)), "Hel");
}

#[test]
fn a_frame_that_does_not_parse_is_a_decode_failure() {
    let body = [
        stream_of(&[START, HEL]).as_slice(),
        frame_of("contentBlockDelta", "not json").as_slice(),
        stream_of(&[STOPPED, METADATA]).as_slice(),
    ]
    .concat();
    let (events, error) = replay(&body);
    assert_eq!(error.expect("the stream fails").kind(), ErrorKind::Decode);
    assert_eq!(texts(&fold(&events)), "Hel");
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, StreamEvent::Stop { .. }))
    );
}

#[test]
fn an_event_without_a_content_block_index_does_not_parse() {
    let body = stream_of(&[START, ("contentBlockDelta", r#"{"delta":{"text":"x"}}"#)]);
    assert_eq!(
        replay(&body).1.expect("the stream fails").kind(),
        ErrorKind::Decode
    );
}

#[test]
fn a_changed_byte_never_passes_unnoticed() {
    // Both checksums are read: a byte changed anywhere in a frame, its lengths included, is caught.
    for (name, body) in bodies() {
        for at in cuts(&body).into_iter().filter(|&at| at < body.len()) {
            let mut changed = body.clone();
            changed[at] ^= 0x01;
            let error = replay(&changed)
                .1
                .unwrap_or_else(|| panic!("not caught at {at} in {name}"));
            assert_eq!(error.kind(), ErrorKind::Decode, "byte {at} in {name}");
        }
    }
}

#[test]
fn a_reply_that_ends_before_its_last_event_is_incomplete() {
    // Without the metadata: the reply said why it stopped, but not what it used.
    let (events, error) = replay(&stream_of(&[START, HEL, STOPPED]));
    assert_eq!(error.expect("incomplete").kind(), ErrorKind::Network);
    assert_eq!(texts(&fold(&events)), "Hel");
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, StreamEvent::Stop { .. }))
    );
    // Without the stop reason.
    let body = stream_of(&[START, HEL, METADATA]);
    assert_eq!(
        replay(&body).1.expect("incomplete").kind(),
        ErrorKind::Network
    );
    // An empty body.
    assert_eq!(
        replay(&[]).1.expect("incomplete").kind(),
        ErrorKind::Network
    );
}

#[test]
fn the_stop_reason_and_the_metadata_arrive_in_either_order() {
    let first = replay(&stream_of(&[START, HEL, METADATA, STOPPED])).0;
    let second = replay(&stream_of(&[START, HEL, STOPPED, METADATA])).0;
    assert_eq!(format!("{first:?}"), format!("{second:?}"));
    let acc = fold(&first);
    assert_eq!(stop(&acc), StopReason::EndTurn);
    assert_eq!(*acc.usage(), Usage::new(3, 2));
}

#[test]
fn every_stop_reason_the_api_names() {
    for (recorded, expected) in [
        ("end_turn", StopReason::EndTurn),
        ("tool_use", StopReason::ToolUse),
        ("max_tokens", StopReason::MaxTokens),
        ("model_context_window_exceeded", StopReason::MaxTokens),
        ("stop_sequence", StopReason::StopSequence),
        ("content_filtered", StopReason::ContentFilter),
        ("guardrail_intervened", StopReason::ContentFilter),
        (
            "malformed_tool_call",
            StopReason::Unknown("malformed_tool_call".into()),
        ),
        (
            "mcp_interruption",
            StopReason::Unknown("mcp_interruption".into()),
        ),
    ] {
        let stopped = format!(r#"{{"stopReason":"{recorded}"}}"#);
        let body = stream_of(&[START, ("messageStop", stopped.as_str()), METADATA]);
        assert_eq!(stop(&complete(&body)), expected, "{recorded}");
    }
    // No stop reason at all reads as the end of the turn.
    let body = stream_of(&[START, ("messageStop", "{}"), METADATA]);
    assert_eq!(stop(&complete(&body)), StopReason::EndTurn);
}

#[test]
fn an_empty_reply() {
    let acc = complete(&stream_of(&[START, STOPPED, METADATA]));
    assert_eq!(blocks(&acc), [] as [Content; 0]);
    assert_eq!(stop(&acc), StopReason::EndTurn);
    assert_eq!(*acc.usage(), Usage::new(3, 2));
}

#[test]
fn encrypted_reasoning_arrives_in_pieces_and_goes_back_as_one() {
    // Two pieces, each encoded on its own: the base64 of their bytes joined is not their base64
    // joined.
    let body = stream_of(&[
        START,
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"redactedContent":"QQ=="}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"redactedContent":"Qg=="}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        STOPPED,
        METADATA,
    ]);
    let blocks = blocks(&complete(&body));
    let [Content::Reasoning(reasoning)] = &blocks[..] else {
        panic!("one reasoning block: {blocks:?}")
    };
    assert_eq!(
        reasoning,
        &Reasoning {
            text: String::new(),
            signature: None,
            encrypted: Some("QUI=".into()),
        }
    );
    // And it goes back as it came.
    let req = Request::new(ModelId::parse("bedrock/m").unwrap()).with_message(Message::new(
        Role::Assistant,
        vec![Content::Reasoning(reasoning.clone())],
    ));
    assert_eq!(
        request_body(&req).unwrap(),
        json!({
            "messages": [{ "role": "assistant", "content": [{
                "reasoningContent": { "redactedContent": "QUI=" }
            }] }]
        })
    );
}

#[test]
fn what_this_version_does_not_know_is_kept() {
    let body = [
        stream_of(&[
        START,
        ("newKind", r#"{"p":"x","a":1}"#),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":1,"delta":{"citation":{"title":"A paper"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":2,"delta":{"toolResult":{"content":[{"text":"x"}]}}}"#,
        ),
        ("contentBlockDelta", r#"{"contentBlockIndex":2,"delta":{}}"#),
        (
            "contentBlockStart",
            r#"{"contentBlockIndex":3,"start":{"toolUse":{"type":"serverTool","name":"search","toolUseId":"srv_1"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":3}"#),
        ])
        .as_slice(),
        frame_with(&[(":message-type", "notice")], r#"{"x":1}"#).as_slice(),
        stream_of(&[STOPPED, METADATA]).as_slice(),
    ]
    .concat();
    let (events, _) = replay(&body);
    let kinds: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Unknown(unknown) => Some(unknown.kind.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        ["newKind", "citation", "toolResult", "delta", "notice"]
    );
    // The block this version does not know is kept whole, as it started.
    assert!(
        events.iter().any(|event| matches!(
            event,
            StreamEvent::BlockDone { index: 3, content: Content::Unknown(unknown) }
                if unknown.kind == "toolUse" && unknown.raw["toolUse"]["name"] == "search"
        )),
        "{events:?}"
    );
}

#[test]
fn a_call_whose_arguments_arrive_before_it_was_announced() {
    let body = stream_of(&[
        START,
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"a\":"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"1}"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        STOPPED,
        METADATA,
    ]);
    let acc = complete(&body);
    assert_eq!(
        calls(&acc),
        [("tooluse_0".to_owned(), String::new(), json!({ "a": 1 }))]
    );
    assert_eq!(stop(&acc), StopReason::EndTurn);
}

#[test]
fn a_delta_after_its_block_stopped_changes_nothing() {
    let body = stream_of(&[
        START,
        (
            "contentBlockStart",
            r#"{"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"t1","name":"ping"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":"{}"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"toolUse":{"input":" late"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":1,"delta":{"text":"Hel"}}"#,
        ),
        STOPPED,
        METADATA,
    ]);
    let (events, _) = replay(&body);
    let acc = fold(&events);
    assert_eq!(
        calls(&acc),
        [("t1".to_owned(), "ping".to_owned(), json!({}))]
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, StreamEvent::ToolCallEnd { .. }))
            .count(),
        1
    );
    // The text of the next block is its own.
    assert_eq!(texts(&acc), "Hel");
}

#[test]
fn a_start_without_a_call_says_nothing() {
    // `start: {}`: the deltas say what the block holds.
    let body = stream_of(&[
        START,
        ("contentBlockStart", r#"{"contentBlockIndex":0,"start":{}}"#),
        HEL,
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        STOPPED,
        METADATA,
    ]);
    assert_eq!(texts(&complete(&body)), "Hel");
}

#[test]
fn reasoning_that_comes_after_an_empty_start_keeps_its_signature() {
    // Some models announce every block, a reasoning one included, with an empty start.
    let body = stream_of(&[
        START,
        ("contentBlockStart", r#"{"contentBlockIndex":0,"start":{}}"#),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"Hmm"}}}"#,
        ),
        (
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"reasoningContent":{"signature":"sig"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        STOPPED,
        METADATA,
    ]);
    assert_eq!(
        thoughts(&complete(&body)),
        [Reasoning {
            text: "Hmm".into(),
            signature: Some("sig".into()),
            encrypted: None,
        }]
    );
}

#[test]
fn a_call_that_comes_without_an_id() {
    let body = stream_of(&[
        START,
        (
            "contentBlockStart",
            r#"{"contentBlockIndex":0,"start":{"toolUse":{"name":"ping"}}}"#,
        ),
        ("contentBlockStop", r#"{"contentBlockIndex":0}"#),
        STOPPED,
        METADATA,
    ]);
    assert_eq!(
        calls(&complete(&body)),
        [("tooluse_0".to_owned(), "ping".to_owned(), json!({}))]
    );
}

// ---- Properties ----

#[test]
fn every_cut_decodes_the_same() {
    for (name, body) in bodies() {
        let expected = format!("{:?}", decode(&[body.as_slice()]));
        for at in cuts(&body) {
            assert_eq!(
                format!("{:?}", decode(&[&body[..at], &body[at..]])),
                expected,
                "cut at {at} in {name}"
            );
        }
    }
}

#[test]
fn stopping_at_any_point_leaves_a_prefix_of_the_reply() {
    for (name, body) in bodies() {
        let (whole, whole_error) = replay(&body);
        assert!(whole_error.is_none(), "{name}");
        let reported = opening(&whole);
        for at in cuts(&body).into_iter().filter(|&at| at < body.len()) {
            let (events, error) = replay(&body[..at]);
            assert!(
                reported.starts_with(opening(&events)),
                "stopped at {at} in {name}"
            );
            assert_eq!(
                error.expect("a stopped reply fails").kind(),
                ErrorKind::Network,
                "stopped at {at} in {name}"
            );
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, StreamEvent::Stop { .. })),
                "stopped at {at} in {name}"
            );
        }
    }
}

#[test]
fn usage_never_decreases_in_any_prefix_of_any_recording() {
    for (name, body) in bodies() {
        let mut last = (0, 0);
        for at in cuts(&body) {
            let (events, _) = replay(&body[..at]);
            let acc = fold(&events);
            let now = (acc.usage().total_input(), acc.usage().output);
            assert!(
                now.0 >= last.0 && now.1 >= last.1,
                "prefix {at} in {name}: {last:?} → {now:?}"
            );
            last = now;
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Network chunks end anywhere: inside a frame's prelude, inside its headers, inside a
    /// multi-byte character of its payload.
    #[test]
    fn network_chunking_does_not_matter(sizes in prop::collection::vec(0usize..3000, 1..12)) {
        for (name, body) in bodies() {
            let expected = format!("{:?}", decode(&[body.as_slice()]));
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < body.len() {
                let end = (at + sizes[at % sizes.len()]).clamp(at + 1, body.len());
                chunks.push(&body[at..end]);
                at = end;
            }
            prop_assert_eq!(format!("{:?}", decode(&chunks)), expected, "{}", name);
        }
    }
}
