//! The reference apps on scripted models: their logic end to end, no tokens spent.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

#[path = "../apps/coding.rs"]
mod coding;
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
