//! Response bodies through the whole pure pipeline: SSE decoding → chunk mapping → normalization →
//! accumulation. Each body is also replayed split at random byte positions, which is where stream
//! parsers usually break.

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::{
    MaxTokensField, Quirks, SendReasoning, StreamDecoder, StructuredOutput, UsageInStream,
};
use crate::ai::accumulate::Accumulator;
use crate::ai::normalize::check_order;
use crate::ai::protocols::endpoint::Envelope;
use crate::provider::{Error, ErrorKind, Executor, StopReason, StreamEvent};

const TEXT: &str = include_str!("../../../../testdata/openai_chat/text.sse");
const TOOL_CALLS: &str = include_str!("../../../../testdata/openai_chat/tool_calls.sse");
const REASONING: &str = include_str!("../../../../testdata/openai_chat/reasoning_deepseek.sse");
const ERROR: &str = include_str!("../../../../testdata/openai_chat/error_midstream.sse");
const CUT: &str = include_str!("../../../../testdata/openai_chat/cut_off.sse");

fn deepseek() -> Quirks {
    Quirks {
        provider: "deepseek".into(),
        max_tokens_field: MaxTokensField::MaxTokens,
        developer_role: false,
        reasoning_field: Some("reasoning_content".into()),
        send_reasoning: SendReasoning::Never,
        usage_in_stream: UsageInStream::End,
        structured_output: StructuredOutput::JsonObject,
        finish_reasons: BTreeMap::new(),
        error_codes: BTreeMap::new(),
        think_tags: None,
        think_starts_inside: false,
        envelope: Envelope::default(),
    }
}

fn decode(quirks: &Quirks, chunks: &[&[u8]]) -> Vec<Result<StreamEvent, Error>> {
    let (decoder, mut out) = chunks.iter().fold(
        (StreamDecoder::new(quirks), Vec::new()),
        |(d, mut out), chunk| {
            let (d, events) = d.feed(chunk);
            out.extend(events);
            (d, out)
        },
    );
    out.extend(decoder.finish());
    out
}

fn split(body: &str) -> (Vec<StreamEvent>, Option<Error>) {
    let mut events = Vec::new();
    let mut error = None;
    for item in decode(&Quirks::openai(), &[body.as_bytes()]) {
        match item {
            Ok(e) => events.push(e),
            Err(e) => error = Some(e),
        }
    }
    (events, error)
}

fn fold(events: &[StreamEvent]) -> Accumulator {
    events.iter().fold(Accumulator::new(), Accumulator::apply)
}

#[test]
fn text() {
    let (events, error) = split(TEXT);
    assert!(error.is_none());
    check_order(&events).unwrap();
    let acc = fold(&events);
    let msg = acc.message();
    assert_eq!(msg.text(), "Hello, 世界!");
    assert_eq!(msg.meta.model.as_deref(), Some("gpt-5-2025-08-07"));
    assert_eq!(msg.meta.response_id.as_deref(), Some("chatcmpl-1"));
    assert_eq!((acc.usage().input, acc.usage().output), (12, 5));
    assert_eq!(acc.stop_reason(), Some(&StopReason::EndTurn));
    insta::assert_debug_snapshot!(events);
}

#[test]
fn parallel_tool_calls() {
    let (events, error) = split(TOOL_CALLS);
    assert!(error.is_none());
    check_order(&events).unwrap();
    let acc = fold(&events);
    let calls: Vec<_> = acc.message().tool_calls().cloned().collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (calls[0].id.as_str(), &calls[0].args["city"]),
        ("call_a", &"Shanghai".into())
    );
    assert_eq!(
        (calls[1].id.as_str(), &calls[1].args["city"]),
        ("call_b", &"Beijing".into())
    );
    assert!(calls.iter().all(|c| c.executor == Executor::Client));
    let u = acc.usage();
    assert_eq!(
        (u.input, u.cache_read, u.output, u.reasoning),
        (176, 1024, 60, 32)
    );
    assert_eq!(acc.stop_reason(), Some(&StopReason::ToolUse));
    insta::assert_debug_snapshot!(events);
}

