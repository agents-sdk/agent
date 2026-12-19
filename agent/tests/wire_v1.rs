//! Every sample in `agent/testdata/wire/v1/` must read back forever. Samples are never deleted or edited;
//! new ones are only added. See `docs/design/protocol-v1.md#wire-v1-serialization-format`.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::fs;
use std::path::Path;

use agent::provider::{Content, Executor, Message, Role, StopReason, StreamEvent};
use serde::Serialize;
use serde::de::DeserializeOwned;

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

    let Content::ToolResult(failed) = &all["tool_result_details.json"].content[0] else {
        panic!("a tool result")
    };
    assert!(failed.is_error);
    assert_eq!(failed.details.as_ref().unwrap()["failed"][1], "rounds_up");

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

/// Reads a sample as `T`, writes it back, and checks that the writing is the sample (canonical v1)
/// and reads back to the same value.
fn canonical<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    name: &str,
    json: &serde_json::Value,
) -> T {
    let value: T = serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let rewritten = serde_json::to_value(&value).unwrap();
    assert_eq!(&rewritten, json, "{name}: not canonical v1");
    let again: T = serde_json::from_value(rewritten).unwrap();
    assert_eq!(again, value, "{name}");
    value
}

fn sequence<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    kind: &str,
) -> Vec<(String, Vec<T>)> {
    samples(kind)
        .into_iter()
        .map(|(name, json)| {
            let items = json
                .as_array()
                .unwrap_or_else(|| panic!("{name}: an array of events"));
            let read = items
                .iter()
                .map(|item| canonical::<T>(&name, item))
                .collect();
            (name, read)
        })
        .collect()
}

#[test]
fn every_stream_event_sample_reads_and_is_canonical() {
    let all: std::collections::HashMap<_, _> = sequence::<StreamEvent>("stream_event")
        .into_iter()
        .collect();
    let tool = &all["tool_call.json"];
    assert!(
        matches!(tool.first(), Some(StreamEvent::Start { meta }) if meta.model.as_deref() == Some("gpt-5"))
    );
    assert!(matches!(
        tool.last(),
        Some(StreamEvent::Stop {
            reason: StopReason::ToolUse,
            ..
        })
    ));
    let unknown = &all["unknown.json"];
    assert!(matches!(&unknown[0], StreamEvent::Unknown(u) if u.kind == "image_delta"));
    assert!(
        matches!(&unknown[1], StreamEvent::Unknown(u) if u.provider.as_deref() == Some("anthropic"))
    );
    assert!(
        matches!(&unknown[2], StreamEvent::Stop { reason: StopReason::Unknown(r), .. } if r == "pause_turn")
    );
    let warnings = &all["warnings.json"];
    assert!(
        matches!(&warnings[1], StreamEvent::Warning(w) if w.setting.as_deref() == Some("seed"))
    );
    assert!(matches!(&warnings[2], StreamEvent::Warning(w) if w.setting.is_none()));
    let transport = &all["transport.json"];
    assert!(
        matches!(&transport[0], StreamEvent::Start { meta } if meta.request_id.as_deref() == Some("req_011"))
    );
    assert!(
        matches!(&transport[1], StreamEvent::Transport(t) if t.status == 200 && t.header("request-id") == Some("req_011"))
    );
}

#[cfg(feature = "core")]
#[test]
fn every_agent_event_sample_reads_and_is_canonical() {
    use agent::Event;
    use agent::core::Outcome;

    let all: std::collections::HashMap<_, _> = sequence::<Event>("event").into_iter().collect();
    // History is a fold over events: the committed messages of a run are its history.
    let history: Vec<Message> = all["tool_run.json"]
        .iter()
        .filter_map(|event| match event {
            Event::Committed(messages) => Some(messages.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(history.len(), 4);
    assert!(
        matches!(all["tool_run.json"].last(), Some(Event::Done(s)) if s.turns == 2 && s.outcome == Outcome::Completed)
    );
    assert!(matches!(&all["compacted_and_unknown.json"][1], Event::Raw(u) if u.kind == "handoff"));
    let outcomes: Vec<Outcome> = all["outcomes.json"]
        .iter()
        .filter_map(|event| match event {
            Event::Done(s) => Some(s.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, [Outcome::Stopped, Outcome::Terminated]);
    let deltas: String = all["tool_input.json"]
        .iter()
        .filter_map(|e| match e {
            Event::ToolInput { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, r#"{"city": "Shanghai"}"#);
    assert!(
        matches!(&all["turn_start.json"][1], Event::TurnStart { turn: 2, model, .. } if model.provider() == "deepseek")
    );
    assert!(
        matches!(&all["warning.json"][0], Event::Warning(w) if w.setting.as_deref() == Some("reasoning"))
    );
    let observed = &all["observed.json"];
    let Event::ModelCall(call) = &observed[1] else {
        panic!("a model call")
    };
    assert_eq!(
        call.meta.model.as_deref(),
        Some("gpt-5-2026-08-07"),
        "who answered"
    );
    assert_eq!(call.meta.request_id.as_deref(), Some("req_1"));
    assert_eq!(call.duration, std::time::Duration::from_millis(1250));
    assert_eq!(
        call.first_output,
        Some(std::time::Duration::from_micros(812_500))
    );
    assert!(
        matches!(&observed[3], Event::ToolDone { duration, .. } if duration.as_micros() == 37_500)
    );
    assert!(
        matches!(&observed[4], Event::ModelCall(c) if c.stop.is_none() && c.transport.is_none())
    );
}

#[cfg(feature = "core")]
#[test]
fn every_snapshot_sample_reads_and_is_canonical() {
    for (name, json) in samples("snapshot") {
        let snapshot: agent::Snapshot = canonical(&name, &json);
        assert!(!snapshot.history.is_empty(), "{name}");
        if name == "queued.json" {
            assert_eq!(snapshot.queued[0].text(), "About autumn, please.");
        }
    }
}

#[cfg(feature = "core")]
#[test]
fn every_journal_sample_reads_is_canonical_and_folds_to_its_checkpoint() {
    use agent::core::{Checkpoint, Entry};
    for (name, entries) in sequence::<Entry>("journal") {
        let checkpoint = entries
            .into_iter()
            .fold(Checkpoint::default(), Checkpoint::apply);
        if name == "in_doubt_call.json" {
            let doubt: Vec<&str> = checkpoint
                .in_doubt()
                .iter()
                .map(|(call, _)| call.id.as_str())
                .collect();
            assert_eq!(
                doubt,
                ["call_1"],
                "call_2 finished; call_1 started and did not"
            );
            let saved = samples("checkpoint")
                .into_iter()
                .find(|(n, _)| n == "open_turn.json")
                .unwrap()
                .1;
            // The sample was written when a finished call stayed in `started`; it still reads, and
            // it means the same checkpoint: same history, counters and calls in doubt.
            let saved: agent::core::Checkpoint = serde_json::from_value(saved).unwrap();
            assert_eq!(saved.history(), checkpoint.history());
            assert_eq!(
                (saved.turn(), saved.usage()),
                (checkpoint.turn(), checkpoint.usage())
            );
            assert_eq!(saved.in_doubt(), checkpoint.in_doubt());
            assert_eq!(saved.awaiting(), checkpoint.awaiting());
        }
    }
}

#[cfg(feature = "core")]
#[test]
fn every_checkpoint_sample_reads_and_is_canonical() {
    for (name, json) in samples("checkpoint") {
        let checkpoint: agent::core::Checkpoint = canonical(&name, &json);
        assert!(!checkpoint.history().is_empty(), "{name}");
    }
}
