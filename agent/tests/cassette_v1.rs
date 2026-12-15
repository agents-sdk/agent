//! Every cassette in `agent/testdata/cassette/v1/` must keep reading and replaying. Samples are never
//! deleted or edited; see `docs/design/protocol-v1.md#cassette-format-v1`.

#![cfg(all(feature = "testing", feature = "openai"))]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::time::Duration;

use agent::ErrorKind;
use agent::testing::Cassette;

fn sample(name: &str) -> Cassette {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/cassette/v1")
        .join(name);
    Cassette::from_json(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[tokio::test]
async fn a_recorded_stream_replays_split_as_it_was_received() {
    let cassette = sample("deepseek_text.json");
    let model = cassette.replay("deepseek/deepseek-chat").unwrap();
    let reply = model.prompt("Say hello.").await.unwrap();
    assert_eq!(reply.text(), "Hello!");
    assert_eq!(reply.usage.total_input(), 8);
    assert_eq!(cassette.unplayed(), 0);
}

#[tokio::test]
async fn a_recorded_failure_replays_as_the_same_error() {
    let cassette = sample("deepseek_rate_limited.json");
    let model = cassette.replay("deepseek/deepseek-chat").unwrap();
    let err = model.prompt("Say hello.").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
}

#[tokio::test]
async fn a_request_that_differs_from_the_recording_fails_the_test() {
    let cassette = sample("deepseek_text.json");
    let model = cassette.replay("deepseek/deepseek-chat").unwrap();
    let err = model.prompt("Say goodbye.").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert!(err.to_string().contains("messages"), "{err}");
    assert_eq!(cassette.unplayed(), 1);

    // One request more than was recorded fails the same way.
    model.prompt("Say hello.").await.unwrap();
    let err = model.prompt("Say hello.").await.unwrap_err();
    assert!(err.to_string().contains("was not recorded"), "{err}");
}

#[test]
fn every_sample_reads_and_writes_back_the_same_exchanges() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/cassette/v1");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let cassette = Cassette::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let again = Cassette::from_json(&cassette.to_json()).unwrap();
            assert_eq!(again.to_json(), cassette.to_json(), "{}", path.display());
            assert!(!cassette.to_json().contains("Bearer"), "{}", path.display());
            seen += 1;
        }
    }
    assert!(seen >= 2);
}
