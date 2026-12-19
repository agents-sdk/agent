//! Event, snapshot, journal-entry and checkpoint wire v1: the JSON form of the agent's events,
//! snapshots and durable state. Pure.
//!
//! Same rules as messages (`provider::wire`): every object carries `"v": 1`; read leniently (an
//! event this version cannot read becomes [`Event::Raw`], unknown fields are ignored); write
//! strictly; a newer `v` is refused. Application messages `M` are written by their own `Serialize`.

use serde::de::{DeserializeOwned, Error as _};
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::event::{Event, ModelCall, Outcome, Summary};
use super::journal::{Checkpoint, Entry, OpenTurn};
use super::snapshot::Snapshot;
use crate::provider::wire::{
    Obj, VERSION, check_version, content_from_json, content_to_json, event_head, meta_from_json,
    meta_to_json, stop_reason_from_name, stop_reason_name, transport_fields, transport_from_json,
    unknown_event_from_json, unknown_event_to_json, usage_from_json, usage_to_json, warning_fields,
    warning_from_json,
};
use crate::provider::{Content, Json, Message, ModelId, ToolCall, ToolCallId, ToolResult, Usage};
use std::collections::BTreeMap;

// ---------- events ----------

fn event_to_json<M: Serialize>(event: &Event<M>) -> Result<Json, serde_json::Error> {
    let (kind, fields): (&str, Vec<(&str, Json)>) = match event {
        Event::Text(text) => ("text", vec![("text", text.clone().into())]),
        Event::Thinking(text) => ("thinking", vec![("text", text.clone().into())]),
        Event::ToolCall(call) => (
            "tool_call",
            vec![("call", content_to_json(&Content::ToolCall(call.clone())))],
        ),
        Event::ToolProgress { id, data } => (
            "tool_progress",
            vec![("id", id.as_str().into()), ("data", data.clone())],
        ),
        Event::ToolInput { id, delta } => (
            "tool_input",
            vec![("id", id.as_str().into()), ("delta", delta.clone().into())],
        ),
        Event::ToolResult(result) => (
            "tool_result",
            vec![(
                "result",
                content_to_json(&Content::ToolResult(result.clone())),
            )],
        ),
        Event::Committed(messages) => {
            ("committed", vec![("messages", messages_to_json(messages)?)])
        }
        Event::Compacted(messages) => {
            ("compacted", vec![("messages", messages_to_json(messages)?)])
        }
        Event::TurnStart { turn, model } => (
            "turn_start",
            vec![("turn", (*turn).into()), ("model", model.as_str().into())],
        ),
        Event::TurnDone { usage } => ("turn_done", vec![("usage", usage_to_json(usage))]),
        Event::Suspended(checkpoint) => (
            "suspended",
            vec![("checkpoint", checkpoint_to_json(checkpoint)?)],
        ),
        Event::Resumed { turns, usage } => (
            "resumed",
            vec![("turns", (*turns).into()), ("usage", usage_to_json(usage))],
        ),
        Event::ModelCall(call) => ("model_call", model_call_fields(call)),
        Event::ToolStart { id, at } => (
            "tool_start",
            vec![("id", id.as_str().into()), ("at_ms", unix_ms(*at).into())],
        ),
        Event::ToolDone { id, duration } => (
            "tool_done",
            vec![("id", id.as_str().into()), ("duration_ms", ms(*duration))],
        ),
        Event::Done(summary) => ("done", vec![("summary", summary_to_json(summary)?)]),
        Event::Warning(warning) => ("warning", warning_fields(warning)),
        Event::Raw(unknown) => return Ok(unknown_event_to_json(unknown)),
    };
    let mut obj = event_head(kind);
    for (key, value) in fields {
        obj.insert(key.into(), value);
    }
    Ok(Json::Object(obj))
}

