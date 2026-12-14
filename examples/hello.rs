//! The smallest agent: one model, one prompt, one answer.
//!
//! ```sh
//! OPENAI_API_KEY=... cargo run -p examples --example hello -- openai/gpt-5-mini "What is ownership in Rust?"
//! ```
//!
//! Any `provider/model` ID works; the key comes from that provider's environment variable.

#![allow(clippy::print_stdout, reason = "an example prints its answer")]

use agent::Agent;

#[tokio::main]
async fn main() -> agent::Result<()> {
    let mut args = std::env::args().skip(1);
    let id = args.next().unwrap_or_else(|| "openai/gpt-5-mini".into());
    let question = args
        .next()
        .unwrap_or_else(|| "Say hello in one sentence.".into());

    let agent = Agent::new(agent::model(&id)?);
    let done = agent.prompt(question).await?;
    println!("{}", done.text());
    Ok(())
}
