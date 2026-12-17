//! Recorded Responses API bodies through the whole pure pipeline: SSE decoding → event mapping →
//! normalization → accumulation, for replies and for the requests a reply becomes. Every body is
//! also replayed split at random byte positions and at single byte positions, stopped at each of
//! them, and with Windows line endings, which is where stream parsers usually break.

use proptest::prelude::*;
use serde_json::{Map, json};

use super::{Quirks, ResponsesDecoder, request_body};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, JsonSchema, Media, Message, ModelId,
    ProviderState, Reasoning, Request, Role, StopReason, StreamEvent, ToolCall, ToolResult,
    ToolSpec, Usage,
};

// Recorded replies, as the API sent them.
const TEXT: &str = include_str!("../../../../testdata/openai_responses/text.sse");
const TOOL_CALL: &str = include_str!("../../../../testdata/openai_responses/tool_call.sse");
const PARALLEL_TOOL_CALLS: &str =
    include_str!("../../../../testdata/openai_responses/parallel_tool_calls.sse");
const TOOL_CALL_CUT: &str =
    include_str!("../../../../testdata/openai_responses/tool_call_cut_by_max_tokens.sse");
const MAX_TOKENS: &str = include_str!("../../../../testdata/openai_responses/max_tokens.sse");
const REASONING_SUMMARY: &str =
    include_str!("../../../../testdata/openai_responses/reasoning_summary.sse");
const REFUSAL: &str = include_str!("../../../../testdata/openai_responses/refusal.sse");
const WEB_SEARCH: &str =
    include_str!("../../../../testdata/openai_responses/web_search_and_citations.sse");
const CACHED_USAGE: &str = include_str!("../../../../testdata/openai_responses/cached_usage.sse");
const REASONING_THEN_TOOL_CALL: &str =
    include_str!("../../../../testdata/openai_responses/reasoning_then_tool_call.sse");
const ERROR_EVENT: &str = include_str!("../../../../testdata/openai_responses/error_event.sse");
const CUSTOM_TOOL_CALL: &str =
    include_str!("../../../../testdata/openai_responses/custom_tool_call.sse");
const ID_ROTATION: &str = include_str!("../../../../testdata/openai_responses/id_rotation.sse");
// Written from recorded frames; see the README next to them.
const CONTENT_FILTER: &str =
    include_str!("../../../../testdata/openai_responses/content_filter.sse");
const EMPTY: &str = include_str!("../../../../testdata/openai_responses/empty.sse");
const ERROR_MIDSTREAM: &str =
    include_str!("../../../../testdata/openai_responses/error_midstream.sse");
const REASONING_TEXT: &str =
    include_str!("../../../../testdata/openai_responses/reasoning_text.sse");

/// Every reply, recorded or written, for the properties that must hold for all of them.
const BODIES: [&str; 17] = [
    TEXT,
    TOOL_CALL,
    PARALLEL_TOOL_CALLS,
    TOOL_CALL_CUT,
    MAX_TOKENS,
    REASONING_SUMMARY,
    REFUSAL,
    WEB_SEARCH,
    CACHED_USAGE,
    REASONING_THEN_TOOL_CALL,
    ERROR_EVENT,
    CUSTOM_TOOL_CALL,
    ID_ROTATION,
    CONTENT_FILTER,
    EMPTY,
    ERROR_MIDSTREAM,
    REASONING_TEXT,
];

// Recorded requests, for what a conversation must come back as.
const RECORDED_TOOL_CALL: &str =
    include_str!("../../../../testdata/openai_responses/recorded_request_tool_call.json");
const RECORDED_CROSS_PROVIDER: &str =
    include_str!("../../../../testdata/openai_responses/recorded_request_cross_provider.json");
const RECORDED_REASONING_AND_IMAGE: &str =
    include_str!("../../../../testdata/openai_responses/recorded_request_reasoning_and_image.json");
const RECORDED_SYSTEM: &str = include_str!(
    "../../../../testdata/openai_responses/recorded_request_mid_conversation_system.json"
);
/// The request Rig sent after the reply in `REASONING_THEN_TOOL_CALL`.
const RECORDED_FOLLOW_UP: &str =
    include_str!("../../../../testdata/openai_responses/recorded_request_follow_up.json");

