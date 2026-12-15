//! Cassette format v1: recorded HTTP exchanges as JSON, read and written. Pure.
//!
//! ```json
//! { "v": 1,
//!   "interactions": [
//!     { "request":  { "method": "POST", "url": "…/chat/completions",
//!                     "headers": { "authorization": "<redacted>", "content-type": "application/json" },
//!                     "body": { … } },
//!       "response": { "status": 200, "headers": { "retry-after": "2" },
//!                     "chunks": [ "data: …\n\n", { "base64": "…" } ] } } ] }
//! ```
//!
//! Secrets never reach the file: header values the shell marks secret, and every header whose name
//! carries a credential, are written `<redacted>`. Chunks are kept as the transport delivered them:
//! text when they are UTF-8, base64 otherwise. Read leniently (unknown keys are ignored), write
//! strictly, refuse another `v`.

use std::time::Duration;

use serde_json::{Map, json};

use crate::provider::{Error, ErrorKind, Json};

/// The cassette format this version reads and writes.
const VERSION: u64 = 1;

/// What a secret header value is written as.
pub(crate) const REDACTED: &str = "<redacted>";

/// Header names whose values are credentials whatever the shell marked them.
const CREDENTIALS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
];

/// The exchanges of one cassette, in the order they happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Tape {
    pub(crate) interactions: Vec<Interaction>,
}

/// One request and the response it got.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Interaction {
    pub(crate) request: Request,
    pub(crate) response: Response,
}

/// A request as recorded: secrets already redacted.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Request {
    pub(crate) url: String,
    /// Lowercase names, sorted.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

/// A response as recorded: its status, the headers the shell reads, and its body as delivered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) retry_after: Option<Duration>,
    pub(crate) chunks: Vec<Vec<u8>>,
}

impl Request {
    /// A request about to be sent, with its secrets redacted: `secret` says which values the shell
    /// marked secret.
    pub(crate) fn redacted(
        url: &str,
        headers: impl IntoIterator<Item = (String, String, bool)>,
        body: &[u8],
    ) -> Self {
        let mut headers: Vec<(String, String)> = headers
            .into_iter()
            .map(|(name, value, secret)| {
                let name = name.to_ascii_lowercase();
                let value = if secret || CREDENTIALS.contains(&name.as_str()) {
                    REDACTED.to_owned()
                } else {
                    value
                };
                (name, value)
            })
            .collect();
        // The file keeps headers by name; sorting here makes a fresh recording equal its reading.
        headers.sort();
        Self {
            url: url.to_owned(),
            headers,
            body: body.to_vec(),
        }
    }
}

/// Whether `actual` is the request recorded as `recorded`: the same body (as JSON when both are
/// JSON, so key order and spacing do not count). URLs and headers are not compared: base URLs differ
/// between machines and gateways, and the body is what identifies a call.
pub(crate) fn check(at: usize, recorded: &Request, actual_body: &[u8]) -> Result<(), Error> {
    let same = match (as_json(&recorded.body), as_json(actual_body)) {
        (Some(recorded), Some(actual)) => recorded == actual,
        _ => recorded.body == actual_body,
    };
    if same {
        return Ok(());
    }
    let hint = match (as_json(&recorded.body), as_json(actual_body)) {
        (Some(Json::Object(recorded)), Some(Json::Object(actual))) => {
            let mut keys: Vec<&str> = recorded
                .keys()
                .chain(actual.keys())
                .filter(|key| recorded.get(*key) != actual.get(*key))
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            keys.dedup();
            format!("; differing keys: {}", keys.join(", "))
        }
        _ => String::new(),
    };
    Err(mismatch(format!(
        "request {} differs from the recording{hint}",
        at + 1
    )))
}

/// An error of the cassette itself: the code under test sent something the recording does not hold.
pub(crate) fn mismatch(what: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::InvalidRequest, format!("cassette: {what}"))
}

fn as_json(bytes: &[u8]) -> Option<Json> {
    serde_json::from_slice(bytes).ok()
}

