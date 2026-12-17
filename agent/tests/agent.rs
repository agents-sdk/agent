//! The agent run lifecycle (`runtime.md`) through the public API, with a scripted provider.

#![cfg(feature = "core")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent::core::tool;
use agent::core::{Decision, Outcome, Prepared, RunContext, Turn, Upcoming};
use agent::provider::{
    Content, Error, ErrorKind, EventStream, Executor, JsonSchema, Message, ModelId, Provider,
    Request, Role, StopReason, StreamEvent, ToolSpec, Usage,
};
use agent::provider::{ToolCall, ToolResult};
use agent::{Agent, Approval, Event, Hooks, Model, Output, Tool, ToolCx, ToolSet, Tools};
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
async fn approval_denies_single_calls() {
    let script = Script::new(vec![
        call(&[("a", "sleep", 0), ("b", "sleep", 0)]),
        say("ok"),
    ]);
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .approve(|call, _| async move {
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

/// Records when each hook ran, among the requests the model saw.
#[derive(Clone, Default)]
struct Recorder {
    log: Arc<Mutex<Vec<String>>>,
    script: Script,
}

impl Recorder {
    fn note(&self, what: &str) {
        let requests = self.script.requests.lock().unwrap().len();
        self.log
            .lock()
            .unwrap()
            .push(format!("{what} after {requests} requests"));
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl Hooks for Recorder {
    async fn approve(&self, call: ToolCall, _context: RunContext) -> Approval {
        self.note(&format!("approve {}", call.id.as_str()));
        Approval::Allow
    }

    async fn compact(&self, history: Vec<Message>) -> Option<Vec<Message>> {
        self.note(&format!("compact {}", history.len()));
        None
    }
}

#[tokio::test]
async fn each_hook_runs_when_its_contract_says() {
    let script = Script::new(vec![
        call(&[("a", "sleep", 0), ("b", "sleep", 0)]),
        say("ok"),
    ]);
    let hooks = Recorder {
        script: script.clone(),
        ..Recorder::default()
    };
    let agent = Agent::new(script.model()).tool(Sleep).hooks(hooks.clone());
    agent.prompt("go").await.unwrap();
    let mut log = hooks.log();
    // The two approvals of one turn are concurrent: their order is not part of the contract.
    log[1..3].sort();
    assert_eq!(
        log,
        [
            // `compact` before every model call, on the history that call is built from…
            "compact 1 after 0 requests",
            // …`approve` once per call, after the response is complete and before any tool runs…
            "approve a after 1 requests",
            "approve b after 1 requests",
            "compact 3 after 1 requests",
        ]
    );
}

#[tokio::test]
async fn hooks_and_closures_are_layers_in_the_order_they_were_added() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let hooks = Recorder {
        script: script.clone(),
        ..Recorder::default()
    };
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .hooks(hooks.clone())
        .approve(|_, _| async { Approval::deny("by the closure") });
    agent.prompt("go").await.unwrap();
    // The `Hooks` layer still approves first; the closure added after it denies.
    assert!(
        hooks
            .log()
            .contains(&"approve a after 1 requests".to_owned())
    );
    assert!(results(&agent.history()[2])[0].2.contains("by the closure"));
}

#[tokio::test]
async fn the_first_deny_ends_the_approval_chain() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let hooks = Recorder {
        script: script.clone(),
        ..Recorder::default()
    };
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .approve(|_, _| async { Approval::deny("first") })
        .hooks(hooks.clone());
    agent.prompt("go").await.unwrap();
    assert!(
        hooks.log().iter().all(|line| line.starts_with("compact")),
        "not asked"
    );
    assert!(results(&agent.history()[2])[0].2.contains("first"));
}

#[tokio::test]
async fn rewrites_chain_through_the_approval_layers() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .approve(|_, _| async { Approval::rewrite(json!({ "ms": 1 })) })
        .approve(move |call, _| {
            log.lock().unwrap().push(call.args.clone());
            async { Approval::Allow }
        });
    agent.prompt("go").await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [json!({ "ms": 1 })]);
}

#[tokio::test]
async fn finish_turn_layers_stop_when_any_says_stop() {
    let script = Script::new(vec![say("one"), say("two")]);
    let agent = Agent::new(script.model())
        .finish_turn(|_| async { Some(Decision::Continue(vec![Message::user("more")])) })
        .finish_turn(|turn: Turn| async move { (turn.number > 1).then_some(Decision::Stop) });
    let done = agent.prompt("go").await.unwrap();
    assert_eq!(done.text(), "two");
    assert_eq!(script.requests().len(), 2);
}

#[tokio::test]
async fn compaction_replaces_the_history_and_says_so() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let agent =
        Agent::new(script.model())
            .tool(Sleep)
            .compact(|history: Vec<Message>| async move {
                // Replace the finished tool turn with a summary once there is one.
                (history.len() > 2).then(|| vec![Message::user("summary")])
            });
    let mut run = agent.prompt("go").stream();
    let mut compacted = Vec::new();
    while let Some(event) = run.next().await {
        if let Event::Compacted(history) = event.unwrap() {
            compacted.push(history.len());
        }
    }
    assert_eq!(compacted, [1]);
    assert_eq!(script.requests()[1].messages.len(), 1);
    // The stored history is the compacted one plus what came after.
    let texts: Vec<_> = agent.history().iter().map(Message::text).collect();
    assert_eq!(texts, ["summary", "ok"]);
}

