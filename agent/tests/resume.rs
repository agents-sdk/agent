//! `Agent::resume` (RFC 0014): a run that crashes at any durable boundary and is resumed from its
//! journal runs no `Replay::Never` call twice, keeps every journaled result, and ends with the
//! history an uninterrupted run would have.

#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    reason = "test code"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent::core::{Checkpoint, Entry};
use agent::provider::{
    Content, ErrorKind, Executor, Meta, StopReason, StreamEvent, ToolCall, ToolCallId, ToolResult,
    Usage,
};
use agent::testing::{Faux, Transcript};
use agent::{Agent, Event, Message, ToolCx, tool};
use serde_json::{Value, json};

/// How many times each call's code ran, across the crashed run and the resumed one.
type Effects = Arc<Mutex<BTreeMap<String, u32>>>;

fn effect(cx: &ToolCx) {
    if let Some(effects) = cx.context().get::<Effects>() {
        *effects
            .lock()
            .unwrap()
            .entry(cx.call_id().as_str().to_owned())
            .or_default() += 1;
    }
}

/// Read a value
#[tool(replay = "safe")]
fn read(key: String, cx: ToolCx) -> String {
    effect(&cx);
    format!("value of {key}")
}

/// Send a message
#[tool]
fn send(to: String, cx: ToolCx) -> String {
    effect(&cx);
    format!("sent to {to}")
}

