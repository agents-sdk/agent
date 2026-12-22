//! Chat Completions error bodies and HTTP statuses → `Error`. Pure.

use std::collections::BTreeMap;
use std::time::Duration;

use super::Quirks;
use crate::provider::{Error, ErrorKind, Json};

/// Classifies an error object (`{"message", "type", "code"}`), from an error response body or an
/// error chunk in the stream. A code that is an HTTP status (`"429"`, or the number — how Azure
/// states it) is read as one: an error chunk has no status of its own. `codes` says what the
/// endpoint's profile makes of a code the protocol has no word for.
pub(crate) fn error_object(
    err: &Json,
    provider: &str,
    codes: &BTreeMap<String, ErrorKind>,
) -> Error {
    let (mut kind, message) = classify(err, codes);
    if kind == ErrorKind::Provider {
        kind = status_in(&err["code"]).map_or(kind, kind_of_status);
    }
    Error::new(kind, message).with_provider(provider)
}

fn classify(err: &Json, codes: &BTreeMap<String, ErrorKind>) -> (ErrorKind, String) {
    let message = err["message"]
        .as_str()
        .unwrap_or("unknown error")
        .to_owned();
    // The code as the endpoint wrote it: a name, or a number it writes as a string or as a number.
    let code = match &err["code"] {
        Json::String(code) => code.clone(),
        Json::Number(number) => number.to_string(),
        _ => String::new(),
    };
    let kind_name = err["type"].as_str().unwrap_or_default();
    let kind = match (code.as_str(), kind_name) {
        ("context_length_exceeded", _) => ErrorKind::ContextOverflow,
        ("rate_limit_exceeded" | "insufficient_quota", _) | (_, "rate_limit_error") => {
            ErrorKind::RateLimited
        }
        ("content_filter" | "content_policy_violation", _) => ErrorKind::ContentFilter,
        (_, "server_error" | "overloaded_error") | ("server_overloaded", _) => {
            ErrorKind::Overloaded
        }
        (_, "authentication_error" | "permission_error") | ("invalid_api_key", _) => {
            ErrorKind::Auth
        }
        (_, "invalid_request_error") => ErrorKind::InvalidRequest,
        // What the endpoint calls it when the protocol has no word for it.
        _ => codes.get(&code).copied().unwrap_or(ErrorKind::Provider),
    };
    (kind, lowercase_first(&message))
}

/// Classifies a non-success HTTP response. The body's error object refines the status when present
/// (a 400 can be a context overflow). OpenAI wraps it in an `error` field; Mistral sends the
/// object itself, and says so in `object`; an endpoint may send it without a word for it, as
/// Cohere's Compatibility API does (`{ message, id }`), or as a string, as Venice does
/// (`{ "error": "Specified model not found: …" }`). A body that says it is of another kind is
/// read by its status alone.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    quirks: &Quirks,
) -> Error {
    let parsed: Option<Json> = serde_json::from_str(body).ok();
    let object = parsed.as_ref().and_then(|j| {
        j.get("error")
            .filter(|e| e.is_object())
            .or_else(|| (j["object"] == "error").then_some(j))
            // No `error`, nothing that says the body is of another kind, and a `message`: the
            // body is the error's.
            .or_else(|| {
                (j.get("object").is_none_or(Json::is_null) && j["message"].is_string()).then_some(j)
            })
    });
    let from_body = object
        .map(|e| classify(e, &quirks.error_codes))
        // The error as a string: it is the message, and the status says the kind.
        .or_else(|| {
            parsed
                .as_ref()
                .and_then(|j| j["error"].as_str())
                .map(|message| (ErrorKind::Provider, lowercase_first(message)))
        });
    let by_status = kind_of_status(status);
    let (kind, message) = match from_body {
        // The body is more specific, except that it must not turn a 429 or 401 into something milder.
        Some((kind, message))
            if kind != ErrorKind::Provider && !matches!(status, 401 | 403 | 429) =>
        {
            (kind, message)
        }
        Some((_, message)) => (by_status, message),
        None => (by_status, format!("http status {status}")),
    };
    let err = Error::new(kind, message).with_provider(&quirks.provider);
    match retry_after {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    }
}