#[tokio::test]
async fn a_compaction_that_cuts_a_call_from_its_result_is_refused() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let agent =
        Agent::new(script.model())
            .tool(Sleep)
            .compact(|history: Vec<Message>| async move {
                // Keeps the tool result but drops its call: not a history the model can read.
                (history.len() > 2)
                    .then(|| vec![Message::user("summary"), history.last().unwrap().clone()])
            });
    let mut run = agent.prompt("go").stream();
    let mut warnings = Vec::new();
    while let Some(event) = run.next().await {
        match event.unwrap() {
            Event::Warning(w) => warnings.push(w.message),
            Event::Compacted(_) => panic!("a refused history is not emitted"),
            _ => {}
        }
    }
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("`a` has no call"), "{}", warnings[0]);
    assert_eq!(script.requests()[1].messages.len(), 3, "the history it had");
}

#[tokio::test]
async fn a_stateless_run_reports_every_change_and_stores_nothing() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("done")]);
    let agent = Agent::new(script.model()).tool(Sleep);
    let given = vec![Message::user("go")];
    let mut stored = given.clone();
    let mut run = agent.run(given).stream();
    while let Some(event) = run.next().await {
        match event.unwrap() {
            Event::Committed(messages) => stored.extend(messages),
            Event::Compacted(history) => stored = history,
            _ => {}
        }
    }
    let roles: Vec<_> = stored.iter().map(|m| m.role).collect();
    assert_eq!(
        roles,
        [Role::User, Role::Assistant, Role::Tool, Role::Assistant]
    );
    assert!(agent.history().is_empty());
    // A stateless run takes no lock: a prompt may run beside it.
    assert_eq!(script.requests()[0].messages.len(), 1);
}

#[tokio::test]
async fn the_stored_history_is_the_fold_of_the_events() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("done")]);
    let agent = Agent::new(script.model()).tool(Sleep);
    let mut folded = Vec::new();
    let mut run = agent.prompt("go").stream();
    while let Some(event) = run.next().await {
        if let Event::Committed(messages) = event.unwrap() {
            folded.extend(messages);
        }
    }
    assert_eq!(folded, agent.history());
}

/// Two tools sharing one counter, added in one call.
struct Counter(Arc<Mutex<u32>>);

