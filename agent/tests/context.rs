//! Run context: values a run carries for its tools and hooks, never for the model.
#![cfg(all(feature = "testing", feature = "macros"))]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]
#![allow(
    clippy::needless_pass_by_value,
    reason = "a tool takes `cx: ToolCx` by value"
)]

use std::sync::{Arc, Mutex};

use agent::core::{RunContext, Upcoming};
use agent::provider::{Content, ErrorKind, ToolCall, ToolResult};
use agent::testing::{Faux, Transcript};
use agent::{Agent, Approval, Tool, ToolCx, tool};
use serde_json::json;

/// Who the run works for.
#[derive(Debug)]
struct User(&'static str);

/// Who is signed in
#[tool]
fn whoami(cx: ToolCx) -> agent::Result<String> {
    Ok(cx.context().require::<User>()?.0.to_owned())
}

fn result_text(run: &Transcript) -> String {
    match &run.tool_results()[0].content[0] {
        Content::Text(t) => t.text.clone(),
        other => panic!("not text: {other:?}"),
    }
}

#[tokio::test]
async fn tools_read_the_runs_values() {
    let faux = Faux::new().call("whoami", json!({})).say("done");
    let agent = Agent::new(faux.model()).tool(WhoamiTool);
    let run = Transcript::of(agent.prompt("who?").context(User("ada"))).await;
    run.assert_valid();
    assert_eq!(result_text(&run), "ada");
}

#[tokio::test]
async fn a_missing_value_is_a_tool_error_the_model_sees() {
    let faux = Faux::new().call("whoami", json!({})).say("done");
    let agent = Agent::new(faux.model()).tool(WhoamiTool);
    let run = Transcript::of(agent.prompt("who?")).await;
    let result = &run.tool_results()[0];
    assert!(result.is_error);
    assert!(result_text(&run).contains("User"), "{}", result_text(&run));
    // Never in what the model is sent.
    assert!(!format!("{:?}", faux.requests()).contains("ada"));
}

#[tokio::test]
async fn require_fails_with_the_tool_kind() {
    let err = RunContext::new().require::<User>().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Tool);
}

#[tokio::test]
async fn concurrent_stateless_runs_of_one_agent_keep_their_own_values() {
    let faux = Faux::new()
        .call("whoami", json!({}))
        .call("whoami", json!({}))
        .say("a")
        .say("b");
    let agent = Agent::new(faux.model()).tool(WhoamiTool);
    let (one, two) = tokio::join!(
        Transcript::of(agent.run(vec!["who?".into()]).context(User("ada"))),
        Transcript::of(agent.run(vec!["who?".into()]).context(User("bob"))),
    );
    // However the two runs interleave, each sees only its own user.
    let texts = |run: &Transcript| -> Vec<String> {
        run.tool_results()
            .iter()
            .map(|r| match &r.content[0] {
                Content::Text(t) => t.text.clone(),
                other => panic!("not text: {other:?}"),
            })
            .collect()
    };
    let (one, two) = (texts(&one), texts(&two));
    assert_eq!(one.len() + two.len(), 2);
    assert!(
        one.iter().all(|t| t == "ada") && two.iter().all(|t| t == "bob"),
        "{one:?} {two:?}"
    );
}

#[tokio::test]
async fn a_runs_value_replaces_the_agents() {
    let faux = Faux::new()
        .call("whoami", json!({}))
        .say("done")
        .call("whoami", json!({}))
        .say("done");
    let agent = Agent::new(faux.model())
        .tool(WhoamiTool)
        .context(User("default"));
    let run = Transcript::of(agent.prompt("who?")).await;
    assert_eq!(result_text(&run), "default");
    let run = Transcript::of(agent.prompt("who?").context(User("ada"))).await;
    assert_eq!(result_text(&run), "ada");
}

#[tokio::test]
async fn hooks_receive_the_context() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (approve, after, prepare) = (seen.clone(), seen.clone(), seen.clone());
    let faux = Faux::new().call("whoami", json!({})).say("done");
    let agent = Agent::new(faux.model())
        .tool(WhoamiTool.needs_approval())
        .approve(move |_: ToolCall, cx: RunContext| {
            approve
                .lock()
                .unwrap()
                .push(format!("approve {}", cx.get::<User>().unwrap().0));
            async { Approval::Allow }
        })
        .after_tool(move |_: ToolCall, _: ToolResult, cx: RunContext| {
            after
                .lock()
                .unwrap()
                .push(format!("after {}", cx.get::<User>().unwrap().0));
            async { None }
        })
        .prepare(move |upcoming: Upcoming| {
            let name = upcoming.context.get::<User>().unwrap().0;
            prepare.lock().unwrap().push(format!("prepare {name}"));
            async { None }
        });
    agent.prompt("who?").context(User("ada")).await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["prepare ada", "approve ada", "after ada", "prepare ada"]
    );
}

#[tokio::test]
async fn a_sub_agent_inherits_the_callers_context() {
    let helper = Agent::new(
        Faux::new()
            .call("whoami", json!({}))
            .say("it is ada")
            .model(),
    )
    .tool(WhoamiTool);
    let lead = Agent::new(
        Faux::new()
            .call("ask", json!({ "task": "who is signed in?" }))
            .say("done")
            .model(),
    )
    .tool(helper.as_tool("ask", "Ask the helper"));
    let run = Transcript::of(lead.prompt("who?").context(User("ada"))).await;
    run.assert_valid();
    assert_eq!(result_text(&run), "it is ada");
}

#[tokio::test]
async fn testing_call_with_passes_a_context() {
    let context = RunContext::new().with(User("ada"));
    let output = agent::testing::call_with(&WhoamiTool, json!({}), context)
        .await
        .unwrap();
    assert_eq!(output, agent::Output::text("ada"));
}
