//! The cross-model conversion rules (protocol-v1 § Cross-model conversion rules) across two real
//! protocols: a history written by one is encoded for the other, and back.

#![allow(clippy::unwrap_used, reason = "test code")]

use std::sync::Arc;

use serde_json::json;

use super::Endpoint;
use crate::ai::providers::parse_profile;
use crate::provider::{
    Content, Json, Message, Meta, ModelId, ProviderState, Reasoning, Request, Role, ToolCall,
    ToolResult, Unknown,
};

const SIGNATURE: &str = "EvgBCpIBsignature-made-by-anthropic";

fn endpoint(profile: &str) -> Arc<dyn Endpoint> {
    parse_profile(profile).unwrap().profile.endpoint
}

/// Chat Completions with an endpoint that reads back every turn's reasoning, so rule 3 has a field
/// to keep plain reasoning in.
fn chat() -> Arc<dyn Endpoint> {
    endpoint(
        r#"
        schema = 1
        id = "chat"
        protocol = "openai-chat"
        [quirks]
        reasoning_field = "reasoning_content"
        send_reasoning = "always"
        "#,
    )
}

fn messages() -> Arc<dyn Endpoint> {
    endpoint("schema = 1\nid = \"anthropic\"\nprotocol = \"anthropic-messages\"\n")
}

fn signed(text: &str) -> Content {
    let mut reasoning = Reasoning::new(text);
    reasoning.signature = Some(SIGNATURE.into());
    Content::Reasoning(reasoning)
}

/// A tool-using conversation as `provider` answered it, with what only that provider can read.
fn history(provider: &str) -> Vec<Message> {
    let mut meta = Meta::default().with_provider(provider);
    meta.state = Some(ProviderState::new(
        provider,
        json!("state-only-the-producer-reads"),
    ));
    vec![
        Message::user("What is the weather in Paris?"),
        Message::new(
            Role::Assistant,
            vec![
                signed("The user wants the weather."),
                Content::text("Let me check."),
                Content::ToolCall(ToolCall::new(
                    "call_1",
                    "weather",
                    json!({ "city": "Paris" }),
                )),
                Content::Unknown(
                    Unknown::new(
                        "server_marker",
                        json!({ "type": "server_marker", "secret": "opaque-block" }),
                    )
                    .with_provider(provider),
                ),
            ],
        )
        .with_meta(meta.clone()),
        Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                "call_1",
                "Sunny, 22°C",
            ))],
        ),
        Message::new(
            Role::Assistant,
            vec![Content::text("It is sunny in Paris.")],
        )
        .with_meta(meta),
        Message::user("Thanks!"),
    ]
}

fn body(endpoint: &dyn Endpoint, history: Vec<Message>) -> String {
    let req = Request::new(ModelId::parse("x/model").unwrap())
        .with_messages(history)
        .with_max_output_tokens(64);
    let body: Json = endpoint.request_body(&req, None).unwrap();
    body.to_string()
}

const VISIBLE: &[&str] = &[
    "What is the weather in Paris?",
    "Let me check.",
    "Sunny, 22°C",
    "It is sunny in Paris.",
    "Thanks!",
    "call_1",
];

/// Rules 1 and 5: what the user saw, and tool call IDs, carry over in both directions.
#[test]
fn what_the_user_saw_carries_over_both_ways() {
    for (from, to) in [("anthropic", chat()), ("chat", messages())] {
        let sent = body(to.as_ref(), history(from));
        for text in VISIBLE {
            assert!(
                sent.contains(text),
                "{from} → {}: `{text}` lost in {sent}",
                to.provider()
            );
        }
    }
}

/// Rule 2: signatures, provider state and blocks this version does not know go back only to their
/// producer.
#[test]
fn opaque_data_goes_back_only_to_its_producer() {
    let to_chat = body(chat().as_ref(), history("anthropic"));
    for opaque in [SIGNATURE, "opaque-block", "state-only-the-producer-reads"] {
        assert!(
            !to_chat.contains(opaque),
            "anthropic → chat sent `{opaque}`: {to_chat}"
        );
    }
    // A signature another Messages endpoint made is not Anthropic's to verify.
    let to_messages = body(messages().as_ref(), history("other-messages-endpoint"));
    for opaque in [SIGNATURE, "opaque-block"] {
        assert!(
            !to_messages.contains(opaque),
            "other → anthropic sent `{opaque}`: {to_messages}"
        );
    }
    // Its own come back.
    let own = body(messages().as_ref(), history("anthropic"));
    for opaque in [SIGNATURE, "opaque-block"] {
        assert!(
            own.contains(opaque),
            "anthropic → anthropic lost `{opaque}`: {own}"
        );
    }
}

/// Rule 3: plain reasoning goes where the target has a field for it and never becomes text.
#[test]
fn reasoning_degrades_and_never_impersonates() {
    let to_chat: Json = serde_json::from_str(&body(chat().as_ref(), history("anthropic"))).unwrap();
    let assistant = &to_chat["messages"][1];
    assert_eq!(
        assistant["reasoning_content"], "The user wants the weather.",
        "{assistant}"
    );
    assert!(
        !assistant["content"].to_string().contains("The user wants"),
        "{assistant}"
    );
    // The Messages API keeps only thinking it can verify: unsigned reasoning is left out.
    let to_messages = body(messages().as_ref(), history("chat"));
    assert!(
        !to_messages.contains("The user wants the weather."),
        "{to_messages}"
    );
}

/// A → B → A: a history that went through the other protocol's encoder unchanged still encodes the
/// same for its producer (encoding never rewrites the history it is given).
#[test]
fn a_round_trip_through_another_protocol_loses_nothing() {
    let original = history("anthropic");
    let before = body(messages().as_ref(), original.clone());
    let _ = body(chat().as_ref(), original.clone());
    assert_eq!(body(messages().as_ref(), original), before);
}