/// Times on the wire: instants as integer milliseconds since the Unix epoch (`*_ms`), durations as
/// milliseconds with a fraction.
fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn from_unix_ms(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

fn ms(duration: Duration) -> Json {
    (duration.as_secs_f64() * 1000.0).into()
}

fn duration_from(v: Option<&Json>) -> Option<Duration> {
    let ms = v?.as_f64()?;
    Duration::try_from_secs_f64(ms / 1000.0).ok()
}

fn model_call_fields(call: &ModelCall) -> Vec<(&'static str, Json)> {
    let mut fields = vec![
        ("turn", call.turn.into()),
        ("model", call.model.as_str().into()),
        ("meta", Json::Object(meta_to_json(&call.meta))),
        ("usage", usage_to_json(&call.usage)),
        ("started_ms", unix_ms(call.started).into()),
        ("duration_ms", ms(call.duration)),
    ];
    if let Some(transport) = &call.transport {
        fields.push((
            "transport",
            Json::Object(
                transport_fields(transport)
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v))
                    .collect(),
            ),
        ));
    }
    if let Some(stop) = &call.stop {
        fields.push(("stop", stop_reason_name(stop).into()));
    }
    if let Some(first) = call.first_output {
        fields.push(("first_output_ms", ms(first)));
    }
    fields
}

fn model_call_from_json(obj: &Obj) -> Option<ModelCall> {
    Some(ModelCall {
        turn: u32::try_from(obj.get("turn")?.as_u64()?).ok()?,
        model: ModelId::parse(obj.get("model")?.as_str()?).ok()?,
        meta: obj
            .get("meta")
            .and_then(Json::as_object)
            .map(meta_from_json)
            .unwrap_or_default(),
        transport: obj
            .get("transport")
            .and_then(Json::as_object)
            .and_then(transport_from_json),
        usage: obj
            .get("usage")
            .and_then(usage_from_json)
            .unwrap_or_default(),
        stop: obj
            .get("stop")
            .and_then(Json::as_str)
            .map(stop_reason_from_name),
        started: from_unix_ms(obj.get("started_ms")?.as_u64()?),
        duration: duration_from(obj.get("duration_ms"))?,
        first_output: duration_from(obj.get("first_output_ms")),
    })
}

fn messages_to_json<M: Serialize>(messages: &[M]) -> Result<Json, serde_json::Error> {
    messages
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map(Json::Array)
}

fn summary_to_json(summary: &Summary) -> Result<Json, serde_json::Error> {
    let mut obj = Obj::new();
    obj.insert("message".into(), serde_json::to_value(&summary.message)?);
    obj.insert("usage".into(), usage_to_json(&summary.usage));
    obj.insert("turns".into(), summary.turns.into());
    obj.insert("outcome".into(), outcome_name(summary.outcome).into());
    Ok(Json::Object(obj))
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "completed",
        Outcome::Stopped => "stopped",
        Outcome::Terminated => "terminated",
        Outcome::MaxTurns => "max_turns",
        Outcome::Aborted => "aborted",
        Outcome::Failed => "failed",
        Outcome::Suspended => "suspended",
    }
}

fn outcome_from_name(name: &str) -> Option<Outcome> {
    Some(match name {
        "completed" => Outcome::Completed,
        "stopped" => Outcome::Stopped,
        "terminated" => Outcome::Terminated,
        "max_turns" => Outcome::MaxTurns,
        "aborted" => Outcome::Aborted,
        "failed" => Outcome::Failed,
        "suspended" => Outcome::Suspended,
        _ => return None,
    })
}

/// Only a newer wire version, or an application message that does not read, is an error; any other
/// event this version cannot read becomes `Event::Raw`.
fn event_from_json<M: DeserializeOwned>(v: Json) -> Result<Event<M>, String> {
    if let Json::Object(obj) = &v {
        check_version(obj)?;
    }
    match known_event(&v)? {
        Some(event) => Ok(event),
        None => Ok(Event::Raw(unknown_event_from_json(v))),
    }
}

