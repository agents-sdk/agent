//! Recorded Messages streams through the whole pure pipeline: SSE decoding → event mapping →
//! normalization → accumulation. Each recording is also replayed split at random byte positions and
//! once at every single byte, which is where stream parsers usually break.

// `Role` and `ToolCall` are used by the cross-protocol test, which needs `openai`.
#![cfg_attr(not(feature = "openai"), allow(unused_imports))]

use proptest::prelude::*;
use serde_json::json;

use super::{MessagesDecoder, PROVIDER, Quirks, request_body};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Message, ModelId, Request, Role,
    StopReason, StreamEvent, ToolCall, Usage,
};

const TEXT: &str = include_str!("../../../../testdata/anthropic/text.sse");
const TOOL_CALL: &str = include_str!("../../../../testdata/anthropic/tool_call.sse");
const PARALLEL_TOOL_CALLS: &str =
    include_str!("../../../../testdata/anthropic/parallel_tool_calls.sse");
const THINKING: &str = include_str!("../../../../testdata/anthropic/thinking.sse");
const REDACTED_THINKING: &str =
    include_str!("../../../../testdata/anthropic/redacted_thinking.sse");
const TOOL_CALL_CUT: &str =
    include_str!("../../../../testdata/anthropic/tool_call_cut_by_max_tokens.sse");
const MAX_TOKENS: &str = include_str!("../../../../testdata/anthropic/max_tokens.sse");
const STOP_SEQUENCE: &str = include_str!("../../../../testdata/anthropic/stop_sequence.sse");
const CITATIONS: &str = include_str!("../../../../testdata/anthropic/citations.sse");
const GATEWAY: &str = include_str!("../../../../testdata/anthropic/gateway_null_usage.sse");
const SERVER_TOOLS: &str = include_str!("../../../../testdata/anthropic/server_tools.sse");
const SERVER_TOOL_WHOLE_INPUT: &str =
    include_str!("../../../../testdata/anthropic/server_tool_whole_input.sse");
const DEFERRED_TOOL_INPUT: &str =
    include_str!("../../../../testdata/anthropic/deferred_tool_input.sse");
const REFUSAL: &str = include_str!("../../../../testdata/anthropic/refusal.sse");
const FALLBACK: &str = include_str!("../../../../testdata/anthropic/fallback_block.sse");
const ERROR: &str = include_str!("../../../../testdata/anthropic/error_midstream.sse");
const CUT: &str = include_str!("../../../../testdata/anthropic/cut_off.sse");
const UNKNOWN: &str = include_str!("../../../../testdata/anthropic/unknown_events.sse");

const EVERY: &[&str] = &[
    TEXT,
    TOOL_CALL,
    PARALLEL_TOOL_CALLS,
    THINKING,
    REDACTED_THINKING,
    TOOL_CALL_CUT,
    MAX_TOKENS,
    STOP_SEQUENCE,
    CITATIONS,
    GATEWAY,
    SERVER_TOOLS,
    SERVER_TOOL_WHOLE_INPUT,
    DEFERRED_TOOL_INPUT,
    REFUSAL,
    FALLBACK,
    ERROR,
    CUT,
    UNKNOWN,
];

/// Feeds `chunks` to a fresh decoder and returns everything it produced.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (current, mut out) = chunks.iter().fold(
        (MessagesDecoder::new(&Quirks::anthropic()), Vec::new()),
        |(current, mut out), chunk| {
            let (current, events) = current.feed(chunk);
            out.extend(events);
            (current, out)
        },
    );
    out.extend(current.finish());
    out
}

/// What a decoder made of one stream.
struct Reply {
    events: Vec<StreamEvent>,
    error: Option<Error>,
    acc: Accumulator,
}

impl Reply {
    fn of(body: &str) -> Self {
        Self::from(decode(&[body.as_bytes()]))
    }

    fn from(items: Vec<Result<StreamEvent, Error>>) -> Self {
        let mut events = Vec::new();
        let mut error = None;
        for item in items {
            match item {
                Ok(event) => events.push(event),
                Err(err) => error = Some(err),
            }
        }
        let acc = events.iter().fold(Accumulator::new(), Accumulator::apply);
        Self { events, error, acc }
    }

    /// A recording that ended well: no error, and every ordering rule holds.
    fn complete(self) -> Self {
        assert!(self.error.is_none(), "{:?}", self.error);
        check_order(&self.events).unwrap();
        self
    }