/// Decodes a body delivered in network chunks.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (decoder, mut out) = chunks.iter().fold(
        (ResponsesDecoder::new(&Quirks::openai()), Vec::new()),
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
                Content::Text(t) => format!(
                    "Done({index}, Text, {} chars, {} annotations)",
                    t.text.chars().count(),
                    t.annotations.len()
                ),
                Content::Reasoning(r) => format!(
                    "Done({index}, Reasoning, {} chars, id {:?}, encrypted {:?})",
                    r.text.chars().count(),
                    r.signature.as_deref().map(|id| &id[..14]),
                    r.encrypted.as_deref().map(str::len)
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
            StreamEvent::Usage(usage) => format!("Usage({usage:?})"),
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

#[test]
fn text() {
    let acc = complete(TEXT);
    let reply = acc.message();
    let [Content::Text(text)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(
        text.text,
        "A solar eclipse occurs when the moon passes between the Earth and the sun, blocking all \
         or part of the sun's light. This alignment causes the moon to cast a shadow on Earth, \
         creating phenomena such as a partial, total, or annular eclipse, depending on the \
         observer's location and the distances between the Earth, moon, and sun. During a total \
         solar eclipse, the sun's corona becomes visible, offering a unique astronomical event."
    );
    assert_eq!(text.annotations, []);
    assert_eq!(*acc.usage(), Usage::new(35, 89));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    let meta = acc.message().meta;
    assert_eq!(meta.provider.as_deref(), Some("openai"));
    assert_eq!(meta.model.as_deref(), Some("gpt-4o-2024-08-06"));
    assert_eq!(
        meta.response_id.as_deref(),
        Some("resp_077dacab6f1410f2006ab394caaa6c87d0a283f932c1b97099")
    );
    // The response was stored: its id is what continues it.
    assert_eq!(
        meta.state,
        Some(ProviderState::new(
            "openai",
            json!("resp_077dacab6f1410f2006ab394caaa6c87d0a283f932c1b97099")
        ))
    );
    insta::assert_debug_snapshot!(shape(&replay(TEXT.as_bytes()).0));
}

#[test]
fn a_tool_call() {
    let acc = complete(TOOL_CALL);
    assert_eq!(
        calls(&acc),
        [(
            "call_AuFxd1Vs7yR79tB3msYfeCb3".into(),
            "subtract".into(),
            json!({ "x": 2, "y": 5 })
        )]
    );
    assert_eq!(*acc.usage(), Usage::new(120, 18));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(replay(TOOL_CALL.as_bytes()).0);
}

#[test]
fn parallel_tool_calls_keep_their_order() {
    let acc = complete(PARALLEL_TOOL_CALLS);
    assert_eq!(
        calls(&acc)
            .iter()
            .map(|(id, name, _)| (id.as_str(), name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("call_M49dv2kEiaRPAsPyhQ9Guj88", "lookup_harbor_label"),
            ("call_AwizH3KraQxkkCNXzpcoSZuP", "lookup_orchard_label")
        ]
    );
    assert_eq!(*acc.usage(), Usage::new(160, 49));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(replay(PARALLEL_TOOL_CALLS.as_bytes()).0);
}

#[test]
fn a_tool_call_cut_by_the_token_limit_keeps_the_arguments_as_written() {
    let acc = complete(TOOL_CALL_CUT);
    assert_eq!(
        calls(&acc),
        [(
            "call_T0C9Gu879up6CnnJ1Dgryjq5".into(),
            "add".into(),
            json!("{\"x\":48151")
        )]
    );
    assert_eq!(*acc.usage(), Usage::new(83, 16));
    assert_eq!(acc.stop_reason(), Some(&StopReason::MaxTokens));
    insta::assert_debug_snapshot!(shape(&replay(TOOL_CALL_CUT.as_bytes()).0));
}

#[test]
fn the_token_limit_inside_reasoning_outputs_only_that_reasoning() {
    let acc = complete(MAX_TOKENS);
    let reply = acc.message();
    let [Content::Reasoning(reasoning)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(reasoning.text, "");
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("rs_08e4e51a907b276e006ab2b526fc6087d08ba55d2c7ab52052")
    );
    assert_eq!(
        reasoning.encrypted.as_deref().map(|e| &e[..12]),
        Some("gAAAAABqsrUn")
    );
    // All 32 output tokens were reasoning tokens.
    assert_eq!(*acc.usage(), Usage::new(20, 32).with_reasoning(32));
    assert_eq!(acc.stop_reason(), Some(&StopReason::MaxTokens));
    insta::assert_debug_snapshot!(shape(&replay(MAX_TOKENS.as_bytes()).0));
}

#[test]
fn a_reasoning_summary_is_reasoning() {
    let acc = complete(REASONING_SUMMARY);
    let reply = acc.message();
    let [Content::Reasoning(reasoning), Content::Text(text)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(
        reasoning.text,
        "**Calculating multiples of six**\n\nI need to calculate how many multiples of 6 are \
         below 400. So, I’ll take the floor of 399 divided by 6, which gives me 66. Then, for \
         numbers that are divisible by both 6 and 9, I'll find the least common multiple, which \
         is 18. Checking how many multiples of 18 are below 400, I find that it's 22. Finally, \
         the difference is 66 minus 22, which is 44."
    );
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("rs_0e2de29183b32bbd006ab2b4783d2c87d092f3c232d304a490")
    );
    assert_eq!(
        reasoning.encrypted.as_deref().map(|e| &e[..12]),
        Some("gAAAAABqsrR5")
    );
    assert_eq!(text.text, "44");
    assert_eq!(*acc.usage(), Usage::new(51, 53).with_reasoning(46));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_debug_snapshot!(shape(&replay(REASONING_SUMMARY.as_bytes()).0));
}

#[test]
fn a_refusal_is_text_and_ends_on_the_content_filter() {
    for body in [REFUSAL, CONTENT_FILTER] {
        let acc = complete(body);
        assert_eq!(
            reply_text(&acc),
            "I'm sorry, I can't assist with that.",
            "{body}"
        );
        assert_eq!(*acc.usage(), Usage::new(43, 11));
        assert_eq!(acc.stop_reason(), Some(&StopReason::ContentFilter));
    }
    insta::assert_debug_snapshot!(replay(REFUSAL.as_bytes()).0);
    insta::assert_debug_snapshot!(shape(&replay(CONTENT_FILTER.as_bytes()).0));
}

#[test]
fn a_provider_run_tool_and_its_events_are_kept_as_they_came() {
    let acc = complete(WEB_SEARCH);
    let reply = acc.message();
    let [reasoning, search, _, message] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert!(matches!(reasoning, Content::Reasoning(_)));
    let Content::Unknown(search) = search else {
        panic!("{search:?}")
    };
    assert_eq!(search.kind, "web_search_call");
    assert_eq!(search.provider.as_deref(), Some("openai"));
    assert_eq!(
        search.raw["id"],
        "ws_0c9ee5501411c397016abc42d9431887d09c20dbe18aa45379"
    );
    assert_eq!(search.raw["status"], "completed");
    let Content::Text(message) = message else {
        panic!("{message:?}")
    };
    assert_eq!(
        message.text,
        "The latest stable Rust release is **Rust 1.98.1**, released on **September 3, 2026**. \
         ([blog.rust-lang.org](https://blog.rust-lang.org/releases/latest/?utm_source=openai))"
    );
    assert_eq!(
        message.annotations,
        [Annotation::Citation {
            url: Some("https://blog.rust-lang.org/releases/latest/?utm_source=openai".into()),
            title: Some("Announcing Rust 1.98.1 | Rust Blog".into()),
            quote: None,
        }]
    );
    assert_eq!(
        acc.unknown_events()
            .iter()
            .map(|u| u.kind.as_str())
            .collect::<Vec<_>>(),
        [
            "response.web_search_call.in_progress",
            "response.web_search_call.searching",
            "response.web_search_call.completed"
        ]
    );
    assert_eq!(*acc.usage(), Usage::new(8610, 136).with_reasoning(89));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    // Nothing to continue: the response was not stored.
    assert_eq!(acc.message().meta.state, None);
    insta::assert_debug_snapshot!(shape(&replay(WEB_SEARCH.as_bytes()).0));
}

#[test]
fn cache_reads_and_writes_are_counted_apart_from_the_input() {
    let acc = complete(CACHED_USAGE);
    // 7279 input tokens on the wire: 7232 read from the cache, 44 written to it, 3 uncached.
    assert_eq!(*acc.usage(), Usage::new(3, 18).with_cache(7232, 44));
    assert_eq!(acc.usage().total_input(), 7279);
    assert_eq!(acc.usage().cost, None, "no price is known here");
    insta::assert_debug_snapshot!(shape(&replay(CACHED_USAGE.as_bytes()).0));
}

#[test]
fn reasoning_then_a_message_then_a_tool_call() {
    let acc = complete(REASONING_THEN_TOOL_CALL);
    let reply = acc.message();
    let [reasoning, message, _] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    let Content::Reasoning(reasoning) = reasoning else {
        panic!("{reasoning:?}")
    };
    assert_eq!(reasoning.text, "");
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("rs_0645eb46766b636c016abf34b83b8c87d0b7ffea80448d6a5e")
    );
    assert_eq!(
        reasoning.encrypted.as_deref().map(|e| &e[..12]),
        Some("gAAAAABqvzS4")
    );
    assert!(
        matches!(message, Content::Text(t) if t.text == "I’ll quickly check the current weather in Paris now."),
        "{message:?}"
    );
    assert_eq!(
        calls(&acc),
        [(
            "call_idkUrOZF9QGSSAjBx290pxZQ".into(),
            "get_weather".into(),
            json!({ "city": "Paris" })
        )]
    );
    assert_eq!(*acc.usage(), Usage::new(83, 58).with_reasoning(20));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(shape(&replay(REASONING_THEN_TOOL_CALL.as_bytes()).0));
}

#[test]
fn reasoning_as_text_is_reasoning() {
    let acc = complete(REASONING_TEXT);
    let reply = acc.message();
    let [Content::Reasoning(reasoning)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(
        reasoning.text,
        "The user asked for the capital, so I answer from what I know."
    );
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("rs_08e4e51a907b276e006ab2b526fc6087d08ba55d2c7ab52052")
    );
    assert!(reasoning.encrypted.is_some());
    assert_eq!(*acc.usage(), Usage::new(20, 11).with_reasoning(11));
    insta::assert_debug_snapshot!(shape(&replay(REASONING_TEXT.as_bytes()).0));
}

#[test]
fn a_tool_this_version_cannot_run_is_kept_whole() {
    let acc = complete(CUSTOM_TOOL_CALL);
    let reply = acc.message();
    let [Content::Unknown(call)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(call.kind, "custom_tool_call");
    assert_eq!(call.raw["input"], "SELECT * FROM users WHERE age > 25");
    assert!(calls(&acc).is_empty(), "nothing is asked of the client");
    assert_eq!(*acc.usage(), Usage::new(50, 20));
    insta::assert_debug_snapshot!(replay(CUSTOM_TOOL_CALL.as_bytes()).0);
}

#[test]
fn deltas_are_followed_by_output_index_not_by_item_id() {
    // Captured from GitHub Copilot's Responses API: every event names the same output item by a
    // different id, so only `output_index` says which block a delta belongs to.
    let acc = complete(ID_ROTATION);
    let reply = acc.message();
    let [Content::Reasoning(reasoning), Content::Text(text)] = blocks(&reply) else {
        panic!("{:?}", blocks(&reply))
    };
    assert_eq!(reasoning.text, "**Counting character occurrences**");
    assert_eq!(
        reasoning.signature.as_deref(),
        Some("capture-id-8"),
        "the id of the item as completed"
    );
    assert_eq!(
        text.text,
        "There are **3** letter **“r”**s in **“strawberry.”**\n\nBreakdown: **s t r a w b e r r y**  \
         \nYou can see **r** at positions **3, 8, and 9**."
    );
    assert_eq!(*acc.usage(), Usage::new(19, 105).with_reasoning(44));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
}

#[test]
fn an_empty_reply_is_start_usage_stop() {
    let acc = complete(EMPTY);
    assert_eq!(acc.message().content, []);
    assert_eq!(*acc.usage(), Usage::new(20, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_debug_snapshot!(replay(EMPTY.as_bytes()).0);
}

#[test]
fn an_error_event_fails_the_stream_once() {
    let (events, error) = replay(ERROR_EVENT.as_bytes());
    assert_eq!(events.len(), 1, "only Start precedes the error: {events:?}");
    assert!(
        matches!(&events[0], StreamEvent::Start { meta } if meta.model.as_deref() == Some("gpt-5-nano-2025-08-07")),
        "{events:?}"
    );
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.provider(), Some("openai"));
    let shown = error.to_string();
    assert!(
        shown.starts_with("you exceeded your current quota"),
        "{shown}"
    );
    assert!(shown.ends_with("(provider: openai)"), "{shown}");
}

#[test]
fn an_error_after_some_text_keeps_the_text() {
    let (events, error) = replay(ERROR_MIDSTREAM.as_bytes());
    assert_eq!(reply_text(&fold(&events)), "Under section");
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, StreamEvent::Stop { .. })),
        "a failed stream has no Stop: {events:?}"
    );
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::Overloaded);
    assert_eq!(
        error.to_string(),
        "the server had an error while processing your request (provider: openai)"
    );
    insta::assert_debug_snapshot!(events);
}

