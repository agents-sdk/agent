//! Guide: your first agent, with one tool.
//!
//! ```sh
//! OPENAI_API_KEY=... cargo run -p examples --example first_agent
//! ```

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::{Agent, tool};

/// Look up the current weather for a city
#[tool]
async fn weather(
    /// City name, for example "Shanghai"
    city: String,
) -> agent::Result<String> {
    // A real tool would call a weather API here.
    Ok(format!("{city}: 22°C, light rain"))
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("openai/gpt-5")?)
        .system("You are a concise travel assistant.")
        .tool(WeatherTool); // `#[tool]` generated `WeatherTool` from `weather`

    // The agent calls `weather` as often as it needs, then answers.
    let done = agent
        .prompt("Should I take an umbrella in Shanghai today?")
        .await?;
    println!("{}", done.text());

    // The conversation is kept: a follow-up question has the context.
    let done = agent.prompt("And what should I wear?").await?;
    println!("{}", done.text());
    Ok(())
}
