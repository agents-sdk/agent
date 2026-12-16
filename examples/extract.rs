//! Reference app 1: a structured-extraction CLI. Reads documents separated by `---` lines from a
//! file or stdin, prints one JSON contact per line, and errors to stderr.
//!
//! ```sh
//! OPENAI_API_KEY=... cargo run -p examples --example extract -- openai/gpt-5-mini contacts.txt
//! ```

#![allow(clippy::print_stdout, clippy::print_stderr, reason = "a CLI prints")]

#[path = "apps/extract.rs"]
mod app;

use std::io::Read as _;

#[tokio::main]
async fn main() -> agent::Result<()> {
    let mut args = std::env::args().skip(1);
    let id = args.next().unwrap_or_else(|| "openai/gpt-5-mini".into());
    let text = args.next().map_or_else(
        || {
            let mut text = String::new();
            let _ = std::io::stdin().read_to_string(&mut text);
            text
        },
        |path| std::fs::read_to_string(path).unwrap_or_default(),
    );
    let model = agent::model(&id)?;
    for (at, result) in app::extract_all(&model, app::documents(&text), 8)
        .await
        .into_iter()
        .enumerate()
    {
        match result {
            Ok(contact) => println!("{}", serde_json::to_string(&contact).unwrap_or_default()),
            Err(e) => eprintln!("document {}: {e}", at + 1),
        }
    }
    Ok(())
}