/// A body cut 30 bytes into the data line of the n-th event named `marker`.
fn cut_inside<'a>(body: &'a str, marker: &str, occurrence: usize) -> &'a str {
    let mut from = 0;
    let mut at = None;
    for _ in 0..=occurrence {
        at = body[from..].find(marker).map(|i| from + i);
        from = at.expect("the marker is in the body") + marker.len();
    }
    let data = at.unwrap() + body[at.unwrap()..].find("\ndata: ").unwrap() + "\ndata: ".len();
    &body[..data + 30]
}

#[test]
fn a_body_cut_mid_reply_is_a_network_failure_that_keeps_the_content_so_far() {
    let full = reply_text(&complete(TEXT));
    let cut = cut_inside(TEXT, "event: response.output_text.delta", 39);
    let (events, error) = replay(cut.as_bytes());
    let error = error.expect("the cut is reported");
    assert_eq!(error.kind(), ErrorKind::Network);
    assert_eq!(error.provider(), Some("openai"));
    let partial = reply_text(&fold(&events));
    assert!(
        full.starts_with(&partial) && partial.len() < full.len(),
        "{} of {} characters",
        partial.len(),
        full.len()
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, StreamEvent::Stop { .. })),
        "a cut stream has no Stop: {events:?}"
    );
}

