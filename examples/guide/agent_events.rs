//! Guide: watching an agent run through its events.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::{Agent, Event, tool};

/// Search the web for a query
#[tool]
async fn search(query: String) -> String {
    format!("3 results for `{query}`")
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("openai/gpt-5")?).tool(SearchTool);

    let mut run = agent.prompt("What changed in Rust 1.92?").stream();
    while let Some(event) = run.next().await {
        match event? {
            Event::TurnStart { turn, .. } => println!("── turn {turn}"),
            Event::Text(delta) => print!("{delta}"),
            Event::Thinking(delta) => print!("\x1b[2m{delta}\x1b[0m"),
            Event::ToolCall(call) => println!("→ {}({})", call.name, call.args),
            Event::ToolResult(result) => println!("← {}", result.content_text()),
            Event::Done(summary) => {
                println!("\n{:?} after {} turns", summary.outcome, summary.turns);
            }
            _ => {} // the enum grows; ignore what you do not show
        }
    }
    Ok(())
}
