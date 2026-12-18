//! Agent API error bodies and stream errors → `Error`. Pure.
//!
//! No reference recorded a failed HTTP response of this API. Its bodies are read in the shapes the
//! AI SDK's schema allows: `error` as a string or as an object (`message`, `type`, `code`), a
//! `detail` that is a string or a list of `{ msg }`, or a `message`. The status says what a body
//! without a known word means.

use std::time::Duration;

use serde_json::json;

use crate::provider::{Error, ErrorKind, Json};

/// Classifies a non-success HTTP response: the status, refined by what the body says.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    provider: &str,
) -> Error {
    let detail = serde_json::from_str::<Json>(body)
        .ok()
        .as_ref()
        .and_then(error_object);
    let by_status = kind_of_status(status);
    let (kind, message) = match detail {
        Some(detail) => {
            let (kind, message) = classify(&detail);
            // The body is the more specific, except that it must not turn a 401 or a 429 into
            // something milder.
            if kind != ErrorKind::Provider && !matches!(status, 401 | 403 | 429) {
                (kind, message)
            } else {
                (by_status, message)
            }
        }
        None => (by_status, format!("http status {status}")),
    };
    let err = Error::new(kind, message).with_provider(provider);
    match retry_after {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    }
}

/// Classifies a `response.failed` event, or a terminal event whose response says it failed.
pub(crate) fn stream_error(event: &Json, provider: &str) -> Error {
    let detail = [&event["error"], &event["response"]["error"]]
        .into_iter()
        .find(|detail| detail.is_object())
        .cloned()
        .unwrap_or_else(|| json!({ "message": "the response failed" }));
    let (kind, message) = classify(&detail);
    Error::new(kind, message).with_provider(provider)
}

