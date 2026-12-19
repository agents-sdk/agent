//! The run's clock: what the shell observes of model calls and tool calls, reported as events
//! (`ModelCall`, `ToolStart`, `ToolDone`). The pure core never sees time; the shell stamps what
//! passes through it.
//!
//! Hides from users: when each stamp is taken. A model call starts when the shell sends it and ends
//! at its `Stop`, its failure, or when the run drops it (an interrupt, the end of the run); a tool
//! call starts when the shell starts its task and ends when the task returns, `after_tool`
//! included.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime};

use super::event::{Event, ModelCall};
use super::step::{Effect, Input};
use crate::provider::{Meta, ModelId, StreamEvent, ToolCallId, TransportInfo, Usage};

/// What the shell has seen of the call in flight.
struct Open {
    turn: u32,
    model: ModelId,
    meta: Meta,
    transport: Option<TransportInfo>,
    usage: Usage,
    started: SystemTime,
    began: Instant,
    first_output: Option<Duration>,
}

impl Open {
    fn close<M>(self, stop: Option<crate::provider::StopReason>) -> Event<M> {
        Event::ModelCall(ModelCall {
            turn: self.turn,
            model: self.model,
            meta: self.meta,
            transport: self.transport,
            usage: self.usage,
            stop,
            started: self.started,
            duration: self.began.elapsed(),
            first_output: self.first_output,
        })
    }
}

#[derive(Default)]
pub(crate) struct Observer {
    turn: u32,
    call: Option<Open>,
    tools: BTreeMap<ToolCallId, Instant>,
}

impl Observer {
    /// The events to send before the shell carries out `effect`.
    pub(crate) fn effect<M>(&mut self, effect: &Effect<M>) -> Vec<Event<M>> {
        match effect {
            Effect::Emit(Event::TurnStart { turn, .. }) => {
                self.turn = *turn;
                Vec::new()
            }
            Effect::CallModel(request, _) => {
                let dropped = self.dropped();
                self.call = Some(Open {
                    turn: self.turn,
                    model: request.model.clone(),
                    meta: Meta::default(),
                    transport: None,
                    usage: Usage::default(),
                    started: SystemTime::now(),
                    began: Instant::now(),
                    first_output: None,
                });
                dropped.into_iter().collect()
            }
            Effect::Prepare(_) | Effect::Finish(_) | Effect::Fail(_) => {
                self.dropped().into_iter().collect()
            }
            Effect::RunTools(calls) => calls
                .iter()
                .map(|(call, _)| {
                    self.tools.insert(call.id.clone(), Instant::now());
                    Event::ToolStart {
                        id: call.id.clone(),
                        at: SystemTime::now(),
                    }
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The event to send before the core reads `input`.
    pub(crate) fn input<M>(&mut self, input: &Input<M>) -> Option<Event<M>> {
        match input {
            Input::Model(event) => {
                let call = self.call.as_mut()?;
                match event {
                    StreamEvent::Start { meta } => call.meta = meta.clone(),
                    StreamEvent::Transport(info) => call.transport = Some(info.clone()),
                    StreamEvent::Usage(usage) => call.usage = usage.clone(),
                    StreamEvent::TextDelta { .. }
                    | StreamEvent::ReasoningDelta { .. }
                    | StreamEvent::ToolCallStart { .. }
                    | StreamEvent::BlockDone { .. } => {
                        call.first_output
                            .get_or_insert_with(|| call.began.elapsed());
                    }
                    StreamEvent::Stop { reason, .. } => {
                        let reason = reason.clone();
                        return self.call.take().map(|call| call.close(Some(reason)));
                    }
                    _ => {}
                }
                None
            }
            Input::ModelFailed(_) => self.call.take().map(|call| call.close(None)),
            Input::ToolFinished(id, _) => {
                let began = self.tools.remove(id)?;
                Some(Event::ToolDone {
                    id: id.clone(),
                    duration: began.elapsed(),
                })
            }
            _ => None,
        }
    }

    /// The call in flight, reported as dropped.
    fn dropped<M>(&mut self) -> Option<Event<M>> {
        self.call.take().map(|call| call.close(None))
    }
}