#[test]
fn a_malformed_event_fails_the_stream_as_a_decode_error() {
    // Not at the end of a body, so it was not cut: the provider sent something that is not an event.
    let (events, error) = replay(b"event: response.created\ndata: {not json\n\n");
    assert!(events.is_empty(), "{events:?}");
    let error = error.expect("the stream fails");
    assert_eq!(error.kind(), ErrorKind::Decode);
    assert!(
        error.to_string().starts_with("invalid stream event"),
        "{error}"
    );
}

#[test]
fn nothing_after_the_end_changes_a_reply() {
    let expected = format!("{:?}", replay(TEXT.as_bytes()));
    let padded = format!(
        "{TEXT}\ndata: not json\n\ndata: {{\"type\":\"response.output_text.delta\",\
         \"output_index\":0,\"delta\":\"late\"}}\n\ndata: [DONE]\n\n"
    );
    assert_eq!(format!("{:?}", replay(padded.as_bytes())), expected);
}

#[test]
fn every_reply_names_its_provider_once() {
    for body in BODIES {
        let (events, _) = replay(body.as_bytes());
        let Some(StreamEvent::Start { meta }) = events.first() else {
            panic!("no Start in {body}")
        };
        assert_eq!(meta.provider.as_deref(), Some("openai"));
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
                }
                (None, Some(_)) => panic!("stopped at {at}: no error where the reply fails"),
            }
        }
    }
}

