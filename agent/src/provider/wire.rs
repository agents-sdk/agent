//! wire v1: the JSON form of messages and stream events, defined separately from the Rust types.
//!
//! Read leniently: unknown fields are ignored and unknown content types become
//! [`Content::Unknown`]. Write strictly: only fields defined by v1. The samples in
//! `agent/testdata/wire/v1/` must keep reading back forever.
//!
//! [`Content::Unknown`] is written so that a newer version can still read it natively: content that
//! was read from the wire (no provider recorded, `raw.type` equal to `kind`) is written back verbatim;
//! anything else is wrapped as `{"type": "unknown", "kind", "provider", "raw"}`.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, json};

use super::{
    Annotation, Content, Executor, Json, Media, MediaSource, Message, Meta, ProviderState,
    Reasoning, Role, StopReason, StreamEvent, Text, ToolCall, ToolCallId, ToolResult,
    TransportInfo, Unknown, Usage, Warning,
};

/// The wire version this crate writes and reads.
pub(crate) const VERSION: u64 = 1;

pub(crate) type Obj = Map<String, Json>;

/// Checks an object's `v`: absent or 1 reads; any other version is refused, never guessed at.
pub(crate) fn check_version(obj: &Obj) -> Result<(), String> {
    match obj.get("v") {
        None => Ok(()),
        Some(v) if v.as_u64() == Some(VERSION) => Ok(()),
        Some(v) => Err(format!(
            "unsupported wire version {v}; this version reads v1"
        )),
    }
}

/// A new object with `v` and `type` set: the head of every event.
pub(crate) fn event_head(kind: &str) -> Obj {
    let mut obj = Obj::new();
    obj.insert("v".into(), VERSION.into());
    obj.insert("type".into(), kind.into());
    obj
}

// ---------- write ----------

