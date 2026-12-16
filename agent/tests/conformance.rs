//! The conformance suite against recordings: the framework's own contract cassettes, and every
//! provider directory that carries `tests/conformance.json`.

#![cfg(all(feature = "conformance", feature = "openai"))]
#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::path::Path;

use agent::provider::Level;
use agent::testing::Cassette;

fn cassette(path: &Path) -> Cassette {
    Cassette::from_json(&std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[tokio::test]
async fn openai_chat_reaches_l2_on_its_contract_cassette() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/conformance/v1/openai_chat.json");
    let cassette = cassette(&path);
    let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat").unwrap()).await;
    report.assert_level(Level::Tools);
    assert_eq!(cassette.unplayed(), 0);
}

#[cfg(feature = "anthropic")]
#[tokio::test]
async fn anthropic_messages_reaches_l2_on_its_contract_cassette() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/conformance/v1/anthropic_messages.json");
    let cassette = cassette(&path);
    let report =
        agent::conformance::run(&cassette.replay("anthropic/claude-sonnet-5-5").unwrap()).await;
    report.assert_level(Level::Tools);
    assert_eq!(cassette.unplayed(), 0);
}

/// A provider directory with a recording proves the level its catalog claims for the model the
/// recording was made with (`tests/conformance.toml`: `model`, `level`).
#[tokio::test]
async fn every_provider_recording_reaches_its_stated_level() {
    let providers = Path::new(env!("CARGO_MANIFEST_DIR")).join("providers");
    for entry in std::fs::read_dir(providers).unwrap() {
        let dir = entry.unwrap().path().join("tests");
        let (recording, stated) = (dir.join("conformance.json"), dir.join("conformance.toml"));
        if !recording.exists() {
            continue;
        }
        let stated: toml::Table = std::fs::read_to_string(&stated)
            .unwrap_or_else(|e| panic!("{}: {e}", stated.display()))
            .parse()
            .unwrap();
        let model = stated["model"].as_str().unwrap();
        let level = u8::try_from(stated["level"].as_integer().unwrap())
            .ok()
            .and_then(Level::from_number)
            .unwrap();
        let cassette = cassette(&recording);
        let report = agent::conformance::run(&cassette.replay(model).unwrap()).await;
        report.assert_level(level);
    }
}

/// A level in a catalog is a claim the suite must back: an entry stating one needs a recording of
/// that model reaching it (`tests/conformance.toml`), checked above.
#[test]
fn every_level_in_a_catalog_is_backed_by_a_recording() {
    let providers = Path::new(env!("CARGO_MANIFEST_DIR")).join("providers");
    for entry in std::fs::read_dir(providers).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(models) = std::fs::read_to_string(dir.join("models.toml")) else {
            continue;
        };
        let models: toml::Table = models.parse().unwrap();
        let stated: Option<toml::Table> =
            std::fs::read_to_string(dir.join("tests/conformance.toml"))
                .ok()
                .map(|text| text.parse().unwrap());
        let provider = dir.file_name().unwrap().to_string_lossy().into_owned();
        for model in models
            .get("model")
            .and_then(|m| m.as_array())
            .into_iter()
            .flatten()
        {
            let Some(claimed) = model.get("level").and_then(toml::Value::as_integer) else {
                continue;
            };
            let id = format!("{provider}/{}", model["id"].as_str().unwrap());
            let backed = stated.as_ref().is_some_and(|stated| {
                stated["model"].as_str() == Some(id.as_str())
                    && stated["level"]
                        .as_integer()
                        .is_some_and(|level| level >= claimed)
            });
            assert!(
                backed,
                "{id} claims level {claimed} without a recording that reaches it"
            );
        }
    }
}

agent::conformance!(
    Cassette::from_json(include_str!("../testdata/conformance/v1/openai_chat.json"))?
        .replay("deepseek/deepseek-chat")?,
    Level::Tools
);
