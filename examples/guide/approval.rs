//! Guide: asking a person before a tool changes something.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::provider::ToolCall;
use agent::{Agent, Approval, Tool, tool};

/// Read a file
#[tool]
async fn read_file(path: String) -> Result<String, String> {
    tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| e.to_string())
}

/// Delete a file
#[tool]
async fn delete_file(path: String) -> Result<String, String> {
    tokio::fs::remove_file(&path)
        .await
        .map(|()| format!("deleted {path}"))
        .map_err(|e| e.to_string())
}

/// Asks on the terminal. A web app would send the call to the browser and wait for the answer.
async fn ask(call: ToolCall) -> Approval {
    println!(
        "The agent wants to run {} with {}. Allow? [y/N]",
        call.name, call.args
    );
    let answer = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    })
    .await;
    match answer {
        Ok(Ok(line)) if line.trim() == "y" => Approval::Allow,
        _ => Approval::deny("the user said no"),
    }
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("anthropic/claude-sonnet-5-5")?)
        .tool(ReadFileTool) // runs freely
        .tool(DeleteFileTool.needs_approval()) // asks first
        .approve(|call, _context| ask(call));

    let done = agent
        .prompt("Clean up the *.tmp files in ./scratch")
        .await?;
    println!("{}", done.text());
    Ok(())
}