fn message_to_json(m: &Message) -> Json {
    let mut obj = Obj::new();
    obj.insert("v".into(), VERSION.into());
    obj.insert("role".into(), role_name(m.role).into());
    obj.insert(
        "content".into(),
        Json::Array(m.content.iter().map(content_to_json).collect()),
    );
    let meta = meta_to_json(&m.meta);
    if !meta.is_empty() {
        obj.insert("meta".into(), Json::Object(meta));
    }
    Json::Object(obj)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

pub(crate) fn meta_to_json(meta: &Meta) -> Obj {
    let mut obj = Obj::new();
    put_opt(&mut obj, "provider", meta.provider.as_deref());
    put_opt(&mut obj, "model", meta.model.as_deref());
    put_opt(&mut obj, "response_id", meta.response_id.as_deref());
    put_opt(&mut obj, "request_id", meta.request_id.as_deref());
    if let Some(state) = &meta.state {
        obj.insert(
            "state".into(),
            json!({ "provider": state.provider, "data": state.data }),
        );
    }
    obj
}

fn put_opt(obj: &mut Obj, key: &str, value: Option<&str>) {
    if let Some(v) = value {
        obj.insert(key.into(), v.into());
    }
}

pub(crate) fn content_to_json(c: &Content) -> Json {
    match c {
        Content::Text(t) => {
            let mut obj = typed("text");
            obj.insert("text".into(), t.text.clone().into());
            if !t.annotations.is_empty() {
                obj.insert(
                    "annotations".into(),
                    Json::Array(t.annotations.iter().map(annotation_to_json).collect()),
                );
            }
            Json::Object(obj)
        }
        Content::Image(m) => media_to_json("image", m),
        Content::Document(m) => media_to_json("document", m),
        Content::Audio(m) => media_to_json("audio", m),
        Content::Reasoning(r) => {
            let mut obj = typed("reasoning");
            obj.insert("text".into(), r.text.clone().into());
            put_opt(&mut obj, "signature", r.signature.as_deref());
            put_opt(&mut obj, "encrypted", r.encrypted.as_deref());
            Json::Object(obj)
        }
        Content::ToolCall(call) => {
            let mut obj = typed("tool_call");
            obj.insert("id".into(), call.id.as_str().into());
            obj.insert("name".into(), call.name.clone().into());
            obj.insert("args".into(), call.args.clone());
            obj.insert(
                "executor".into(),
                match call.executor {
                    Executor::Client => "client",
                    Executor::Provider => "provider",
                }
                .into(),
            );
            Json::Object(obj)
        }
        Content::ToolResult(r) => {
            let mut obj = typed("tool_result");
            obj.insert("call_id".into(), r.call_id.as_str().into());
            obj.insert(
                "content".into(),
                Json::Array(r.content.iter().map(content_to_json).collect()),
            );
            obj.insert("is_error".into(), r.is_error.into());
            if let Some(details) = &r.details {
                obj.insert("details".into(), details.clone());
            }
            Json::Object(obj)
        }
        Content::Unknown(u) => unknown_to_json(u),
    }
}

fn typed(kind: &str) -> Obj {
    let mut obj = Obj::new();
    obj.insert("type".into(), kind.into());
    obj
}

fn media_to_json(kind: &str, m: &Media) -> Json {
    let mut obj = typed(kind);
    obj.insert("mime".into(), m.mime.clone().into());
    let source = match &m.source {
        MediaSource::Base64(data) => json!({ "type": "base64", "data": data }),
        MediaSource::Url(url) => json!({ "type": "url", "url": url }),
    };
    obj.insert("source".into(), source);
    Json::Object(obj)
}

fn annotation_to_json(a: &Annotation) -> Json {
    match a {
        Annotation::Citation { url, title, quote } => {
            let mut obj = typed("citation");
            put_opt(&mut obj, "url", url.as_deref());
            put_opt(&mut obj, "title", title.as_deref());
            put_opt(&mut obj, "quote", quote.as_deref());
            Json::Object(obj)
        }
        Annotation::Unknown(u) => unknown_to_json(u),
    }
}

pub(crate) fn unknown_to_json(u: &Unknown) -> Json {
    let verbatim =
        u.provider.is_none() && u.raw.get("type").and_then(Json::as_str) == Some(u.kind.as_str());
    if verbatim {
        return u.raw.clone();
    }
    let mut obj = typed("unknown");
    obj.insert("kind".into(), u.kind.clone().into());
    put_opt(&mut obj, "provider", u.provider.as_deref());
    obj.insert("raw".into(), u.raw.clone());
    Json::Object(obj)
}

// ---------- read ----------

fn message_from_json(v: Json) -> Result<Message, String> {
    let Json::Object(mut obj) = v else {
        return Err("a message must be a JSON object".into());
    };
    check_version(&obj)?;
    let role = match obj.get("role").and_then(Json::as_str) {
        Some("system") => Role::System,
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        Some("tool") => Role::Tool,
        Some(other) => return Err(format!("unknown role `{other}`")),
        None => return Err("missing `role`".into()),
    };
    let content = match obj.remove("content") {
        Some(Json::Array(items)) => items.into_iter().map(content_from_json).collect(),
        Some(Json::String(text)) => vec![Content::text(text)],
        None | Some(Json::Null) => Vec::new(),
        Some(_) => return Err("`content` must be an array".into()),
    };
    let meta = match obj.remove("meta") {
        Some(Json::Object(m)) => meta_from_json(&m),
        _ => Meta::default(),
    };
    Ok(Message {
        role,
        content,
        meta,
    })
}

pub(crate) fn meta_from_json(obj: &Obj) -> Meta {
    let state = obj.get("state").and_then(|s| {
        Some(ProviderState::new(
            s.get("provider")?.as_str()?,
            s.get("data").cloned().unwrap_or(Json::Null),
        ))
    });
    Meta {
        provider: str_field(obj, "provider"),
        model: str_field(obj, "model"),
        response_id: str_field(obj, "response_id"),
        request_id: str_field(obj, "request_id"),
        state,
    }
}

/// The fields of a `transport` object: `status`, and `headers` as `[name, value]` pairs.
pub(crate) fn transport_fields(transport: &TransportInfo) -> Vec<(&'static str, Json)> {
    let headers = transport
        .headers
        .iter()
        .map(|(name, value)| json!([name, value]))
        .collect();
    vec![
        ("status", transport.status.into()),
        ("headers", Json::Array(headers)),
    ]
}

pub(crate) fn transport_from_json(obj: &Obj) -> Option<TransportInfo> {
    let status = u16::try_from(obj.get("status")?.as_u64()?).ok()?;
    let headers = obj
        .get("headers")
        .and_then(Json::as_array)
        .map_or(&[][..], Vec::as_slice);
    Some(
        headers
            .iter()
            .fold(TransportInfo::new(status), |info, pair| {
                match (
                    pair.get(0).and_then(Json::as_str),
                    pair.get(1).and_then(Json::as_str),
                ) {
                    (Some(name), Some(value)) => info.with_header(name, value),
                    _ => info,
                }
            }),
    )
}

pub(crate) fn str_field(obj: &Obj, key: &str) -> Option<String> {
    obj.get(key).and_then(Json::as_str).map(str::to_owned)
}

/// Never fails: anything that is not a recognizable v1 content block becomes `Content::Unknown`.
pub(crate) fn content_from_json(v: Json) -> Content {
    known_content(&v).unwrap_or_else(|| Content::Unknown(unknown_from_json(v)))
}

fn known_content(v: &Json) -> Option<Content> {
    let obj = v.as_object()?;
    Some(match obj.get("type")?.as_str()? {
        "text" => Content::Text(Text {
            text: obj.get("text")?.as_str()?.to_owned(),
            annotations: match obj.get("annotations") {
                Some(Json::Array(items)) => {
                    items.iter().cloned().map(annotation_from_json).collect()
                }
                _ => Vec::new(),
            },
        }),
        "image" => Content::Image(media_from_json(obj)?),
        "document" => Content::Document(media_from_json(obj)?),
        "audio" => Content::Audio(media_from_json(obj)?),
        "reasoning" => Content::Reasoning(Reasoning {
            text: str_field(obj, "text").unwrap_or_default(),
            signature: str_field(obj, "signature"),
            encrypted: str_field(obj, "encrypted"),
        }),
        "tool_call" => Content::ToolCall(ToolCall {
            id: ToolCallId::new(obj.get("id")?.as_str()?),
            name: obj.get("name")?.as_str()?.to_owned(),
            args: obj.get("args").cloned().unwrap_or(Json::Object(Obj::new())),
            executor: match obj.get("executor").and_then(Json::as_str) {
                None | Some("client") => Executor::Client,
                Some("provider") => Executor::Provider,
                Some(_) => return None,
            },
        }),
        "tool_result" => Content::ToolResult(ToolResult {
            call_id: ToolCallId::new(obj.get("call_id")?.as_str()?),
            content: match obj.get("content") {
                Some(Json::Array(items)) => items.iter().cloned().map(content_from_json).collect(),
                Some(Json::String(text)) => vec![Content::text(text.clone())],
                _ => Vec::new(),
            },
            is_error: obj.get("is_error").and_then(Json::as_bool).unwrap_or(false),
            details: obj.get("details").cloned(),
        }),
        "unknown" => Content::Unknown(wrapped_unknown(obj)?),
        _ => return None,
    })
}

fn media_from_json(obj: &Obj) -> Option<Media> {
    let mime = obj.get("mime")?.as_str()?.to_owned();
    let source = obj.get("source")?;
    let source = match source.get("type")?.as_str()? {
        "base64" => MediaSource::Base64(source.get("data")?.as_str()?.to_owned()),
        "url" => MediaSource::Url(source.get("url")?.as_str()?.to_owned()),
        _ => return None,
    };
    Some(Media { mime, source })
}

fn annotation_from_json(v: Json) -> Annotation {
    let known = v
        .as_object()
        .and_then(|obj| match obj.get("type")?.as_str()? {
            "citation" => Some(Annotation::Citation {
                url: str_field(obj, "url"),
                title: str_field(obj, "title"),
                quote: str_field(obj, "quote"),
            }),
            "unknown" => wrapped_unknown(obj).map(Annotation::Unknown),
            _ => None,
        });
    known.unwrap_or_else(|| Annotation::Unknown(unknown_from_json(v)))
}

pub(crate) fn wrapped_unknown(obj: &Obj) -> Option<Unknown> {
    Some(Unknown {
        provider: str_field(obj, "provider"),
        kind: obj.get("kind")?.as_str()?.to_owned(),
        raw: obj.get("raw").cloned().unwrap_or(Json::Null),
    })
}

pub(crate) fn unknown_from_json(v: Json) -> Unknown {
    let kind = v
        .get("type")
        .and_then(Json::as_str)
        .unwrap_or("unknown")
        .to_owned();
    Unknown {
        provider: None,
        kind,
        raw: v,
    }
}

// ---------- stream events ----------

fn stream_event_to_json(event: &StreamEvent) -> Json {
    let (kind, fields): (&str, Vec<(&str, Json)>) = match event {
        StreamEvent::Start { meta } => ("start", vec![("meta", Json::Object(meta_to_json(meta)))]),
        StreamEvent::TextDelta { index, text } => (
            "text_delta",
            vec![("index", (*index).into()), ("text", text.clone().into())],
        ),
        StreamEvent::ReasoningDelta { index, text } => (
            "reasoning_delta",
            vec![("index", (*index).into()), ("text", text.clone().into())],
        ),
        StreamEvent::ToolCallStart {
            index,
            id,
            name,
            executor,
        } => (
            "tool_call_start",
            vec![
                ("index", (*index).into()),
                ("id", id.as_str().into()),
                ("name", name.clone().into()),
                ("executor", executor_name(*executor).into()),
            ],
        ),
        StreamEvent::ToolCallDelta { index, json } => (
            "tool_call_delta",
            vec![("index", (*index).into()), ("json", json.clone().into())],
        ),
        StreamEvent::ToolCallEnd { index } => ("tool_call_end", vec![("index", (*index).into())]),
        StreamEvent::BlockDone { index, content } => (
            "block_done",
            vec![
                ("index", (*index).into()),
                ("content", content_to_json(content)),
            ],
        ),
        StreamEvent::Usage(usage) => ("usage", vec![("usage", usage_to_json(usage))]),
        StreamEvent::Warning(warning) => ("warning", warning_fields(warning)),
        StreamEvent::Transport(transport) => ("transport", transport_fields(transport)),
        StreamEvent::Stop { reason, state } => {
            let mut fields = vec![("reason", stop_reason_name(reason).into())];
            if let Some(state) = state {
                fields.push((
                    "state",
                    json!({ "provider": state.provider, "data": state.data }),
                ));
            }
            ("stop", fields)
        }
        StreamEvent::Unknown(unknown) => return unknown_event_to_json(unknown),
    };
    let mut obj = event_head(kind);
    for (key, value) in fields {
        obj.insert(key.into(), value);
    }
    Json::Object(obj)
}

/// A warning's fields: `setting` only when it names one.
pub(crate) fn warning_fields(warning: &Warning) -> Vec<(&'static str, Json)> {
    let mut fields = Vec::new();
    if let Some(setting) = &warning.setting {
        fields.push(("setting", setting.clone().into()));
    }
    fields.push(("message", warning.message.clone().into()));
    fields
}

/// A warning from an event object that has a `message`.
pub(crate) fn warning_from_json(obj: &Obj) -> Option<Warning> {
    let message = obj.get("message")?.as_str()?;
    Some(match obj.get("setting").and_then(Json::as_str) {
        Some(setting) => Warning::unsupported(setting, message),
        None => Warning::new(message),
    })
}

/// An event this version could not read is written back as it came; any other unknown is wrapped.
pub(crate) fn unknown_event_to_json(unknown: &Unknown) -> Json {
    match unknown_to_json(unknown) {
        Json::Object(mut obj) => {
            obj.entry("v").or_insert(VERSION.into());
            Json::Object(obj)
        }
        other => other,
    }
}

fn executor_name(executor: Executor) -> &'static str {
    match executor {
        Executor::Client => "client",
        Executor::Provider => "provider",
    }
}

