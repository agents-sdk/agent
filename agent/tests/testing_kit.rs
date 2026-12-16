//! `agent::testing` as users use it: scripted models, transcripts and the run event rules, and tools
//! called alone.

#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::unused_async,
    reason = "test code"
)]

use agent::core::Outcome;
use agent::provider::{Error, ErrorKind, StopReason, StreamEvent, Usage};
use agent::testing::{self, Faux, Transcript};
use agent::{Agent, Event, ToolCx, tool};
use serde_json::json;

/// Look up the weather for a city
#[tool]
async fn weather(city: String, cx: ToolCx) -> agent::Result<String> {
    cx.progress(json!({ "looking": city }));
    Ok(format!("Sunny in {city}"))
}

/// Always fails
#[tool]
fn broken() -> Result<String, String> {
    Err("out of order".to_owned())
}

#[tokio::test]
async fn a_scripted_run_with_parallel_calls_keeps_the_rules() {
    let faux = Faux::new()
        .calls([
            ("weather", json!({ "city": "Paris" })),
            ("broken", json!({})),
        ])
        .call("weather", json!({ "city": "Tokyo" }))
        .say("Paris is sunny; Tokyo too.");
    let agent = Agent::new(faux.model()).tool(WeatherTool).tool(BrokenTool);

    let run = Transcript::of(agent.prompt("Weather?")).await;
    run.assert_valid();
    assert_eq!(run.tool_calls(), ["weather", "broken", "weather"]);
    assert_eq!(run.text(), "Paris is sunny; Tokyo too.");
    let summary = run.summary().unwrap();
    assert_eq!((summary.turns, summary.outcome), (3, Outcome::Completed));
    let failed: Vec<_> = run
        .tool_results()
        .iter()
        .filter(|r| r.is_error)
        .map(|r| r.call_id.as_str())
        .collect();
    assert_eq!(failed, ["call_2"]);
    assert!(
        run.events()
            .iter()
            .any(|e| matches!(e, Event::ToolProgress { id, .. } if id.as_str() == "call_3"))
    );

    // The history the events fold to is the agent's.
    assert_eq!(run.history(Vec::new()), agent.history());
    // The model was sent the tools, and each turn's results.
    let requests = faux.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].tools.len(), 2);
    assert_eq!(faux.unplayed(), 0);
}

#[tokio::test]
async fn a_failed_model_call_fails_the_run_without_done() {
    let faux = Faux::new()
        .call("weather", json!({ "city": "Paris" }))
        .fail(Error::new(ErrorKind::RateLimited, "slow down"));
    let agent = Agent::new(faux.model()).tool(WeatherTool);
    let run = Transcript::of(agent.prompt("Weather?")).await;
    run.assert_valid();
    assert_eq!(run.error().unwrap().kind(), ErrorKind::RateLimited);
    assert!(run.summary().is_none());
}

#[tokio::test]
async fn running_past_the_script_is_an_error_that_says_so() {
    let agent = Agent::new(Faux::new().model());
    let run = Transcript::of(agent.prompt("hi")).await;
    run.assert_valid();
    let error = run.error().unwrap();
    assert_eq!(error.kind(), ErrorKind::Provider);
    assert!(error.to_string().contains("0 replies"), "{error}");
}

#[tokio::test]
async fn raw_events_script_what_the_shortcuts_do_not() {
    let faux = Faux::new().events([
        StreamEvent::ReasoningDelta {
            index: 0,
            text: "hm".into(),
        },
        StreamEvent::TextDelta {
            index: 1,
            text: "42".into(),
        },
        StreamEvent::Usage(Usage::new(7, 3)),
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        },
    ]);
    let agent = Agent::new(faux.model());
    let run = Transcript::of(agent.prompt("?")).await;
    run.assert_valid();
    assert!(
        run.events()
            .iter()
            .any(|e| matches!(e, Event::Thinking(t) if t == "hm"))
    );
    assert_eq!(run.summary().unwrap().usage.output, 3);
}

#[tokio::test]
async fn a_tool_is_called_alone() {
    let output = testing::call(&WeatherTool, json!({ "city": "Rome" }))
        .await
        .unwrap();
    assert_eq!(output, agent::Output::text("Sunny in Rome"));
    let error = testing::call(&BrokenTool, json!({})).await.unwrap_err();
    assert_eq!(error.to_string(), "out of order");
}
