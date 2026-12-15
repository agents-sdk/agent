//! The built-in middleware (`extension-points.md`, "Built-in middleware") through the public API.

#![cfg(feature = "ai")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use agent::Model;
use agent::ai::middleware::{Budget, MemoryCache, Retry};
use agent::provider::{
    Error, ErrorKind, EventStream, ModelId, Provider, Request, StopReason, StreamEvent, Usage,
};

/// What one call answers.
#[derive(Clone)]
enum Reply {
    Text(&'static str),
    FailAtOnce(ErrorKind),
    FailAfterText(&'static str, ErrorKind),
}

/// Answers each call with the next reply and counts the calls.
#[derive(Clone)]
struct Script {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    calls: Arc<Mutex<u32>>,
}

impl Script {
    fn new(replies: Vec<Reply>) -> Self {
        Self {
            replies: Arc::new(Mutex::new(replies.into())),
            calls: Arc::default(),
        }
    }

    fn model(&self) -> Model {
        Model::new(self.clone(), ModelId::parse("test/m").unwrap())
    }

    fn calls(&self) -> u32 {
        *self.calls.lock().unwrap()
    }
}

fn text(text: &str) -> Vec<Result<StreamEvent, Error>> {
    vec![
        Ok(StreamEvent::TextDelta {
            index: 0,
            text: text.into(),
        }),
        Ok(StreamEvent::Usage(Usage::new(10, 5))),
        Ok(StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        }),
    ]
}

impl Provider for Script {
    fn stream(&self, _req: Request) -> EventStream {
        *self.calls.lock().unwrap() += 1;
        let reply = self.replies.lock().unwrap().pop_front();
        EventStream::from_events(match reply {
            Some(Reply::Text(t)) => text(t),
            Some(Reply::FailAtOnce(kind)) => vec![Err(Error::new(kind, "failed"))],
            Some(Reply::FailAfterText(t, kind)) => {
                let mut events = text(t);
                events.truncate(1);
                events.push(Err(Error::new(kind, "cut")));
                events
            }
            None => vec![Err(Error::new(ErrorKind::Provider, "script exhausted"))],
        })
    }
}

#[tokio::test]
async fn retry_calls_again_only_before_content_and_only_for_its_kinds() {
    let script = Script::new(vec![
        Reply::FailAtOnce(ErrorKind::Overloaded),
        Reply::FailAtOnce(ErrorKind::RateLimited),
        Reply::Text("ok"),
    ]);
    let reply = script
        .model()
        .retry(Retry::attempts(3))
        .prompt("hi")
        .await
        .unwrap();
    assert_eq!((reply.text().as_str(), script.calls()), ("ok", 3));

    // Out of attempts: the last failure stands.
    let script = Script::new(vec![Reply::FailAtOnce(ErrorKind::Overloaded); 3]);
    let err = script
        .model()
        .retry(Retry::attempts(2))
        .prompt("hi")
        .await
        .unwrap_err();
    assert_eq!((err.kind(), script.calls()), (ErrorKind::Overloaded, 2));

    // A kind it does not retry, and a failure after content, are not retried.
    let script = Script::new(vec![
        Reply::FailAtOnce(ErrorKind::Auth),
        Reply::Text("never"),
    ]);
    let err = script
        .model()
        .retry(Retry::attempts(3))
        .prompt("hi")
        .await
        .unwrap_err();
    assert_eq!((err.kind(), script.calls()), (ErrorKind::Auth, 1));
    let script = Script::new(vec![
        Reply::FailAfterText("par", ErrorKind::Network),
        Reply::Text("never"),
    ]);
    let err = script
        .model()
        .retry(Retry::attempts(3))
        .prompt("hi")
        .await
        .unwrap_err();
    assert_eq!((err.kind(), script.calls()), (ErrorKind::Network, 1));
    assert_eq!(err.partial().unwrap().text(), "par");
}

#[tokio::test]
async fn fallback_takes_over_before_content() {
    let primary = Script::new(vec![Reply::FailAtOnce(ErrorKind::Overloaded)]);
    let backup = Script::new(vec![Reply::Text("from the backup")]);
    let reply = primary
        .model()
        .fallback(backup.model())
        .prompt("hi")
        .await
        .unwrap();
    assert_eq!(reply.text(), "from the backup");

    let primary = Script::new(vec![Reply::FailAfterText("half", ErrorKind::Network)]);
    let backup = Script::new(vec![Reply::Text("never")]);
    let err = primary
        .model()
        .fallback(backup.model())
        .prompt("hi")
        .await
        .unwrap_err();
    assert_eq!((err.kind(), backup.calls()), (ErrorKind::Network, 0));
}

#[tokio::test]
async fn a_budget_refuses_calls_once_spent_and_is_shared_by_clones() {
    let script = Script::new(vec![Reply::Text("a"), Reply::Text("b"), Reply::Text("c")]);
    let budget = Budget::tokens(20);
    let model = script.model().budget(budget.clone());
    model.prompt("hi").await.unwrap();
    model.clone().prompt("hi").await.unwrap();
    assert_eq!(budget.spent_tokens(), 30);
    let err = model.prompt("hi").await.unwrap_err();
    assert_eq!((err.kind(), script.calls()), (ErrorKind::BudgetExceeded, 2));
}

#[tokio::test]
async fn a_cache_answers_a_request_it_has_seen() {
    let script = Script::new(vec![Reply::Text("once"), Reply::Text("twice")]);
    let cache = MemoryCache::new();
    let model = script.model().cache(cache.clone());
    assert_eq!(model.prompt("hi").await.unwrap().text(), "once");
    assert_eq!(model.prompt("hi").await.unwrap().text(), "once");
    assert_eq!(model.prompt("other").await.unwrap().text(), "twice");
    assert_eq!(script.calls(), 2);
    assert!(!cache.is_empty());

    // A failed call is not stored.
    let script = Script::new(vec![
        Reply::FailAtOnce(ErrorKind::Overloaded),
        Reply::Text("ok"),
    ]);
    let model = script.model().cache(MemoryCache::new());
    model.prompt("hi").await.unwrap_err();
    assert_eq!(model.prompt("hi").await.unwrap().text(), "ok");
}

#[cfg(feature = "tokio")]
mod timer {
    use std::time::Duration;