#[test]
fn usage_never_decreases_in_any_prefix_of_any_recording() {
    for body in BODIES {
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

/// The conversation a recorded request carries, as this crate holds it.
fn request_from_recorded(recorded: &Json) -> Request {
    let mut req = Request::new(
        ModelId::parse(&format!("openai/{}", recorded["model"].as_str().unwrap())).unwrap(),
    );
    if let Some(max) = recorded["max_output_tokens"].as_u64() {
        req = req.with_max_output_tokens(u32::try_from(max).unwrap());
    }
    if let Some(instructions) = recorded["instructions"].as_str() {
        req = req.with_system(instructions);
    }
    let options = recorded
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "model"
                    | "input"
                    | "tools"
                    | "stream"
                    | "instructions"
                    | "store"
                    | "include"
                    | "max_output_tokens"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<_, _>>();
    req = req.with_provider_options("openai", Json::Object(options));
    for tool in recorded["tools"].as_array().into_iter().flatten() {
        req = req.with_tool(recorded_tool(tool));
    }
    for item in recorded["input"].as_array().into_iter().flatten() {
        req = req.with_message(message_from_item(item));
    }
    req
}

fn recorded_tool(tool: &Json) -> ToolSpec {
    ToolSpec::new(
        tool["name"].as_str().unwrap(),
        tool["description"].as_str().unwrap(),
        JsonSchema::new(tool["parameters"].clone()),
    )
}

/// One recorded input item as the message this crate makes of it.
fn message_from_item(item: &Json) -> Message {
    match item["type"].as_str().unwrap() {
        "message" => {
            let role = match item["role"].as_str().unwrap() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                "system" => Role::System,
                other => panic!("role {other}"),
            };
            let content = item["content"]
                .as_array()
                .unwrap()
                .iter()
                .map(content_part)
                .collect();
            Message::new(role, content)
        }
        "reasoning" => Message::new(
            Role::Assistant,
            vec![Content::Reasoning(Reasoning {
                text: item["summary"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                signature: item["id"].as_str().map(str::to_owned),
                encrypted: item["encrypted_content"].as_str().map(str::to_owned),
            })],
        ),
        "function_call" => Message::new(
            Role::Assistant,
            vec![Content::ToolCall(ToolCall::new(
                item["call_id"].as_str().unwrap(),
                item["name"].as_str().unwrap(),
                serde_json::from_str(item["arguments"].as_str().unwrap()).unwrap(),
            ))],
        ),
        "function_call_output" => Message::new(
            Role::User,
            vec![Content::ToolResult(ToolResult::new(
                item["call_id"].as_str().unwrap(),
                item["output"].as_array().map_or_else(
                    || vec![Content::text(item["output"].as_str().unwrap())],
                    |parts| parts.iter().map(content_part).collect(),
                ),
            ))],
        ),
        other => panic!("item {other}"),
    }
}

fn content_part(part: &Json) -> Content {
    match part["type"].as_str().unwrap() {
        "input_text" | "output_text" => Content::text(part["text"].as_str().unwrap()),
        "input_image" => Content::Image(media(part["image_url"].as_str().unwrap(), "image/png")),
        "input_file" => {
            Content::Document(media(part["file_url"].as_str().unwrap(), "application/pdf"))
        }
        other => panic!("part {other}"),
    }
}

/// A data URL as the bytes it carries; anything else as the URL it is.
fn media(url: &str, mime: &str) -> Media {
    match url.split_once(";base64,") {
        Some((head, data)) => {
            Media::base64(head.strip_prefix("data:").unwrap_or(head), data.to_owned())
        }
        None => Media::url(mime, url),
    }
}

/// What must survive, item by item: the type and role, the text, and for a call its id, name,
/// arguments and output. Fields this module deliberately leaves out are not looked at.
fn essence(body: &Json) -> Vec<Json> {
    body["input"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let mut kept = Map::new();
            // The id of a reasoning item is kept (it is what its ciphertext is verified against);
            // the id of a message or of a call item is not: a result is tied to its call by
            // `call_id`, which is kept.
            let keys: &[&str] = if item["type"] == "reasoning" {
                &["type", "id", "encrypted_content"]
            } else {
                &["type", "role", "call_id", "name", "arguments"]
            };
            for key in keys {
                if let Some(value) = item.get(*key).filter(|value| !value.is_null()) {
                    kept.insert((*key).into(), value.clone());
                }
            }
            match &item["content"] {
                Json::Array(parts) if !parts.is_empty() => {
                    kept.insert("content".into(), json!(part_essence(parts)));
                }
                // An assistant message this module sends as the plain text it carries.
                Json::String(text) => {
                    kept.insert("content".into(), json!([{ "type": "text", "text": text }]));
                }
                _ => {}
            }
            if item["type"] == "function_call_output" {
                kept.insert(
                    "output".into(),
                    match &item["output"] {
                        Json::Array(parts) => json!(part_essence(parts)),
                        output => output.clone(),
                    },
                );
            }
            Json::Object(kept)
        })
        .collect()
}

/// Parts without what the API defaults: `input_text` and `output_text` are both text here.
fn part_essence(parts: &[Json]) -> Vec<Json> {
    parts
        .iter()
        .map(|part| match part["type"].as_str().unwrap() {
            "input_text" | "output_text" => json!({ "type": "text", "text": part["text"] }),
            "input_image" => json!({ "type": "image", "image_url": part["image_url"] }),
            "input_file" => json!({ "type": "file", "file_url": part["file_url"] }),
            other => panic!("part {other}"),
        })
        .collect()
}

/// The recorded request as this module sends it: stateless, always streaming, and with `strict`
/// left to its default.
fn as_we_send_it(recorded: &Json) -> Json {
    let mut expected = recorded.clone();
    expected["store"] = json!(false);
    expected["stream"] = json!(true);
    for tool in expected["tools"].as_array_mut().into_iter().flatten() {
        if let Some(tool) = tool.as_object_mut() {
            tool.remove("strict");
        }
    }
    expected
}

fn without_input(body: &Json) -> Json {
    let rest: Map<_, _> = body
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| key.as_str() != "input")
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Json::Object(rest)
}

