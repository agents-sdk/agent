//! Observable runs: model calls and tool calls reported as timed events by the run's shell.

#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::time::{Duration, SystemTime};

use agent::core::ModelCall;
use agent::provider::{Error, ErrorKind, Meta, StopReason, StreamEvent, TransportInfo, Usage};
use agent::testing::{Faux, Transcript};
use agent::{Agent, Event, tool};
use serde_json::json;

/// Waits a little
#[tool]
async fn nap(ms: u64) -> String {
    tokio::time::sleep(Duration::from_millis(ms)).await;
    "rested".to_owned()
}

fn calls(run: &Transcript) -> Vec<&ModelCall> {
    run.events()
        .iter()
        .filter_map(|e| match e {
            Event::ModelCall(call) => Some(call),
            _ => None,
        })
        .collect()
}

/// The event kinds of a run, without the content deltas.
fn shape(run: &Transcript) -> Vec<&'static str> {
    run.events()
        .iter()
        .filter_map(|e| {
            Some(match e {
                Event::TurnStart { .. } => "turn_start",
                Event::ModelCall(_) => "model_call",
                Event::ToolCall(_) => "tool_call",
                Event::ToolStart { .. } => "tool_start",
                Event::ToolDone { .. } => "tool_done",
                Event::ToolResult(_) => "tool_result",
                Event::TurnDone { .. } => "turn_done",
                Event::Done(_) => "done",
                _ => return None,
            })
        })
        .collect()
}

#[tokio::test]
async fn every_model_call_and_tool_call_is_reported_with_its_timing() {
    let before = SystemTime::now();
    let faux = Faux::new().call("nap", json!({ "ms": 20 })).say("done");
    let agent = Agent::new(faux.model()).tool(NapTool);
    let run = Transcript::of(agent.prompt("rest")).await;
    run.assert_valid();
    assert_eq!(
        shape(&run),
        [
            "turn_start",
            "tool_call",
            "model_call",
            "tool_start",
            "tool_done",
            "tool_result",
            "turn_done",
            "turn_start",
            "model_call",
            "turn_done",
            "done"
        ]
    );
    let calls = calls(&run);
    assert_eq!((calls[0].turn, calls[1].turn), (1, 2));
    assert_eq!(calls[0].stop, Some(StopReason::ToolUse));
    assert_eq!(calls[1].stop, Some(StopReason::EndTurn));
    assert_eq!(calls[0].model.as_str(), "faux/scripted");
    assert!(calls[0].started >= before);
    assert!(calls[0].first_output.unwrap() <= calls[0].duration);
    let tool = run
        .events()
        .iter()
        .find_map(|e| match e {
            Event::ToolDone { duration, .. } => Some(*duration),
            _ => None,
        })
        .unwrap();
    assert!(tool >= Duration::from_millis(20), "{tool:?}");
}

#[tokio::test]
async fn a_call_reports_who_answered_its_ids_and_its_transport() {
    let faux = Faux::new().events([
        StreamEvent::Start {
            meta: Meta::default()
                .with_model("gpt-5-2026-08-07")
                .with_response_id("resp_1")
                .with_request_id("req_1"),
        },
        StreamEvent::Transport(TransportInfo::new(200).with_header("x-ratelimit-remaining", "9")),
        StreamEvent::TextDelta {
            index: 0,
            text: "hi".into(),
        },
        StreamEvent::Usage(Usage::new(12, 3)),
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        },
    ]);
    let agent = Agent::new(faux.model());
    let run = Transcript::of(agent.prompt("hello")).await;
    let call = calls(&run)[0];
    assert_eq!(call.meta.model.as_deref(), Some("gpt-5-2026-08-07"));
    assert_eq!(call.meta.request_id.as_deref(), Some("req_1"));
    assert_eq!(
        call.transport
            .as_ref()
            .unwrap()
            .header("x-ratelimit-remaining"),
        Some("9")
    );
    assert_eq!(call.usage, Usage::new(12, 3));
}

#[tokio::test]
async fn a_failed_call_is_reported_without_a_stop_reason() {
    let faux = Faux::new().fail(Error::new(ErrorKind::Overloaded, "busy"));
    let agent = Agent::new(faux.model());
    let run = Transcript::of(agent.prompt("hello")).await;
    assert!(run.error().is_some());
    let calls = calls(&run);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].stop, None);
}

#[tokio::test]
async fn observed_events_never_reach_the_history() {
    let faux = Faux::new().call("nap", json!({ "ms": 1 })).say("done");
    let agent = Agent::new(faux.model()).tool(NapTool);
    agent.prompt("rest").await.unwrap();
    let history = format!("{:?}", agent.history());
    assert!(!history.contains("duration") && !history.contains("ToolStart"));
}
