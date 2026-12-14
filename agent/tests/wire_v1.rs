//! Every sample in `agent/testdata/wire/v1/` must read back forever. Samples are never deleted or edited;
//! new ones are only added. See `docs/design/protocol-v1.md#wire-v1-serialization-format`.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::fs;
use std::path::Path;

use agent::provider::{Content, Executor, Message, Role};

fn samples(kind: &str) -> Vec<(String, serde_json::Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/wire/v1")
        .join(kind);
    let mut out: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            let json =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                json,
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "no samples in {}", dir.display());
    out
}

#[test]
fn every_message_sample_reads_and_is_stable_on_rewrite() {
    for (name, json) in samples("message") {
        let message: Message =
            serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let rewritten = serde_json::to_value(&message).unwrap();
        // Writing what we read and reading it again must not change the message.
        let again: Message = serde_json::from_value(rewritten.clone()).unwrap();
        assert_eq!(again, message, "{name}");
        // Samples are written in canonical v1 form, so rewriting reproduces them exactly.
        assert_eq!(rewritten, json, "{name}: not canonical v1");
    }
}

#[test]
fn samples_mean_what_they_say() {
    let all: std::collections::HashMap<_, _> = samples("message")
        .into_iter()
        .map(|(name, json)| (name, serde_json::from_value::<Message>(json).unwrap()))
        .collect();

    let call = &all["assistant_tool_call.json"];
    assert_eq!(call.role, Role::Assistant);
    assert_eq!(call.text(), "Let me check.");
    let calls: Vec<_> = call.tool_calls().collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].args["city"], "Shanghai");

    let provider = &all["provider_tool_and_citation.json"];
    assert_eq!(
        provider.tool_calls().next().unwrap().executor,
        Executor::Provider
    );
    assert_eq!(provider.meta.state.as_ref().unwrap().provider, "openai");

    let unknown = &all["unknown_content.json"];
    assert!(
        matches!(&unknown.content[..], [Content::Unknown(a), Content::Unknown(b)]
        if a.kind == "hologram" && b.kind == "server_tool_use" && b.provider.as_deref() == Some("anthropic"))
    );
}

#[test]
fn unrecognized_executor_values_roundtrip_without_becoming_client_calls() {
    for value in [
        serde_json::json!("future_executor"),
        serde_json::json!({"kind": "worker"}),
        serde_json::Value::Null,
    ] {
        let wire = serde_json::json!({
            "v": 1,
            "role": "assistant",
            "content": [{
                "type": "tool_call", "id": "a", "name": "test", "args": {}, "executor": value
            }],
        });
        let message: Message = serde_json::from_value(wire.clone()).unwrap();
        assert!(message.tool_calls().next().is_none());
        assert!(matches!(&message.content[..], [Content::Unknown(_)]));
        assert_eq!(serde_json::to_value(message).unwrap(), wire);
    }
}
