//! The agent run lifecycle (`runtime.md`) through the public API, with a scripted provider.

#![cfg(feature = "core")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent::core::Outcome;
use agent::provider::{
    Content, Error, ErrorKind, EventStream, Executor, JsonSchema, Message, ModelId, Provider,
    Request, Role, StopReason, StreamEvent, ToolSpec, Usage,
};
use agent::{Agent, Approval, Event, Model, Output, Tool, ToolCx};
use serde_json::{Value, json};

/// Answers each request with the next scripted reply and records the requests.
#[derive(Clone, Default)]
struct Script {
    replies: Arc<Mutex<VecDeque<Vec<StreamEvent>>>>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Script {
    fn new(replies: Vec<Vec<StreamEvent>>) -> Self {
        Self {
            replies: Arc::new(Mutex::new(replies.into())),
            requests: Arc::default(),
        }
    }

    fn model(&self) -> Model {
        Model::new(self.clone(), ModelId::parse("test/m").unwrap())
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Provider for Script {
    fn stream(&self, req: Request) -> EventStream {
        self.requests.lock().unwrap().push(req);
        let reply = self.replies.lock().unwrap().pop_front();
        match reply {
            Some(events) => EventStream::from_events(events.into_iter().map(Ok::<_, Error>)),
            None => EventStream::from_events(vec![Err(Error::new(
                ErrorKind::Provider,
                "script exhausted",
            ))]),
        }
    }
}

fn say(text: &str) -> Vec<StreamEvent> {
    vec![
        StreamEvent::TextDelta {
            index: 0,
            text: text.into(),
        },
        StreamEvent::Usage(Usage::new(10, 3)),
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        },
    ]
}

/// One response calling `name` once per id, with `{ "ms": .. }` arguments.
fn call(calls: &[(&str, &str, u64)]) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    for (i, (id, name, ms)) in calls.iter().enumerate() {
        let index = u32::try_from(i).unwrap();
        events.push(StreamEvent::ToolCallStart {
            index,
            id: (*id).into(),
            name: (*name).into(),
            executor: Executor::Client,
        });
        events.push(StreamEvent::ToolCallDelta {
            index,
            json: json!({ "ms": ms }).to_string(),
        });
    }
    events.push(StreamEvent::Usage(Usage::new(10, 5)));
    events.push(StreamEvent::Stop {
        reason: StopReason::ToolUse,
        state: None,
    });
    events
}

/// Sleeps for `ms`, reports progress, and returns its call id.
struct Sleep;

impl Tool for Sleep {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new(
            "sleep",
            "Sleeps for a while",
            JsonSchema::new(json!({ "type": "object" })),
        )
    }

    async fn call(&self, args: Value, cx: ToolCx) -> agent::Result<Output> {
        cx.progress("sleeping");
        let ms = args["ms"].as_u64().unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(ms)).await;
        Ok(Output::text(format!("slept {}", cx.call_id().as_str())))
    }
}

/// Always fails.
struct Broken;

impl Tool for Broken {
    fn spec(&self) -> ToolSpec {
        ToolSpec::new("broken", "Always fails", JsonSchema::new(json!({})))
    }

    fn call(
        &self,
        _args: Value,
        _cx: ToolCx,
    ) -> impl Future<Output = agent::Result<Output>> + Send {
        std::future::ready(Err(Error::new(ErrorKind::Provider, "disk on fire")))
    }
}

fn results(message: &Message) -> Vec<(String, bool, String)> {
    message
        .content
        .iter()
        .filter_map(|c| match c {
            Content::ToolResult(r) => Some((
                r.call_id.as_str().to_owned(),
                r.is_error,
                text_of(&r.content),
            )),
            _ => None,
        })
        .collect()
}

