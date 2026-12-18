//! Guide: retries, fallbacks, timeouts, budgets and defaults for model calls.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use std::time::Duration;

use agent::ai::middleware::{self, Budget, Retry, Timeout};
use agent::provider::Request;
use agent::{Agent, ErrorKind};

#[tokio::main]
async fn main() -> agent::Result<()> {
    let backup = agent::model("anthropic/claude-sonnet-5-5")?;
    let primary = agent::model("openai/gpt-5")?;

    // Settings every call through this model gets, unless the call sets its own.
    let house = Request::new(primary.id().clone())
        .with_temperature(0.3)
        .with_max_output_tokens(2_000);

    let budget = Budget::tokens(200_000); // shared by every clone of the model below
    // Each method wraps the model built so far: the first one is the innermost.
    let model = primary
        .with(middleware::defaults(house))
        .timeout(
            // per attempt: a stalled call fails with ErrorKind::Timeout…
            Timeout::new()
                .first_event(Duration::from_secs(20))
                .idle(Duration::from_secs(30)),
        )
        .retry(
            // …which the retry counts as transient, like rate limits and network errors
            Retry::attempts(3)
                .backoff(Duration::from_millis(500))
                .honor_retry_after(),
        )
        .fallback(backup) // when every attempt failed
        .budget(budget.clone());

    let agent = Agent::new(model);
    match agent
        .prompt("Summarize the Rust 2024 edition changes.")
        .await
    {
        Ok(done) => println!("{}", done.text()),
        Err(e) if e.kind() == ErrorKind::BudgetExceeded => println!("out of budget"),
        Err(e) => return Err(e),
    }
    println!("{} tokens spent", budget.spent_tokens());
    Ok(())
}