/// The error object of a body, in the shapes the schema allows.
fn error_object(body: &Json) -> Option<Json> {
    match &body["error"] {
        error @ Json::Object(_) => Some(error.clone()),
        Json::String(message) => Some(json!({ "message": message })),
        _ => match &body["detail"] {
            Json::String(message) => Some(json!({ "message": message })),
            Json::Array(items) => Some(json!({
                "message": items
                    .iter()
                    .filter_map(|item| item["msg"].as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            })),
            _ => body["message"]
                .is_string()
                .then(|| json!({ "message": body["message"] })),
        },
    }
}

/// What an error object says: its `type` and `code` name the failure, as they do across the
/// OpenAI-shaped APIs; the wording of the message says when the context window was exceeded.
fn classify(err: &Json) -> (ErrorKind, String) {
    let message = err["message"].as_str().unwrap_or("unknown error");
    let lower = message.to_ascii_lowercase();
    let names: Vec<String> = [&err["type"], &err["code"]]
        .into_iter()
        .filter_map(|name| match name {
            Json::String(name) => Some(name.to_ascii_lowercase()),
            Json::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .collect();
    let says = |words: &[&str]| {
        names
            .iter()
            .any(|name| words.iter().any(|word| name.contains(word)))
    };
    let kind = if says(&["context_length", "context_window"])
        || lower.contains("exceeds the context window")
    {
        ErrorKind::ContextOverflow
    } else if says(&["rate_limit", "insufficient_quota"]) {
        ErrorKind::RateLimited
    } else if says(&["content_filter", "content_policy"]) {
        ErrorKind::ContentFilter
    } else if says(&["server_error", "overloaded"]) {
        ErrorKind::Overloaded
    } else if says(&["auth", "permission", "api_key"]) {
        ErrorKind::Auth
    } else if says(&["invalid_request", "validation", "bad_request"]) {
        ErrorKind::InvalidRequest
    } else if says(&["timeout", "timed_out"]) {
        ErrorKind::Timeout
    } else if let Some(status) = names.iter().find_map(|name| name.parse::<u16>().ok()) {
        // A code that is an HTTP status, as some gateways state it.
        kind_of_status(status)
    } else {
        ErrorKind::Provider
    };
    (kind, lowercase_first(message))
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

/// Error messages start lowercase and carry no trailing period.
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
    fn statuses_and_bodies() {
        for (status, body, expected) in [
            // A request that names no preset and no model the API routes to.
            (
                400,
                r#"{"detail":[{"msg":"field required","type":"value_error"}]}"#,
                ErrorKind::InvalidRequest,
            ),
            (
                400,
                r#"{"error":"Invalid request"}"#,
                ErrorKind::InvalidRequest,
            ),
            (400, "", ErrorKind::InvalidRequest),
            (
                401,
                r#"{"error":{"message":"Invalid API key","type":"authentication_error"}}"#,
                ErrorKind::Auth,
            ),
            (403, "forbidden", ErrorKind::Auth),
            (404, "", ErrorKind::InvalidRequest),
            (408, "", ErrorKind::Timeout),
            (
                413,
                r#"{"error":{"message":"Request body too large"}}"#,
                ErrorKind::InvalidRequest,
            ),
            (
                429,
                r#"{"error":{"message":"Rate limit reached","type":"rate_limit_error"}}"#,
                ErrorKind::RateLimited,
            ),
            (
                500,
                r#"{"error":{"message":"Agent run failed","type":"server_error"}}"#,
                ErrorKind::Overloaded,
            ),
            (503, "", ErrorKind::Overloaded),
            (504, "", ErrorKind::Overloaded),
            (418, "", ErrorKind::Provider),
        ] {
            let err = status_error(status, body, None, "perplexity");
            assert_eq!(err.kind(), expected, "status {status}: {body}");
            assert_eq!(err.provider(), Some("perplexity"));
        }
        assert_eq!(
            status_error(
                400,
                r#"{"detail":[{"msg":"field required"},{"msg":"invalid preset"}]}"#,
                None,
                "perplexity"
            )
            .to_string(),
            "field required, invalid preset (provider: perplexity)"
        );
        assert_eq!(
            status_error(400, r#"{"detail":"Not found"}"#, None, "perplexity").to_string(),
            "not found (provider: perplexity)"
        );
        assert_eq!(
            status_error(500, "<html>bad gateway</html>", None, "perplexity").to_string(),
            "http status 500 (provider: perplexity)"
        );
    }

    #[test]
    fn the_body_refines_the_status_but_never_softens_a_401_or_a_429() {
        // A 400 whose body says the prompt was filtered, or that the context was exceeded.
        let filtered = r#"{"error":{"message":"Prompt flagged","type":"invalid_request_error","code":"content_filter"}}"#;
        assert_eq!(
            status_error(400, filtered, None, "perplexity").kind(),
            ErrorKind::ContentFilter
        );
        for body in [
            r#"{"error":{"message":"Too many tokens","code":"context_length_exceeded"}}"#,
            r#"{"error":{"message":"Your input exceeds the context window of this model."}}"#,
        ] {
            assert_eq!(
                status_error(400, body, None, "perplexity").kind(),
                ErrorKind::ContextOverflow
            );
        }
        // A 429 stays a rate limit whatever its body calls it.
        let limited = r#"{"error":{"message":"Slow down","type":"invalid_request_error"}}"#;
        let err = status_error(429, limited, Some(Duration::from_secs(2)), "perplexity");
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
        assert_eq!(err.to_string(), "slow down (provider: perplexity)");
        // A code that is not known changes nothing: the status stands.
        let odd = r#"{"error":{"message":"Odd","type":"teapot_error","code":"418"}}"#;
        assert_eq!(
            status_error(418, odd, None, "perplexity").kind(),
            ErrorKind::Provider
        );
    }

    #[test]
    fn a_failed_response_is_its_error() {
        let failed = json!({
            "type": "response.failed",
            "sequence_number": 0,
            "error": { "message": "Agent run failed", "type": "server_error" },
        });
        let err = stream_error(&failed, "perplexity");
        assert_eq!(err.kind(), ErrorKind::Overloaded);
        assert_eq!(err.to_string(), "agent run failed (provider: perplexity)");

        let nested = json!({
            "type": "response.failed",
            "response": { "status": "failed", "error": { "code": 429, "message": "Rate limit reached" } },
        });
        assert_eq!(
            stream_error(&nested, "perplexity").kind(),
            ErrorKind::RateLimited
        );

        let silent = json!({ "type": "response.failed", "error": null });
        let err = stream_error(&silent, "perplexity");
        assert_eq!(err.kind(), ErrorKind::Provider);
        assert_eq!(
            err.to_string(),
            "the response failed (provider: perplexity)"
        );
    }
}
