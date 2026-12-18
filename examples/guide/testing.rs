//! Guide: testing an agent without a network or a key. Run it with
//! `cargo run -p examples --example testing`: it needs nothing.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::testing::{Faux, Transcript};
use agent::{Agent, tool};
use serde_json::json;

/// Convert an amount between currencies
#[tool]
async fn convert(amount: f64, from: String, to: String) -> String {
    let rate = if from == "USD" && to == "EUR" {
        0.9
    } else {
        1.0
    };
    format!("{:.2} {to}", amount * rate)
}

/// The agent under test: built the same way in tests and in production.
fn assistant(model: agent::Model) -> Agent {
    Agent::new(model)
        .system("You convert currencies.")
        .tool(ConvertTool)
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    // A scripted model: first it calls the tool, then it answers.
    let faux = Faux::new()
        .call(
            "convert",
            json!({ "amount": 100.0, "from": "USD", "to": "EUR" }),
        )
        .say("100 USD is 90.00 EUR.");
    let agent = assistant(faux.model());

    let run = Transcript::of(agent.prompt("How much is 100 USD in EUR?")).await;
    run.assert_valid(); // event order, one Done, every call answered

    assert_eq!(run.tool_calls(), ["convert"]);
    assert_eq!(run.tool_results()[0].content_text(), "90.00 EUR");
    assert_eq!(run.text(), "100 USD is 90.00 EUR.");

    // What the model was sent, request by request.
    let requests = faux.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].tools[0].name, "convert");

    // A tool on its own, with no model at all.
    let output = agent::testing::call(
        &ConvertTool,
        json!({ "amount": 10.0, "from": "USD", "to": "EUR" }),
    )
    .await?;
    assert_eq!(output, agent::Output::text("9.00 EUR"));

    println!("all checks passed");
    Ok(())
}
