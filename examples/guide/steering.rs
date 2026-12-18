//! Guide: talking to an agent while it works.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::core::Delivery;
use agent::{Agent, Event};
use tokio::io::{AsyncBufReadExt as _, BufReader};

#[tokio::main]
async fn main() -> agent::Result<()> {
    let agent = Agent::new(agent::model("openai/gpt-5")?);

    // Anything typed while the agent works is sent to it. `Agent` is a cheap handle: clone it.
    let handle = agent.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let delivery = if let Some(now) = line.strip_prefix('!') {
                handle.interrupt(now).await // restart the current answer if it has not begun
            } else {
                handle.steer(line).await // before the next model call
            };
            match delivery {
                Delivery::Delivered { turn } => println!("[seen by turn {turn}]"),
                Delivery::Appended => println!("[kept for the next prompt]"),
                other => println!("[not delivered: {other:?}]"),
            }
        }
    });

    let mut run = agent.prompt("Plan a three-day trip to Kyoto.").stream();
    while let Some(event) = run.next().await {
        if let Event::Text(delta) = event? {
            print!("{delta}");
        }
    }
    Ok(())
}