impl ToolSet for Counter {
    fn add_to(self, tools: Tools) -> Tools {
        let schema = || JsonSchema::new(json!({ "type": "object" }));
        let state = self.0;
        let inc = Arc::clone(&state);
        tools
            .tool(tool::from_fn(
                "inc",
                "Adds one",
                schema(),
                move |_: Value, _| {
                    let inc = Arc::clone(&inc);
                    async move {
                        *inc.lock().unwrap() += 1;
                        Ok(Output::text("ok"))
                    }
                },
            ))
            .tool(tool::from_fn(
                "get",
                "Reads the count",
                schema(),
                move |_: Value, _| {
                    let n = *state.lock().unwrap();
                    async move { Ok(Output::text(n.to_string())) }
                },
            ))
    }
}

#[tokio::test]
async fn a_tool_set_and_closure_tools_run_like_any_tool() {
    let script = Script::new(vec![
        call(&[("a", "inc", 0)]),
        call(&[("b", "get", 0)]),
        say("1"),
    ]);
    let count = Arc::new(Mutex::new(0));
    let agent = Agent::new(script.model()).tools(Counter(Arc::clone(&count)));
    agent.prompt("go").await.unwrap();
    assert_eq!(*count.lock().unwrap(), 1);
    assert_eq!(results(&agent.history()[4])[0].2, "1");
    assert_eq!(script.requests()[0].tools.len(), 2);
}

#[tokio::test]
async fn arguments_a_closure_tool_cannot_read_go_back_to_the_model() {
    #[derive(serde::Deserialize)]
    #[allow(dead_code, reason = "only deserialized")]
    struct Args {
        n: u32,
    }
    let script = Script::new(vec![call(&[("a", "typed", 0)]), say("sorry")]);
    let typed = tool::from_fn(
        "typed",
        "Needs a number",
        JsonSchema::new(json!({ "type": "object" })),
        |_: Args, _| async { Ok(Output::text("never")) },
    );
    let agent = Agent::new(script.model()).tool(typed);
    agent.prompt("go").await.unwrap();
    let results = results(&agent.history()[2]);
    assert!(
        results[0].1 && results[0].2.contains("invalid arguments for `typed`"),
        "{results:?}"
    );
}

#[tokio::test]
async fn a_snapshot_carries_the_history_and_what_is_queued() {
    let script = Script::new(vec![say("one"), say("two")]);
    let agent = Agent::new(script.model());
    agent.prompt("hi").await.unwrap();
    let run = agent.prompt("go").stream();
    agent.follow_up("and then?");
    let snapshot = agent.snapshot();
    drop(run);
    let texts = |messages: &[Message]| messages.iter().map(Message::text).collect::<Vec<_>>();
    assert_eq!(texts(&snapshot.history), ["hi", "one"]);
    assert_eq!(texts(&snapshot.queued), ["and then?"]);

    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["v"], 1);
    let read: agent::Snapshot = serde_json::from_value(json).unwrap();
    assert_eq!(read, snapshot);

    let restored = Agent::new(Script::default().model()).restore(read);
    assert_eq!(texts(&restored.history()), ["hi", "one", "and then?"]);
}

#[tokio::test]
async fn calls_in_a_response_cut_off_by_the_output_limit_do_not_run() {
    let mut cut_off = call(&[("c1", "sleep", 0)]);
    cut_off.pop();
    cut_off.push(StreamEvent::Stop {
        reason: StopReason::MaxTokens,
        state: None,
    });
    let script = Script::new(vec![cut_off, say("sorry")]);
    let ran = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&ran);
    let agent = Agent::new(script.model()).tool(tool::from_fn(
        "sleep",
        "Sleeps for a while",
        JsonSchema::new(json!({ "type": "object" })),
        move |_: Value, _| {
            *counted.lock().unwrap() += 1;
            async { Ok(Output::text("slept")) }
        },
    ));
    let summary = agent.prompt("go").await.unwrap();
    assert_eq!(summary.text(), "sorry");
    assert_eq!(*ran.lock().unwrap(), 0);
    let history = agent.history();
    let (_, is_error, text) = results(&history[2]).remove(0);
    assert!(is_error);
    assert!(text.contains("output token limit"), "{text}");
}