pub(crate) fn stop_reason_name(reason: &StopReason) -> &str {
    match reason {
        StopReason::EndTurn => "end_turn",
        StopReason::ToolUse => "tool_use",
        StopReason::MaxTokens => "max_tokens",
        StopReason::StopSequence => "stop_sequence",
        StopReason::ContentFilter => "content_filter",
        StopReason::Aborted => "aborted",
        StopReason::Unknown(other) => other,
    }
}

pub(crate) fn stop_reason_from_name(name: &str) -> StopReason {
    match name {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "content_filter" => StopReason::ContentFilter,
        "aborted" => StopReason::Aborted,
        other => StopReason::Unknown(other.to_owned()),
    }
}

/// `Usage` as an object; zero counters are written too, so a reader sees every field.
pub(crate) fn usage_to_json(usage: &Usage) -> Json {
    let mut obj = Obj::new();
    obj.insert("input".into(), usage.input.into());
    obj.insert("cache_read".into(), usage.cache_read.into());
    obj.insert("cache_write".into(), usage.cache_write.into());
    obj.insert("output".into(), usage.output.into());
    obj.insert("reasoning".into(), usage.reasoning.into());
    if let Some(cost) = usage.cost {
        obj.insert("cost".into(), cost.into());
    }
    Json::Object(obj)
}