fn known_event<M: DeserializeOwned>(v: &Json) -> Result<Option<Event<M>>, String> {
    let Some(obj) = v.as_object() else {
        return Ok(None);
    };
    let text = |key: &str| obj.get(key).and_then(Json::as_str).map(str::to_owned);
    let event = match obj.get("type").and_then(Json::as_str) {
        Some("text") => text("text").map(Event::Text),
        Some("thinking") => text("text").map(Event::Thinking),
        Some("tool_call") => match obj.get("call").cloned().map(content_from_json) {
            Some(Content::ToolCall(call)) => Some(Event::ToolCall(call)),
            _ => None,
        },
        Some("tool_input") => text("id")
            .zip(text("delta"))
            .map(|(id, delta)| Event::ToolInput {
                id: ToolCallId::new(id),
                delta,
            }),
        Some("tool_progress") => text("id").map(|id| Event::ToolProgress {
            id: ToolCallId::new(id),
            data: obj.get("data").cloned().unwrap_or(Json::Null),
        }),
        Some("tool_result") => match obj.get("result").cloned().map(content_from_json) {
            Some(Content::ToolResult(result)) => Some(Event::ToolResult(result)),
            _ => None,
        },
        Some("warning") => warning_from_json(obj).map(Event::Warning),
        Some("committed") => messages_from_json(obj.get("messages"))?.map(Event::Committed),
        Some("compacted") => messages_from_json(obj.get("messages"))?.map(Event::Compacted),
        // A checkpoint is state to resume from: one that does not read is an error, not `Raw`.
        Some("suspended") => Some(Event::Suspended(checkpoint_from_json(
            obj.get("checkpoint").cloned().unwrap_or(Json::Null),
        )?)),
        Some("turn_start") => obj
            .get("turn")
            .and_then(Json::as_u64)
            .and_then(|turn| u32::try_from(turn).ok())
            .zip(
                obj.get("model")
                    .and_then(Json::as_str)
                    .and_then(|id| ModelId::parse(id).ok()),
            )
            .map(|(turn, model)| Event::TurnStart { turn, model }),
        Some("model_call") => model_call_from_json(obj).map(Event::ModelCall),
        Some("resumed") => obj
            .get("turns")
            .and_then(Json::as_u64)
            .and_then(|turns| u32::try_from(turns).ok())
            .map(|turns| Event::Resumed {
                turns,
                usage: obj
                    .get("usage")
                    .and_then(usage_from_json)
                    .unwrap_or_default(),
            }),
        Some("tool_start") => {
            text("id")
                .zip(obj.get("at_ms").and_then(Json::as_u64))
                .map(|(id, at)| Event::ToolStart {
                    id: ToolCallId::new(id),
                    at: from_unix_ms(at),
                })
        }
        Some("tool_done") => {
            text("id")
                .zip(duration_from(obj.get("duration_ms")))
                .map(|(id, duration)| Event::ToolDone {
                    id: ToolCallId::new(id),
                    duration,
                })
        }
        Some("turn_done") => obj
            .get("usage")
            .and_then(usage_from_json)
            .map(|usage| Event::TurnDone { usage }),
        Some("done") => obj
            .get("summary")
            .and_then(summary_from_json)
            .map(Event::Done),
        _ => None,
    };
    Ok(event)
}

/// History events carry application messages: one that does not read is an error, because
/// dropping it would change the history a subscriber rebuilds.
fn messages_from_json<M: DeserializeOwned>(v: Option<&Json>) -> Result<Option<Vec<M>>, String> {
    let Some(Json::Array(items)) = v else {
        return Ok(None);
    };
    items
        .iter()
        .map(|item| serde_json::from_value(item.clone()).map_err(|e| e.to_string()))
        .collect::<Result<Vec<M>, String>>()
        .map(Some)
}