    /// `(input, cache read, cache write, output, reasoning)` of the final usage.
    fn usage(&self) -> (u64, u64, u64, u64, u64) {
        let usage = self.acc.usage();
        (
            usage.input,
            usage.cache_read,
            usage.cache_write,
            usage.output,
            usage.reasoning,
        )
    }
}

/// The names and executors of every tool call the stream announced.
fn calls(events: &[StreamEvent]) -> Vec<(String, Executor)> {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::ToolCallStart { name, executor, .. } => Some((name.clone(), *executor)),
            _ => None,
        })
        .collect()
}

fn kinds(items: Vec<Result<StreamEvent, Error>>) -> Vec<Result<StreamEvent, ErrorKind>> {
    items
        .into_iter()
        .map(|item| item.map_err(|err| err.kind()))
        .collect()
}

#[test]
fn text() {
    let reply = Reply::of(TEXT).complete();
    assert_eq!(reply.acc.message().text(), "ready.");
    let meta = reply.acc.message().meta;
    assert_eq!(
        (
            meta.provider.as_deref(),
            meta.model.as_deref(),
            meta.response_id.as_deref(),
        ),
        (
            Some(PROVIDER),
            Some("claude-sonnet-4-6"),
            Some("msg_011CfLcYw9V5jZGSZLPkBUyZ"),
        )
    );
    assert_eq!(reply.usage(), (26, 0, 0, 5, 0));
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn tool_call() {
    let reply = Reply::of(TOOL_CALL).complete();
    let message = reply.acc.message();
    let call = message.tool_calls().next().unwrap();
    assert_eq!(
        (call.id.as_str(), call.name.as_str(), call.executor),
        (
            "toolu_01GmCL1fghqcG9yf4uWRdvv4",
            "subtract",
            Executor::Client
        )
    );
    assert_eq!(call.args, json!({ "x": 2, "y": 5 }));
    // The empty fragment the API sends first carries no argument text.
    assert!(
        !reply.events.iter().any(
            |event| matches!(event, StreamEvent::ToolCallDelta { json, .. } if json.is_empty())
        )
    );
    assert_eq!(reply.usage(), (703, 0, 0, 69, 0));
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn parallel_tool_calls() {
    let reply = Reply::of(PARALLEL_TOOL_CALLS).complete();
    assert_eq!(
        reply.acc.message().text(),
        "I'll call both tools simultaneously right now!"
    );
    let calls = calls(&reply.events);
    assert_eq!(
        calls,
        [
            ("lookup_harbor_label".to_owned(), Executor::Client),
            ("lookup_orchard_label".to_owned(), Executor::Client),
        ]
    );
    let message = reply.acc.message();
    assert!(
        message
            .tool_calls()
            .all(|call| call.args == json!({}) && call.executor == Executor::Client)
    );
    assert_eq!(reply.usage(), (700, 0, 0, 70, 0));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn thinking_keeps_its_signature() {
    let reply = Reply::of(THINKING).complete();
    let content = reply.acc.message().content;
    assert!(matches!(
        &content[0],
        Content::Reasoning(reasoning)
            if reasoning.text == "144"
                && reasoning.signature.as_deref().is_some_and(|s| s.starts_with("EvgBCpIBCBIYAipAKnhWKgywsbqL0MYDI"))
    ));
    assert_eq!(reply.acc.message().text(), "144");
    // Thinking tokens are part of the output and reported apart.
    assert_eq!(reply.usage(), (68, 0, 0, 13, 7));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn redacted_thinking_is_kept_encrypted() {
    let reply = Reply::of(REDACTED_THINKING).complete();
    let content = reply.acc.message().content;
    assert!(matches!(
        &content[0],
        Content::Reasoning(reasoning)
            if reasoning.text.is_empty()
                && reasoning.signature.is_none()
                && reasoning.encrypted.as_deref().is_some_and(|d| d.starts_with("EvcBCpIBCBIYAipAAAq97Z7w0"))
    ));
    assert_eq!(reply.acc.message().text(), "OK");
    assert_eq!(reply.usage(), (100, 0, 0, 13, 7));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_tool_call_cut_by_max_tokens_keeps_its_unfinished_arguments() {
    let reply = Reply::of(TOOL_CALL_CUT).complete();
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::MaxTokens));
    let call = reply.acc.message().tool_calls().next().cloned().unwrap();
    assert_eq!(call.name, "subtract");
    // No longer JSON: kept as written, so the model can be shown what went wrong.
    assert_eq!(call.args, json!("{\"x\": 2, \"y\": 5"));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn max_tokens_after_a_complete_block() {
    let reply = Reply::of(MAX_TOKENS).complete();
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::MaxTokens));
    assert!(reply.acc.message().text().ends_with("allowing the Sun"));
    assert_eq!(reply.usage(), (33, 0, 0, 64, 0));
}

#[test]
fn stop_sequence_without_any_content() {
    let reply = Reply::of(STOP_SEQUENCE).complete();
    assert_eq!(reply.acc.message().content, Vec::<Content>::new());
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::StopSequence));
    assert_eq!(reply.usage(), (18, 0, 0, 1, 0));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn cache_usage_and_citations() {
    let reply = Reply::of(CITATIONS).complete();
    // The API counts uncached input, cache reads and cache writes apart; so does the spec.
    assert_eq!(reply.usage(), (4, 15948, 96, 69, 0));
    assert_eq!(reply.acc.usage().total_input(), 16048);
    let content = reply.acc.message().content;
    assert_eq!(content.len(), 2);
    let Content::Text(text) = &content[1] else {
        panic!("the second block is text, {content:?}")
    };
    assert_eq!(
        text.annotations,
        vec![Annotation::Citation {
            url: None,
            title: Some("Northwind Outfitters store policy".into()),
            quote: Some(
                "15.3 The store answers every customs request within 71 business hours and \
                 confirms the outcome by email, quoting this section's number.\n"
                    .into()
            ),
        }]
    );
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_gateway_sends_nulls_and_a_done_line() {
    let reply = Reply::of(GATEWAY).complete();
    assert_eq!(reply.usage(), (32, 0, 0, 16, 0));
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::MaxTokens));
    assert_eq!(
        reply.acc.message().text(),
        "A solar eclipse occurs when the Moon passes directly between the Earth and the Sun,"
    );
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn server_tools_are_shown_as_calls_and_kept_whole() {
    let reply = Reply::of(SERVER_TOOLS).complete();
    // The call is visible while it streams, and it is the provider that ran it.
    assert_eq!(
        calls(&reply.events),
        [("echo".to_owned(), Executor::Provider)]
    );
    // The message keeps the original blocks, input completed, so they go back as they came.
    let message = reply.acc.message();
    let [call, result, text] = message.content.as_slice() else {
        panic!("three blocks, {:?}", message.content)
    };
    let (Content::Unknown(call), Content::Unknown(result), Content::Text(text)) =
        (call, result, text)
    else {
        panic!("two unknown blocks and text, {call:?} {result:?}")
    };
    assert_eq!(
        (call.kind.as_str(), call.provider.as_deref()),
        ("mcp_tool_use", Some(PROVIDER))
    );
    assert_eq!(call.raw["input"], json!({ "message": "hello world" }));
    assert_eq!(call.raw["server_name"], "echo");
    assert_eq!(result.kind, "mcp_tool_result");
    assert_eq!(
        result.raw["tool_use_id"],
        "mcptoolu_017CuqaJcXe5ZHJjaz3KS1AT"
    );
    assert_eq!(
        text.text,
        "The echo tool responded back with: **hello world**\n\nIt simply echoed back the exact \
         message that was sent to it."
    );
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_server_tool_may_arrive_with_its_whole_input() {
    let reply = Reply::of(SERVER_TOOL_WHOLE_INPUT).complete();
    // One input is streamed, the other arrives whole; both are calls the provider runs.
    assert_eq!(
        calls(&reply.events),
        [
            ("code_execution".to_owned(), Executor::Provider),
            ("web_fetch".to_owned(), Executor::Provider)
        ]
    );
    assert!(
        reply
            .events
            .iter()
            .any(|event| matches!(event, StreamEvent::ToolCallDelta { index: 1, json } if json == r#"{"url":"https://example.com"}"#)),
        "{:?}",
        reply.events
    );
    let message = reply.acc.message();
    let fetched = message
        .content
        .iter()
        .find_map(|content| match content {
            Content::Unknown(unknown) if unknown.raw["name"] == "web_fetch" => {
                Some(unknown.raw["input"].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(fetched, json!({ "url": "https://example.com" }));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_deferred_tool_call_arrives_with_its_whole_input() {
    let reply = Reply::of(DEFERRED_TOOL_INPUT).complete();
    let call = reply.acc.message().tool_calls().next().cloned().unwrap();
    assert_eq!(
        (call.name.as_str(), call.executor),
        ("rollDie", Executor::Client)
    );
    assert_eq!(call.args, json!({ "player": "player1" }));
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_refusal_is_the_content_filter() {
    let reply = Reply::of(REFUSAL).complete();
    assert_eq!(reply.acc.message().content, Vec::<Content>::new());
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::ContentFilter));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn a_block_this_version_does_not_know_is_kept_whole() {
    let reply = Reply::of(FALLBACK).complete();
    assert!(matches!(
        &reply.acc.message().content[0],
        Content::Unknown(unknown)
            if unknown.kind == "fallback" && unknown.raw["to"]["model"] == "claude-opus-4-8"
    ));
    assert_eq!(
        reply.acc.message().text(),
        "The printing press was invented by Johannes Gutenberg around 1440."
    );
    assert_eq!(reply.usage(), (412, 0, 0, 264, 0));
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn events_this_version_does_not_know_are_kept() {
    let reply = Reply::of(UNKNOWN).complete();
    let kept: Vec<&str> = reply
        .events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Unknown(unknown) => Some(unknown.kind.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(kept, ["queue_update", "stdout_delta"]);
    assert!(matches!(
        &reply.acc.message().content[0],
        Content::Unknown(unknown)
            if unknown.kind == "code_execution_result"
                && unknown.provider.as_deref() == Some(PROVIDER)
    ));
    assert_eq!(reply.acc.message().text(), "Recovered.");
    assert_eq!(
        reply.acc.stop_reason(),
        Some(&StopReason::Unknown("pause_turn".into()))
    );
    insta::assert_debug_snapshot!(reply.events);
}

#[test]
fn an_error_event_ends_the_stream_with_partial_content() {
    let reply = Reply::of(ERROR);
    let error = reply.error.unwrap();
    assert_eq!(error.kind(), ErrorKind::Overloaded);
    assert_eq!(error.to_string(), "overloaded (provider: anthropic)");
    assert_eq!(reply.acc.message().text(), "Partial an");
    assert!(
        !reply
            .events
            .iter()
            .any(|event| matches!(event, StreamEvent::Stop { .. }))
    );
}

#[test]
fn a_cut_connection_is_a_network_error_with_partial_content() {
    let reply = Reply::of(CUT);
    assert_eq!(reply.error.unwrap().kind(), ErrorKind::Network);
    assert_eq!(reply.acc.message().text(), "ready");
}

#[test]
fn a_missing_message_stop_after_the_stop_reason_still_stops() {
    // Nothing follows the stop reason but `message_stop`. The cut is made by position: the
    // recordings keep whatever line endings the checkout gives them.
    let at = TEXT.rfind("event: message_stop").unwrap();
    let reply = Reply::of(&TEXT[..at]).complete();
    assert_eq!(reply.acc.stop_reason(), Some(&StopReason::EndTurn));
}

fn sent(message: Message) -> Json {
    let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-6").unwrap())
        .with_max_output_tokens(64)
        .with_message(Message::user("12 × 12?"))
        .with_message(message);
    request_body(&req, &Quirks::anthropic()).unwrap()["messages"][1]["content"].clone()
}

/// What went back, as blocks: a lone text block travels as a plain string.
#[cfg(feature = "openai")]
fn sent_blocks(message: Message) -> Vec<Json> {
    match sent(message) {
        Json::Array(blocks) => blocks,
        Json::String(text) => vec![json!({ "type": "text", "text": text })],
        other => panic!("a string or an array of blocks, {other:?}"),
    }
}

#[test]
fn a_decoded_reply_goes_back_as_it_came() {
    let reply = Reply::of(THINKING).complete();
    let Content::Reasoning(reasoning) = &reply.acc.message().content[0] else {
        panic!("thinking first")
    };
    assert_eq!(
        sent(reply.acc.message()),
        json!([
            { "type": "thinking", "thinking": "144", "signature": reasoning.signature },
            { "type": "text", "text": "144" }
        ])
    );

    let reply = Reply::of(TOOL_CALL).complete();
    assert_eq!(
        sent(reply.acc.message()),
        json!([{
            "type": "tool_use",
            "id": "toolu_01GmCL1fghqcG9yf4uWRdvv4",
            "name": "subtract",
            "input": { "x": 2, "y": 5 }
        }])
    );

    let reply = Reply::of(SERVER_TOOLS).complete();
    let back = sent(reply.acc.message());
    assert_eq!(back.as_array().unwrap().len(), 3);
    assert_eq!(back[0]["type"], "mcp_tool_use");
    assert_eq!(back[0]["input"], json!({ "message": "hello world" }));
    assert_eq!(back[1]["type"], "mcp_tool_result");
}

/// A reply decoded from Anthropic, written for Chat Completions and read back for Anthropic keeps
/// its text and tool calls. Reasoning does not survive the trip: Chat Completions cannot carry a
/// signature, so it is dropped by rule.
#[cfg(feature = "openai")]
#[test]
fn a_reply_survives_a_round_trip_through_chat_completions() {
    use crate::ai::protocols::openai_chat::{Quirks, request_body as chat_request_body};

    for body in [TEXT, TOOL_CALL, PARALLEL_TOOL_CALLS, THINKING] {
        let original = Reply::of(body).complete().acc.message();
        let req = Request::new(ModelId::parse("anthropic/claude-sonnet-4-6").unwrap())
            .with_max_output_tokens(64)
            .with_message(original.clone());
        let chat = chat_request_body(&req, &Quirks::openai()).unwrap();
        let assistant = &chat["messages"][0];
        let mut back = Message::new(Role::Assistant, Vec::new());
        if let Some(text) = assistant["content"].as_str() {
            back = back.with(Content::text(text));
        }
        for call in assistant["tool_calls"].as_array().into_iter().flatten() {
            back = back.with(Content::ToolCall(ToolCall::new(
                call["id"].as_str().unwrap(),
                call["function"]["name"].as_str().unwrap(),
                serde_json::from_str(call["function"]["arguments"].as_str().unwrap()).unwrap(),
            )));
        }
        let kept: Vec<Json> = original
            .content
            .iter()
            .filter(|content| !matches!(content, Content::Reasoning(_)))
            .map(|content| match content {
                Content::Text(text) => json!({ "type": "text", "text": text.text }),
                Content::ToolCall(call) => {
                    json!({ "type": "tool_use", "id": call.id.as_str(), "name": call.name, "input": call.args })
                }
                other => panic!("unexpected content {other:?}"),
            })
            .collect();
        assert_eq!(sent_blocks(back), kept, "{body}");
    }
}

fn pieces(bytes: &[u8], cuts: &[prop::sample::Index]) -> Vec<Vec<u8>> {
    let mut points: Vec<usize> = cuts.iter().map(|cut| cut.index(bytes.len() + 1)).collect();
    points.sort_unstable();
    points.dedup();
    let mut out = Vec::new();
    let mut last = 0;
    for point in points.into_iter().chain([bytes.len()]) {
        out.push(bytes[last..point].to_vec());
        last = point;
    }
    out
}

proptest! {
    /// However the network splits a recording, the decoder produces the same events.
    #[test]
    fn network_chunking_does_not_matter(
        body in prop::sample::select(EVERY.to_vec()),
        cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..80),
    ) {
        let bytes = body.as_bytes();
        let whole = kinds(decode(&[bytes]));
        let split = pieces(bytes, &cuts);
        let chunks: Vec<&[u8]> = split.iter().map(Vec::as_slice).collect();
        prop_assert_eq!(kinds(decode(&chunks)), whole);
    }
}

#[test]
fn every_single_split_decodes_the_same() {
    for body in EVERY {
        let bytes = body.as_bytes();
        let whole = kinds(decode(&[bytes]));
        for cut in 0..=bytes.len() {
            assert_eq!(
                kinds(decode(&[&bytes[..cut], &bytes[cut..]])),
                whole,
                "{body:?} cut at byte {cut}"
            );
        }
    }
}

#[test]
fn stopping_at_any_point_leaves_a_prefix_of_the_reply() {
    let started = |events: &[StreamEvent]| {
        events
            .iter()
            .filter(|event| matches!(event, StreamEvent::ToolCallStart { .. }))
            .count()
    };
    for body in EVERY {
        let bytes = body.as_bytes();
        let full = Reply::of(body);
        for cut in 0..=bytes.len() {
            let partial = Reply::from(decode(&[&bytes[..cut]]));
            assert!(
                full.acc
                    .message()
                    .text()
                    .starts_with(&partial.acc.message().text()),
                "{body:?} at {cut}"
            );
            assert!(
                started(&full.events) >= started(&partial.events),
                "{body:?} at {cut}"
            );
        }
    }
}

#[test]
fn usage_never_decreases_in_any_prefix_of_any_recording() {
    for body in EVERY {
        let bytes = body.as_bytes();
        for cut in 0..=bytes.len() {
            let mut previous = Usage::default();
            for event in Reply::from(decode(&[&bytes[..cut]])).events {
                if let StreamEvent::Usage(usage) = event {
                    assert!(
                        usage.total_input() >= previous.total_input()
                            && usage.output >= previous.output
                            && usage.reasoning >= previous.reasoning,
                        "{body:?} at {cut}: {previous:?} then {usage:?}"
                    );
                    previous = usage;
                }
            }
        }
    }
}
