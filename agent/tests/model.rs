//! `Model` and its call shapes, through the public API, with in-memory providers.

#![cfg(feature = "ai")]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::unnecessary_wraps,
    reason = "test code"
)]

use agent::provider::{
    Content, Error, ErrorKind, EventStream, Meta, ModelId, Provider, Request, StopReason,
    StreamEvent, Usage,
};
use agent::{Model, Response};

/// Replays a fixed list of events for every request, and records the last request.
struct Scripted {
    events: Vec<Result<StreamEvent, Error>>,
    seen: std::sync::Mutex<Option<Request>>,
}

impl Scripted {
    fn new(events: Vec<Result<StreamEvent, Error>>) -> Self {
        Self {
            events,
            seen: std::sync::Mutex::new(None),
        }
    }
}

impl Provider for Scripted {
    fn stream(&self, req: Request) -> EventStream {
        *self.seen.lock().unwrap() = Some(req);
        EventStream::from_events(self.events.clone())
    }
}

fn model(events: Vec<Result<StreamEvent, Error>>) -> Model {
    Model::new(Scripted::new(events), ModelId::parse("test/m").unwrap())
}

fn text(index: u32, text: &str) -> Result<StreamEvent, Error> {
    Ok(StreamEvent::TextDelta {
        index,
        text: text.into(),
    })
}

fn stop(reason: StopReason) -> Result<StreamEvent, Error> {
    Ok(StreamEvent::Stop {
        reason,
        state: None,
    })
}

/// A provider that only translates (no `Start`, no `BlockDone`) — the common case.
fn hello() -> Vec<Result<StreamEvent, Error>> {
    vec![
        text(0, "Hello"),
        text(0, ", world"),
        Ok(StreamEvent::Usage(Usage::new(5, 2))),
        stop(StopReason::EndTurn),
    ]
}

#[tokio::test]
async fn await_returns_the_complete_response() {
    let reply: Response = model(hello()).prompt("hi").await.unwrap();
    assert_eq!(reply.text(), "Hello, world");
    assert_eq!(reply.usage.output, 2);
    assert_eq!(reply.stop, StopReason::EndTurn);
}

#[tokio::test]
async fn prompt_options_reach_the_provider() {
    struct Shared(std::sync::Arc<Scripted>);
    impl Provider for Shared {
        fn stream(&self, req: Request) -> EventStream {
            self.0.stream(req)
        }
    }
    let provider = std::sync::Arc::new(Scripted::new(hello()));
    let model = Model::new(
        Shared(std::sync::Arc::clone(&provider)),
        ModelId::parse("test/m").unwrap(),
    );
    model
        .prompt("hi")
        .system("be brief")
        .max_output_tokens(64)
        .temperature(0.2)
        .await
        .unwrap();
    let req = provider.seen.lock().unwrap().clone().unwrap();
    assert_eq!(req.model.as_str(), "test/m");
    assert_eq!(req.system.as_deref(), Some("be brief"));
    assert_eq!(req.max_output_tokens, Some(64));
    assert_eq!(req.messages[0].text(), "hi");
}

#[tokio::test]
async fn stream_is_normalized_whatever_the_provider_sent() {
    let mut stream = model(hello()).prompt("hi").stream();
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(matches!(events.last(), Some(StreamEvent::Stop { .. })));
    assert!(events.iter().any(
        |e| matches!(e, StreamEvent::BlockDone { content: Content::Text(t), .. } if t.text == "Hello, world")
    ));
}

#[tokio::test]
async fn text_stream_yields_only_text() {
    let mut text = model(hello()).prompt("hi").text_stream();
    let mut pieces = Vec::new();
    while let Some(piece) = text.next().await {
        pieces.push(piece.unwrap());
    }
    assert_eq!(pieces, ["Hello", ", world"]);
}

#[tokio::test]
async fn errors_carry_the_partial_content() {
    let events = vec![
        Ok(StreamEvent::Start {
            meta: Meta::default(),
        }),
        text(0, "Partial"),
        Err(Error::new(ErrorKind::Network, "connection reset")),
    ];
    let err = model(events).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert_eq!(err.partial().unwrap().text(), "Partial");
}

#[tokio::test]
async fn a_stream_without_stop_is_an_error_not_a_silent_success() {
    let err = model(vec![text(0, "cut")]).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Provider);
    assert_eq!(err.partial().unwrap().text(), "cut");
}

#[tokio::test]
async fn abort_returns_what_was_received() {
    let mut stream = model(hello()).prompt("hi").stream();
    // Start, then the first delta.
    stream.next().await.unwrap().unwrap();
    stream.next().await.unwrap().unwrap();
    let partial = stream.abort();
    assert_eq!(partial.text(), "Hello");
    assert_eq!(partial.stop, StopReason::Aborted);
}

#[test]
fn model_is_a_cheap_handle() {
    fn assert<T: Clone + Send + Sync + 'static>() {}
    assert::<Model>();
    let m = model(hello());
    assert_eq!(format!("{m:?}"), r#"Model("test/m")"#);
}