// ---------- write ----------

/// The cassette as v1 JSON text.
pub(crate) fn write(tape: &Tape) -> String {
    let interactions: Vec<Json> = tape.interactions.iter().map(interaction_to_json).collect();
    let value = json!({ "v": VERSION, "interactions": interactions });
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text
}

fn interaction_to_json(interaction: &Interaction) -> Json {
    let request = &interaction.request;
    let mut req = Map::new();
    req.insert("method".into(), "POST".into());
    req.insert("url".into(), request.url.clone().into());
    req.insert(
        "headers".into(),
        Json::Object(
            request
                .headers
                .iter()
                .map(|(name, value)| (name.clone(), Json::from(value.clone())))
                .collect(),
        ),
    );
    match as_json(&request.body) {
        Some(body) => req.insert("body".into(), body),
        None => req.insert("body_base64".into(), base64::encode(&request.body).into()),
    };

    let response = &interaction.response;
    let mut res = Map::new();
    res.insert("status".into(), response.status.into());
    if let Some(after) = response.retry_after {
        res.insert(
            "headers".into(),
            json!({ "retry-after": after.as_secs().to_string() }),
        );
    }
    res.insert(
        "chunks".into(),
        Json::Array(
            response
                .chunks
                .iter()
                .map(|chunk| match std::str::from_utf8(chunk) {
                    Ok(text) => Json::from(text),
                    Err(_) => json!({ "base64": base64::encode(chunk) }),
                })
                .collect(),
        ),
    );
    json!({ "request": req, "response": res })
}

// ---------- read ----------

