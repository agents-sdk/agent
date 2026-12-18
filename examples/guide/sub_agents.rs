//! Guide: an agent that delegates to other agents.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::{Agent, Event, tool};

/// Search the web
#[tool]
async fn search(query: String) -> String {
    format!("results for `{query}`: …")
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let researcher = Agent::new(agent::model("openai/gpt-5-mini")?)
        .system("Research one question with search; report facts with sources.")
        .tool(SearchTool);
    let writer = Agent::new(agent::model("anthropic/claude-sonnet-5-5")?)
        .system("Turn notes into a clear, short article.");

    let lead = Agent::new(agent::model("anthropic/claude-opus-5-5")?)
        .system("Split the task, give parts to your team, and check their work.")
        .tool(researcher.as_tool("research", "Researches one focused question"))
        .tool(writer.as_tool("write", "Writes an article from notes"));

    let mut run = lead
        .prompt("Write a short article on Rust in the Linux kernel.")
        .stream();
    while let Some(event) = run.next().await {
        match event? {
            Event::ToolCall(call) => println!("lead → {}: {}", call.name, call.args["task"]),
            // A sub-agent's own events arrive as progress of the call that runs it.
            Event::ToolProgress { id, data, .. } => {
                if let Ok(Event::<agent::Message>::ToolCall(inner)) = serde_json::from_value(data) {
                    println!("   {id} → {}", inner.name);
                }
            }
            Event::Done(summary) => println!("\n{}", summary.text()),
            _ => {}
        }
    }
    Ok(())
}