/// A missing counter is zero; anything that is not a usage object is `None`.
pub(crate) fn usage_from_json(v: &Json) -> Option<Usage> {
    let obj = v.as_object()?;
    let count = |key: &str| obj.get(key).and_then(Json::as_u64).unwrap_or(0);
    Some(Usage {
        input: count("input"),
        cache_read: count("cache_read"),
        cache_write: count("cache_write"),
        output: count("output"),
        reasoning: count("reasoning"),
        cost: obj.get("cost").and_then(Json::as_f64),
    })
}

/// Never fails on content: an event this version cannot read becomes `StreamEvent::Unknown`. Only
/// a newer wire version is an error.
fn stream_event_from_json(v: Json) -> Result<StreamEvent, String> {
    if let Json::Object(obj) = &v {
        check_version(obj)?;
    }
    Ok(known_stream_event(&v).unwrap_or_else(|| StreamEvent::Unknown(unknown_event_from_json(v))))
}

/// An unreadable event as `Unknown`: a wrapped one is unwrapped, anything else is kept whole.
pub(crate) fn unknown_event_from_json(v: Json) -> Unknown {
    let wrapped = v
        .as_object()
        .filter(|obj| obj.get("type").and_then(Json::as_str) == Some("unknown"))
        .and_then(wrapped_unknown);
    wrapped.unwrap_or_else(|| {
        let mut v = v;
        if let Json::Object(obj) = &mut v {
            obj.remove("v");
        }
        unknown_from_json(v)
    })
}

