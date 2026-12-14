//! `Model` and its call shapes, through the public API, with in-memory providers.

#![cfg(feature = "ai")]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::unnecessary_wraps,
    reason = "test code"
)]

use agent::provider::{
    Content, Error, ErrorKind, EventStream, Executor, Meta, ModelId, Provider, Request, StopReason,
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
async fn external_provider_streams_interleaved_tool_arguments_through_an_explicit_request() {
    let start = |index, id: &str| {
        Ok(StreamEvent::ToolCallStart {
            index,
            id: id.into(),
            name: "lookup".into(),
            executor: Executor::Client,
        })
    };
    let delta = |index, json: &str| {
        Ok(StreamEvent::ToolCallDelta {
            index,
            json: json.into(),
        })
    };
    let model = model(vec![
        start(1, "b"),
        delta(1, r#"{"key":"#),
        start(0, "a"),
        delta(0, r#"{"key":"#),
        delta(1, "2}"),
        delta(0, "1}"),
        stop(StopReason::ToolUse),
    ]);
    let mut stream = model.stream(Request::new(model.id().clone()));
    let mut indices = Vec::new();
    let mut reason = None;
    while let Some(item) = stream.next().await {
        match item.unwrap() {
            StreamEvent::ToolCallDelta { index, .. } => indices.push(index),
            StreamEvent::Stop { reason: stop, .. } => reason = Some(stop),
            _ => {}
        }
    }
    assert_eq!(indices, [1, 0, 1, 0]);
    assert_eq!(reason, Some(StopReason::ToolUse));
    let message = stream.message();
    let calls: Vec<_> = message
        .tool_calls()
        .map(|call| (call.id.as_str(), &call.args))
        .collect();
    assert_eq!(
        calls,
        [
            ("a", &serde_json::json!({"key": 1})),
            ("b", &serde_json::json!({"key": 2}))
        ]
    );
}

#[tokio::test]
async fn a_provider_violation_terminates_with_delivered_content_and_usage() {
    let usage = Usage::new(7, 4);
    let model = model(vec![
        text(0, "partial"),
        Ok(StreamEvent::Usage(usage.clone())),
        Ok(StreamEvent::Usage(Usage::new(7, 2))),
        stop(StopReason::EndTurn),
    ]);
    let mut stream = model.prompt("hi").stream();
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::Start { .. }))
    ));
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::TextDelta { .. }))
    ));
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::Usage(_)))
    ));
    let error = stream.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Provider);
    assert_eq!(error.partial().unwrap().text(), "partial");
    assert_eq!(error.partial_usage(), Some(&usage));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn a_delivered_stop_releases_the_provider_even_while_the_response_handle_is_kept() {
    struct Channel(std::sync::Mutex<Option<EventStream>>);
    impl Provider for Channel {
        fn stream(&self, _: Request) -> EventStream {
            self.0.lock().unwrap().take().unwrap()
        }
    }

    let (send, receive) = EventStream::channel();
    send.send(StreamEvent::Stop {
        reason: StopReason::EndTurn,
        state: None,
    })
    .unwrap();
    let provider = Channel(std::sync::Mutex::new(Some(receive)));
    let model = Model::new(provider, ModelId::parse("test/channel").unwrap());
    let mut stream = model.prompt("hi").stream();
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::Start { .. }))
    ));
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::Stop { .. }))
    ));
    assert!(send.is_closed());
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn abort_uses_the_delivered_terminal_state() {
    let model = model(vec![text(0, "partial"), stop(StopReason::MaxTokens)]);
    let mut stream = model.prompt("hi").stream();
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::Start { .. }))
    ));
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::TextDelta { .. }))
    ));
    assert!(matches!(
        stream.next().await,
        Some(Ok(StreamEvent::BlockDone { .. }))
    ));
    assert_eq!(stream.abort().stop, StopReason::Aborted);

    let mut stream = model.prompt("hi").stream();
    while stream.next().await.is_some() {}
    assert_eq!(stream.abort().stop, StopReason::MaxTokens);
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

mod middleware_chain {
    use super::*;
    use agent::ai::middleware::{self, Next};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn the_middleware_added_last_sees_the_request_first() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let (a, b) = (Arc::clone(&order), Arc::clone(&order));
        let model = model(hello())
            .with(middleware::from_fn(move |req, next: Next| {
                a.lock().unwrap().push("inner");
                next.run(req)
            }))
            .with(middleware::from_fn(move |req, next: Next| {
                b.lock().unwrap().push("outer");
                next.run(req)
            }));
        model.prompt("hi").await.unwrap();
        assert_eq!(*order.lock().unwrap(), ["outer", "inner"]);
    }

    #[tokio::test]
    async fn next_can_be_called_again_to_retry() {
        struct Flaky(AtomicUsize);
        impl Provider for Flaky {
            fn stream(&self, _req: Request) -> EventStream {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    EventStream::from_events([Err(Error::new(ErrorKind::Overloaded, "busy"))])
                } else {
                    EventStream::from_events(hello())
                }
            }
        }
        let retry_once = middleware::from_fn(|req: Request, next: Next| {
            EventStream::new(move |tx| async move {
                let mut first = next.run(req.clone());
                match first.next().await {
                    Some(Err(e)) if e.kind() == ErrorKind::Overloaded => {
                        let mut second = next.run(req);
                        while let Some(item) = second.next().await {
                            let sent = match item {
                                Ok(event) => tx.send(event),
                                Err(err) => tx.fail(err),
                            };
                            if sent.is_err() {
                                return;
                            }
                        }
                    }
                    _ => panic!("expected the first attempt to fail"),
                }
            })
        });
        let model = Model::new(
            Flaky(AtomicUsize::new(0)),
            ModelId::parse("test/m").unwrap(),
        )
        .with(retry_once);
        assert_eq!(model.prompt("hi").await.unwrap().text(), "Hello, world");
    }

    #[tokio::test]
    async fn next_returns_a_normalized_stream() {
        let saw_block_done = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&saw_block_done);
        let model = model(hello()).with(middleware::from_fn(move |req, next: Next| {
            let seen = Arc::clone(&seen);
            let mut inner = next.run(req);
            EventStream::new(move |tx| async move {
                while let Some(Ok(event)) = inner.next().await {
                    if matches!(event, StreamEvent::BlockDone { .. }) {
                        seen.fetch_add(1, Ordering::SeqCst);
                    }
                    let _ = tx.send(event);
                }
            })
        }));
        model.prompt("hi").await.unwrap();
        assert_eq!(saw_block_done.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn middleware_does_not_change_the_model_type() {
        let m: Model = model(hello()).with(middleware::from_fn(|req, next: Next| next.run(req)));
        assert_eq!(m.id().as_str(), "test/m");
    }
}
