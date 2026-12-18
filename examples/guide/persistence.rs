//! Guide: saving a conversation and picking it up later.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::{Agent, Event, Message, Snapshot};

#[tokio::main]
async fn main() -> agent::Result<()> {
    let model = agent::model("anthropic/claude-sonnet-5-5")?;

    // A stateful agent keeps its conversation; a snapshot is that conversation as data.
    let agent = Agent::new(model.clone());
    agent.prompt("My name is Ada. Remember it.").await?;
    let saved: String = serde_json::to_string(&agent.snapshot()).expect("messages serialize");

    // Later, perhaps in another process: the same configuration, the saved conversation.
    let snapshot: Snapshot = serde_json::from_str(&saved).expect("a snapshot we wrote");
    let agent = Agent::new(model.clone()).restore(snapshot);
    println!("{}", agent.prompt("What is my name?").await?.text());

    // A server keeps no agent per user: it loads the history, runs, and stores what was added.
    let stateless = Agent::new(model);
    let mut history = vec![Message::user("Hi, I'm Grace.")];
    let mut run = stateless.run(history.clone()).stream();
    while let Some(event) = run.next().await {
        if let Event::Committed(added) = event? {
            history.extend(added); // whole turns: write these to your database
        }
    }
    println!("{} messages stored", history.len());
    Ok(())
}
