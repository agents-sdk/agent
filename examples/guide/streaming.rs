//! Guide: streaming a model call as text, then as events.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use std::io::Write as _;

use agent::provider::StreamEvent;

#[tokio::main]
async fn main() -> agent::Result<()> {
    let model = agent::model("openai/gpt-5-mini")?;

    // Text only: each item is the next piece of the answer.
    let mut text = model
        .prompt("Write a haiku about the borrow checker.")
        .text_stream();
    while let Some(piece) = text.next().await {
        print!("{}", piece?);
        std::io::stdout().flush().ok();
    }
    println!();

    // Every event: text, reasoning, tool calls, usage, the stop reason.
    let mut events = model.prompt("Count from one to five.").stream();
    while let Some(event) = events.next().await {
        match event? {
            StreamEvent::TextDelta { text, .. } => print!("{text}"),
            StreamEvent::ReasoningDelta { text, .. } => print!("[thinking: {text}]"),
            StreamEvent::Stop { reason, .. } => println!("\n(stopped: {reason:?})"),
            _ => {}
        }
    }
    // What arrived so far, at any point (here: everything).
    println!("{} output tokens", events.usage().output);
    Ok(())
}