fn summary_from_json(v: &Json) -> Option<Summary> {
    let obj = v.as_object()?;
    Some(Summary {
        message: serde_json::from_value::<Message>(obj.get("message")?.clone()).ok()?,
        usage: obj
            .get("usage")
            .and_then(usage_from_json)
            .unwrap_or_default(),
        turns: u32::try_from(obj.get("turns").and_then(Json::as_u64).unwrap_or(0)).ok()?,
        outcome: outcome_from_name(obj.get("outcome")?.as_str()?)?,
    })
}

// ---------- snapshots ----------

fn snapshot_to_json<M: Serialize>(snapshot: &Snapshot<M>) -> Result<Json, serde_json::Error> {
    let mut obj = Obj::new();
    obj.insert("v".into(), VERSION.into());
    obj.insert("history".into(), messages_to_json(&snapshot.history)?);
    obj.insert("queued".into(), messages_to_json(&snapshot.queued)?);
    Ok(Json::Object(obj))
}

fn snapshot_from_json<M: DeserializeOwned>(v: Json) -> Result<Snapshot<M>, String> {
    let Json::Object(obj) = v else {
        return Err("a snapshot must be a JSON object".into());
    };
    check_version(&obj)?;
    let history = messages_from_json(obj.get("history"))?
        .ok_or("a snapshot needs `history`, an array of messages")?;
    let queued = match obj.get("queued") {
        None | Some(Json::Null) => Vec::new(),
        queued => messages_from_json(queued)?.ok_or("`queued` must be an array of messages")?,
    };
    Ok(Snapshot::new(history).with_queued(queued))
}

// ---------- journal entries and checkpoints ----------
//
// Unlike events, an entry or checkpoint this version cannot read is an error, never skipped:
// dropping one would change the state a resumed run starts from.

fn calls_to_json(calls: &[ToolCall]) -> Json {
    calls
        .iter()
        .map(|c| content_to_json(&Content::ToolCall(c.clone())))
        .collect()
}

fn calls_from_json(v: Option<&Json>) -> Result<Vec<ToolCall>, String> {
    let Some(Json::Array(items)) = v else {
        return Err("`calls` must be an array of tool calls".into());
    };
    items
        .iter()
        .map(|item| match content_from_json(item.clone()) {
            Content::ToolCall(call) => Ok(call),
            _ => Err(format!("not a tool call: {item}")),
        })
        .collect()
}

fn result_to_json(result: &ToolResult) -> Json {
    content_to_json(&Content::ToolResult(result.clone()))
}

fn result_from_json(v: Option<&Json>) -> Result<ToolResult, String> {
    match v.cloned().map(content_from_json) {
        Some(Content::ToolResult(result)) => Ok(result),
        _ => Err("`result` must be a tool result".into()),
    }
}

fn ids_to_json<'a>(ids: impl Iterator<Item = &'a ToolCallId>) -> Json {
    ids.map(|id| Json::from(id.as_str())).collect()
}

/// An array of call IDs; `None` if `v` is not one.
fn ids_from_json(v: Option<&Json>) -> Option<Vec<ToolCallId>> {
    v?.as_array()?
        .iter()
        .map(|id| id.as_str().map(ToolCallId::new))
        .collect()
}

fn u32_field(obj: &Obj, key: &str) -> Result<u32, String> {
    obj.get(key)
        .and_then(Json::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("`{key}` must be a non-negative integer"))
}

fn usage_field(obj: &Obj) -> Usage {
    obj.get("usage")
        .and_then(usage_from_json)
        .unwrap_or_default()
}

fn message_field(obj: &Obj) -> Result<Message, String> {
    serde_json::from_value(obj.get("message").cloned().ok_or("`message` is missing")?)
        .map_err(|e| e.to_string())
}

