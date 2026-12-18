//! Guide: hooks that shape each model call and decide when a run ends.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::core::{Decision, Prepared, Turn, Upcoming, turns};
use agent::{Agent, Message};

/// Keep the first message and the last whole turns once the history is long.
fn compact(history: Vec<Message>) -> Option<Vec<Message>> {
    if history.len() < 60 {
        return None;
    }
    let ranges = turns(&history); // whole turns: never splits a tool call from its result
    let keep_from = ranges.iter().rev().nth(4).map_or(0, |turn| turn.start);
    let mut kept = vec![history[0].clone()];
    kept.extend_from_slice(&history[keep_from..]);
    Some(kept)
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let fast = agent::model("openai/gpt-5-mini")?;
    let strong = agent::model("openai/gpt-5")?;

    let agent = Agent::new(fast)
        // Before every model call: change the model, tools, system prompt or history.
        .prepare(move |upcoming: Upcoming| {
            let strong = strong.clone();
            async move {
                // Hard problems get many turns: move to the stronger model after the third.
                (upcoming.turn > 3).then(|| Prepared::new().with_model(strong))
            }
        })
        // Replace the history before a call; the change is kept.
        .compact(|history| async move { compact(history) })
        // After every turn: stop early, or continue with more messages.
        .finish_turn(|turn: Turn| async move {
            if turn.message.text().contains("DONE") {
                Some(Decision::Stop)
            } else if turn.results.is_empty() && !turn.message.text().ends_with('.') {
                Some(Decision::Continue(vec![Message::user(
                    "Please finish your answer.",
                )]))
            } else {
                None // the default: continue while the model calls tools
            }
        });

    let done = agent
        .prompt("Prove that there are infinitely many primes.")
        .await?;
    println!("{}\n({:?})", done.text(), done.outcome);
    Ok(())
}
