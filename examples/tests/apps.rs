//! The reference apps on scripted models: their logic end to end, no tokens spent.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

#[path = "../apps/coding.rs"]
mod coding;
#[path = "../apps/durable.rs"]
mod durable;
#[path = "../apps/extract.rs"]
mod extract;
#[path = "../apps/policies.rs"]
mod policies;
#[path = "../apps/research.rs"]
mod research;
#[path = "../apps/spans.rs"]
mod spans;

use std::collections::BTreeMap;
use std::sync::Arc;

use agent::provider::{Message, Role};
use agent::testing::{Faux, Transcript};
use agent::{Approval, ErrorKind, Event};
use serde_json::json;

#[tokio::test]
async fn extraction_keeps_input_order_and_each_documents_failure() {
    let faux = Faux::new()
        .say(r#"{"name":"Ada Lovelace","email":"ada@example.com","company":null,"topics":["engines"]}"#)
        .say("Sorry, I cannot find a contact.")
        .say(r#"{"name":"Grace Hopper","topics":[]}"#);
    let docs =
        extract::documents("Ada, ada@example.com, engines\n---\nnothing here\n---\nGrace Hopper");
    let results = extract::extract_all(&faux.model(), docs, 1).await;

    assert_eq!(results[0].as_ref().unwrap().name, "Ada Lovelace");
    let failed = results[1].as_ref().unwrap_err();
    assert_eq!(failed.kind(), ErrorKind::Decode);
    assert_eq!(
        failed.partial().unwrap().text(),
        "Sorry, I cannot find a contact."
    );
    assert_eq!(results[2].as_ref().unwrap().email, None);

    // Every call carried the app's instructions and the record's schema.
    let request = &faux.requests()[0];
    assert_eq!(request.system.as_deref(), Some(extract::INSTRUCTIONS));
    let schema = request.output_schema.as_ref().unwrap().as_json();
    assert_eq!(schema["required"], json!(["name", "topics"]));
}

#[tokio::test]
async fn the_coding_agent_reads_freely_and_asks_before_writing() {
    let dir = std::env::temp_dir().join(format!("agent-coding-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
    let faux = Faux::new()
        .calls([
            ("list_dir", json!({})),
            ("read_file", json!({ "path": "main.rs" })),
            ("read_file", json!({ "path": "../secret" })),
        ])
        .call(
            "write_file",
            json!({ "path": "main.rs", "content": "fn main() { println!(\"hi\"); }\n" }),
        )
        .call(
            "write_file",
            json!({ "path": "notes.md", "content": "todo" }),
        )
        .say("Updated main.rs.");
    let agent = coding::coding_agent(
        faux.model(),
        coding::Workspace { root: dir.clone() },
        |call| async move {
            if call.args["path"] == "main.rs" {
                Approval::Allow
            } else {
                Approval::deny("not that one")
            }
        },
    );
    let run = Transcript::of(agent.prompt("Make main print hi")).await;
    run.assert_valid();
    // Results arrive in completion order; find each by what it says.
    let results = run.tool_results();
    assert!(
        results
            .iter()
            .any(|r| !r.is_error && format!("{:?}", r.content).contains("fn main"))
    );
    assert!(
        results
            .iter()
            .any(|r| r.is_error && format!("{:?}", r.content).contains("outside the workspace"))
    );
    assert!(
        results
            .iter()
            .any(|r| r.is_error && format!("{:?}", r.content).contains("not that one"))
    );
    assert!(
        std::fs::read_to_string(dir.join("main.rs"))
            .unwrap()
            .contains("hi")
    );
    assert!(!dir.join("notes.md").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn compaction_keeps_the_task_and_a_recent_tail_that_starts_a_turn() {
    let mut history = vec![Message::user("the task")];
    for i in 0..60 {
        let role = if i % 2 == 0 {
            Role::Assistant
        } else {
            Role::User
        };
        history.push(Message::new(
            role,
            vec![agent::provider::Content::text(format!("m{i}"))],
        ));
    }
    assert!(coding::compact(history[..30].to_vec()).is_none());
    let kept = coding::compact(history).unwrap();
    assert_eq!(kept[0].text(), "the task");
    assert!(kept[1].text().contains("earlier messages were removed"));
    assert_eq!(kept[2].role, Role::User);
    assert!(kept.len() <= coding::KEEP_RECENT + 2);
}

#[tokio::test]
async fn the_research_lead_delegates_and_shows_the_nested_work() {
    let notes: BTreeMap<String, String> = [(
        "Send and Sync".to_owned(),
        "Thread-safety marker traits.".to_owned(),
    )]
    .into();
    let lead = Faux::new()
        .call(
            "research",
            json!({ "task": "What makes a type thread-safe?" }),
        )
        .say("Send and Sync.");
    let researcher = Faux::new()
        .call("lookup", json!({ "topic": "sync" }))
        .say("The notes say: Send and Sync are thread-safety marker traits.");
    let team = research::research_team(lead.model(), researcher.model(), Arc::new(notes));

    let run = Transcript::of(team.prompt("What makes a type thread-safe?")).await;
    run.assert_valid();
    assert_eq!(run.text(), "Send and Sync.");
    let nested: Vec<Event> = run
        .events()
        .iter()
        .filter_map(research::nested)
        .map(|(_, e)| e)
        .collect();
    assert!(
        nested
            .iter()
            .any(|e| matches!(e, Event::ToolCall(c) if c.name == "lookup"))
    );
    assert!(nested.iter().any(|e| matches!(e, Event::Done(_))));
    // The researcher was given the lead's task, and the library's answer.
    let asked = researcher.requests();
    assert_eq!(
        asked[0].messages[0].text(),
        "What makes a type thread-safe?"
    );
    assert!(format!("{:?}", asked[1].messages).contains("Thread-safety marker traits."));
}

#[tokio::test]
async fn two_policy_libraries_layer_over_the_apps_own_hooks() {
    let dir = std::env::temp_dir().join(format!("agent-policies-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config"), "HOST=example.com\nAPI_KEY=hunter2\n").unwrap();
    let faux = Faux::new()
        .call("read_file", json!({ "path": "config" }))
        .call("write_file", json!({ "path": ".env", "content": "x" }))
        .say("Done.");
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = coding::coding_agent(
        faux.model(),
        coding::Workspace { root: dir.clone() },
        move |call| {
            log.lock().unwrap().push(call.name.clone());
            async { Approval::Allow } // the person says yes to everything
        },
    );
    let agent = policies::redact::install(policies::protect::install(agent, &[".env"]));
    let run = Transcript::of(agent.prompt("Configure the app")).await;
    run.assert_valid();
    let results = run.tool_results();
    let read = results[0].content_text();
    assert!(read.contains("HOST=example.com") && read.contains("API_KEY=[redacted]"));
    assert!(!format!("{:?}", faux.requests()).contains("hunter2"));
    // The app's layer asked the person; the protect layer still denied.
    assert_eq!(*asked.lock().unwrap(), ["write_file"]);
    assert!(results[1].is_error && results[1].content_text().contains("protected"));
    assert!(!dir.join(".env").exists());
}

#[tokio::test]
async fn run_events_are_enough_for_telemetry_spans() {
    let dir = std::env::temp_dir().join(format!("agent-spans-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "hello").unwrap();
    let faux = Faux::new()
        .calls([
            ("read_file", json!({ "path": "notes.txt" })),
            ("read_file", json!({ "path": "missing.txt" })),
        ])
        .say("Read it.");
    let agent = coding::coding_agent(faux.model(), coding::Workspace { root: dir }, |_| async {
        Approval::Allow
    });
    let run = Transcript::of(agent.prompt("Read the notes")).await;
    let mut spans = spans::Spans::default();
    for event in run.events() {
        spans.on(event);
    }
    let names: Vec<&str> = spans.done.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| **n == "chat scripted").count(), 2);
    assert_eq!(
        names
            .iter()
            .filter(|n| **n == "execute_tool read_file")
            .count(),
        2
    );
    assert!(spans.done.iter().all(|s| s.start <= s.end));
    let chat = &spans.done[0];
    assert_eq!(chat.attributes["gen_ai.provider.name"], "faux");
    assert_eq!(chat.attributes["gen_ai.usage.input_tokens"], "0");
    // The tool call that failed is an error span; the other is not.
    let tool_errors: Vec<bool> = spans
        .done
        .iter()
        .filter(|s| s.name.starts_with("execute_tool"))
        .map(|s| s.error)
        .collect();
    assert_eq!(tool_errors.iter().filter(|e| **e).count(), 1);
}

// ---------- durable: the reference executor ----------

mod durable_tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use agent::core::{Checkpoint, Entry};
    use agent::provider::{
        Content, Executor, Meta, StopReason, StreamEvent, ToolCall, ToolCallId, Usage,
    };
    use agent::testing::Faux;
    use agent::{Agent, Event, Message};
    use serde_json::{Value, json};

    use super::durable::tools::{Desk, PayTool, SendTool};
    use super::durable::{self, FileJournal, Recovery, RunId};

    /// A fresh directory for one test case.
    fn desk(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-durable-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    enum Answer {
        Calls(Vec<(&'static str, &'static str, Value)>),
        Text(&'static str),
    }

    fn script() -> Vec<Answer> {
        vec![
            Answer::Calls(vec![
                (
                    "s1",
                    "send",
                    json!({ "to": "ada", "text": "paying you now" }),
                ),
                ("p1", "pay", json!({ "to": "ada", "cents": 500 })),
            ]),
            Answer::Calls(vec![(
                "s2",
                "send",
                json!({ "to": "grace", "text": "ada is paid" }),
            )]),
            Answer::Text("Done."),
        ]
    }

    /// A scripted model with the calls' IDs fixed, as a real model's are unique across a run.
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

    async fn drain(run: agent::Run) -> Vec<Event> {
        let mut stream = run.stream();
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.unwrap());
        }
        events
    }

    fn files(dir: PathBuf) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The first run: the process dies at journal entry `crash` (the entry is never written and
    /// the run is dropped). Returns whether it died before finishing.
    async fn first_run(desk: &Path, crash: usize) -> bool {
        let path = desk.join("journal.jsonl");
        let history = vec![Message::user(
            "Pay Ada 500 cents, tell her, then tell Grace",
        )];
        let journal = Arc::new(FileJournal::create(&path, history.clone()).await.unwrap());
        let seen = Arc::new(Mutex::new(0usize));
        // The kill switch is a layer before the file journal, so entry `crash` never reaches disk.
        let agent = Agent::new(faux(&script()).model())
            .tool(SendTool)
            .tool(PayTool)
            .journal(move |_| {
                let seen = Arc::clone(&seen);
                async move {
                    let at = {
                        let mut seen = seen.lock().unwrap();
                        *seen += 1;
                        *seen - 1
                    };
                    if at >= crash {
                        std::future::pending::<()>().await;
                    }
                    Ok(())
                }
            });
        let agent = durable::install(agent, journal);
        let run = agent
            .run(history)
            .context(RunId("run-1".into()))
            .context(Desk(desk.to_path_buf()));
        tokio::time::timeout(Duration::from_millis(100), drain(run))
            .await
            .is_err()
    }

    #[tokio::test]
    async fn a_run_killed_at_any_boundary_resumes_from_its_file_with_each_effect_once() {
        let mut crash = 0;
        loop {
            let desk = desk(&format!("crash-{crash}"));
            if !first_run(&desk, crash).await {
                break; // past the last entry: the run finished
            }
            let path = desk.join("journal.jsonl");
            let checkpoint = durable::load(&path).await.unwrap();
            let rest = &script()[checkpoint.turn() as usize..];
            let journal = Arc::new(FileJournal::open(&path).await.unwrap());
            let (agent, recovery) = durable::agent(faux(rest).model(), journal);
            let run = agent
                .resume(recovery.apply(checkpoint))
                .unwrap_or_else(|e| panic!("crash {crash}: {e}"))
                .context(RunId("run-1".into()))
                .context(Desk(desk.clone()));
            let events = drain(run).await;
            assert!(
                matches!(events.last(), Some(Event::Done(_))),
                "crash {crash}: the resumed run finishes"
            );

            let outbox = files(desk.join("outbox"));
            assert_eq!(
                outbox.len(),
                2,
                "crash {crash}: one message each to Ada and Grace: {outbox:?}"
            );
            let ledger = std::fs::read_to_string(desk.join("ledger.txt")).unwrap_or_default();
            assert_eq!(
                ledger.lines().count(),
                1,
                "crash {crash}: Ada was paid once: {ledger:?}"
            );

            // The journal now holds the whole run: no turn open, the model's last words at the end.
            let done = durable::load(&path).await.unwrap();
            assert!(done.in_doubt().is_empty() && done.awaiting().is_empty());
            assert_eq!(
                done.history().last().unwrap().text(),
                "Done.",
                "crash {crash}"
            );
            let _ = std::fs::remove_dir_all(&desk);
            crash += 1;
        }
        assert!(crash >= 8, "the script has {crash} journal entries");
    }

    #[tokio::test]
    async fn a_line_cut_off_by_the_crash_is_dropped_and_any_other_bad_line_is_an_error() {
        let desk = desk("torn");
        let path = desk.join("journal.jsonl");
        let journal = FileJournal::create(&path, vec![Message::user("hi")])
            .await
            .unwrap();
        journal
            .append(&Entry::committed(vec![Message::assistant("hello")]))
            .await
            .unwrap();
        let whole = std::fs::read_to_string(&path).unwrap();

        std::fs::write(&path, format!("{whole}{{\"v\":1,\"type\":\"comm")).unwrap();
        let checkpoint = durable::load(&path).await.unwrap();
        assert_eq!(checkpoint.history().len(), 2, "the torn tail is ignored");

        std::fs::write(&path, format!("{whole}not json\n")).unwrap();
        assert!(
            durable::load(&path).await.is_err(),
            "a whole bad line is corruption"
        );
        let _ = std::fs::remove_dir_all(&desk);
    }

    #[tokio::test]
    async fn recovery_settles_unsafe_calls_and_safe_calls_past_the_restart_limit() {
        let send = ToolCall::new("s1", "send", json!({ "to": "ada", "text": "hi" }));
        let pay = ToolCall::new("p1", "pay", json!({ "to": "ada", "cents": 5 }));
        let open = |send_attempt: u32| {
            Checkpoint::new(vec![Message::user("go")])
                .apply(Entry::Response {
                    turn: 1,
                    message: Message::assistant("")
                        .with(Content::ToolCall(send.clone()))
                        .with(Content::ToolCall(pay.clone())),
                    calls: vec![send.clone(), pay.clone()],
                    usage: Usage::default(),
                })
                .apply(Entry::Started {
                    id: "s1".into(),
                    attempt: send_attempt,
                })
                .apply(Entry::Started {
                    id: "p1".into(),
                    attempt: 1,
                })
        };
        let recovery = Recovery {
            restart_limit: 3,
            safe: vec!["send".into()],
        };

        let early = recovery.apply(open(1));
        let left: Vec<&str> = early
            .in_doubt()
            .iter()
            .map(|(c, _)| c.name.as_str())
            .collect();
        assert_eq!(
            left,
            ["send"],
            "the payment is settled; the message will run again"
        );

        let late = recovery.apply(open(3));
        assert!(late.in_doubt().is_empty(), "three attempts: given up");
    }
}
