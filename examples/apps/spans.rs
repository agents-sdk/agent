//! A sketch of an OpenTelemetry subscriber: run events folded into spans named and attributed by
//! the OpenTelemetry semantic conventions for generative AI. It needs no hook and no clock of its own: every
//! span's start and end come from the events (`ModelCall`, `ToolStart`, `ToolDone`), so it works
//! the same on a live run and on events read back from storage.
//!
//! A real exporter maps each [`Span`] onto the `opentelemetry` API: a span built with its start
//! time (`SpanBuilder::with_start_time`), its attributes, `Status::error` when `error` is set, and
//! ended at its end time (`Span::end_with_timestamp`). That crate is not a dependency here.

use std::collections::BTreeMap;
use std::time::SystemTime;

use agent::Event;
use agent::provider::ToolCallId;

/// One finished span.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// `chat {model}` or `execute_tool {name}`.
    pub name: String,
    pub start: SystemTime,
    pub end: SystemTime,
    /// `gen_ai.*` attributes, as text.
    pub attributes: BTreeMap<&'static str, String>,
    /// The call failed or was dropped.
    pub error: bool,
}

/// Turns a run's events into spans as they arrive.
#[derive(Default)]
pub struct Spans {
    /// Tool names, by call, from `ToolCall`.
    names: BTreeMap<ToolCallId, String>,
    /// Running tool calls and when they started.
    running: BTreeMap<ToolCallId, SystemTime>,
    /// Spans finished so far, in end order.
    pub done: Vec<Span>,
}

impl Spans {
    /// Reads one event.
    pub fn on(&mut self, event: &Event) {
        match event {
            Event::ModelCall(call) => {
                let mut attributes = BTreeMap::from([
                    ("gen_ai.operation.name", "chat".to_owned()),
                    ("gen_ai.request.model", call.model.model().to_owned()),
                    ("gen_ai.provider.name", call.model.provider().to_owned()),
                    ("gen_ai.usage.input_tokens", call.usage.input.to_string()),
                    ("gen_ai.usage.output_tokens", call.usage.output.to_string()),
                ]);
                let meta = [
                    ("gen_ai.response.model", &call.meta.model),
                    ("gen_ai.response.id", &call.meta.response_id),
                ];
                for (key, value) in meta {
                    if let Some(value) = value {
                        attributes.insert(key, value.clone());
                    }
                }
                if let Some(stop) = &call.stop {
                    attributes.insert("gen_ai.response.finish_reasons", format!("{stop:?}"));
                }
                if let Some(status) = call.transport.as_ref().map(|t| t.status) {
                    attributes.insert("http.response.status_code", status.to_string());
                }
                self.done.push(Span {
                    name: format!("chat {}", call.model.model()),
                    start: call.started,
                    end: call.started + call.duration,
                    attributes,
                    error: call.stop.is_none(),
                });
            }
            Event::ToolCall(call) => {
                self.names.insert(call.id.clone(), call.name.clone());
            }
            Event::ToolStart { id, at, .. } => {
                self.running.insert(id.clone(), *at);
            }
            Event::ToolDone { id, duration, .. } => {
                let Some(start) = self.running.remove(id) else {
                    return;
                };
                let name = self.names.get(id).cloned().unwrap_or_default();
                self.done.push(Span {
                    name: format!("execute_tool {name}"),
                    start,
                    end: start + *duration,
                    attributes: BTreeMap::from([
                        ("gen_ai.operation.name", "execute_tool".to_owned()),
                        ("gen_ai.tool.name", name),
                        ("gen_ai.tool.call.id", id.as_str().to_owned()),
                    ]),
                    error: false,
                });
            }
            Event::ToolResult(result) if result.is_error => {
                // The result follows `ToolDone`: mark the tool span it belongs to.
                let id = result.call_id.as_str();
                if let Some(span) = self.done.iter_mut().rev().find(|s| {
                    s.attributes.get("gen_ai.tool.call.id").map(String::as_str) == Some(id)
                }) {
                    span.error = true;
                }
            }
            _ => {}
        }
    }
}