fn known_stream_event(v: &Json) -> Option<StreamEvent> {
    let obj = v.as_object()?;
    let index = || u32::try_from(obj.get("index")?.as_u64()?).ok();
    let text = |key: &str| Some(obj.get(key)?.as_str()?.to_owned());
    Some(match obj.get("type")?.as_str()? {
        "start" => StreamEvent::Start {
            meta: match obj.get("meta") {
                Some(Json::Object(meta)) => meta_from_json(meta),
                _ => Meta::default(),
            },
        },
        "text_delta" => StreamEvent::TextDelta {
            index: index()?,
            text: text("text")?,
        },
        "reasoning_delta" => StreamEvent::ReasoningDelta {
            index: index()?,
            text: text("text")?,
        },
        "tool_call_start" => StreamEvent::ToolCallStart {
            index: index()?,
            id: ToolCallId::new(text("id")?),
            name: text("name")?,
            executor: match obj.get("executor").and_then(Json::as_str) {
                None | Some("client") => Executor::Client,
                Some("provider") => Executor::Provider,
                Some(_) => return None,
            },
        },
        "tool_call_delta" => StreamEvent::ToolCallDelta {
            index: index()?,
            json: text("json")?,
        },
        "tool_call_end" => StreamEvent::ToolCallEnd { index: index()? },
        "block_done" => StreamEvent::BlockDone {
            index: index()?,
            content: content_from_json(obj.get("content")?.clone()),
        },
        "usage" => StreamEvent::Usage(usage_from_json(obj.get("usage")?)?),
        "warning" => StreamEvent::Warning(warning_from_json(obj)?),
        "transport" => StreamEvent::Transport(transport_from_json(obj)?),
        "stop" => StreamEvent::Stop {
            reason: stop_reason_from_name(obj.get("reason")?.as_str()?),
            state: obj.get("state").and_then(|s| {
                Some(ProviderState::new(
                    s.get("provider")?.as_str()?,
                    s.get("data").cloned().unwrap_or(Json::Null),
                ))
            }),
        },
        _ => return None,
    })
}

