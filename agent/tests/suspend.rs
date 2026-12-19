//! `Approval::Suspend` (RFC 0015): a run ends while a call waits for a person, nothing waits in
//! the process, and `Agent::resume` goes on with the decision, hours later.

#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    reason = "test code"
)]

use std::sync::{Arc, Mutex};

use agent::core::{Approval, Checkpoint, Entry, Outcome};
use agent::provider::{Content, ErrorKind};
use agent::testing::{Faux, Transcript};
use agent::{Agent, Event, Message, tool};
use serde_json::json;

/// Refund an order
#[tool(needs_approval)]
fn refund(cents: u64) -> String {
    format!("refunded {cents} cents")
}

/// Look an order up
#[tool]
fn lookup(order: String) -> String {
    format!("order {order}: paid")
}

/// An agent whose large refunds wait for a person.
fn agent(faux: &Faux) -> Agent {
    Agent::new(faux.model())
        .tool(RefundTool)
        .tool(LookupTool)
        .approve(|call, _| async move {
            if call.args["cents"].as_u64().unwrap_or(0) > 10_000 {
                Approval::Suspend
            } else {
                Approval::Allow
            }
        })
}

fn prompt() -> Vec<Message> {
    vec![Message::user("Refund order 42")]
}

/// Runs `run` to the end; its events, and the checkpoint if it suspended.
async fn suspended(run: agent::Run) -> (Transcript, Checkpoint) {
    let transcript = Transcript::of(run).await;
    transcript.assert_valid();
    let checkpoint = transcript
        .events()
        .iter()
        .find_map(|e| match e {
            Event::Suspended(c) => Some(c.clone()),
            _ => None,
        })
        .expect("the run suspended");
    (transcript, checkpoint)
}

fn script() -> Faux {
    Faux::new().calls([
        ("lookup", json!({ "order": "42" })),
        ("refund", json!({ "cents": 90_000 })),
    ])
}

#[tokio::test]
async fn a_suspended_call_waits_for_a_decision_made_after_the_run_ended() {
    let (run, checkpoint) = suspended(agent(&script()).run(prompt())).await;
    assert_eq!(run.summary().unwrap().outcome, Outcome::Suspended);
    assert_eq!(
        run.tool_results().len(),
        1,
        "the lookup ran; the refund waits"
    );
    let waiting = checkpoint.awaiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].name, "refund");

    // The checkpoint is plain data: store it, and come back tomorrow.
    let stored = serde_json::to_string(&checkpoint).unwrap();
    let checkpoint: Checkpoint = serde_json::from_str(&stored).unwrap();
    let id = checkpoint.awaiting()[0].id.clone();

    let faux = Faux::new().say("Refunded 900 dollars.");
    let resumed = agent(&faux)
        .resume(checkpoint.decide(id, Approval::Allow))
        .unwrap();
    let run = Transcript::of(resumed).await;
    run.assert_valid();
    assert_eq!(run.text(), "Refunded 900 dollars.");
    let refund = run
        .tool_results()
        .into_iter()
        .find(|r| r.content_text().starts_with("refunded"))
        .unwrap();
    assert_eq!(refund.content_text(), "refunded 90000 cents");
    // The model's second request carried both results, in its order.
    let request = &faux.requests()[0];
    let results: Vec<String> = request
        .messages
        .last()
        .unwrap()
        .content
        .iter()
        .filter_map(|c| match c {
            Content::ToolResult(r) => Some(r.content_text()),
            _ => None,
        })
        .collect();
    assert_eq!(results, ["order 42: paid", "refunded 90000 cents"]);
}

#[tokio::test]
async fn a_denial_after_the_fact_reaches_the_model_and_a_rewrite_runs_with_the_new_arguments() {
    let (_, checkpoint) = suspended(agent(&script()).run(prompt())).await;
    let id = checkpoint.awaiting()[0].id.clone();

    let faux = Faux::new().say("I could not refund that.");
    let denied = checkpoint
        .clone()
        .decide(id.clone(), Approval::deny("over the limit; ask a manager"));
    let run = Transcript::of(agent(&faux).resume(denied).unwrap()).await;
    run.assert_valid();
    let refund = run.tool_results().into_iter().last().unwrap().clone();
    assert!(refund.is_error);
    assert_eq!(refund.content_text(), "over the limit; ask a manager");

    let faux = Faux::new().say("Refunded 50 dollars.");
    let smaller = checkpoint.decide(id, Approval::rewrite(json!({ "cents": 5_000 })));
    let mut stream = agent(&faux).resume(smaller).unwrap().stream();
    let mut history = prompt();
    while let Some(event) = stream.next().await {
        if let Event::Committed(messages) = event.unwrap() {
            history.extend(messages);
        }
    }
    let assistant = &history[1];
    let call = assistant.tool_calls().find(|c| c.name == "refund").unwrap();
    assert_eq!(
        call.args,
        json!({ "cents": 5_000 }),
        "the history records what ran"
    );
    assert!(history[2].content.iter().any(|c| matches!(
        c,
        Content::ToolResult(r) if r.content_text() == "refunded 5000 cents"
    )));
}

#[tokio::test]
async fn an_undecided_call_stops_resume_before_anything_runs() {
    let (_, checkpoint) = suspended(agent(&script()).run(prompt())).await;
    let faux = Faux::new().say("never");
    let err = agent(&faux).resume(checkpoint).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert!(err.to_string().contains("wait for a decision"), "{err}");
    assert!(faux.requests().is_empty());
}

#[tokio::test]
async fn the_journal_folds_to_the_checkpoint_the_run_suspended_with() {
    let entries: Arc<Mutex<Vec<Entry>>> = Arc::default();
    let log = Arc::clone(&entries);
    let journaled = agent(&script()).journal(move |entry| {
        let log = Arc::clone(&log);
        async move {
            log.lock().unwrap().push(entry);
            Ok(())
        }
    });
    let (_, checkpoint) = suspended(journaled.run(prompt())).await;
    let folded = entries
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .fold(Checkpoint::new(prompt()), Checkpoint::apply);
    assert_eq!(folded, checkpoint);

    // Resuming records the decision before anything runs, so a crash right after loses nothing.
    let id = checkpoint.awaiting()[0].id.clone();
    entries.lock().unwrap().clear();
    let log = Arc::clone(&entries);
    let faux = Faux::new().say("done");
    let resumed = agent(&faux).journal(move |entry| {
        let log = Arc::clone(&log);
        async move {
            log.lock().unwrap().push(entry);
            Ok(())
        }
    });
    let decided = checkpoint.clone().decide(id, Approval::Allow);
    Transcript::of(resumed.resume(decided).unwrap()).await;
    let after_decision: Vec<Entry> = entries
        .lock()
        .unwrap()
        .iter()
        .take_while(|e| !matches!(e, Entry::Started { .. }))
        .cloned()
        .collect();
    let at_crash = after_decision
        .into_iter()
        .fold(checkpoint, Checkpoint::apply);
    assert!(
        at_crash.awaiting().is_empty(),
        "the decision is in the journal"
    );
    assert_eq!(at_crash.in_doubt().len(), 0);
}
