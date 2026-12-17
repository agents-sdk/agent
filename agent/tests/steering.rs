//! What becomes of messages sent to a running prompt: `steer`, `interrupt`, `follow_up` and their
//! `Delivery`.

#![cfg(feature = "core")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::sync::{Arc, Mutex};

use agent::core::{Delivery, Undelivered};
use agent::provider::{
    Error, ErrorKind, EventSender, EventStream, Meta, ModelId, Provider, Request, StopReason,
    StreamEvent, Usage,
};
use agent::{Agent, Event, Model};

/// The first call starts and then waits for the test (`first()`); every later call answers "ok".
#[derive(Clone, Default)]
struct Gate {
    first: Arc<Mutex<Option<EventSender>>>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Gate {
    fn model(&self) -> Model {
        Model::new(self.clone(), ModelId::parse("test/m").unwrap())
    }

    /// The first call's sender, to stream into it.
    fn first<T>(&self, f: impl FnOnce(&EventSender) -> T) -> T {
        f(self.first.lock().unwrap().as_ref().unwrap())
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

fn answer(text: &str) -> Vec<StreamEvent> {
    vec![
        StreamEvent::Start {
            meta: Meta::default(),
        },
        StreamEvent::TextDelta {
            index: 0,
            text: text.into(),
        },
        StreamEvent::Usage(Usage::new(10, 2)),
        StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        },
    ]
}

impl Provider for Gate {
    fn stream(&self, req: Request) -> EventStream {
        let mut requests = self.requests.lock().unwrap();
        requests.push(req);
        if requests.len() == 1 {
            let (tx, stream) = EventStream::channel();
            tx.send(StreamEvent::Start {
                meta: Meta::default(),
            })
            .unwrap();
            *self.first.lock().unwrap() = Some(tx);
            stream
        } else {
            EventStream::from_events(answer("ok").into_iter().map(Ok::<_, Error>))
        }
    }
}

/// Streams `agent.prompt(..)` until the first model call is under way.
async fn first_call_started(agent: &Agent) -> agent::RunStream {
    let mut run = agent.prompt("go").stream();
    while let Some(event) = run.next().await {
        if let Event::TurnStart { turn: 1, .. } = event.unwrap() {
            return run;
        }
    }
    panic!("no first call")
}

#[tokio::test]
async fn an_interrupt_makes_a_call_that_produced_nothing_again() {
    let gate = Gate::default();
    let agent = Agent::new(gate.model());
    let mut run = first_call_started(&agent).await;
    let steering = agent.interrupt("this instead");
    let mut turn_starts = 0;
    let mut calls = Vec::new();
    while let Some(event) = run.next().await {
        match event.unwrap() {
            Event::TurnStart { turn, .. } => {
                assert_eq!(turn, 1, "the call is made again as turn 1");
                turn_starts += 1;
            }
            Event::ModelCall(call) => calls.push((call.turn, call.stop.is_some())),
            _ => {}
        }
    }
    assert_eq!(turn_starts, 1);
    // The dropped call is reported too: same turn, no stop reason.
    assert_eq!(calls, [(1, false), (1, true)]);
    assert_eq!(steering.await, Delivery::Delivered { turn: 1 });
    let requests = gate.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].messages.last().unwrap().text(), "this instead");
    assert!(
        gate.first(EventSender::is_closed),
        "the first call was dropped"
    );
    let history: Vec<String> = agent.history().iter().map(agent::Message::text).collect();
    assert_eq!(history, ["go", "this instead", "ok"]);
}

#[tokio::test]
async fn a_steer_waits_for_the_call_in_flight() {
    let gate = Gate::default();
    let agent = Agent::new(gate.model());
    let mut run = first_call_started(&agent).await;
    let steering = agent.steer("and then this");
    for event in answer("first") {
        if !matches!(event, StreamEvent::Start { .. }) {
            gate.first(|tx| tx.send(event)).unwrap();
        }
    }
    while let Some(event) = run.next().await {
        event.unwrap();
    }
    assert_eq!(steering.await, Delivery::Delivered { turn: 2 });
    assert_eq!(gate.requests().len(), 2);
}

#[tokio::test]
async fn a_failed_run_reports_its_queued_messages() {
    let gate = Gate::default();
    let agent = Agent::new(gate.model());
    let mut run = first_call_started(&agent).await;
    let steering = agent.steer("never seen");
    // Let the run take the message from its mailbox before the call fails.
    tokio::task::yield_now().await;
    gate.first(|tx| tx.fail(Error::new(ErrorKind::Provider, "boom")))
        .unwrap();
    while let Some(event) = run.next().await {
        if event.is_err() {
            break;
        }
    }
    assert_eq!(
        steering.await,
        Delivery::NotDelivered {
            reason: Undelivered::Failed
        }
    );
}

#[tokio::test]
async fn dropping_the_run_reports_its_queued_messages_as_aborted() {
    let gate = Gate::default();
    let agent = Agent::new(gate.model());
    let run = first_call_started(&agent).await;
    let steering = agent.steer("never seen");
    drop(run);
    assert!(matches!(
        steering.await,
        Delivery::NotDelivered {
            reason: Undelivered::Aborted
        }
    ));
}

#[tokio::test]
async fn messages_to_an_idle_agent_are_appended() {
    let agent = Agent::new(Gate::default().model());
    assert_eq!(agent.follow_up("later").await, Delivery::Appended);
    assert_eq!(agent.interrupt("now").await, Delivery::Appended);
    assert_eq!(agent.history().len(), 2);
}