/// One model reply, with explicit call IDs so a resumed script answers with the same ones.
#[derive(Clone)]
enum Answer {
    Calls(Vec<(&'static str, &'static str, Value)>),
    Text(&'static str),
}

fn script() -> Vec<Answer> {
    vec![
        Answer::Calls(vec![
            ("r1", "read", json!({ "key": "inbox" })),
            ("s1", "send", json!({ "to": "ada" })),
        ]),
        Answer::Calls(vec![("s2", "send", json!({ "to": "grace" }))]),
        Answer::Text("Both sent."),
    ]
}

fn faux(answers: &[Answer]) -> Faux {
    answers
        .iter()
        .fold(Faux::new(), |faux, answer| match answer {
            Answer::Text(text) => faux.say(*text),
            Answer::Calls(calls) => {
                let mut events = vec![StreamEvent::Start {
                    meta: Meta::default(),
                }];
                for (at, (id, name, args)) in calls.iter().enumerate() {
                    let index = u32::try_from(at).unwrap();
                    events.extend([
                        StreamEvent::ToolCallStart {
                            index,
                            id: ToolCallId::new(*id),
                            name: (*name).into(),
                            executor: Executor::Client,
                        },
                        StreamEvent::ToolCallDelta {
                            index,
                            json: args.to_string(),
                        },
                        StreamEvent::ToolCallEnd { index },
                        StreamEvent::BlockDone {
                            index,
                            content: Content::ToolCall(ToolCall::new(*id, *name, args.clone())),
                        },
                    ]);
                }
                events.extend([
                    StreamEvent::Usage(Usage::default()),
                    StreamEvent::Stop {
                        reason: StopReason::ToolUse,
                        state: None,
                    },
                ]);
                faux.events(events)
            }
        })
}

fn agent(answers: &[Answer], effects: &Effects) -> Agent {
    Agent::new(faux(answers).model())
        .tool(ReadTool)
        .tool(SendTool)
        .context(Arc::clone(effects))
}

fn prompt() -> Vec<Message> {
    vec![Message::user(
        "Check the inbox, then write to Ada and Grace",
    )]
}

/// The history a run leaves: what it was given, folded with its `Committed` / `Compacted` events.
fn history_after(start: Vec<Message>, events: &[Event]) -> Vec<Message> {
    events.iter().fold(start, |mut history, event| {
        match event {
            Event::Committed(messages) => history.extend(messages.iter().cloned()),
            Event::Compacted(replaced) => history.clone_from(replaced),
            _ => {}
        }
        history
    })
}

async fn events_of(run: agent::Run) -> Vec<Event> {
    let mut stream = run.stream();
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    events
}

/// The run without a crash: its history and how many entries it journals.
async fn uninterrupted() -> (Vec<Message>, usize) {
    let effects = Effects::default();
    let entries: Arc<Mutex<Vec<Entry>>> = Arc::default();
    let log = Arc::clone(&entries);
    let agent = agent(&script(), &effects).journal(move |entry| {
        let log = Arc::clone(&log);
        async move {
            log.lock().unwrap().push(entry);
            Ok(())
        }
    });
    let events = events_of(agent.run(prompt())).await;
    let count = entries.lock().unwrap().len();
    (history_after(prompt(), &events), count)
}

/// A run whose process dies at journal entry `crash`: that entry is never recorded, nothing after
/// it in the same task happens, and the run is dropped. Returns what the journal kept.
async fn crash_at(crash: usize, effects: &Effects) -> Vec<Entry> {
    let entries: Arc<Mutex<Vec<Entry>>> = Arc::default();
    let seen = Arc::new(Mutex::new(0usize));
    let log = Arc::clone(&entries);
    let agent = agent(&script(), effects).journal(move |entry| {
        let (log, seen) = (Arc::clone(&log), Arc::clone(&seen));
        async move {
            let index = {
                let mut seen = seen.lock().unwrap();
                *seen += 1;
                *seen - 1
            };
            if index >= crash {
                std::future::pending::<()>().await;
            }
            log.lock().unwrap().push(entry);
            Ok(())
        }
    });
    let run = events_of(agent.run(prompt()));
    let finished = tokio::time::timeout(Duration::from_millis(100), run).await;
    assert!(finished.is_err(), "the run should hang at entry {crash}");
    entries.lock().unwrap().clone()
}

#[tokio::test(flavor = "current_thread")]
async fn crashing_at_every_boundary_and_resuming_gives_the_uninterrupted_history() {
    let (expected, total) = uninterrupted().await;
    assert!(total >= 8, "the script journals {total} entries");

    for crash in 0..total {
        let effects = Effects::default();
        let kept = crash_at(crash, &effects).await;
        let finished: Vec<String> = kept
            .iter()
            .filter_map(|e| match e {
                Entry::Finished { result, .. } => Some(result.call_id.as_str().to_owned()),
                _ => None,
            })
            .collect();
        let mut checkpoint = kept
            .into_iter()
            .fold(Checkpoint::new(prompt()), Checkpoint::apply);

        // The application settles calls whose tools may not run again. It looks the effect up (a
        // reconciliation) and settles with what the call returned.
        let ran_before = effects.lock().unwrap().clone();
        let in_doubt: Vec<ToolCall> = checkpoint
            .in_doubt()
            .into_iter()
            .filter(|(call, _)| call.name == "send")
            .map(|(call, _)| call.clone())
            .collect();
        for call in in_doubt {
            assert_eq!(
                ran_before.get(call.id.as_str()),
                Some(&1),
                "crash {crash}: a call is in doubt only once its code ran"
            );
            let to = call.args["to"].as_str().unwrap();
            checkpoint =
                checkpoint.settle(ToolResult::text(call.id.clone(), format!("sent to {to}")));
        }

        let rest = &script()[checkpoint.turn() as usize..];
        let resumed = agent(rest, &effects)
            .resume(checkpoint.clone())
            .unwrap_or_else(|e| panic!("crash {crash}: {e}"));
        let events = events_of(resumed).await;
        assert_eq!(
            history_after(checkpoint.history().to_vec(), &events),
            expected,
            "crash {crash}: the resumed run ends with the uninterrupted history"
        );

        let ran = effects.lock().unwrap().clone();
        for id in ["s1", "s2"] {
            assert_eq!(
                ran.get(id),
                Some(&1),
                "crash {crash}: `{id}` ran exactly once"
            );
        }
        for id in &finished {
            assert_eq!(
                ran.get(id.as_str()),
                ran_before.get(id.as_str()),
                "crash {crash}: `{id}` was journaled as finished and did not run again"
            );
        }
    }
}

#[tokio::test]
async fn a_replay_safe_call_runs_again_with_a_higher_attempt() {
    let call = ToolCall::new("r1", "read", json!({ "key": "inbox" }));
    let checkpoint = Checkpoint::new(prompt())
        .apply(Entry::Response {
            turn: 1,
            message: Message::assistant("").with(Content::ToolCall(call.clone())),
            calls: vec![call],
            usage: Usage::default(),
        })
        .apply(Entry::Started {
            id: "r1".into(),
            attempt: 1,
        });
    let attempts: Arc<Mutex<Vec<u32>>> = Arc::default();
    let seen = Arc::clone(&attempts);
    let agent = Agent::new(Faux::new().say("ok").model())
        .tool(ReadTool)
        .journal(move |entry| {
            let seen = Arc::clone(&seen);
            async move {
                if let Entry::Started { attempt, .. } = entry {
                    seen.lock().unwrap().push(attempt);
                }
                Ok(())
            }
        });
    let run = Transcript::of(agent.resume(checkpoint).unwrap()).await;
    run.assert_valid();
    assert_eq!(*attempts.lock().unwrap(), [2]);
}

#[tokio::test]
async fn an_unsettled_call_that_may_not_run_again_stops_resume_before_anything_runs() {
    let call = ToolCall::new("s1", "send", json!({ "to": "ada" }));
    let checkpoint = Checkpoint::new(prompt())
        .apply(Entry::Response {
            turn: 1,
            message: Message::assistant("").with(Content::ToolCall(call.clone())),
            calls: vec![call],
            usage: Usage::default(),
        })
        .apply(Entry::Started {
            id: "s1".into(),
            attempt: 1,
        });
    let faux = Faux::new().say("ok");
    let agent = Agent::new(faux.model()).tool(SendTool);
    let err = agent.resume(checkpoint).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert!(err.to_string().contains("`s1` (send)"), "{err}");
    assert!(faux.requests().is_empty());
}

#[tokio::test]
async fn a_checkpoint_without_an_open_turn_resumes_with_a_model_call() {
    let checkpoint = Checkpoint::new(prompt());
    let faux = Faux::new().say("hello");
    let run = Transcript::of(Agent::new(faux.model()).resume(checkpoint).unwrap()).await;
    run.assert_valid();
    assert_eq!(run.text(), "hello");
}
