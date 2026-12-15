//! Observations → verdicts: each invariant decided from what the scenarios produced. Pure.

use std::collections::BTreeMap;

use super::registry::Invariant;
use super::report::{Report, Verdict};
use super::scenario::{SCENARIOS, Scenario, WEATHER};
use crate::provider::order::{self, Violation};
use crate::provider::{Content, Error, ErrorKind, Executor, Json, StopReason, StreamEvent};

/// What one scenario produced: the events received, and the error that ended the stream, if any.
#[derive(Clone, Debug, Default)]
pub(crate) struct Observation {
    pub(crate) events: Vec<StreamEvent>,
    pub(crate) error: Option<Error>,
}

/// The verdict on every invariant, from the observations of the scenarios.
pub(crate) fn check(observations: &BTreeMap<Scenario, Observation>) -> Report {
    // The first ordering violation of each stream that ended without an error.
    let violations: Vec<(Scenario, Violation)> = SCENARIOS
        .iter()
        .filter_map(|scenario| {
            let seen = observations.get(scenario)?;
            if seen.error.is_some() {
                return None;
            }
            order::check(&seen.events).err().map(|v| (*scenario, v))
        })
        .collect();
    let streamed = SCENARIOS
        .iter()
        .any(|s| observations.get(s).is_some_and(|o| o.error.is_none()));

    Report::new(|invariant: &'static Invariant| {
        let verdict = match invariant.id {
            order::START
            | order::STOP
            | order::BLOCKS
            | order::USAGE_MONOTONIC
            | order::TOOL_PAIRS => ordering(invariant.id, streamed, &violations),
            "stream.block-content" => all_streams(observations, block_content),
            "usage.reported" => scenario(observations, Scenario::Text, usage_reported),
            "text.answer" => scenario(observations, Scenario::Text, text_answer),
            "stop.end-turn" => scenario(observations, Scenario::Text, |o| {
                stops(o, &StopReason::EndTurn)
            }),
            "error.classified" => error_classified(observations.get(&Scenario::UnknownModel)),
            "tools.call" => scenario(observations, Scenario::Tool, tool_called),
            "tools.args" => tool_args(observations),
            "stop.tool-use" => scenario(observations, Scenario::Tool, |o| {
                stops(o, &StopReason::ToolUse)
            }),
            "tools.parallel" => scenario(observations, Scenario::Parallel, parallel),
            "tools.result" => scenario(observations, Scenario::ToolResult, |o| {
                text_answer(o)?;
                stops(o, &StopReason::EndTurn)
            }),
            _ => return None,
        };
        Some(verdict)
    })
}

fn ordering(rule: &str, streamed: bool, violations: &[(Scenario, Violation)]) -> Verdict {
    if let Some((scenario, violation)) = violations.iter().find(|(_, v)| v.rule == rule) {
        return Verdict::Fail(format!("{scenario:?}: {violation}"));
    }
    if streamed {
        Verdict::Pass
    } else {
        Verdict::Fail("no scenario streamed a response".into())
    }
}

/// The verdict of `test` on one scenario's stream; a failed request fails it.
fn scenario(
    observations: &BTreeMap<Scenario, Observation>,
    scenario: Scenario,
    test: impl Fn(&Observation) -> Result<(), String>,
) -> Verdict {
    let Some(seen) = observations.get(&scenario) else {
        return Verdict::Fail(format!("{scenario:?}: not run"));
    };
    if let Some(error) = &seen.error {
        return Verdict::Fail(format!("{scenario:?}: the request failed: {error}"));
    }
    match test(seen) {
        Ok(()) => Verdict::Pass,
        Err(why) => Verdict::Fail(format!("{scenario:?}: {why}")),
    }
}

/// The verdict of `test` on every stream that ended without an error.
fn all_streams(
    observations: &BTreeMap<Scenario, Observation>,
    test: impl Fn(&Observation) -> Result<(), String>,
) -> Verdict {
    for (scenario, seen) in observations {
        if seen.error.is_none() {
            if let Err(why) = test(seen) {
                return Verdict::Fail(format!("{scenario:?}: {why}"));
            }
        }
    }
    Verdict::Pass
}

