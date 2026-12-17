//! `#[tool]`, `#[tools]` and `#[derive(Schema)]` as users write them: the declaration the model
//! receives (snapshots), and calls through a real run.

#![cfg(feature = "macros")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]
// The functions are tools, and also called directly to show they are untouched.
#![allow(clippy::unused_async, clippy::unused_self)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use agent::provider::{
    Error, ErrorKind, EventStream, Executor, ModelId, Provider, Request, StopReason, StreamEvent,
    ToolCall, Usage,
};
use agent::{Agent, Event, Model, Output, Schema, Tool, ToolCx, tool, tools};
use serde::Deserialize;
use serde_json::{Value, json};

/// A temperature unit
#[derive(Debug, Deserialize, Schema)]
#[serde(rename_all = "lowercase")]
enum Unit {
    Celsius,
    Fahrenheit,
}

/// Look up the weather for a city
#[tool]
async fn weather(
    /// City name, e.g. "Shanghai"
    city: String,
    unit: Option<Unit>,
) -> agent::Result<String> {
    Ok(format!(
        "22° {} in {city}",
        if matches!(unit, Some(Unit::Fahrenheit)) {
            "F"
        } else {
            "C"
        }
    ))
}

/// Add two numbers
#[tool(
    name = "add_numbers",
    description = "Adds a and b; use it for arithmetic"
)]
fn add(a: i64, b: i64) -> i64 {
    a + b
}

/// Report progress, then fail
#[tool]
async fn flaky(cx: ToolCx, attempt: u32) -> Result<(), std::io::Error> {
    cx.progress(json!({ "attempt": attempt }));
    Err(std::io::Error::other(format!("attempt {attempt} failed")))
}

/// The arguments of a search
#[derive(Debug, Deserialize, Schema)]
#[serde(deny_unknown_fields)]
struct Query {
    /// What to look for
    text: String,
    #[serde(default, rename = "maxResults")]
    max_results: u32,
    #[serde(skip)]
    #[allow(dead_code)]
    internal: u8,
}

/// Search the notes
#[tool]
async fn search(query: Query) -> Vec<String> {
    vec![format!("{} ({} at most)", query.text, query.max_results)]
}

/// A notebook the agent reads and writes
struct Notes {
    entries: Mutex<Vec<String>>,
}

#[tools]
impl Notes {
    /// Add an entry
    async fn add(&self, entry: String) -> agent::Result<usize> {
        let mut entries = self.entries.lock().unwrap();
        entries.push(entry);
        Ok(entries.len())
    }

    #[tool(name = "list_entries")]
    /// List every entry
    fn list(&self) -> Vec<String> {
        self.entries.lock().unwrap().clone()
    }
}

fn spec(tool: &impl Tool) -> Value {
    let spec = tool.spec();
    json!({ "name": spec.name, "description": spec.description, "parameters": spec.parameters.as_json() })
}

#[test]
fn the_declarations_the_model_receives() {
    insta::assert_snapshot!(
        "weather",
        serde_json::to_string_pretty(&spec(&WeatherTool)).unwrap()
    );
    insta::assert_snapshot!(
        "add",
        serde_json::to_string_pretty(&spec(&AddTool)).unwrap()
    );
    insta::assert_snapshot!(
        "flaky",
        serde_json::to_string_pretty(&spec(&FlakyTool)).unwrap()
    );
    insta::assert_snapshot!(
        "search",
        serde_json::to_string_pretty(&spec(&SearchTool)).unwrap()
    );
    insta::assert_snapshot!(
        "described",
        serde_json::to_string_pretty(&spec(&WeatherTool.describe("Weather, always in Celsius")))
            .unwrap()
    );
}

#[tokio::test]
async fn the_functions_are_untouched() {
    assert_eq!(
        weather("Paris".into(), None).await.unwrap(),
        "22° C in Paris"
    );
    assert_eq!(add(2, 3), 5);
}

// ----- through a run ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Script {
    replies: Arc<Mutex<VecDeque<Vec<StreamEvent>>>>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Provider for Script {
    fn stream(&self, req: Request) -> EventStream {
        self.requests.lock().unwrap().push(req);
        let reply = self.replies.lock().unwrap().pop_front().unwrap_or_default();
        EventStream::from_events(reply.into_iter().map(Ok::<_, Error>))
    }
}

fn calls(calls: &[(&str, &str, Value)]) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    for (index, (id, name, args)) in calls.iter().enumerate() {
        let index = u32::try_from(index).unwrap();
        events.push(StreamEvent::ToolCallStart {
            index,
            id: (*id).into(),
            name: (*name).into(),
            executor: Executor::Client,
        });
        events.push(StreamEvent::ToolCallDelta {
            index,
            json: args.to_string(),
        });
        events.push(StreamEvent::ToolCallEnd { index });
    }
    events.push(StreamEvent::Usage(Usage::new(1, 1)));
    events.push(StreamEvent::Stop {
        reason: StopReason::ToolUse,
        state: None,
    });
    events
}

fn done() -> Vec<StreamEvent> {
    vec![
        StreamEvent::TextDelta {
            index: 0,
            text: "done".into(),
        },
        StreamEvent::Usage(Usage::new(1, 1)),
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        },
    ]
}