fn text_of(content: &[Content]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            Content::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_run_loops_until_the_model_stops_calling_tools() {
    let script = Script::new(vec![
        call(&[("slow", "sleep", 40), ("fast", "sleep", 0)]),
        say("done"),
    ]);
    let agent = Agent::new(script.model()).system("sys").tool(Sleep);

    let mut run = agent.prompt("go").stream();
    let mut events = Vec::new();
    while let Some(event) = run.next().await {
        events.push(event.unwrap());
    }

    // Results arrive in completion order…
    let finished: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult(r) => Some(r.call_id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(finished, ["fast", "slow"]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ToolProgress { .. }))
    );

    let Some(Event::Done(summary)) = events.last() else {
        panic!("no Done: {events:?}");
    };
    assert_eq!(summary.text(), "done");
    assert_eq!(summary.turns, 2);
    assert_eq!(summary.outcome, Outcome::Completed);
    assert_eq!((summary.usage.input, summary.usage.output), (20, 8));

    // …and are committed in request order.
    let history = agent.history();
    let roles: Vec<_> = history.iter().map(|m| m.role).collect();
    assert_eq!(
        roles,
        [Role::User, Role::Assistant, Role::Tool, Role::Assistant]
    );
    assert_eq!(
        results(&history[2]),
        [
            ("slow".into(), false, "slept slow".into()),
            ("fast".into(), false, "slept fast".into())
        ]
    );

    let requests = script.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].system.as_deref(), Some("sys"));
    assert_eq!(requests[0].tools.len(), 1);
    assert_eq!(requests[1].messages.len(), 3);
}

#[tokio::test]
async fn tool_failures_and_unknown_tools_go_back_to_the_model() {
    let script = Script::new(vec![
        call(&[("a", "broken", 0), ("b", "missing", 0)]),
        say("sorry"),
    ]);
    let agent = Agent::new(script.model()).tool(Broken);
    let done = agent.prompt("go").await.unwrap();
    assert_eq!(done.text(), "sorry");
    let tool_message = &agent.history()[2];
    let results = results(tool_message);
    assert!(results.iter().all(|(_, is_error, _)| *is_error));
    assert!(results[0].2.contains("disk on fire"));
    assert!(results[1].2.contains("unknown tool"));
}

#[tokio::test]
async fn malformed_arguments_do_not_reach_approval_and_are_returned_as_a_tool_error() {
    let mut first = call(&[("bad", "sleep", 0), ("good", "sleep", 0)]);
    for event in &mut first {
        if let StreamEvent::ToolCallDelta { index: 0, json } = event {
            *json = r#"{"ms":"#.into();
        }
    }
    let script = Script::new(vec![first, say("recovered")]);
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .approve(|call| async move {
            assert_eq!(call.id.as_str(), "good");
            Approval::Allow
        });

    assert_eq!(agent.prompt("go").await.unwrap().text(), "recovered");
    assert_eq!(
        results(&agent.history()[2]),
        [
            (
                "bad".into(),
                true,
                "tool arguments must be a JSON object".into()
            ),
            ("good".into(), false, "slept good".into()),
        ]
    );
}

#[tokio::test]
async fn duplicate_tool_ids_fail_the_run_before_approval() {
    let script = Script::new(vec![call(&[("same", "sleep", 0), ("same", "sleep", 0)])]);
    let agent = Agent::new(script.model()).tool(Sleep).approve(|_| async {
        panic!("a duplicate call must not reach approval");
    });
    let error = agent.prompt("go").await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Provider);
    assert!(error.to_string().contains("duplicate client tool call id"));
    assert_eq!(agent.history().len(), 1);
}

#[tokio::test]
async fn a_token_limit_preserves_the_reason_without_dispatching_partial_calls() {
    let mut response = call(&[("unfinished", "sleep", 0)]);
    *response.last_mut().unwrap() = StreamEvent::Stop {
        reason: StopReason::MaxTokens,
        state: None,
    };
    let script = Script::new(vec![response]);
    let agent = Agent::new(script.model()).tool(Sleep).approve(|_| async {
        panic!("a truncated response must not reach approval");
    });
    let done = agent.prompt("go").await.unwrap();
    assert_eq!(done.model_stop, Some(StopReason::MaxTokens));
    assert_eq!(done.message.tool_calls().count(), 1);
    assert_eq!(agent.history().len(), 1);
    assert_eq!(script.requests().len(), 1);
}