#[test]
fn reasoning_field_quirk() {
    let out: Vec<_> = decode(&deepseek(), &[REASONING.as_bytes()])
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    check_order(&out).unwrap();
    let acc = fold(&out);
    let msg = acc.message();
    assert_eq!(msg.text(), "Hi!");
    assert!(matches!(&msg.content[0],
        crate::provider::Content::Reasoning(r) if r.text == "The user greets me. Reply briefly."));
    assert_eq!(msg.meta.provider.as_deref(), Some("deepseek"));
    let u = acc.usage();
    assert_eq!(
        (u.input, u.cache_read, u.output, u.reasoning),
        (4, 16, 15, 12)
    );

    // Without the quirk the reasoning is not recognized and only the answer remains.
    let (events, _) = split(REASONING);
    assert_eq!(fold(&events).message().content.len(), 1);
}

#[test]
fn error_chunk_ends_the_stream_with_partial_content() {
    let (events, error) = split(ERROR);
    let error = error.unwrap();
    assert_eq!(error.kind(), ErrorKind::Overloaded);
    assert_eq!(fold(&events).message().text(), "Partial an");
    assert!(!events.iter().any(|e| matches!(e, StreamEvent::Stop { .. })));
}

#[test]
fn cut_connection_is_a_network_error_with_partial_content() {
    let (events, error) = split(CUT);
    assert_eq!(error.unwrap().kind(), ErrorKind::Network);
    assert_eq!(fold(&events).message().text(), "This answer never");
}

fn chunks(body: &str, cuts: &[prop::sample::Index]) -> Vec<Vec<u8>> {
    let bytes = body.as_bytes();
    let mut points: Vec<usize> = cuts.iter().map(|i| i.index(bytes.len() + 1)).collect();
    points.sort_unstable();
    points.dedup();
    let mut out = Vec::new();
    let mut last = 0;
    for p in points.into_iter().chain([bytes.len()]) {
        out.push(bytes[last..p].to_vec());
        last = p;
    }
    out
}

fn comparable(items: Vec<Result<StreamEvent, Error>>) -> Vec<Result<StreamEvent, ErrorKind>> {
    items.into_iter().map(|r| r.map_err(|e| e.kind())).collect()
}

proptest! {
    /// Every body decodes to the same events however the network splits it.
    #[test]
    fn network_chunking_does_not_matter(
        body in prop::sample::select(vec![TEXT, TOOL_CALLS, REASONING, ERROR, CUT]),
        cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..40),
    ) {
        let quirks = deepseek();
        let whole = comparable(decode(&quirks, &[body.as_bytes()]));
        let pieces = chunks(body, &cuts);
        let refs: Vec<&[u8]> = pieces.iter().map(Vec::as_slice).collect();
        prop_assert_eq!(comparable(decode(&quirks, &refs)), whole);
    }
}

#[test]
fn think_tags_quirk_splits_reasoning_out_of_the_text() {
    use crate::provider::Content;

    let quirks: toml::Table =
        toml::from_str("think_tags = \"think\"\nthink_starts_inside = true").unwrap();
    let endpoint = super::configure("vllm", Some(quirks), &mut Vec::new()).unwrap();
    let chunk = |content: &str| {
        format!(
            "data: {}\n\n",
            serde_json::json!({ "id": "c", "object": "chat.completion.chunk", "model": "qwen3",
                "choices": [{ "index": 0, "delta": { "content": content }, "finish_reason": null }] })
        )
    };
    let body = [
        chunk("\nLet me th"),
        chunk("ink.</th"),
        chunk("ink>\n\nSix."),
        "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"model\":\"qwen3\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned(),
    ];
    let mut decoder = endpoint.decoder();
    let mut events: Vec<StreamEvent> = Vec::new();
    for piece in &body {
        events.extend(
            decoder
                .feed(piece.as_bytes())
                .into_iter()
                .map(Result::unwrap),
        );
    }
    events.extend(decoder.finish().into_iter().map(Result::unwrap));
    check_order(&events).unwrap();
    let message = fold(&events).message();
    assert!(matches!(&message.content[0], Content::Reasoning(r) if r.text == "Let me think."));
    assert_eq!(message.text(), "Six.");
}

#[test]
fn think_starts_inside_needs_think_tags() {
    let quirks: toml::Table = toml::from_str("think_starts_inside = true").unwrap();
    let err = super::configure("vllm", Some(quirks), &mut Vec::new()).unwrap_err();
    assert!(err.to_string().contains("think_tags"), "{err}");
}