/// The tool results a run produced: `(call ID, text, is_error)`.
async fn results(agent: &Agent) -> Vec<(String, String, bool)> {
    let mut stream = agent.prompt("go").stream();
    let mut out = Vec::new();
    while let Some(event) = stream.next().await {
        if let Event::ToolResult(result) = event.unwrap() {
            let text = result
                .content
                .iter()
                .map(|c| match c {
                    agent::provider::Content::Text(t) => t.text.clone(),
                    other => format!("{other:?}"),
                })
                .collect::<String>();
            out.push((result.call_id.as_str().to_owned(), text, result.is_error));
        }
    }
    out
}

#[tokio::test]
async fn calls_reach_the_functions_and_their_results_reach_the_model() {
    let script = Script::default();
    script.replies.lock().unwrap().extend([
        calls(&[
            (
                "w",
                "weather",
                json!({ "city": "Tokyo", "unit": "fahrenheit" }),
            ),
            ("a", "add_numbers", json!({ "a": 2, "b": 40 })),
            ("f", "flaky", json!({ "attempt": 3 })),
            ("s", "search", json!({ "query": { "text": "rust" } })),
            ("bad", "weather", json!({ "town": "Tokyo" })),
            ("n1", "add", json!({ "entry": "milk" })),
        ]),
        calls(&[("n2", "list_entries", json!({}))]),
        done(),
    ]);
    let model = Model::new(script.clone(), ModelId::parse("test/m").unwrap());
    let agent = Agent::new(model)
        .tool(WeatherTool)
        .tool(AddTool)
        .tool(FlakyTool)
        .tool(SearchTool)
        .tools(Notes {
            entries: Mutex::new(Vec::new()),
        });

    let mut got = results(&agent).await;
    got.sort();
    let get = |id: &str| got.iter().find(|(call, ..)| call == id).cloned().unwrap();
    assert_eq!(get("w"), ("w".into(), "22° F in Tokyo".into(), false));
    assert_eq!(get("a"), ("a".into(), "42".into(), false));
    assert_eq!(get("f"), ("f".into(), "attempt 3 failed".into(), true));
    assert_eq!(
        get("s"),
        ("s".into(), r#"["rust (0 at most)"]"#.into(), false)
    );
    let bad = get("bad");
    assert!(
        bad.2 && bad.1.contains("invalid arguments for `weather`"),
        "{bad:?}"
    );
    assert_eq!(get("n1"), ("n1".into(), "1".into(), false));
    assert_eq!(get("n2"), ("n2".into(), r#"["milk"]"#.into(), false));

    // Every tool was declared to the model, `#[tools]` methods by their names.
    let names: Vec<String> = script.requests.lock().unwrap()[0]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(
        names,
        [
            "add",
            "add_numbers",
            "flaky",
            "list_entries",
            "search",
            "weather"
        ]
    );
    let _ = ToolCall::new("x", "y", json!({}));
    let _ = ErrorKind::Provider;
}

#[cfg_attr(
    not(feature = "testing"),
    allow(dead_code, reason = "only the `testing` tests run it")
)]
struct Repo;

#[cfg_attr(
    not(feature = "testing"),
    allow(dead_code, reason = "only the `testing` tests run it")
)]
#[tools]
impl Repo {
    /// Read a file
    #[tool(replay = "safe")]
    fn read(&self, path: String) -> String {
        path
    }

    /// Write a file
    #[tool(needs_approval, exclusive)]
    fn write(&self, path: String) -> String {
        path
    }
}

/// Run the tests
#[tool(exclusive)]
fn test_suite() -> Output {
    Output::error("2 failed").with_details(json!({ "failed": ["a", "b"] }))
}

/// Divide two numbers
#[cfg_attr(
    not(feature = "testing"),
    allow(dead_code, reason = "only the `testing` tests run it")
)]
#[tool]
fn divide(a: f64, b: f64) -> Result<f64, String> {
    if b == 0.0 {
        Err("division by zero".into())
    } else {
        Ok(a / b)
    }
}

#[test]
fn tool_attributes_set_how_calls_run() {
    use agent::core::Replay;
    assert!(TestSuiteTool.is_exclusive());
    assert_eq!(TestSuiteTool.replay(), Replay::Never);
    assert!(TestSuiteTool.approval_rule().is_none());
}

#[cfg(feature = "testing")]
#[tokio::test]
async fn a_tools_method_marked_needs_approval_is_the_only_one_asked_about() {
    use agent::Approval;
    use agent::testing::{Faux, Transcript};

    let faux = Faux::new()
        .calls([
            ("read", json!({ "path": "a" })),
            ("write", json!({ "path": "b" })),
        ])
        .say("done");
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = std::sync::Arc::clone(&asked);
    let agent = agent::Agent::new(faux.model())
        .tools(Repo)
        .approve(move |call, _| {
            log.lock().unwrap().push(call.name.clone());
            async { Approval::Allow }
        });
    Transcript::of(agent.prompt("go")).await.assert_valid();
    assert_eq!(*asked.lock().unwrap(), ["write"]);
}

#[cfg(feature = "testing")]
#[tokio::test]
async fn an_error_output_keeps_its_details_and_a_tool_error_has_its_kind() {
    let out = agent::testing::call(&TestSuiteTool, json!({}))
        .await
        .unwrap();
    assert!(out.is_error);
    assert_eq!(out.details.unwrap()["failed"][1], "b");

    let err = agent::testing::call(&DivideTool, json!({ "a": 1.0, "b": 0.0 }))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), agent::ErrorKind::Tool);
    assert_eq!(err.to_string(), "division by zero");
}
