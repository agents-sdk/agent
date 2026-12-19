//! Recorded Agent API bodies through the whole pure pipeline: SSE decoding → event mapping →
//! normalization → accumulation. Every body is also replayed split at every byte position that
//! matters and at random ones, stopped at each of them, and with Windows line endings, which is
//! where stream parsers usually break.

use proptest::prelude::*;
use serde_json::json;

use super::{AgentDecoder, Quirks};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Message, StopReason, StreamEvent, Usage,
};

// The reply the AI SDK captured from the live API; see the README next to it.
const WEB_SEARCH: &str =
    include_str!("../../../../testdata/perplexity/agent-web-search.recorded.sse");
// Written from the events of the AI SDK's tests; see the README next to them.
const TOOL_CALL: &str = include_str!("../../../../testdata/perplexity/tool_call.sse");
const TOOL_CALLS: &str = include_str!("../../../../testdata/perplexity/tool_calls.sse");
const REASONING: &str = include_str!("../../../../testdata/perplexity/reasoning.sse");
const MAX_TOKENS: &str = include_str!("../../../../testdata/perplexity/max_tokens.sse");
const CONTENT_FILTER: &str = include_str!("../../../../testdata/perplexity/content_filter.sse");
const FAILED: &str = include_str!("../../../../testdata/perplexity/failed.sse");
const BARE_TERMINAL: &str = include_str!("../../../../testdata/perplexity/bare_terminal.sse");
const EMPTY: &str = include_str!("../../../../testdata/perplexity/empty.sse");
const MISSING_TEXT: &str = include_str!("../../../../testdata/perplexity/missing_text.sse");
const UNKNOWN: &str = include_str!("../../../../testdata/perplexity/unknown.sse");
const CUT: &str = include_str!("../../../../testdata/perplexity/cut.sse");

/// Every body, recorded or written, for the properties that must hold for all of them.
const BODIES: [&str; 12] = [
    WEB_SEARCH,
    TOOL_CALL,
    TOOL_CALLS,
    REASONING,
    MAX_TOKENS,
    CONTENT_FILTER,
    FAILED,
    BARE_TERMINAL,
    EMPTY,
    MISSING_TEXT,
    UNKNOWN,
    CUT,
];

/// Decodes a body delivered in network chunks.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (decoder, mut out) = chunks.iter().fold(
        (AgentDecoder::new(&Quirks::new("perplexity")), Vec::new()),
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

/// A body that ends in a complete response: checked against the ordering rules and folded.
fn complete(body: &str) -> Accumulator {
    let (events, error) = replay(body.as_bytes());
    assert!(error.is_none(), "{error:?}");
    check_order(&events).unwrap();
    events.iter().fold(Accumulator::new(), Accumulator::apply)
}

