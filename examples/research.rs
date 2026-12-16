//! Reference app 5: multi-agent research in a terminal, the researchers' work shown nested under
//! the lead's calls.
//!
//! ```sh
//! OPENAI_API_KEY=... cargo run -p examples --example research -- openai/gpt-5 openai/gpt-5-mini "How does Rust prevent data races?"
//! ```

#![allow(clippy::print_stdout, reason = "a terminal app prints")]

#[path = "apps/research.rs"]
mod app;

use std::collections::BTreeMap;
use std::sync::Arc;

use agent::Event;

#[tokio::main]
async fn main() -> agent::Result<()> {
    let mut args = std::env::args().skip(1);
    let lead = args.next().unwrap_or_else(|| "openai/gpt-5".into());
    let researcher = args.next().unwrap_or_else(|| "openai/gpt-5-mini".into());
    let question = args
        .next()
        .unwrap_or_else(|| "How does Rust prevent data races?".into());
    let notes: BTreeMap<String, String> = [
        (
            "Ownership",
            "Every value has one owner; it is dropped when the owner goes out of scope.",
        ),
        (
            "Borrow checker",
            "Many shared references or one mutable reference, never both at once.",
        ),
        (
            "Send and Sync",
            "Marker traits for types that may move to or be shared between threads.",
        ),
    ]
    .into_iter()
    .map(|(t, n)| (t.to_owned(), n.to_owned()))
    .collect();
    let team = app::research_team(
        agent::model(&lead)?,
        agent::model(&researcher)?,
        Arc::new(notes),
    );
    let mut run = team.prompt(question).stream();
    while let Some(event) = run.next().await {
        let event = event?;
        if let Some((call, inner)) = app::nested(&event) {
            match inner {
                Event::ToolCall(c) => println!("  [{call}] {}({})", c.name, c.args),
                Event::Text(text) => print!("{text}"),
                _ => {}
            }
            continue;
        }
        match event {
            Event::ToolCall(c) => println!("\n→ {}({})", c.name, c.args),
            Event::Text(text) => print!("{text}"),
            _ => {}
        }
    }
    println!();
    Ok(())
}
