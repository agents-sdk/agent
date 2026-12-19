//! Recorded and written native chat API bodies through the whole pure pipeline: SSE decoding →
//! event mapping → normalization → accumulation. Every body is also replayed split at every byte
//! position that matters and at random ones, with Windows line endings, and — for the recorded
//! ones — cut at every byte, which is where stream parsers usually break.

use proptest::prelude::*;
use serde_json::json;

use super::{ChatDecoder, Quirks};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::provider::{
    Annotation, Content, Error, ErrorKind, Executor, Json, Message, StopReason, StreamEvent, Usage,
};

// The replies the references captured from the live API; see the README next to them.
const TEXT: &str = include_str!("../../../../testdata/cohere/text.recorded.sse");
const TOOL_CALL: &str = include_str!("../../../../testdata/cohere/tool-call.recorded.sse");
const EMPTY_TOOL_CALL: &str =
    include_str!("../../../../testdata/cohere/empty-tool-call.recorded.sse");
const REASONING: &str = include_str!("../../../../testdata/cohere/reasoning.recorded.sse");
const CITATIONS: &str = include_str!("../../../../testdata/cohere/citations.recorded.sse");
const LOGPROBS: &str = include_str!("../../../../testdata/cohere/logprobs.recorded.sse");
const LOGPROBS_REASONING: &str =
    include_str!("../../../../testdata/cohere/logprobs-reasoning.recorded.sse");
const PLAN_AND_CALL: &str = include_str!("../../../../testdata/cohere/plan-and-call.recorded.sse");
const DOCUMENTS_CITATIONS: &str =
    include_str!("../../../../testdata/cohere/documents-citations.recorded.sse");
// Written from the events of the references' tests; see the README next to them.
const NULL_ARGS: &str = include_str!("../../../../testdata/cohere/null-args.sse");
const CITATIONS_LIST: &str = include_str!("../../../../testdata/cohere/citations-list.sse");
const ERROR: &str = include_str!("../../../../testdata/cohere/error.sse");
const UNKNOWN: &str = include_str!("../../../../testdata/cohere/unknown.sse");
const BARE_TERMINAL: &str = include_str!("../../../../testdata/cohere/bare-terminal.sse");
const LATE_PLAN: &str = include_str!("../../../../testdata/cohere/late-plan.sse");
const COUNTS_AS_STRINGS: &str = include_str!("../../../../testdata/cohere/counts-as-strings.sse");
const CUT: &str = include_str!("../../../../testdata/cohere/cut.sse");

/// Every body, recorded or written, for the properties that must hold for all of them.
const BODIES: [&str; 17] = [
    TEXT,
    TOOL_CALL,
    EMPTY_TOOL_CALL,
    REASONING,
    CITATIONS,
    LOGPROBS,
    LOGPROBS_REASONING,
    PLAN_AND_CALL,
    DOCUMENTS_CITATIONS,
    NULL_ARGS,
    CITATIONS_LIST,
    ERROR,
    UNKNOWN,
    BARE_TERMINAL,
    LATE_PLAN,
    COUNTS_AS_STRINGS,
    CUT,
];

/// Decodes a body delivered in network chunks.
fn decode(chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (decoder, mut out) = chunks.iter().fold(
        (ChatDecoder::new(&Quirks::new("cohere")), Vec::new()),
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

/// The reasoning blocks of a folded reply.
fn thoughts(acc: &Accumulator) -> Vec<String> {
    acc.message()
        .content
        .into_iter()
        .filter_map(|content| match content {
            Content::Reasoning(reasoning) => Some(reasoning.text),
            _ => None,
        })
        .collect()
}

/// What was streamed, delta by delta: a prefix of it is what a cut connection keeps.
fn streamed(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                StreamEvent::TextDelta { .. }
                    | StreamEvent::ReasoningDelta { .. }
                    | StreamEvent::ToolCallDelta { .. }
            )
        })
        .map(|event| format!("{event:?}"))
        .collect()
}