/// Stops after the turn that called `sleep`, recording every turn it saw.
#[derive(Clone, Default)]
struct StopAfterSleep {
    seen: Arc<Mutex<Vec<(u32, usize)>>>,
}

impl Hooks for StopAfterSleep {
    async fn finish_turn(&self, turn: Turn) -> Option<Decision> {
        self.seen
            .lock()
            .unwrap()
            .push((turn.number, turn.results.len()));
        turn.called("sleep").then_some(Decision::Stop)
    }
}

#[tokio::test]
async fn finish_turn_stops_a_run_through_hooks() {
    let script = Script::new(vec![call(&[("c1", "sleep", 0)]), say("never asked for")]);
    let hooks = StopAfterSleep::default();
    let agent = Agent::new(script.model()).tool(Sleep).hooks(hooks.clone());
    let summary = agent.prompt("go").await.unwrap();
    assert_eq!(summary.outcome, Outcome::Stopped);
    assert_eq!(script.requests().len(), 1);
    assert_eq!(*hooks.seen.lock().unwrap(), [(1, 1)]);
    assert_eq!(agent.history().len(), 3, "the stopped turn is committed");
}

#[tokio::test]
async fn continue_keeps_a_finished_run_going_with_the_applications_message() {
    let script = Script::new(vec![say("done?"), say("tests pass")]);
    let agent = Agent::new(script.model()).finish_turn(|turn: Turn| async move {
        (turn.number == 1).then(|| Decision::Continue(vec![Message::user("run the tests first")]))
    });
    let summary = agent.prompt("fix it").await.unwrap();
    assert_eq!((summary.text().as_str(), summary.turns), ("tests pass", 2));
    let second = script.requests().pop().unwrap();
    assert_eq!(
        second.messages.last().unwrap().text(),
        "run the tests first"
    );
}

#[tokio::test]
async fn a_tool_ends_the_run_when_it_is_the_only_call() {
    let script = Script::new(vec![call(&[("c1", "submit", 0)]), say("never asked for")]);
    let agent = Agent::new(script.model()).tool(tool::from_fn(
        "submit",
        "Submit the answer",
        JsonSchema::new(json!({ "type": "object" })),
        |_: Value, _| async { Ok(Output::text("submitted").terminate()) },
    ));
    let summary = agent.prompt("go").await.unwrap();
    assert_eq!(summary.outcome, Outcome::Terminated);
    assert_eq!(script.requests().len(), 1);
}

#[tokio::test]
async fn compact_runs_first_and_prepare_sees_its_history() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .compact(|history: Vec<Message>| async move {
            (history.len() > 2).then(|| vec![Message::user("summary")])
        })
        .prepare(move |upcoming: Upcoming| {
            log.lock()
                .unwrap()
                .push((upcoming.turn, upcoming.history.len()));
            async move { (upcoming.turn == 2).then(|| Prepared::new().with_system("final turn")) }
        });
    agent.prompt("go").await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [(1, 1), (2, 1)]);
    let requests = script.requests();
    assert_eq!(requests[0].system, None);
    assert_eq!(requests[1].system.as_deref(), Some("final turn"));
    assert_eq!(requests[1].messages.len(), 1);
}

/// Routes every call after the first to another model.
struct Route(Model);

impl Hooks for Route {
    async fn prepare(&self, upcoming: Upcoming) -> Option<Prepared> {
        (upcoming.turn > 1).then(|| Prepared::new().with_model(self.0.clone()))
    }
}

