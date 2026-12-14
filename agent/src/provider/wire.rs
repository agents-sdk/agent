//! wire v1: the JSON form of messages, defined separately from the Rust types.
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
    Reasoning, Role, Text, ToolCall, ToolCallId, ToolResult, Unknown,
};

const VERSION: u64 = 1;

type Obj = Map<String, Json>;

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

fn meta_to_json(meta: &Meta) -> Obj {
    let mut obj = Obj::new();
    put_opt(&mut obj, "provider", meta.provider.as_deref());
    put_opt(&mut obj, "model", meta.model.as_deref());
    put_opt(&mut obj, "response_id", meta.response_id.as_deref());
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

fn content_to_json(c: &Content) -> Json {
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

fn unknown_to_json(u: &Unknown) -> Json {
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
    match obj.get("v") {
        None => {}
        Some(v) if v.as_u64() == Some(VERSION) => {}
        Some(v) => {
            return Err(format!(
                "unsupported wire version {v}; this version reads v1"
            ));
        }
    }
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

fn meta_from_json(obj: &Obj) -> Meta {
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
        state,
    }
}

fn str_field(obj: &Obj, key: &str) -> Option<String> {
    obj.get(key).and_then(Json::as_str).map(str::to_owned)
}

/// Never fails: anything that is not a recognizable v1 content block becomes `Content::Unknown`.
fn content_from_json(v: Json) -> Content {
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
            executor: match obj.get("executor") {
                None => Executor::Client,
                Some(Json::String(value)) if value == "client" => Executor::Client,
                Some(Json::String(value)) if value == "provider" => Executor::Provider,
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

fn wrapped_unknown(obj: &Obj) -> Option<Unknown> {
    Some(Unknown {
        provider: str_field(obj, "provider"),
        kind: obj.get("kind")?.as_str()?.to_owned(),
        raw: obj.get("raw").cloned().unwrap_or(Json::Null),
    })
}

fn unknown_from_json(v: Json) -> Unknown {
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