/// One line per event, short enough to read: what a body decodes to.
fn shape(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| match event {
            StreamEvent::TextDelta { index, text } => format!("text {index} {text:?}"),
            StreamEvent::ReasoningDelta { index, text } => format!("thinking {index} {text:?}"),
            StreamEvent::ToolCallStart { index, name, .. } => format!("call-start {index} {name}"),
            StreamEvent::ToolCallDelta { index, json } => format!("call-delta {index} {json:?}"),
            StreamEvent::ToolCallEnd { index } => format!("call-end {index}"),
            StreamEvent::BlockDone { index, content } => format!("done {index} {content:?}"),
            StreamEvent::Unknown(unknown) => {
                format!("unknown {} {}", unknown.kind, unknown.raw)
            }
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_recorded_text_reply() {
    let acc = complete(TEXT);
    let reply: Message = acc.message();
    let [Content::Text(text)] = reply.content.as_slice() else {
        panic!("{:?}", reply.content)
    };
    assert_eq!(text.text, "The capital of France is Paris.");
    assert_eq!(text.annotations, []);
    // `tokens` are the model's; the cache is part of its input. The billed units are not tokens.
    assert_eq!(
        *acc.usage(),
        Usage::new(59, 10).with_cache(448, 0).with_reasoning(0)
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    let meta = acc.meta();
    assert_eq!(meta.provider.as_deref(), Some("cohere"));
    assert_eq!(
        meta.response_id.as_deref(),
        Some("321d178c-2c12-44d3-ae42-2f5510f6b1cc")
    );
    insta::assert_snapshot!(shape(&replay(TEXT.as_bytes()).0).join("\n"));
}

#[test]
fn a_recorded_tool_call_reply_with_its_plan() {
    let acc = complete(TOOL_CALL);
    assert_eq!(
        thoughts(&acc),
        [
            "I will use the weather tool to find the weather in San Francisco and the \
          cityAttractions tool to find attractions in San Francisco."
        ]
    );
    assert_eq!(
        calls(&acc),
        [
            (
                "weather_e8p4pn45zt0t".to_owned(),
                "weather".to_owned(),
                json!({ "location": "San Francisco" })
            ),
            (
                "cityAttractions_pyxssbwnq9fq".to_owned(),
                "cityAttractions".to_owned(),
                json!({ "city": "San Francisco" })
            )
        ]
    );
    assert_eq!(acc.message().text(), "");
    assert_eq!(*acc.usage(), Usage::new(45, 95).with_cache(1504, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    assert_eq!(acc.message().content.len(), 3);
    insta::assert_snapshot!(shape(&replay(TOOL_CALL.as_bytes()).0).join("\n"));
}

#[test]
fn a_recorded_call_without_arguments() {
    let acc = complete(EMPTY_TOOL_CALL);
    assert_eq!(
        thoughts(&acc),
        ["I will use the currentTime tool to find the current time."]
    );
    assert_eq!(
        calls(&acc),
        [(
            "currentTime_y46ar19t5gvw".to_owned(),
            "currentTime".to_owned(),
            json!({})
        )]
    );
    assert_eq!(*acc.usage(), Usage::new(741, 43).with_cache(704, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
}

#[test]
fn a_recorded_reasoning_reply() {
    let acc = complete(REASONING);
    assert_eq!(
        thoughts(&acc),
        [
            "The user is asking for the sum of 2 and 2. Since this is a straightforward arithmetic \
          problem, I don't need to use any tools. I can calculate the answer directly."
        ]
    );
    assert_eq!(acc.message().text(), "The answer to 2 + 2 is 4.");
    assert_eq!(acc.message().content.len(), 2);
    assert_eq!(*acc.usage(), Usage::new(34, 54).with_cache(1360, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_snapshot!(shape(&replay(REASONING.as_bytes()).0).join("\n"));
}

#[test]
fn recorded_citations_stay_on_the_text_they_cite() {
    // The AI SDK's: one document, by its title, for a passage of the answer.
    let acc = complete(CITATIONS);
    assert_eq!(
        acc.message().text(),
        "The capital of the fictional country Zephyria is Marrowdale."
    );
    assert_eq!(
        citations(&acc),
        [Annotation::Citation {
            url: None,
            title: Some("zephyria.txt".to_owned()),
            quote: Some("Marrowdale.".to_owned()),
        }]
    );
    assert_eq!(*acc.usage(), Usage::new(1586, 27).with_cache(112, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));

    // rig's: two documents without titles, each cited for a passage; the citations arrive while
    // the text streams, each under its own index.
    let acc = complete(DOCUMENTS_CITATIONS);
    assert_eq!(
        acc.message().text(),
        "Dock Seven has beacon amber-73, and it closes for repairs every Tuesday."
    );
    assert_eq!(
        citations(&acc),
        [
            Annotation::Citation {
                url: None,
                title: Some("Document".to_owned()),
                quote: Some("Dock Seven".to_owned()),
            },
            Annotation::Citation {
                url: None,
                title: Some("Document".to_owned()),
                quote: Some("closes for repairs every Tuesday.".to_owned()),
            }
        ]
    );
    assert_eq!(*acc.usage(), Usage::new(1584, 41).with_cache(112, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_snapshot!(shape(&replay(DOCUMENTS_CITATIONS.as_bytes()).0).join("\n"));
}

#[test]
fn log_probabilities_are_not_text() {
    let acc = complete(LOGPROBS);
    assert_eq!(acc.message().text(), "Hello there! It's great to connect");
    assert_eq!(acc.message().content.len(), 1);
    assert_eq!(*acc.usage(), Usage::new(11, 8).with_cache(192, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::MaxTokens));
    // Returned for reasoning too: thinking and text, each with its own.
    let acc = complete(LOGPROBS_REASONING);
    assert_eq!(acc.message().text(), "4");
    assert_eq!(thoughts(&acc).len(), 1);
    assert_eq!(acc.message().content.len(), 2);
    assert_eq!(
        *acc.usage(),
        Usage::new(39, 36).with_cache(0, 0).with_reasoning(31)
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    let events = replay(LOGPROBS_REASONING.as_bytes()).0;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, StreamEvent::Unknown(_))),
        "the log probabilities are the delta's own field, not content"
    );
}

#[test]
fn a_recorded_plan_and_call_as_the_wire_carries_it() {
    let acc = complete(PLAN_AND_CALL);
    assert_eq!(
        thoughts(&acc),
        ["I will use the subtract tool to calculate 2 - 5."]
    );
    assert_eq!(
        calls(&acc),
        [(
            "subtract_d41p5xnhmncp".to_owned(),
            "subtract".to_owned(),
            json!({ "x": 2, "y": 5 })
        )]
    );
    assert_eq!(*acc.usage(), Usage::new(1406, 56).with_cache(112, 0));
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    let events = replay(PLAN_AND_CALL.as_bytes()).0;
    // The arguments stream as they arrive: twelve fragments, then the call whole.
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, StreamEvent::ToolCallDelta { .. }))
            .count(),
        12
    );
    insta::assert_snapshot!(shape(&events).join("\n"));
}

#[test]
fn the_written_bodies() {
    // `null` is what the API writes for a call to a tool that takes no arguments.
    let acc = complete(NULL_ARGS);
    assert_eq!(
        calls(&acc),
        [(
            "test-tool-call".to_owned(),
            "currentTime".to_owned(),
            json!({})
        )]
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));

    // A list in one event: the same citation twice and one without its fields are citations; one
    // that cites a tool's output alone is not; an event with no citation states nothing.
    let acc = complete(CITATIONS_LIST);
    assert_eq!(acc.message().text(), "sunny");
    assert_eq!(
        citations(&acc),
        [
            Annotation::Citation {
                url: None,
                title: Some("test.txt".to_owned()),
                quote: Some("sunn".to_owned()),
            },
            Annotation::Citation {
                url: None,
                title: Some("test.txt".to_owned()),
                quote: Some("sunn".to_owned()),
            },
            Annotation::Citation {
                url: None,
                title: Some("Document".to_owned()),
                quote: None,
            },
        ]
    );
    assert_eq!(*acc.usage(), Usage::new(5, 2));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_snapshot!(shape(&replay(CITATIONS_LIST.as_bytes()).0).join("\n"));

    // A reply that ends in an error says why, and ends with the reason the API gives.
    let acc = complete(ERROR);
    assert_eq!(
        acc.stop_reason(),
        Some(&StopReason::Unknown("ERROR".into()))
    );
    assert_eq!(*acc.usage(), Usage::new(3, 0));
    let unknown: Vec<_> = replay(ERROR.as_bytes())
        .0
        .into_iter()
        .filter_map(|event| match event {
            StreamEvent::Unknown(unknown) => Some((unknown.kind, unknown.raw)),
            _ => None,
        })
        .collect();
    assert_eq!(
        unknown,
        [("error".to_owned(), json!({ "error": "overloaded" }))]
    );
    // An end that states neither a reason nor a usage ends the turn, and states no usage.
    let bare = complete(BARE_TERMINAL);
    assert_eq!(bare.stop_reason(), Some(&StopReason::EndTurn));
    assert_eq!(bare.message().text(), "Late");
    assert!(
        !replay(BARE_TERMINAL.as_bytes())
            .0
            .iter()
            .any(|event| matches!(event, StreamEvent::Usage(_))),
        "a usage that was not stated is not an event"
    );
    assert_eq!(
        complete(UNKNOWN).stop_reason(),
        Some(&StopReason::Unknown("TIMEOUT".into()))
    );

    // Counts written as digits in strings are counts.
    assert_eq!(
        *complete(COUNTS_AS_STRINGS).usage(),
        Usage::new(59, 10).with_cache(448, 0)
    );
}

#[test]
fn what_this_version_does_not_know_is_kept() {
    let acc = complete(UNKNOWN);
    // A delta carrying the field its part does not hold is not text.
    assert_eq!(acc.message().text(), "ok");
    assert_eq!(acc.message().content, [Content::text("ok")]);
    let unknown: Vec<(String, Json)> = replay(UNKNOWN.as_bytes())
        .0
        .into_iter()
        .filter_map(|event| match event {
            StreamEvent::Unknown(unknown) => Some((unknown.kind, unknown.raw)),
            _ => None,
        })
        .collect();
    assert_eq!(
        unknown
            .iter()
            .map(|(kind, _)| kind.as_str())
            .collect::<Vec<_>>(),
        ["debug", "x-new-event", "content-start", "content-end"]
    );
    assert_eq!(unknown[0].1["event_type"], "stream-start");
    assert_eq!(
        unknown[2].1["delta"]["message"]["content"]["type"],
        "x-new-part"
    );
    // A fragment of the plan after a call began goes in a block of its own, after the call.
    let acc = complete(LATE_PLAN);
    let kinds: Vec<&str> = acc
        .message()
        .content
        .iter()
        .map(|content| match content {
            Content::Reasoning(_) => "thinking",
            Content::ToolCall(_) => "call",
            Content::Text(_) => "text",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["thinking", "call", "thinking"]);
    assert_eq!(thoughts(&acc), ["Call the tool.", " Then report."]);
    insta::assert_snapshot!(shape(&replay(UNKNOWN.as_bytes()).0).join("\n"));
    insta::assert_snapshot!(shape(&replay(LATE_PLAN.as_bytes()).0).join("\n"));
}

#[test]
fn a_cut_body_keeps_what_arrived_as_a_prefix() {
    let whole = replay(TEXT.as_bytes()).0;
    let (events, error) = replay(CUT.as_bytes());
    let error = error.expect("a body that ends before its `message-end` is a network error");
    assert_eq!(error.kind(), ErrorKind::Network);
    // What the cut reply streamed is all the whole one streamed, deltas included; only the end
    // is missing.
    assert_eq!(streamed(&events), streamed(&whole));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, StreamEvent::Stop { .. }))
    );

    // Cut anywhere: what comes out is a start of what the whole body streams, and a body that
    // reaches its end is the whole.
    for body in [TEXT, PLAN_AND_CALL] {
        let whole = replay(body.as_bytes()).0;
        let whole_streamed = streamed(&whole);
        for at in cuts(body.as_bytes()) {
            let (events, error) = replay(&body.as_bytes()[..at]);
            let got = streamed(&events);
            assert!(
                whole_streamed.starts_with(&got),
                "{} cut at {at}: {got:?}",
                body.len()
            );
            let ended = events
                .iter()
                .any(|event| matches!(event, StreamEvent::Stop { .. }));
            assert_eq!(error.is_none(), ended, "{} cut at {at}", body.len());
            if ended {
                assert_eq!(events, whole, "{} cut at {at}", body.len());
            }
        }
    }
}

#[test]
fn every_body_reads_the_same_however_the_network_splits_it() {
    for body in BODIES {
        let bytes = body.as_bytes();
        let whole = items(&[bytes]);
        assert_ne!(whole.len(), 0, "{:?}", &body[..body.len().min(40)]);
        let name = &body[..body.len().min(40)];
        for at in cuts(bytes) {
            assert_eq!(
                items(&[&bytes[..at], &bytes[at..]]),
                whole,
                "{name:?} split at {at}"
            );
        }
        // One byte per network chunk.
        let single: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(items(&single), whole, "{name:?} one byte at a time");
        // The same body with Windows line endings.
        let windows = crlf(body);
        let windows = windows.as_bytes();
        assert_eq!(items(&[windows]), whole, "{name:?} CRLF whole");
        for at in cuts(windows) {
            assert_eq!(
                items(&[&windows[..at], &windows[at..]]),
                whole,
                "{name:?} CRLF split at {at}"
            );
        }
        // Without the final sentinel, which only the recorded wire carries: `message-end` ends the
        // reply on its own.
        let bare = body.trim_end_matches("data: [DONE]\n\n");
        assert_eq!(
            items(&[bare.as_bytes()]),
            whole,
            "{name:?} without the sentinel"
        );
    }
}

#[test]
fn an_event_that_does_not_read_is_a_decode_error() {
    let body = "event: content-delta\ndata: {not json}\n\n";
    let (_, error) = replay(body.as_bytes());
    let error = error.expect("an unreadable event is an error");
    assert_eq!(error.kind(), ErrorKind::Decode);
    assert!(
        error.to_string().starts_with("invalid stream event: "),
        "{error}"
    );
    assert_eq!(error.provider(), Some("cohere"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn network_chunking_does_not_matter(sizes in prop::collection::vec(0usize..3000, 1..12)) {
        for body in BODIES {
            let expected = format!("{:?}", items(&[body.as_bytes()]));
            let bytes = body.as_bytes();
            let mut chunks: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let end = (at + sizes[at % sizes.len()]).clamp(at + 1, bytes.len());
                chunks.push(&bytes[at..end]);
                at = end;
            }
            prop_assert_eq!(format!("{:?}", items(&chunks)), expected);
        }
    }
}
