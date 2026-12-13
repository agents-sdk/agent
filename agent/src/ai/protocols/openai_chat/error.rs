//! Chat Completions error bodies and HTTP statuses → `Error`. Pure.

use std::time::Duration;

use crate::provider::{Error, ErrorKind, Json};

/// Classifies an error object (`{"message", "type", "code"}`), from an error response body or an
/// error chunk in the stream. A code that is an HTTP status (`"429"`, or the number — how Azure
/// states it) is read as one: an error chunk has no status of its own.
pub(crate) fn error_object(err: &Json, provider: &str) -> Error {
    let (mut kind, message) = classify(err);
    if kind == ErrorKind::Provider {
        kind = status_in(&err["code"]).map_or(kind, kind_of_status);
    }
    Error::new(kind, message).with_provider(provider)
}

fn classify(err: &Json) -> (ErrorKind, String) {
    let message = err["message"]
        .as_str()
        .unwrap_or("unknown error")
        .to_owned();
    let code = err["code"].as_str().unwrap_or_default();
    let kind_name = err["type"].as_str().unwrap_or_default();
    let kind = match (code, kind_name) {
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
        _ => ErrorKind::Provider,
    };
    (kind, lowercase_first(&message))
}

/// Classifies a non-success HTTP response. The body's error object refines the status when present
/// (a 400 can be a context overflow).
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    provider: &str,
) -> Error {
    let parsed: Option<Json> = serde_json::from_str(body).ok();
    let from_body = parsed
        .as_ref()
        .and_then(|j| j.get("error"))
        .filter(|e| e.is_object())
        .map(classify);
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
    let err = Error::new(kind, message).with_provider(provider);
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
            assert_eq!(error_object(&obj, "openai").kind(), kind, "{obj}");
        }
    }

    #[test]
    fn statuses_and_bodies() {
        let body = r#"{"error":{"message":"This model's maximum context length is 128000 tokens.","code":"context_length_exceeded","type":"invalid_request_error"}}"#;
        let err = status_error(400, body, None, "openai");
        assert_eq!(err.kind(), ErrorKind::ContextOverflow);
        assert_eq!(
            err.to_string(),
            "this model's maximum context length is 128000 tokens (provider: openai)"
        );

        let err = status_error(
            429,
            r#"{"error":{"message":"x","type":"invalid_request_error"}}"#,
            Some(Duration::from_secs(2)),
            "openai",
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));

        assert_eq!(
            status_error(401, "not json", None, "x").kind(),
            ErrorKind::Auth
        );
        assert_eq!(
            status_error(503, "", None, "x").kind(),
            ErrorKind::Overloaded
        );
        assert_eq!(status_error(418, "", None, "x").kind(), ErrorKind::Provider);
    }
}