/// Reads a cassette from its v1 JSON text.
pub(crate) fn parse(text: &str) -> Result<Tape, Error> {
    let value: Json =
        serde_json::from_str(text).map_err(|e| malformed(format!("not valid JSON: {e}")))?;
    let Json::Object(root) = value else {
        return Err(malformed("a cassette is a JSON object"));
    };
    match root.get("v").and_then(Json::as_u64) {
        Some(VERSION) => {}
        Some(other) => {
            return Err(malformed(format!(
                "format version {other}: this version reads {VERSION}"
            )));
        }
        None => return Err(malformed("`v` is missing")),
    }
    let interactions = match root.get("interactions") {
        None => Vec::new(),
        Some(Json::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(at, item)| {
                interaction_from_json(item)
                    .map_err(|what| malformed(format!("interaction {}: {what}", at + 1)))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(malformed("`interactions` must be an array")),
    };
    Ok(Tape { interactions })
}

fn interaction_from_json(item: &Json) -> Result<Interaction, String> {
    let request = item.get("request").ok_or("`request` is missing")?;
    let response = item.get("response").ok_or("`response` is missing")?;
    let url = request
        .get("url")
        .and_then(Json::as_str)
        .ok_or("`request.url` is missing")?
        .to_owned();
    let headers = match request.get("headers") {
        None => Vec::new(),
        Some(Json::Object(headers)) => headers
            .iter()
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|value| (name.to_ascii_lowercase(), value.to_owned()))
                    .ok_or_else(|| format!("header `{name}` must be a string"))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("`request.headers` must be an object".into()),
    };
    let body = match (request.get("body"), request.get("body_base64")) {
        (Some(body), _) => serde_json::to_vec(body).map_err(|e| e.to_string())?,
        (None, Some(Json::String(encoded))) => {
            base64::decode(encoded).ok_or("`request.body_base64` is not base64")?
        }
        (None, _) => Vec::new(),
    };
    let status = response
        .get("status")
        .and_then(Json::as_u64)
        .and_then(|status| u16::try_from(status).ok())
        .ok_or("`response.status` must be an HTTP status")?;
    let retry_after = response
        .get("headers")
        .and_then(|headers| headers.get("retry-after"))
        .and_then(Json::as_str)
        .and_then(|seconds| seconds.trim().parse().ok())
        .map(Duration::from_secs);
    let chunks = match response.get("chunks") {
        None => Vec::new(),
        Some(Json::Array(chunks)) => chunks
            .iter()
            .map(|chunk| match chunk {
                Json::String(text) => Ok(text.as_bytes().to_vec()),
                Json::Object(obj) => obj
                    .get("base64")
                    .and_then(Json::as_str)
                    .and_then(base64::decode)
                    .ok_or_else(|| "a chunk is a string or `{ \"base64\": .. }`".to_owned()),
                _ => Err("a chunk is a string or `{ \"base64\": .. }`".to_owned()),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("`response.chunks` must be an array".into()),
    };
    Ok(Interaction {
        request: Request { url, headers, body },
        response: Response {
            status,
            retry_after,
            chunks,
        },
    })
}

fn malformed(what: impl std::fmt::Display) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("invalid cassette: {what}"),
    )
}

/// Standard base64 with padding: binary chunks (the AWS event stream) in a text file. Written here
/// rather than depended on: two small functions, used only by cassettes.
mod base64 {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub(super) fn encode(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for group in bytes.chunks(3) {
            let b = [
                group[0],
                group.get(1).copied().unwrap_or(0),
                group.get(2).copied().unwrap_or(0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for (at, shift) in [18, 12, 6, 0].into_iter().enumerate() {
                if at <= group.len() {
                    out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    pub(super) fn decode(text: &str) -> Option<Vec<u8>> {
        let text = text.trim_end_matches('=');
        let mut out = Vec::with_capacity(text.len() * 3 / 4);
        let mut acc = 0u32;
        let mut bits = 0;
        for c in text.bytes() {
            let value = ALPHABET.iter().position(|&a| a == c)?;
            acc = (acc << 6) | u32::try_from(value).ok()?;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tape() -> Tape {
        Tape {
            interactions: vec![Interaction {
                request: Request::redacted(
                    "https://api.example.com/v1/chat/completions",
                    [
                        ("Content-Type".into(), "application/json".into(), false),
                        ("authorization".into(), "Bearer sk-secret".into(), true),
                        ("x-api-key".into(), "sk-other".into(), false),
                    ],
                    br#"{"model":"m","stream":true}"#,
                ),
                response: Response {
                    status: 429,
                    retry_after: Some(Duration::from_secs(2)),
                    chunks: vec![b"data: {}\n\n".to_vec(), vec![0, 159, 146, 150, 255]],
                },
            }],
        }
    }

    #[test]
    fn writes_and_reads_back_without_secrets() {
        let text = write(&tape());
        assert!(!text.contains("sk-"), "{text}");
        assert!(text.contains(REDACTED));
        assert_eq!(parse(&text).unwrap(), tape());
    }

    #[test]
    fn base64_roundtrips_every_length() {
        for len in 0..10u8 {
            let bytes: Vec<u8> = (0..len).map(|b| b.wrapping_mul(37)).collect();
            assert_eq!(base64::decode(&base64::encode(&bytes)).unwrap(), bytes);
        }
        assert_eq!(base64::encode(b"Man"), "TWFu");
        assert_eq!(base64::encode(b"Ma"), "TWE=");
    }

    #[test]
    fn a_body_matches_as_json_and_a_different_one_names_the_keys() {
        let recorded = &tape().interactions[0].request;
        assert!(check(0, recorded, br#"{ "stream": true, "model": "m" }"#).is_ok());
        let err = check(0, recorded, br#"{"model":"n","stream":true}"#).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert!(
            err.to_string().contains("request 1") && err.to_string().contains("model"),
            "{err}"
        );
    }

    #[test]
    fn refuses_other_versions_and_reads_unknown_keys() {
        assert!(parse(r#"{ "v": 2, "interactions": [] }"#).is_err());
        assert!(parse(r#"{ "interactions": [] }"#).is_err());
        assert_eq!(
            parse(r#"{ "v": 1, "recorded_by": "someone" }"#).unwrap(),
            Tape::default()
        );
    }
}