fn entry_to_json<M: Serialize>(entry: &Entry<M>) -> Result<Json, serde_json::Error> {
    let (kind, fields): (&str, Vec<(&str, Json)>) = match entry {
        Entry::Committed {
            messages,
            turn,
            usage,
        } => (
            "committed",
            vec![
                ("messages", messages_to_json(messages)?),
                ("turn", (*turn).into()),
                ("usage", usage_to_json(usage)),
            ],
        ),
        Entry::Compacted(messages) => {
            ("compacted", vec![("messages", messages_to_json(messages)?)])
        }
        Entry::Response {
            turn,
            message,
            calls,
            usage,
        } => (
            "response",
            vec![
                ("turn", (*turn).into()),
                ("message", serde_json::to_value(message)?),
                ("calls", calls_to_json(calls)),
                ("usage", usage_to_json(usage)),
            ],
        ),
        Entry::Suspended { calls } => ("suspended", vec![("calls", ids_to_json(calls.iter()))]),
        Entry::Started { id, attempt } => (
            "started",
            vec![("id", id.as_str().into()), ("attempt", (*attempt).into())],
        ),
        Entry::Finished { result, terminate } => {
            let mut fields = vec![("result", result_to_json(result))];
            if *terminate {
                fields.push(("terminate", true.into()));
            }
            ("finished", fields)
        }
    };
    let mut obj = event_head(kind);
    for (key, value) in fields {
        obj.insert(key.into(), value);
    }
    Ok(Json::Object(obj))
}

fn entry_from_json<M: DeserializeOwned>(v: Json) -> Result<Entry<M>, String> {
    let Json::Object(obj) = v else {
        return Err("a journal entry must be a JSON object".into());
    };
    check_version(&obj)?;
    let messages = |key: &str| {
        messages_from_json(obj.get(key))?.ok_or_else(|| format!("`{key}` must be an array"))
    };
    match obj.get("type").and_then(Json::as_str) {
        Some("committed") => Ok(Entry::Committed {
            messages: messages("messages")?,
            turn: u32_field(&obj, "turn")?,
            usage: usage_field(&obj),
        }),
        Some("compacted") => Ok(Entry::Compacted(messages("messages")?)),
        Some("response") => Ok(Entry::Response {
            turn: u32_field(&obj, "turn")?,
            message: message_field(&obj)?,
            calls: calls_from_json(obj.get("calls"))?,
            usage: usage_field(&obj),
        }),
        Some("suspended") => Ok(Entry::Suspended {
            calls: ids_from_json(obj.get("calls")).ok_or("`calls` must be an array of IDs")?,
        }),
        Some("started") => Ok(Entry::Started {
            id: ToolCallId::new(
                obj.get("id")
                    .and_then(Json::as_str)
                    .ok_or("`id` must be a string")?,
            ),
            attempt: u32_field(&obj, "attempt")?,
        }),
        Some("finished") => Ok(Entry::Finished {
            result: result_from_json(obj.get("result"))?,
            terminate: obj
                .get("terminate")
                .and_then(Json::as_bool)
                .unwrap_or(false),
        }),
        other => Err(format!("unknown journal entry type {other:?}")),
    }
}

fn checkpoint_to_json<M: Serialize>(c: &Checkpoint<M>) -> Result<Json, serde_json::Error> {
    let (history, turn, usage, open) = c.parts();
    let mut obj = Obj::new();
    obj.insert("v".into(), VERSION.into());
    obj.insert("history".into(), messages_to_json(history)?);
    obj.insert("turn".into(), turn.into());
    obj.insert("usage".into(), usage_to_json(usage));
    if let Some(open) = open {
        let mut o = Obj::new();
        o.insert("message".into(), serde_json::to_value(&open.message)?);
        o.insert("calls".into(), calls_to_json(&open.calls));
        let started: Vec<Json> = open
            .started
            .iter()
            .map(|(id, attempt)| serde_json::json!({ "id": id.as_str(), "attempt": attempt }))
            .collect();
        o.insert("started".into(), started.into());
        let results: Vec<Json> = open.results.values().map(result_to_json).collect();
        o.insert("results".into(), results.into());
        if !open.terminating.is_empty() {
            o.insert("terminating".into(), ids_to_json(open.terminating.iter()));
        }
        if !open.awaiting.is_empty() {
            o.insert("awaiting".into(), ids_to_json(open.awaiting.iter()));
        }
        obj.insert("open".into(), Json::Object(o));
    }
    Ok(Json::Object(obj))
}

