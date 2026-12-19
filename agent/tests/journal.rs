//! The `journal` hook: every durable boundary is recorded before the run goes past it (RFC 0014).

#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    reason = "test code"
)]

use std::sync::{Arc, Mutex};

use agent::core::{Checkpoint, Entry, Hooks, RunContext, ToolCx};
use agent::provider::{Error, ErrorKind, ToolCall, ToolResult};
use agent::testing::{Faux, Transcript};
use agent::{Agent, Message, tool};
use serde_json::json;

/// One log for the journal and the tools, so the test sees the order between them.
type Log = Arc<Mutex<Vec<String>>>;

/// Sends a note
#[tool]
fn note(text: String, cx: ToolCx) -> String {
    if let Some(log) = cx.context().get::<Log>() {
        log.lock().unwrap().push(format!("ran {text}"));
    }
    format!("noted {text}")
}

fn describe(entry: &Entry) -> String {
    match entry {
        Entry::Committed { messages, turn, .. } => format!("committed {} @{turn}", messages.len()),
        Entry::Compacted(m) => format!("compacted {}", m.len()),
        Entry::Response { turn, calls, .. } => format!("response {} @{turn}", calls.len()),
        Entry::Started { id, attempt } => format!("started {} #{attempt}", id.as_str()),
        Entry::Finished { result, .. } => format!("finished {}", result.call_id.as_str()),
        other => format!("{other:?}"),
    }
}

/// A journal that keeps entries and logs them; fails on the entries `fail_on` matches.
#[derive(Clone, Default)]
struct Recorder {
    entries: Arc<Mutex<Vec<Entry>>>,
    log: Log,
    fail_on: Option<&'static str>,
}

impl Hooks for Recorder {
    async fn journal(&self, entry: Entry) -> Result<(), Error> {
        let text = describe(&entry);
        if self.fail_on.is_some_and(|prefix| text.starts_with(prefix)) {
            return Err(Error::new(ErrorKind::Network, "journal unavailable"));
        }
        self.log.lock().unwrap().push(text);
        self.entries.lock().unwrap().push(entry);
        Ok(())
    }

    async fn after_tool(
        &self,
        call: ToolCall,
        _result: ToolResult,
        _context: RunContext,
    ) -> Option<ToolResult> {
        self.log
            .lock()
            .unwrap()
            .push(format!("after_tool {}", call.id.as_str()));
        None
    }
}

fn fold(entries: &Mutex<Vec<Entry>>) -> Checkpoint {
    entries
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .fold(Checkpoint::default(), Checkpoint::apply)
}

#[tokio::test]
async fn a_call_is_journaled_before_it_runs_and_its_result_before_the_run_takes_it() {
    let recorder = Recorder::default();
    let faux = Faux::new().call("note", json!({ "text": "a" })).say("done");
    let agent = Agent::new(faux.model())
        .tool(NoteTool)
        .context(Arc::clone(&recorder.log))
        .hooks(recorder.clone());
    let run = Transcript::of(agent.prompt("take a note")).await;
    run.assert_valid();

    let log = recorder.log.lock().unwrap().clone();
    let id = run.tool_results()[0].call_id.as_str().to_owned();
    assert_eq!(
        log,
        [
            "committed 1 @0".to_owned(),
            "response 1 @1".to_owned(),
            format!("started {id} #1"),
            "ran a".to_owned(),
            format!("after_tool {id}"),
            format!("finished {id}"),
            "committed 2 @1".to_owned(),
            "committed 1 @2".to_owned(),
        ]
    );

    // Folding the journal gives the history the run's events give.
    let checkpoint = fold(&recorder.entries);
    assert_eq!(checkpoint.history(), run.history(Vec::new()));
    assert_eq!(checkpoint.turn(), 2);
    assert_eq!(checkpoint.usage(), &run.summary().unwrap().usage);
    assert!(checkpoint.in_doubt().is_empty());
}

#[tokio::test]
async fn a_failed_start_keeps_the_call_from_running() {
    let recorder = Recorder {
        fail_on: Some("started"),
        ..Recorder::default()
    };
    let faux = Faux::new()
        .call("note", json!({ "text": "b" }))
        .say("could not");
    let agent = Agent::new(faux.model())
        .tool(NoteTool)
        .context(Arc::clone(&recorder.log))
        .hooks(recorder.clone());
    let run = Transcript::of(agent.prompt("take a note")).await;
    run.assert_valid();

    let result = run.tool_results()[0];
    assert!(result.is_error);
    assert!(result.content_text().contains("journal unavailable"));
    let log = recorder.log.lock().unwrap().clone();
    assert!(!log.iter().any(|l| l.starts_with("ran")), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("after_tool")), "{log:?}");
    assert!(log.iter().any(|l| l.starts_with("finished")), "{log:?}");
}

#[tokio::test]
async fn a_failed_commit_fails_the_run() {
    let recorder = Recorder {
        fail_on: Some("committed 2"),
        ..Recorder::default()
    };
    let faux = Faux::new().call("note", json!({ "text": "c" })).say("done");
    let agent = Agent::new(faux.model())
        .tool(NoteTool)
        .context(Arc::clone(&recorder.log))
        .hooks(recorder.clone());
    let run = Transcript::of(agent.prompt("take a note")).await;
    assert_eq!(run.error().map(Error::kind), Some(ErrorKind::Network));
    assert_eq!(faux.requests().len(), 1, "no model call after the failure");
}

#[tokio::test]
async fn journal_layers_run_in_order_and_the_first_error_ends_the_chain() {
    let order: Log = Arc::default();
    let first = Arc::clone(&order);
    let second = Arc::clone(&order);
    let agent = Agent::new(Faux::new().say("hi").model())
        .journal(move |entry| {
            let order = Arc::clone(&first);
            async move {
                order
                    .lock()
                    .unwrap()
                    .push(format!("first {}", describe(&entry)));
                match entry {
                    Entry::Committed { turn: 1, .. } => Err(Error::new(ErrorKind::Network, "full")),
                    _ => Ok(()),
                }
            }
        })
        .journal(move |entry| {
            let order = Arc::clone(&second);
            async move {
                order
                    .lock()
                    .unwrap()
                    .push(format!("second {}", describe(&entry)));
                Ok(())
            }
        });
    let run = Transcript::of(agent.prompt("hello")).await;
    assert!(run.error().is_some());
    assert_eq!(
        *order.lock().unwrap(),
        [
            "first committed 1 @0",
            "second committed 1 @0",
            "first committed 1 @1"
        ]
    );
}

#[tokio::test]
async fn an_agent_without_a_journal_runs_as_before() {
    let agent = Agent::new(Faux::new().say("hi").model());
    let run = Transcript::of(agent.prompt("hello")).await;
    run.assert_valid();
    assert_eq!(run.history(Vec::new()).len(), 2);
    let _: Vec<Message> = run.history(Vec::new());
}