#[test]
fn recorded_requests_are_rebuilt_as_they_were_sent() {
    for recorded in [
        RECORDED_TOOL_CALL,
        RECORDED_CROSS_PROVIDER,
        RECORDED_REASONING_AND_IMAGE,
    ] {
        let recorded: Json = serde_json::from_str(recorded).unwrap();
        let built = request_body(&request_from_recorded(&recorded), &Quirks::openai()).unwrap();
        let expected = as_we_send_it(&recorded);
        assert_eq!(essence(&built), essence(&expected), "input of {recorded}");
        assert_eq!(
            without_input(&built),
            without_input(&expected),
            "options of {recorded}"
        );
    }
}

#[test]
fn a_conversation_from_another_provider_keeps_its_call_ids() {
    let recorded: Json = serde_json::from_str(RECORDED_CROSS_PROVIDER).unwrap();
    // Rig recorded this request for a conversation captured from Anthropic: the tool call and
    // its result travel under the id Anthropic gave, with no item id of this API.
    let built = request_body(&request_from_recorded(&recorded), &Quirks::openai()).unwrap();
    assert_eq!(
        built["input"][3],
        json!({
            "type": "function_call",
            "call_id": "toolu_01Ff8SvRFsSFtzWxi9QsBM4W",
            "name": "get_weather",
            "arguments": "{\"city\":\"Tokyo, Japan\"}"
        })
    );
    assert_eq!(
        built["input"][4]["call_id"],
        "toolu_01Ff8SvRFsSFtzWxi9QsBM4W"
    );
    assert_eq!(
        built["input"][4]["output"],
        "Weather in Tokyo, Japan: 72F (22C), sunny with light clouds, humidity 45%, wind 8 mph NW"
    );
}

