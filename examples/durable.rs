//! Reference durable executor: an errand agent whose runs survive the process. Start a run with a
//! task; kill it at any point (Ctrl-C, `kill -9`); run again without a task to resume it from its
//! journal. Payments cut off mid-call are reported to the model as interrupted; messages are sent
//! again, and the outbox keeps one per idempotency key.
//!
//! ```sh
//! ANTHROPIC_API_KEY=... cargo run -p examples --example durable -- anthropic/claude-sonnet-5-5 ./desk "Pay Ada 500 cents and tell her"
//! ANTHROPIC_API_KEY=... cargo run -p examples --example durable -- anthropic/claude-sonnet-5-5 ./desk
//! ```

#![allow(clippy::print_stdout, reason = "a terminal app prints")]

#[path = "apps/durable.rs"]
mod app;

use std::sync::Arc;

use agent::{Event, Message};
use app::tools::Desk;
use app::{FileJournal, RunId};

#[tokio::main]
async fn main() -> agent::Result<()> {
    let mut args = std::env::args().skip(1);
    let id = args
        .next()
        .unwrap_or_else(|| "anthropic/claude-sonnet-5-5".into());
    let desk = std::path::PathBuf::from(args.next().unwrap_or_else(|| "./desk".into()));
    let task = args.next();
    std::fs::create_dir_all(&desk)
        .map_err(|e| agent::Error::new(agent::ErrorKind::Network, e.to_string()))?;
    let path = desk.join("journal.jsonl");

    let run = if let Some(task) = task {
        let history = vec![Message::user(task)];
        let journal = Arc::new(FileJournal::create(&path, history.clone()).await?);
        let (agent, _) = app::agent(agent::model(&id)?, journal);
        agent.run(history)
    } else {
        let checkpoint = app::load(&path).await?;
        let journal = Arc::new(FileJournal::open(&path).await?);
        let (agent, recovery) = app::agent(agent::model(&id)?, journal);
        println!("resuming from turn {}", checkpoint.turn());
        agent.resume(recovery.apply(checkpoint))?
    };
    // The journal file is this run's identity; a real app keeps a run ID in its own store.
    let mut stream = run
        .context(RunId(path.display().to_string()))
        .context(Desk(desk))
        .stream();
    while let Some(event) = stream.next().await {
        match event? {
            Event::Text(text) => print!("{text}"),
            Event::ToolCall(call) => println!("\n→ {}({})", call.name, call.args),
            Event::ToolResult(result) => println!("← {}", result.content_text()),
            Event::Done(summary) => println!("\n[{:?}]", summary.outcome),
            _ => {}
        }
    }
    Ok(())
}