#[tokio::test]
async fn prepare_through_hooks_routes_a_call_to_another_model() {
    let first = Script::new(vec![call(&[("a", "sleep", 0)])]);
    let second = Script::new(vec![say("from the second model")]);
    let agent = Agent::new(first.model())
        .tool(Sleep)
        .hooks(Route(second.model()));
    let mut run = agent.prompt("go").stream();
    let mut models = Vec::new();
    while let Some(event) = run.next().await {
        if let Event::TurnStart { turn, model, .. } = event.unwrap() {
            models.push((turn, model.as_str().to_owned()));
        }
    }
    assert_eq!(run.summary().text(), "from the second model");
    assert_eq!((first.requests().len(), second.requests().len()), (1, 1));
    assert_eq!(models.len(), 2);
}

#[tokio::test]
async fn after_tool_replaces_what_the_model_and_the_subscribers_see() {
    let script = Script::new(vec![
        call(&[("a", "sleep", 0), ("b", "nope", 0)]),
        say("ok"),
    ]);
    let agent = Agent::new(script.model())
        .tool(Sleep)
        .after_tool(|call, result, _| async move {
            Some(ToolResult::text(
                "ignored-id",
                format!("{} via hook, error {}", call.name, result.is_error),
            ))
        });
    let mut run = agent.prompt("go").stream();
    let mut seen = Vec::new();
    while let Some(event) = run.next().await {
        if let Event::ToolResult(r) = event.unwrap() {
            seen.push((r.call_id.as_str().to_owned(), text_of(&r.content)));
        }
    }
    seen.sort();
    assert_eq!(
        seen,
        [
            ("a".to_owned(), "sleep via hook, error false".to_owned()),
            ("b".to_owned(), "nope via hook, error true".to_owned()),
        ]
    );
    let sent = &script.requests()[1];
    assert_eq!(
        results(sent.messages.last().unwrap())[0].2,
        "sleep via hook, error false"
    );
}

/// Renames calls to `snooze` into calls to `sleep`.
struct Snooze;

impl Hooks for Snooze {
    async fn repair(
        &self,
        mut call: ToolCall,
        problem: String,
        _context: RunContext,
    ) -> Option<ToolCall> {
        assert_eq!(problem, "unknown tool `snooze`");
        call.name = "sleep".into();
        Some(call)
    }
}

#[tokio::test]
async fn repair_through_hooks_fixes_the_call_and_the_history() {
    let script = Script::new(vec![call(&[("a", "snooze", 0)]), say("ok")]);
    let agent = Agent::new(script.model()).tool(Sleep).hooks(Snooze);
    agent.prompt("go").await.unwrap();
    let history = agent.history();
    assert_eq!(history[1].tool_calls().next().unwrap().name, "sleep");
    let (_, is_error, text) = results(&history[2]).remove(0);
    assert!(!is_error, "{text}");
}

#[tokio::test]
async fn a_marked_tool_without_an_approve_hook_does_not_run() {
    let script = Script::new(vec![call(&[("a", "sleep", 0)]), say("ok")]);
    let agent = Agent::new(script.model()).tool(Sleep.needs_approval());
    agent.prompt("go").await.unwrap();
    let (_, is_error, text) = results(&agent.history()[2]).remove(0);
    assert!(is_error);
    assert!(text.contains("needs approval"), "{text}");
}

#[tokio::test]
async fn needs_approval_if_asks_only_when_its_rule_holds() {
    let script = Script::new(vec![
        call(&[("a", "sleep", 5), ("b", "sleep", 500)]),
        say("ok"),
    ]);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let agent = Agent::new(script.model())
        .tool(Sleep.needs_approval_if(|args| args["ms"].as_u64() > Some(100)))
        .approve(move |call, _| {
            log.lock().unwrap().push(call.id.as_str().to_owned());
            async { Approval::deny("too long") }
        });
    agent.prompt("go").await.unwrap();
    assert_eq!(*asked.lock().unwrap(), ["b"]);
}