fn checkpoint_from_json<M: DeserializeOwned>(v: Json) -> Result<Checkpoint<M>, String> {
    let Json::Object(obj) = v else {
        return Err("a checkpoint must be a JSON object".into());
    };
    check_version(&obj)?;
    let history = messages_from_json(obj.get("history"))?
        .ok_or("a checkpoint needs `history`, an array of messages")?;
    let turn = match obj.get("turn") {
        None => 0,
        Some(_) => u32_field(&obj, "turn")?,
    };
    let open = match obj.get("open") {
        None | Some(Json::Null) => None,
        Some(Json::Object(o)) => {
            let mut started = BTreeMap::new();
            for item in o
                .get("started")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                let item = item.as_object().ok_or("`started` holds objects")?;
                let id = item
                    .get("id")
                    .and_then(Json::as_str)
                    .ok_or("a started call needs an `id`")?;
                started.insert(ToolCallId::new(id), u32_field(item, "attempt")?);
            }
            let mut results = BTreeMap::new();
            for item in o
                .get("results")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                let result = result_from_json(Some(item))?;
                results.insert(result.call_id.clone(), result);
            }
            let ids = |key: &str| {
                ids_from_json(o.get(key))
                    .unwrap_or_default()
                    .into_iter()
                    .collect()
            };
            Some(OpenTurn {
                message: message_field(o)?,
                calls: calls_from_json(o.get("calls"))?,
                started,
                results,
                terminating: ids("terminating"),
                awaiting: ids("awaiting"),
            })
        }
        Some(_) => return Err("`open` must be an object".into()),
    };
    Ok(Checkpoint::from_parts(
        history,
        turn,
        usage_field(&obj),
        open,
    ))
}

// ---------- serde ----------

impl<M: Serialize> Serialize for Event<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        event_to_json(self)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de, M: DeserializeOwned> Deserialize<'de> for Event<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        event_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl Serialize for Summary {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        summary_to_json(self)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Summary {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        summary_from_json(&Json::deserialize(deserializer)?)
            .ok_or_else(|| D::Error::custom("not a v1 summary"))
    }
}