fn block_content(seen: &Observation) -> Result<(), String> {
    let mut joined: BTreeMap<u32, String> = BTreeMap::new();
    for event in &seen.events {
        match event {
            StreamEvent::TextDelta { index, text }
            | StreamEvent::ReasoningDelta { index, text } => {
                joined.entry(*index).or_default().push_str(text);
            }
            StreamEvent::BlockDone { index, content } => {
                let done = match content {
                    Content::Text(text) => &text.text,
                    Content::Reasoning(reasoning) => &reasoning.text,
                    _ => continue,
                };
                let deltas = joined.remove(index).unwrap_or_default();
                if *done != deltas {
                    return Err(format!(
                        "block {index}: BlockDone holds {done:?}, its deltas joined are {deltas:?}"
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn usage_reported(seen: &Observation) -> Result<(), String> {
    let last = seen.events.iter().rev().find_map(|event| match event {
        StreamEvent::Usage(usage) => Some(usage),
        _ => None,
    });
    match last {
        Some(usage) if usage.output > 0 => Ok(()),
        Some(_) => Err("the last Usage reports no output tokens".into()),
        None => Err("no Usage event".into()),
    }
}

fn text_of(seen: &Observation) -> String {
    seen.events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn text_answer(seen: &Observation) -> Result<(), String> {
    if text_of(seen).trim().is_empty() {
        Err("no text was streamed".into())
    } else {
        Ok(())
    }
}

fn stops(seen: &Observation, expected: &StopReason) -> Result<(), String> {
    match seen.events.last() {
        Some(StreamEvent::Stop { reason, .. }) if reason == expected => Ok(()),
        Some(StreamEvent::Stop { reason, .. }) => {
            Err(format!("stopped with {reason:?}, not {expected:?}"))
        }
        _ => Err("the stream does not end with Stop".into()),
    }
}

fn error_classified(seen: Option<&Observation>) -> Verdict {
    let Some(seen) = seen else {
        return Verdict::Fail("UnknownModel: not run".into());
    };
    let content = seen.events.iter().any(|event| {
        matches!(
            event,
            StreamEvent::TextDelta { .. }
                | StreamEvent::ReasoningDelta { .. }
                | StreamEvent::ToolCallStart { .. }
        )
    });
    match &seen.error {
        None => Verdict::Fail("UnknownModel: the request succeeded".into()),
        Some(_) if content => {
            Verdict::Fail("UnknownModel: content arrived before the error".into())
        }
        Some(error)
            if matches!(
                error.kind(),
                ErrorKind::Provider | ErrorKind::Decode | ErrorKind::Network
            ) =>
        {
            Verdict::Fail(format!(
                "UnknownModel: unclassified error {:?}: {error}",
                error.kind()
            ))
        }
        Some(_) => Verdict::Pass,
    }
}

/// The client tool calls a stream completed.
fn calls(seen: &Observation) -> Vec<&crate::provider::ToolCall> {
    seen.events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::BlockDone {
                content: Content::ToolCall(call),
                ..
            } if call.executor == Executor::Client => Some(call),
            _ => None,
        })
        .collect()
}

fn tool_called(seen: &Observation) -> Result<(), String> {
    let found = calls(seen);
    let Some(call) = found.first() else {
        return Err("no client tool call".into());
    };
    if call.name != WEATHER {
        return Err(format!("called `{}`, not `{WEATHER}`", call.name));
    }
    if !call.args.get("city").is_some_and(Json::is_string) {
        return Err(format!("arguments {} have no string `city`", call.args));
    }
    Ok(())
}

fn parallel(seen: &Observation) -> Result<(), String> {
    match calls(seen).len() {
        n if n >= 2 => Ok(()),
        n => Err(format!("{n} tool call(s) in one response, expected 2")),
    }
}

fn tool_args(observations: &BTreeMap<Scenario, Observation>) -> Verdict {
    let tool_scenarios = [Scenario::Tool, Scenario::Parallel];
    let mut checked = false;
    for scenario in tool_scenarios {
        let Some(seen) = observations.get(&scenario).filter(|o| o.error.is_none()) else {
            continue;
        };
        let mut deltas: BTreeMap<u32, String> = BTreeMap::new();
        for event in &seen.events {
            match event {
                StreamEvent::ToolCallDelta { index, json } => {
                    deltas.entry(*index).or_default().push_str(json);
                }
                StreamEvent::BlockDone {
                    index,
                    content: Content::ToolCall(call),
                } => {
                    checked = true;
                    if !call.args.is_object() {
                        return Verdict::Fail(format!(
                            "{scenario:?}: arguments {} are not an object",
                            call.args
                        ));
                    }
                    if let Some(streamed) = deltas.remove(index) {
                        let parsed: Option<Json> = serde_json::from_str(&streamed).ok();
                        if parsed.as_ref() != Some(&call.args) {
                            return Verdict::Fail(format!(
                                "{scenario:?}: block {index}: arguments {} differ from the streamed {streamed:?}",
                                call.args
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if checked {
        Verdict::Pass
    } else {
        Verdict::Fail("no tool call was streamed".into())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::conformance::registry::INVARIANTS;
    use crate::provider::{Level, Meta, ToolCall, ToolCallId, Usage};

    fn start() -> StreamEvent {
        StreamEvent::Start {
            meta: Meta::default(),
        }
    }

    fn stop(reason: StopReason) -> StreamEvent {
        StreamEvent::Stop {
            reason,
            state: None,
        }
    }

    fn text_stream(text: &str) -> Vec<StreamEvent> {
        vec![
            start(),
            StreamEvent::TextDelta {
                index: 0,
                text: text.into(),
            },
            StreamEvent::BlockDone {
                index: 0,
                content: Content::text(text),
            },
            StreamEvent::Usage(Usage::new(10, 2)),
            stop(StopReason::EndTurn),
        ]
    }

    fn call_blocks(cities: &[&str]) -> Vec<StreamEvent> {
        let mut events = vec![start()];
        for (at, city) in cities.iter().enumerate() {
            let index = u32::try_from(at).unwrap_or_default();
            let args = json!({ "city": city });
            events.extend([
                StreamEvent::ToolCallStart {
                    index,
                    id: ToolCallId::new(format!("call_{at}")),
                    name: WEATHER.into(),
                    executor: Executor::Client,
                },
                StreamEvent::ToolCallDelta {
                    index,
                    json: args.to_string(),
                },
                StreamEvent::ToolCallEnd { index },
                StreamEvent::BlockDone {
                    index,
                    content: Content::ToolCall(ToolCall::new(format!("call_{at}"), WEATHER, args)),
                },
            ]);
        }
        events.extend([
            StreamEvent::Usage(Usage::new(10, 5)),
            stop(StopReason::ToolUse),
        ]);
        events
    }

    fn ok(events: Vec<StreamEvent>) -> Observation {
        Observation {
            events,
            error: None,
        }
    }

    /// A provider that does everything right.
    fn good() -> BTreeMap<Scenario, Observation> {
        BTreeMap::from([
            (Scenario::Text, ok(text_stream("Hello!"))),
            (Scenario::Tool, ok(call_blocks(&["Paris"]))),
            (Scenario::Parallel, ok(call_blocks(&["Paris", "Tokyo"]))),
            (Scenario::ToolResult, ok(text_stream("Sunny."))),
            (
                Scenario::UnknownModel,
                Observation {
                    events: Vec::new(),
                    error: Some(Error::new(ErrorKind::InvalidRequest, "no such model")),
                },
            ),
        ])
    }

    /// For each invariant, a provider broken in exactly that way.
    fn broken(id: &str) -> BTreeMap<Scenario, Observation> {
        let mut seen = good();
        let mut edit = |scenario: Scenario, change: &dyn Fn(&mut Observation)| {
            if let Some(o) = seen.get_mut(&scenario) {
                change(o);
            }
        };
        match id {
            "stream.start" => edit(Scenario::Text, &|o| {
                o.events.remove(0);
            }),
            "stream.stop" => edit(Scenario::Text, &|o| {
                o.events.push(stop(StopReason::EndTurn));
            }),
            "stream.blocks" => edit(Scenario::Text, &|o| {
                o.events.insert(
                    3,
                    StreamEvent::TextDelta {
                        index: 0,
                        text: "late".into(),
                    },
                );
            }),
            "stream.block-content" => edit(Scenario::Text, &|o| {
                o.events[2] = StreamEvent::BlockDone {
                    index: 0,
                    content: Content::text("Hello"),
                };
            }),
            "usage.monotonic" => edit(Scenario::Text, &|o| {
                o.events.insert(4, StreamEvent::Usage(Usage::new(1, 1)));
            }),
            "usage.reported" => edit(Scenario::Text, &|o| {
                o.events.retain(|e| !matches!(e, StreamEvent::Usage(_)));
            }),
            "text.answer" => edit(Scenario::Text, &|o| *o = ok(text_stream(""))),
            "stop.end-turn" => edit(Scenario::Text, &|o| {
                *o.events.last_mut().unwrap_or(&mut start()) = stop(StopReason::MaxTokens);
            }),
            "error.classified" => edit(Scenario::UnknownModel, &|o| {
                o.error = Some(Error::new(ErrorKind::Provider, "500"));
            }),
            "tools.pairs" => edit(Scenario::Tool, &|o| {
                o.events.remove(3);
            }),
            "tools.call" => edit(Scenario::Tool, &|o| *o = ok(text_stream("Paris is sunny."))),
            "tools.args" => edit(Scenario::Tool, &|o| {
                o.events[2] = StreamEvent::ToolCallDelta {
                    index: 0,
                    json: "{\"city\":\"Lyon\"}".into(),
                };
            }),
            "stop.tool-use" => edit(Scenario::Tool, &|o| {
                *o.events.last_mut().unwrap_or(&mut start()) = stop(StopReason::EndTurn);
            }),
            "tools.parallel" => edit(Scenario::Parallel, &|o| *o = ok(call_blocks(&["Paris"]))),
            "tools.result" => edit(Scenario::ToolResult, &|o| {
                o.error = Some(Error::new(
                    ErrorKind::InvalidRequest,
                    "tool role not accepted",
                ));
            }),
            other => panic!("no broken provider for `{other}`: add one"),
        }
        seen
    }

    #[test]
    fn a_provider_that_does_everything_right_reaches_the_highest_sealed_level() {
        let report = check(&good());
        assert_eq!(report.failures().count(), 0, "{report}");
        assert_eq!(report.level(), Some(Level::Tools));
    }

    /// Every invariant can fail: a provider broken in its way fails it, and the level drops below
    /// the invariant's.
    #[test]
    fn every_invariant_can_fail() {
        for invariant in INVARIANTS {
            let report = check(&broken(invariant.id));
            let failed: Vec<_> = report.failures().map(|e| e.invariant.id).collect();
            assert!(failed.contains(&invariant.id), "{}: {report}", invariant.id);
            assert!(
                report.level() < Some(invariant.level),
                "{}: {report}",
                invariant.id
            );
        }
    }

    #[test]
    fn a_provider_without_tools_reaches_l1() {
        let mut seen = good();
        for scenario in [Scenario::Tool, Scenario::Parallel, Scenario::ToolResult] {
            seen.insert(
                scenario,
                Observation {
                    events: Vec::new(),
                    error: Some(Error::new(
                        ErrorKind::InvalidRequest,
                        "tools are not supported",
                    )),
                },
            );
        }
        assert_eq!(check(&seen).level(), Some(Level::Text));
    }
}