#[tokio::test]
async fn approval_denies_single_calls() {
    let script = Script::new(vec![
        call(&[("a", "sleep", 0), ("b", "sleep", 0)]),
        say("ok"),
    ]);
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .approve(|call| async move {
            if call.id.as_str() == "a" {
                Approval::deny("not this one")
            } else {
                Approval::Allow
            }
        });
    agent.prompt("go").await.unwrap();
    let results = results(&agent.history()[2]);
    assert_eq!(results[0].0, "a");
    assert!(results[0].1 && results[0].2.contains("not this one"));
    assert_eq!(results[1], ("b".into(), false, "slept b".into()));
}

#[tokio::test]
async fn steering_reaches_the_next_model_call() {
    let script = Script::new(vec![call(&[("a", "sleep", 20)]), say("ok")]);
    let agent = Agent::new(script.model()).tool(Sleep);
    let mut run = agent.prompt("go").stream();
    while let Some(event) = run.next().await {
        if let Event::ToolCall(_) = event.unwrap() {
            agent.steer("change of plan");
        }
    }
    let second = &script.requests()[1];
    let last = second.messages.last().unwrap();
    assert_eq!(
        (last.role, last.text()),
        (Role::User, "change of plan".to_owned())
    );
}

#[tokio::test]
async fn follow_ups_continue_a_finished_run() {
    let script = Script::new(vec![say("one"), say("two")]);
    let agent = Agent::new(script.model());
    let mut run = agent.prompt("go").stream();
    agent.follow_up("and then?");
    let mut last = None;
    while let Some(event) = run.next().await {
        last = Some(event.unwrap());
    }
    let Some(Event::Done(summary)) = last else {
        panic!()
    };
    assert_eq!((summary.text(), summary.turns), ("two".to_owned(), 2));
    assert_eq!(agent.history().len(), 4);
}

#[tokio::test]
async fn one_run_at_a_time() {
    let script = Script::new(vec![say("first"), say("second")]);
    let agent = Agent::new(script.model());
    let pending = agent.prompt("one");
    let err = agent.prompt("two").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    pending.await.unwrap();
    assert_eq!(agent.prompt("two").await.unwrap().text(), "second");
}

#[tokio::test]
async fn messages_without_an_active_run_join_the_history() {
    let agent = Agent::new(Script::default().model());
    agent.steer("note");
    agent.follow_up("later");
    // A run dropped before it started does not hold the agent.
    drop(agent.prompt("never sent"));
    agent.steer("after");
    let texts: Vec<_> = agent.history().iter().map(Message::text).collect();
    assert_eq!(texts, ["note", "later", "after"]);
}

#[tokio::test]
async fn abort_returns_what_was_produced_and_frees_the_agent() {
    let script = Script::new(vec![call(&[("a", "sleep", 10_000)]), say("again")]);
    let agent = Agent::new(script.model()).tool(Sleep);
    let mut run = agent.prompt("go").stream();
    while let Some(event) = run.next().await {
        if let Event::ToolProgress { .. } = event.unwrap() {
            break;
        }
    }
    let summary = run.abort();
    assert_eq!(summary.outcome, Outcome::Aborted);
    // Only whole turns are committed: the interrupted turn is not.
    assert_eq!(agent.history().len(), 1);
    assert_eq!(agent.prompt("retry").await.unwrap().text(), "again");
}

#[tokio::test]
async fn max_turns_stops_a_tool_loop() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), call(&[("b", "sleep", 0)])]);
    let agent = Agent::new(script.model()).tool(Sleep).max_turns(1);
    let done = agent.prompt("go").await.unwrap();
    assert_eq!((done.outcome, done.turns), (Outcome::MaxTurns, 1));
    assert_eq!(script.requests().len(), 1);
}

#[tokio::test]
async fn a_model_failure_fails_the_run() {
    let agent = Agent::new(Script::default().model());
    let err = agent.prompt("go").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Provider);
    assert_eq!(agent.history().len(), 1);
}
