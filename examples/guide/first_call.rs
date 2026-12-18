//! Guide: your first model call.
//!
//! ```sh
//! ANTHROPIC_API_KEY=... cargo run -p examples --example first_call
//! ```

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

#[tokio::main]
async fn main() -> agent::Result<()> {
    // `provider/model`: checked now, the key read from ANTHROPIC_API_KEY.
    let model = agent::model("anthropic/claude-sonnet-5-5")?;

    // One call: build the prompt, then `.await` it.
    let reply = model
        .prompt("Explain Rust ownership in two sentences.")
        .await?;

    println!("{}", reply.text());
    println!(
        "({} tokens in, {} out)",
        reply.usage.input, reply.usage.output
    );
    Ok(())
}
