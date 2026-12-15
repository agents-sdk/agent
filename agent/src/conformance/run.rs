//! Running the scenarios against a model: the only effectful part of the suite.

use std::collections::BTreeMap;

use super::check::{Observation, check};
use super::report::Report;
use super::scenario::SCENARIOS;
use crate::ai::Model;

/// Runs every spec v1 scenario against `model`, in order, and checks what came back.
///
/// The model decides what is exercised: a model from [`agent::model`](crate::model) or
/// [`Model::new`] calls the live API; one from
/// [`Cassette::replay`](crate::testing::Cassette::replay) replays a recording, and one from
/// `Cassette::record` makes that recording. Middleware on the model runs as in production. The
/// suite sets no timeout: wrap the model with one if the provider can hang.
///
/// Cancellation safe: dropping the future drops the scenario in flight.
pub async fn run(model: &Model) -> Report {
    let mut observations = BTreeMap::new();
    for scenario in SCENARIOS {
        let mut stream = model.raw_events(scenario.request(model.id()));
        let mut seen = Observation::default();
        while let Some(item) = stream.next().await {
            match item {
                Ok(event) => seen.events.push(event),
                Err(error) => {
                    seen.error = Some(error);
                    break;
                }
            }
        }
        observations.insert(*scenario, seen);
    }
    check(&observations)
}
