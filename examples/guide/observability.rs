//! Guide: logging every model call and tool call from the run's events.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::{Agent, Event, tool};

/// Fetch a web page
#[tool]
async fn fetch(url: String) -> String {
    format!("<html>… {url} …</html>")
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("openai/gpt-5")?).tool(FetchTool);

    let mut run = agent
        .prompt("What is on https://www.rust-lang.org?")
        .stream();
    while let Some(event) = run.next().await {
        match event? {
            Event::ModelCall(call) => println!(
                "model call: turn {} {} (answered by {}) {:?} total, first token after {:?}, \
                 {} in / {} out, request {}",
                call.turn,
                call.model,
                call.meta.model.as_deref().unwrap_or("?"),
                call.duration,
                call.first_output,
                call.usage.input,
                call.usage.output,
                call.meta.request_id.as_deref().unwrap_or("-"),
            ),
            Event::ToolStart { id, .. } => println!("tool {id} started"),
            Event::ToolDone { id, duration, .. } => println!("tool {id} took {duration:?}"),
            Event::Done(summary) => {
                println!("{:?}: {} tokens", summary.outcome, summary.usage.output);
            }
            _ => {}
        }
    }
    Ok(())
}