    use super::*;
    use agent::ai::middleware::Timeout;

    /// Sends one piece of text, then waits `then` before the next.
    struct Slow {
        then: Duration,
    }

    impl Provider for Slow {
        fn stream(&self, _req: Request) -> EventStream {
            let then = self.then;
            EventStream::new(move |tx| async move {
                let _ = tx.send(StreamEvent::TextDelta {
                    index: 0,
                    text: "so far".into(),
                });
                tokio::time::sleep(then).await;
                let _ = tx.send(StreamEvent::Stop {
                    reason: StopReason::EndTurn,
                    state: None,
                });
            })
        }
    }

    fn slow(then: Duration) -> Model {
        Model::new(Slow { then }, ModelId::parse("test/slow").unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_limit_fails_the_call_with_what_arrived() {
        let model =
            slow(Duration::from_secs(60)).timeout(Timeout::new().idle(Duration::from_secs(5)));
        let err = model.prompt("hi").await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Timeout);
        assert_eq!(err.partial().unwrap().text(), "so far");
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_within_its_limits_is_untouched() {
        let model = slow(Duration::from_secs(1)).timeout(
            Timeout::new()
                .idle(Duration::from_secs(5))
                .total(Duration::from_secs(10)),
        );
        assert_eq!(model.prompt("hi").await.unwrap().text(), "so far");
    }

    #[tokio::test(start_paused = true)]
    async fn retry_waits_the_backoff_between_attempts() {
        let script = Script::new(vec![
            Reply::FailAtOnce(ErrorKind::Overloaded),
            Reply::Text("ok"),
        ]);
        let started = tokio::time::Instant::now();
        let model = script
            .model()
            .retry(Retry::attempts(2).backoff(Duration::from_secs(3)));
        model.prompt("hi").await.unwrap();
        assert!(started.elapsed() >= Duration::from_secs(3));
    }
}