#[test]
fn a_leading_system_message_is_the_instructions_and_a_later_one_stays_in_place() {
    let recorded: Json = serde_json::from_str(RECORDED_SYSTEM).unwrap();
    let items = recorded["input"].as_array().unwrap();
    let mut req = Request::new(ModelId::parse("openai/gpt-4o").unwrap())
        .with_system(items[0]["content"][0]["text"].as_str().unwrap());
    for item in &items[1..] {
        req = req.with_message(message_from_item(item));
    }
    let built = request_body(&req, &Quirks::openai()).unwrap();
    // Rig keeps the first system message among the items and sends no `instructions`; both are
    // the same text to the API.
    assert_eq!(built["instructions"], "You are a concise assistant.");
    assert_eq!(built["input"].as_array().unwrap().len(), 4);
    assert_eq!(
        built["input"][2],
        json!({
            "type": "message",
            "role": "system",
            "content": [{ "type": "input_text", "text": "The user's codename is FALCON-9. Always refer to the user by codename." }]
        })
    );
}

#[test]
fn a_recorded_reply_becomes_the_request_that_followed_it() {
    let recorded: Json = serde_json::from_str(RECORDED_FOLLOW_UP).unwrap();
    let items = recorded["input"].as_array().unwrap();
    let mut req = Request::new(ModelId::parse("openai/gpt-5.3-codex").unwrap())
        .with_system(recorded["instructions"].as_str().unwrap())
        .with_max_output_tokens(600)
        .with_provider_options("openai", json!({ "reasoning": { "effort": "low" } }));
    for tool in recorded["tools"].as_array().unwrap() {
        req = req.with_tool(recorded_tool(tool));
    }
    let req = req
        .with_message(message_from_item(&items[0]))
        // The reply, decoded here from the recording of it, then the tool's result.
        .with_message(complete(REASONING_THEN_TOOL_CALL).message())
        .with_message(message_from_item(&items[4]))
        .with_message(message_from_item(&items[5]));
    let built = request_body(&req, &Quirks::openai()).unwrap();
    let expected = as_we_send_it(&recorded);
    assert_eq!(essence(&built), essence(&expected));
    assert_eq!(without_input(&built), without_input(&expected));
}