/// What an HTTP status says about a failure when nothing more specific is known.
fn kind_of_status(status: u16) -> ErrorKind {
    match status {
        400 | 404 | 405 | 409 | 413 | 415 | 422 => ErrorKind::InvalidRequest,
        401 | 403 => ErrorKind::Auth,
        408 => ErrorKind::Timeout,
        429 => ErrorKind::RateLimited,
        500 | 502 | 503 | 504 | 529 => ErrorKind::Overloaded,
        _ => ErrorKind::Provider,
    }
}

/// The HTTP status an error code states, when it is one.
fn status_in(code: &Json) -> Option<u16> {
    let digits = match code {
        Json::String(digits) => digits.clone(),
        Json::Number(number) => number.to_string(),
        _ => return None,
    };
    digits
        .parse::<u16>()
        .ok()
        .filter(|status| (400..=599).contains(status))
}

fn lowercase_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first
            .to_lowercase()
            .chain(chars)
            .collect::<String>()
            .trim_end_matches('.')
            .to_owned(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_error_objects() {
        for (obj, kind) in [
            (
                json!({ "message": "too long", "code": "context_length_exceeded", "type": "invalid_request_error" }),
                ErrorKind::ContextOverflow,
            ),
            (
                json!({ "message": "slow down", "type": "rate_limit_error" }),
                ErrorKind::RateLimited,
            ),
            (
                json!({ "message": "bad", "type": "invalid_request_error" }),
                ErrorKind::InvalidRequest,
            ),
            (
                json!({ "message": "oops", "type": "server_error" }),
                ErrorKind::Overloaded,
            ),
            (json!({ "message": "??" }), ErrorKind::Provider),
        ] {
            assert_eq!(
                error_object(&obj, "openai", &BTreeMap::new()).kind(),
                kind,
                "{obj}"
            );
        }
    }

    #[test]
    fn statuses_and_bodies() {
        let body = r#"{"error":{"message":"This model's maximum context length is 128000 tokens.","code":"context_length_exceeded","type":"invalid_request_error"}}"#;
        let err = status_error(400, body, None, &Quirks::openai());
        assert_eq!(err.kind(), ErrorKind::ContextOverflow);
        assert_eq!(
            err.to_string(),
            "this model's maximum context length is 128000 tokens (provider: openai)"
        );

        let err = status_error(
            429,
            r#"{"error":{"message":"x","type":"invalid_request_error"}}"#,
            Some(Duration::from_secs(2)),
            &Quirks::openai(),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));

        assert_eq!(
            status_error(401, "not json", None, &Quirks::neutral("x")).kind(),
            ErrorKind::Auth
        );
        assert_eq!(
            status_error(503, "", None, &Quirks::neutral("x")).kind(),
            ErrorKind::Overloaded
        );
        assert_eq!(
            status_error(418, "", None, &Quirks::neutral("x")).kind(),
            ErrorKind::Provider
        );
    }

    /// A profile says what the endpoint's own codes mean; the protocol has no word for them.
    #[test]
    fn an_error_object_sent_as_the_body_itself_keeps_its_message() {
        // Mistral's shape, as rig recorded it: no `error` field, and `object` says what it is.
        let body = r#"{"code":"1500","message":"Invalid model: definitely-not-a-model","object":"error","param":null,"raw_status_code":400,"type":"invalid_model"}"#;
        let err = status_error(400, body, None, &Quirks::neutral("mistral"));
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "invalid model: definitely-not-a-model (provider: mistral)"
        );
        // A body of another kind is still read by its status alone.
        let err = status_error(
            400,
            r#"{"object":"list","message":"not an error"}"#,
            None,
            &Quirks::neutral("mistral"),
        );
        assert_eq!(err.to_string(), "http status 400 (provider: mistral)");
    }

    #[test]
    fn an_error_sent_as_a_string_keeps_its_message() {
        // Venice's, as rig recorded it: the error is a string, with no code and no type.
        let body = r#"{"error":"Specified model not found: venice-nonexistent-rig-test. Did you mean: venice-uncensored-1-2, venice-uncensored-role-play?"}"#;
        let err = status_error(404, body, None, &Quirks::neutral("venice"));
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "specified model not found: venice-nonexistent-rig-test. Did you mean: \
             venice-uncensored-1-2, venice-uncensored-role-play? (provider: venice)"
        );
        // A string does not make a 401 or a 429 into something milder.
        let err = status_error(
            401,
            r#"{"error":"no key"}"#,
            None,
            &Quirks::neutral("venice"),
        );
        assert_eq!(err.kind(), ErrorKind::Auth);
    }

    #[test]
    fn an_error_object_sent_without_saying_so_keeps_its_message() {
        // Cohere's Compatibility API, as rig recorded it: the object itself, and no `object`.
        let body = r#"{"id":"a9a94239-15e6-469e-93de-b3557cb3b5b2","message":"model 'command-does-not-exist' not found, make sure the correct model ID was used and that you have access to the model."}"#;
        let quirks = Quirks::neutral("cohere-compat");
        let err = status_error(404, body, None, &quirks);
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "model 'command-does-not-exist' not found, make sure the correct model ID was used and \
             that you have access to the model (provider: cohere-compat)"
        );
        // What such a body states is read as anywhere else: a type, and a code the profile names.
        let err = status_error(
            400,
            r#"{"message":"too long","type":"invalid_request_error"}"#,
            None,
            &quirks,
        );
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        let mut quirks = Quirks::neutral("x");
        quirks
            .error_codes
            .insert("1261".into(), ErrorKind::ContextOverflow);
        let err = status_error(
            400,
            r#"{"message":"Prompt too long","code":"1261"}"#,
            None,
            &quirks,
        );
        assert_eq!(err.kind(), ErrorKind::ContextOverflow);
        assert_eq!(err.to_string(), "prompt too long (provider: x)");
        // The status still decides an authentication failure and a rate limit.
        let err = status_error(
            401,
            r#"{"message":"No API key provided."}"#,
            None,
            &Quirks::neutral("x"),
        );
        assert_eq!(err.kind(), ErrorKind::Auth);
        assert_eq!(err.to_string(), "no API key provided (provider: x)");
        let err = status_error(
            429,
            r#"{"message":"slow down","type":"invalid_request_error"}"#,
            None,
            &Quirks::neutral("x"),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
    }

    #[test]
    fn a_profile_names_the_codes_the_protocol_does_not_know() {
        let mut quirks = Quirks::neutral("zhipu");
        quirks
            .error_codes
            .insert("1261".into(), ErrorKind::ContextOverflow);
        let codes = &quirks.error_codes;
        // Zhipu writes its code as a string; a number is read the same.
        for code in [json!("1261"), json!(1261)] {
            let err = error_object(
                &json!({ "code": code, "message": "Prompt too long" }),
                "zhipu",
                codes,
            );
            assert_eq!(err.kind(), ErrorKind::ContextOverflow);
            assert_eq!(err.to_string(), "prompt too long (provider: zhipu)");
        }
        // A 400 whose body carries the code is the overflow, not any invalid request.
        let body = r#"{"error":{"code":"1261","message":"Prompt too long"}}"#;
        let err = status_error(400, body, None, &quirks);
        assert_eq!(err.kind(), ErrorKind::ContextOverflow);
        assert_eq!(err.provider(), Some("zhipu"));
        // Without the quirk the same body is what its status says.
        assert_eq!(
            status_error(400, body, None, &Quirks::neutral("zhipu")).kind(),
            ErrorKind::InvalidRequest
        );
        // A code the profile does not name either.
        assert_eq!(
            error_object(&json!({ "code": "1113", "message": "x" }), "zhipu", codes).kind(),
            ErrorKind::Provider
        );
        // The profile's word does not turn a 429 or a 401 into something milder.
        quirks
            .error_codes
            .insert("1308".into(), ErrorKind::InvalidRequest);
        let err = status_error(
            429,
            r#"{"error":{"code":"1308","message":"limit"}}"#,
            None,
            &quirks,
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.to_string(), "limit (provider: zhipu)");
    }
}
