//! Reference app 3: a minimal coding agent in a terminal. Each line you type is a task; the agent
//! reads and lists files freely and asks before it writes one.
//!
//! ```sh
//! ANTHROPIC_API_KEY=... cargo run -p examples --example coding -- anthropic/claude-sonnet-5-5 ./my-project
//! ```

#![allow(clippy::print_stdout, reason = "a terminal app prints")]

#[path = "apps/coding.rs"]
mod app;
#[path = "apps/policies.rs"]
mod policies;

use std::io::{BufRead as _, Write as _};

use agent::{Approval, Event};
use policies::{protect, redact};

#[tokio::main]
async fn main() -> agent::Result<()> {
    let mut args = std::env::args().skip(1);
    let id = args
        .next()
        .unwrap_or_else(|| "anthropic/claude-sonnet-5-5".into());
    let root = args.next().unwrap_or_else(|| ".".into());
    let agent = app::coding_agent(
        agent::model(&id)?,
        app::Workspace { root: root.into() },
        |call| async move {
            print!("\nallow {}({})? [y/N] ", call.name, call.args);
            let _ = std::io::stdout().flush();
            let answer = tokio::task::spawn_blocking(|| {
                let mut line = String::new();
                let _ = std::io::stdin().lock().read_line(&mut line);
                line
            })
            .await
            .unwrap_or_default();
            if answer.trim().eq_ignore_ascii_case("y") {
                Approval::Allow
            } else {
                Approval::deny("The user declined this change.")
            }
        },
    );
    // Two policy libraries, each adding a hook on top of the app's own. The person is asked
    // first (the app's layer); `.env` stays protected even if they say yes.
    let agent = redact::install(protect::install(agent, &[".env"]));
    let stdin = std::io::stdin();
    loop {
        print!("\n> ");
        let _ = std::io::stdout().flush();
        let mut task = String::new();
        if stdin.lock().read_line(&mut task).unwrap_or(0) == 0 {
            return Ok(());
        }
        let mut run = agent.prompt(task.trim().to_owned()).stream();
        while let Some(event) = run.next().await {
            match event? {
                Event::Text(text) => print!("{text}"),
                Event::ToolCall(call) => println!("\n· {}({})", call.name, call.args),
                Event::Compacted(_) => println!("\n· (history compacted)"),
                _ => {}
            }
            let _ = std::io::stdout().flush();
        }
        println!();
    }
}