impl<M: Serialize> Serialize for Snapshot<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        snapshot_to_json(self)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de, M: DeserializeOwned> Deserialize<'de> for Snapshot<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        snapshot_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl<M: Serialize> Serialize for Entry<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        entry_to_json(self)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de, M: DeserializeOwned> Deserialize<'de> for Entry<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        entry_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl<M: Serialize> Serialize for Checkpoint<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        checkpoint_to_json(self)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de, M: DeserializeOwned> Deserialize<'de> for Checkpoint<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        checkpoint_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::provider::{ToolCall, ToolResult, Unknown, Usage};

    fn every_event() -> Vec<Event> {
        vec![
            Event::Thinking("hm".into()),
            Event::Text("Let me check.".into()),
            Event::ToolCall(ToolCall::new(
                "call_1",
                "weather",
                json!({ "city": "Shanghai" }),
            )),
            Event::ToolProgress {
                id: ToolCallId::new("call_1"),
                data: json!({ "percent": 50 }),
            },
            Event::ToolResult(ToolResult::text("call_1", "Sunny")),
            Event::Committed(vec![Message::user("hi"), Message::assistant("hello")]),
            Event::Compacted(vec![Message::user("summary")]),
            Event::TurnDone {
                usage: Usage::new(10, 5),
            },
            Event::Done(Summary {
                message: Message::assistant("Sunny"),
                usage: Usage::new(20, 9).with_cost(0.25),
                turns: 2,
                outcome: Outcome::MaxTurns,
            }),
            Event::Raw(Unknown::new("ping", json!({ "x": 1 })).with_provider("openai")),
        ]
    }

    #[test]
    fn roundtrips_every_event() {
        for event in every_event() {
            let v = serde_json::to_value(&event).unwrap();
            assert_eq!(v["v"], 1, "{v}");
            let back: Event = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(back, event, "{v}");
        }
    }

    #[test]
    fn an_event_this_version_cannot_read_becomes_raw() {
        for v in [
            json!({ "v": 1, "type": "handoff", "to": "researcher" }),
            json!({ "v": 1, "type": "done", "summary": { "outcome": "paused" } }),
        ] {
            let event: Event = serde_json::from_value(v.clone()).unwrap();
            assert!(matches!(&event, Event::Raw(_)), "{v} → {event:?}");
        }
        let newer = json!({ "v": 2, "type": "text", "text": "x" });
        assert!(serde_json::from_value::<Event>(newer).is_err());
    }

    #[test]
    fn a_history_message_that_does_not_read_is_an_error() {
        let v = json!({ "v": 1, "type": "committed", "messages": [{ "role": "robot" }] });
        assert!(serde_json::from_value::<Event>(v).is_err());
    }

    #[test]
    fn snapshot_reads_without_queued_and_refuses_newer_versions() {
        let s: Snapshot =
            serde_json::from_value(json!({ "v": 1, "history": [], "future": true })).unwrap();
        assert_eq!(s, Snapshot::new(Vec::new()));
        assert!(serde_json::from_value::<Snapshot>(json!({ "v": 2, "history": [] })).is_err());
        assert!(serde_json::from_value::<Snapshot>(json!({ "v": 1 })).is_err());
    }

    fn every_entry() -> Vec<Entry> {
        let call = ToolCall::new("c1", "send", json!({ "to": "ada" }));
        vec![
            Entry::Committed {
                messages: vec![Message::user("hi")],
                turn: 0,
                usage: Usage::default(),
            },
            Entry::Compacted(vec![Message::user("summary")]),
            Entry::Response {
                turn: 1,
                message: Message::assistant("").with(Content::ToolCall(call.clone())),
                calls: vec![call],
                usage: Usage::new(10, 5),
            },
            Entry::Started {
                id: ToolCallId::new("c1"),
                attempt: 1,
            },
            Entry::Finished {
                result: ToolResult::text("c1", "sent"),
                terminate: true,
            },
        ]
    }

    #[test]
    fn roundtrips_every_entry_and_its_checkpoint() {
        let mut checkpoint = Checkpoint::default();
        for entry in every_entry() {
            let v = serde_json::to_value(&entry).unwrap();
            assert_eq!(v["v"], 1, "{v}");
            let back: Entry = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(back, entry, "{v}");
            checkpoint = checkpoint.apply(entry);
            let v = serde_json::to_value(&checkpoint).unwrap();
            let back: Checkpoint = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(back, checkpoint, "{v}");
        }
    }

    #[test]
    fn an_entry_this_version_cannot_read_is_an_error() {
        for v in [
            json!({ "v": 1, "type": "handoff" }),
            json!({ "v": 2, "type": "started", "id": "c1", "attempt": 1 }),
            json!({ "v": 1, "type": "started", "id": "c1" }),
        ] {
            assert!(serde_json::from_value::<Entry>(v.clone()).is_err(), "{v}");
        }
        assert!(serde_json::from_value::<Checkpoint>(json!({ "v": 1 })).is_err());
        let c: Checkpoint = serde_json::from_value(json!({ "v": 1, "history": [] })).unwrap();
        assert_eq!(c, Checkpoint::default());
    }
}