// ---------- serde ----------

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        message_to_json(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        message_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl Serialize for Content {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        content_to_json(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(content_from_json(Json::deserialize(deserializer)?))
    }
}

impl Serialize for StreamEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        stream_event_to_json(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StreamEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        stream_event_from_json(Json::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl Serialize for Usage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        usage_to_json(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Usage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        usage_from_json(&Json::deserialize(deserializer)?)
            .ok_or_else(|| D::Error::custom("usage must be a JSON object"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(m: &Message) -> Message {
        let s = serde_json::to_string(m).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn rich_message() -> Message {
        Message::new(
            Role::Assistant,
            vec![
                Content::Reasoning(Reasoning {
                    text: "thinking".into(),
                    signature: Some("sig".into()),
                    encrypted: None,
                }),
                Content::Text(Text {
                    text: "Sunny".into(),
                    annotations: vec![Annotation::Citation {
                        url: Some("https://example.com".into()),
                        title: None,
                        quote: Some("sunny".into()),
                    }],
                }),
                Content::Image(Media::url("image/png", "https://example.com/a.png")),
                Content::Document(Media::base64("application/pdf", "JVBERi0=")),
                Content::ToolCall(
                    ToolCall::new("call_1", "search", json!({ "q": "weather" }))
                        .with_executor(Executor::Provider),
                ),
                Content::ToolResult(ToolResult::error("call_1", "boom")),
                Content::Unknown(
                    Unknown::new("server_thing", json!({ "x": 1 })).with_provider("anthropic"),
                ),
            ],
        )
        .with_meta(
            Meta::default()
                .with_provider("anthropic")
                .with_model("claude-sonnet-4-5")
                .with_response_id("msg_1")
                .with_state(ProviderState::new("anthropic", json!({ "k": "v" }))),
        )
    }

    fn every_stream_event() -> Vec<StreamEvent> {
        vec![
            StreamEvent::Start {
                meta: Meta::default().with_provider("openai").with_model("gpt-5"),
            },
            StreamEvent::ReasoningDelta {
                index: 0,
                text: "hm".into(),
            },
            StreamEvent::TextDelta {
                index: 1,
                text: "Sunny".into(),
            },
            StreamEvent::ToolCallStart {
                index: 2,
                id: ToolCallId::new("call_1"),
                name: "weather".into(),
                executor: Executor::Client,
            },
            StreamEvent::ToolCallDelta {
                index: 2,
                json: "{\"city\"".into(),
            },
            StreamEvent::ToolCallEnd { index: 2 },
            StreamEvent::BlockDone {
                index: 1,
                content: Content::text("Sunny"),
            },
            StreamEvent::Usage(
                Usage::new(10, 5)
                    .with_cache(2, 1)
                    .with_reasoning(3)
                    .with_cost(0.5),
            ),
            StreamEvent::Stop {
                reason: StopReason::Unknown("pause_turn".into()),
                state: Some(ProviderState::new("openai", json!("resp_1"))),
            },
            StreamEvent::Unknown(Unknown::new("ping", json!({ "type": "ping" }))),
            StreamEvent::Unknown(Unknown::new("x", json!(1)).with_provider("anthropic")),
        ]
    }

    #[test]
    fn roundtrips_every_stream_event() {
        for event in every_stream_event() {
            let v = serde_json::to_value(&event).unwrap();
            assert_eq!(v["v"], 1, "{v}");
            let back: StreamEvent = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(back, event, "{v}");
        }
    }

    #[test]
    fn an_event_this_version_cannot_read_is_kept_not_refused() {
        let future = json!({ "v": 1, "type": "image_delta", "index": 0, "data": "…" });
        let event: StreamEvent = serde_json::from_value(future).unwrap();
        assert!(
            matches!(&event, StreamEvent::Unknown(u) if u.kind == "image_delta"),
            "{event:?}"
        );
        let newer = json!({ "v": 2, "type": "text_delta", "index": 0, "text": "x" });
        assert!(serde_json::from_value::<StreamEvent>(newer).is_err());
    }

    #[test]
    fn roundtrips_every_content_kind() {
        let m = rich_message();
        assert_eq!(roundtrip(&m), m);
    }

    #[test]
    fn writes_version_and_omits_empty_fields() {
        let v = serde_json::to_value(Message::user("hi")).unwrap();
        assert_eq!(
            v,
            json!({ "v": 1, "role": "user", "content": [{ "type": "text", "text": "hi" }] })
        );
    }

    #[test]
    fn reads_unknown_content_and_writes_it_back_verbatim() {
        let future = json!({ "type": "hologram", "frames": 3 });
        let v = json!({ "v": 1, "role": "assistant", "content": [future.clone()], "extra": true });
        let m: Message = serde_json::from_value(v).unwrap();
        match &m.content[..] {
            [Content::Unknown(u)] => {
                assert_eq!(u.kind, "hologram");
                assert_eq!(u.raw, future);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(serde_json::to_value(&m).unwrap()["content"][0], future);
    }

    #[test]
    fn malformed_known_type_becomes_unknown_instead_of_failing() {
        let v = json!({ "role": "user", "content": [{ "type": "image", "mime": "image/png" }] });
        let m: Message = serde_json::from_value(v).unwrap();
        assert!(matches!(&m.content[..], [Content::Unknown(u)] if u.kind == "image"));
    }

    #[test]
    fn rejects_newer_versions_and_bad_roles() {
        for v in [
            json!({ "v": 2, "role": "user", "content": [] }),
            json!({ "v": 1, "role": "robot", "content": [] }),
            json!({ "v": 1, "content": [] }),
            json!([1, 2]),
        ] {
            assert!(serde_json::from_value::<Message>(v).is_err());
        }
    }
}