/// The events of a body delivered in network chunks, as values that compare.
fn items(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, String>> {
    decode(chunks)
        .into_iter()
        .map(|item| item.map_err(|err| format!("{err:?}")))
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

/// A body as the Windows runner checks it out.
fn crlf(body: &str) -> String {
    body.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// The citations of the text blocks of a folded reply.
fn citations(acc: &Accumulator) -> Vec<Annotation> {
    acc.message()
        .content
        .iter()
        .filter_map(|content| match content {
            Content::Text(text) => Some(text.annotations.clone()),
            _ => None,
        })
        .flatten()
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
                    "Done({index}, Text, {} chars, {} annotations: {:?})",
                    t.text.chars().count(),
                    t.annotations.len(),
                    t.annotations
                ),
                Content::Reasoning(r) => {
                    format!("Done({index}, Reasoning, {} chars)", r.text.chars().count())
                }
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

#[test]
fn a_recorded_web_search() {
    let acc = complete(WEB_SEARCH);
    let reply: Message = acc.message();
    let [reasoning, text] = reply.content.as_slice() else {
        panic!("{:?}", reply.content)
    };
    let Content::Reasoning(reasoning) = reasoning else {
        panic!("first block: {reasoning:?}")
    };
    // The thoughts of the two reasoning events, and only those: the queries and the results are
    // told again by the items.
    assert_eq!(reasoning.text, "Searching the web...Found 10 results");
    let Content::Text(text) = text else {
        panic!("second block: {text:?}")
    };
    assert_eq!(
        text.text,
        "The official TypeScript website is **typescriptlang.org**; TypeScript is a strongly typed \
         programming language that builds on JavaScript and adds syntax for types.[7]"
    );
    // Ten search results, each a citation with its title and the passage the answer drew on.
    let found = citations(&acc);
    assert_eq!(found.len(), 10);
    assert_eq!(
        found[0],
        Annotation::Citation {
            url: Some("https://en.wikipedia.org/wiki/TypeScript".to_owned()),
            title: Some("TypeScript - Wikipedia".to_owned()),
            quote: Some(
                "|Developer|Microsoft|\n...\n|Website|www.typescriptlang.org|\n...\n**TypeScript** \
                 (**TS**) is a high-level programming language that adds static typing with \
                 optional type annotations to JavaScript.\nIt is designed for developing large \
                 applications.\nIt transpiles to JavaScript.^[6]^ It is developed by Microsoft as \
                 free and open-source software released under the Apache License 2.0."
                    .to_owned()
            )
        }
    );
    assert_eq!(
        *acc.usage(),
        Usage::new(3, 37).with_cache(3004, 0).with_cost(0.001_05)
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    let meta = acc.meta();
    assert_eq!(meta.provider.as_deref(), Some("perplexity"));
    assert_eq!(meta.model.as_deref(), Some("fast"));
    assert_eq!(
        meta.response_id.as_deref(),
        Some("resp_5619693e-4309-4fec-b395-5e21e59aba39")
    );
    insta::assert_snapshot!(shape(&replay(WEB_SEARCH.as_bytes()).0).join("\n"));
}

#[test]
fn a_tool_call_arrives_whole_and_the_reply_waits_for_it() {
    let acc = complete(TOOL_CALL);
    assert_eq!(
        calls(&acc),
        [(
            "call-123".to_owned(),
            "weather".to_owned(),
            json!({ "city": "San Francisco" })
        )]
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    // The usage of the AI SDK's example: a cache read and a cache write inside the input, the
    // reasoning inside the output.
    assert_eq!(
        *acc.usage(),
        Usage::new(90, 45)
            .with_cache(20, 10)
            .with_reasoning(5)
            .with_cost(0.006)
    );
    insta::assert_snapshot!(shape(&replay(TOOL_CALL.as_bytes()).0).join("\n"));
}

#[test]
fn two_calls_in_one_reply() {
    let acc = complete(TOOL_CALLS);
    assert_eq!(
        calls(&acc),
        [
            (
                "call-123".to_owned(),
                "weather".to_owned(),
                json!({ "city": "San Francisco" })
            ),
            (
                "call-456".to_owned(),
                "get_time".to_owned(),
                json!({ "zone": "UTC" })
            ),
        ]
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    // Told by their items and again by the terminal response: each goes out once.
    let started = replay(TOOL_CALLS.as_bytes())
        .0
        .iter()
        .filter(|event| matches!(event, StreamEvent::ToolCallStart { .. }))
        .count();
    assert_eq!(started, 2);
}

#[test]
fn an_empty_reply() {
    let acc = complete(EMPTY);
    assert!(
        acc.message().content.is_empty(),
        "{:?}",
        acc.message().content
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    assert_eq!(acc.meta().response_id.as_deref(), Some("resp-123"));
}

#[test]
fn thoughts_are_reasoning_and_the_sources_are_citations() {
    let acc = complete(REASONING);
    let blocks = &acc.message().content;
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    let Content::Reasoning(reasoning) = &blocks[0] else {
        panic!("first block: {:?}", blocks[0])
    };
    assert_eq!(
        reasoning.text,
        "Planning. Searching. Reviewing results. Fetching details. Checking details. Done."
    );
    let Content::Text(text) = &blocks[1] else {
        panic!("second block: {:?}", blocks[1])
    };
    assert_eq!(text.text, "Hello from Perplexity.");
    assert_eq!(
        text.annotations,
        [Annotation::Citation {
            url: Some("https://example.com/source".to_owned()),
            title: Some("Example source".to_owned()),
            quote: Some("An example search result.".to_owned()),
        }]
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_snapshot!(shape(&replay(REASONING.as_bytes()).0).join("\n"));
}

#[test]
fn the_token_limit_and_the_content_filter() {
    for (body, reason) in [
        (MAX_TOKENS, StopReason::MaxTokens),
        (CONTENT_FILTER, StopReason::ContentFilter),
    ] {
        let acc = complete(body);
        // No delta arrived: the text is the response's own.
        assert_eq!(acc.message().text(), "Hello from Perplexity.");
        assert_eq!(acc.stop_reason(), Some(&reason));
        assert_eq!(acc.usage().input, 90);
    }
}

#[test]
fn text_a_delta_did_not_deliver_is_sent_once() {
    let acc = complete(MISSING_TEXT);
    let texts: Vec<String> = acc
        .message()
        .content
        .iter()
        .map(|content| match content {
            Content::Text(text) => text.text.clone(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(texts, ["Hello world.", "Second part."]);
    let events = replay(MISSING_TEXT.as_bytes()).0;
    let deltas: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, ["Hello ", "world.", "Second ", "part."]);
}

#[test]
fn a_failed_response_is_an_error() {
    let (events, error) = replay(FAILED.as_bytes());
    assert!(events.is_empty(), "{events:?}");
    let error = error.expect("the failed response is an error");
    assert_eq!(error.kind(), ErrorKind::Overloaded);
    assert_eq!(error.to_string(), "agent run failed (provider: perplexity)");
}

#[test]
fn a_terminal_event_without_its_response_still_ends_the_reply() {
    let acc = complete(BARE_TERMINAL);
    assert_eq!(acc.message().text(), "");
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    assert_eq!(acc.meta().provider.as_deref(), Some("perplexity"));
}

#[test]
fn what_this_version_does_not_know_is_kept() {
    let acc = complete(UNKNOWN);
    // The trace of a native tool that is not a search: kept whole, and sent back to no request.
    assert_eq!(
        acc.message().content.len(),
        3,
        "{:?}",
        acc.message().content
    );
    let Content::Unknown(kept) = &acc.message().content[0] else {
        panic!("{:?}", acc.message().content[0])
    };
    assert_eq!(kept.kind, "finance_results");
    assert_eq!(kept.provider.as_deref(), Some("perplexity"));
    assert_eq!(
        kept.raw,
        json!({
            "type": "finance_results",
            "categories": ["quote"],
            "tickers": ["AAPL"],
            "results": [{
                "category": "quote", "content": "AAPL: $230.00",
                "sources": ["https://example.com/quote"], "tickers": ["AAPL"]
            }]
        })
    );
    // The thought is reasoning, and the native search left no tool call for the client to run.
    assert!(calls(&acc).is_empty(), "{:?}", acc.message().content);
    let Content::Reasoning(reasoning) = &acc.message().content[1] else {
        panic!("{:?}", acc.message().content[1])
    };
    assert_eq!(reasoning.text, "Searching the web...");
    assert_eq!(acc.message().text(), "Done.");
    assert_eq!(acc.unknown_events().len(), 1);
    assert_eq!(acc.unknown_events()[0].kind, "response.web_hook.ping");
    insta::assert_snapshot!(shape(&replay(UNKNOWN.as_bytes()).0).join("\n"));
}

#[test]
fn a_cut_body_keeps_what_arrived_as_a_prefix() {
    let whole = replay(WEB_SEARCH.as_bytes()).0;
    let (events, error) = replay(CUT.as_bytes());
    let error = error.expect("a body that ends before its terminal event is a network error");
    assert_eq!(error.kind(), ErrorKind::Network);
    // What the cut reply streamed is the start of what the whole one streamed, deltas included.
    let streamed = |events: &[StreamEvent]| -> Vec<String> {
        events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    StreamEvent::TextDelta { .. } | StreamEvent::ReasoningDelta { .. }
                )
            })
            .map(|event| format!("{event:?}"))
            .collect()
    };
    assert_eq!(
        streamed(&events),
        streamed(&whole)[..streamed(&events).len()]
    );
    assert_eq!(
        streamed(&events),
        [
            "ReasoningDelta { index: 0, text: \"Searching the web...\" }",
            "ReasoningDelta { index: 0, text: \"Found 10 results\" }",
            "TextDelta { index: 1, text: \"The\" }"
        ]
    );
}

#[test]
fn every_body_reads_the_same_however_the_network_splits_it() {
    for body in BODIES {
        let bytes = body.as_bytes();
        let whole = items(&[bytes]);
        for at in cuts(bytes) {
            let split = items(&[&bytes[..at], &bytes[at..]]);
            assert_eq!(split, whole, "split at {at}");
        }
        // The same body with Windows line endings.
        let windows = crlf(body);
        let windows = windows.as_bytes();
        assert_eq!(items(&[windows]), whole, "CRLF whole");
        for at in cuts(windows) {
            let split = items(&[&windows[..at], &windows[at..]]);
            assert_eq!(split, whole, "CRLF split at {at}");
        }
        // The same events without the final sentinel, as the API is recorded: a terminal event
        // ends the reply on its own.
        let bare = body.trim_end_matches("data: [DONE]\n\n");
        assert_eq!(items(&[bare.as_bytes()]), whole, "without the sentinel");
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
