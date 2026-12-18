//! Guide: a provider of your own, used like any other model. Runs with no key:
//! `cargo run -p examples --example custom_provider`.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::provider::{
    Content, EventStream, Meta, ModelId, Provider, Request, StopReason, StreamEvent, Usage,
};
use agent::{Agent, Model};

/// Answers every prompt by echoing it: stands in for an in-house model server.
struct Echo;

impl Provider for Echo {
    fn stream(&self, request: Request) -> EventStream {
        let last = request
            .messages
            .last()
            .map(agent::Message::text)
            .unwrap_or_default();
        // The future runs as the stream is polled; dropping the stream cancels it.
        EventStream::new(|tx| async move {
            let _ = tx.send(StreamEvent::Start {
                meta: Meta::default().with_model("echo-1"),
            });
            for word in last.split_inclusive(' ') {
                let _ = tx.send(StreamEvent::TextDelta {
                    index: 0,
                    text: word.to_owned(),
                });
            }
            let _ = tx.send(StreamEvent::BlockDone {
                index: 0,
                content: Content::text(last),
            });
            let _ = tx.send(StreamEvent::Usage(Usage::new(1, 1)));
            let _ = tx.send(StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: None,
            });
        })
    }
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let model = Model::new(Echo, ModelId::parse("echo/echo-1")?);

    // Everything works on it: prompts, middleware, agents.
    println!("{}", model.prompt("hello there").await?.text());
    let done = Agent::new(model).prompt("agents too").await?;
    println!("{}", done.text());
    Ok(())
}
