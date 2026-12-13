//! Messages API error bodies and HTTP statuses → `Error`. Pure.
//!
//! Anthropic uses one shape everywhere: `{"type":"error","error":{"type","message"},"request_id"}`
//! in a failed response and `{"type":"error","error":{"type","message"}}` as a stream event. The error
//! type says more than the status (a 400 may be a context overflow, a 529 is an overload), so the
//! type decides and the status only classifies a body that could not be read.

use std::time::Duration;

use crate::provider::{Error, ErrorKind, Json};

/// Classifies a non-success HTTP response. `request_id` is the `request-id` response header, used
/// when the body carries none. `provider` is the name of the deployment that answered, for the
/// error.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    request_id: Option<&str>,
    provider: &str,
) -> Error {
    let parsed: Option<Json> = serde_json::from_str(body).ok();
    let detail = parsed
        .as_ref()
        .and_then(|json| json.get("error"))
        .filter(|error| error.is_object());
    let (kind, message) = match detail {
        Some(error) => (
            error["type"]
                .as_str()
                .and_then(|kind| kind_of(kind, message_of(error)))
                .unwrap_or_else(|| by_status(status)),
            message_of(error).to_owned(),
        ),
        None => (by_status(status), format!("http status {status}")),
    };
    let err = Error::new(kind, tidy(&message)).with_provider(provider);
    let err = match retry_after {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    };
    let request_id = request_id
        .or_else(|| parsed.as_ref().and_then(|json| json["request_id"].as_str()))
        .filter(|id| !id.is_empty());
    match request_id {
        Some(id) => err.with_request_id(id),
        None => err,
    }
}

/// Classifies the payload of an `error` event inside a stream.
pub(crate) fn stream_error(error: &Json, provider: &str) -> Error {
    let kind = error["type"]
        .as_str()
        .and_then(|kind| kind_of(kind, message_of(error)))
        .unwrap_or(ErrorKind::Provider);
    Error::new(kind, tidy(message_of(error))).with_provider(provider)
}

fn message_of(error: &Json) -> &str {
    error["message"].as_str().unwrap_or("unknown error")
}

fn kind_of(kind: &str, message: &str) -> Option<ErrorKind> {
    match kind {
        "invalid_request_error" if is_context_overflow(message) => Some(ErrorKind::ContextOverflow),
        "invalid_request_error" | "not_found_error" => Some(ErrorKind::InvalidRequest),
        // The request exceeded the byte-size limit: a conversation that does not fit, in bytes.
        "request_too_large" => Some(ErrorKind::ContextOverflow),
        "authentication_error" | "permission_error" => Some(ErrorKind::Auth),
        "rate_limit_error" => Some(ErrorKind::RateLimited),
        "overloaded_error" => Some(ErrorKind::Overloaded),
        "timeout_error" => Some(ErrorKind::Timeout),
        // A server fault or an account problem: nothing in the request can be corrected.
        "api_error" | "billing_error" => Some(ErrorKind::Provider),
        _ => None,
    }
}

/// "prompt is too long: 213462 tokens > 200000 maximum".
fn is_context_overflow(message: &str) -> bool {
    message.to_ascii_lowercase().contains("prompt is too long")
}

fn by_status(status: u16) -> ErrorKind {
    match status {
        // Too many bytes for the request whatever the body says: a conversation that does not fit.
        413 => ErrorKind::ContextOverflow,
        400 | 404 | 405 | 409 | 415 | 422 => ErrorKind::InvalidRequest,
        401 | 403 => ErrorKind::Auth,
        408 | 504 => ErrorKind::Timeout,
        429 => ErrorKind::RateLimited,
        502 | 503 | 529 => ErrorKind::Overloaded,
        // A 500 is a server fault; it is neither a timeout nor an overload.
        _ => ErrorKind::Provider,
    }
}

/// Messages start lowercase and carry no trailing period. An acronym ("API key is invalid") keeps
/// its capital.
fn tidy(message: &str) -> String {
    let trimmed = message.trim().trim_end_matches('.');
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) if first.is_uppercase() && chars.next().is_some_and(char::is_lowercase) => {
            first.to_lowercase().collect::<String>() + &trimmed[first.len_utf8()..]
        }
        Some(_) => trimmed.to_owned(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::anthropic::PROVIDER;
    use crate::provider::ErrorKind::{self, *};
    use serde_json::json;

    /// A recorded response: `rig-cassette/fixtures/cassettes/anthropic/corpus_outcome/model_error.yaml`.
    const INVALID_KEY: &str = r#"{"error": {"message": "API key is invalid.", "type": "authentication_error"}, "request_id": null, "type": "error"}"#;

    /// A recorded response: `rig-cassette/fixtures/cassettes/anthropic/strict_schema_matrix/scalar_root_schema_is_rejected_for_tool_input.yaml`.
    const BAD_SCHEMA: &str = r#"{"error": {"message": "tools.0.custom.input_schema.type: Input should be 'object'", "type": "invalid_request_error"}, "request_id": "req_011CfipNVgzYTtkh327SVBkd", "type": "error"}"#;

    #[test]
    fn recorded_error_responses() {
        let err = status_error(401, INVALID_KEY, None, None, PROVIDER);
        assert_eq!(err.kind(), Auth);
        assert_eq!(err.to_string(), "API key is invalid (provider: anthropic)");
        assert_eq!(err.request_id(), None);

        let err = status_error(400, BAD_SCHEMA, None, None, PROVIDER);
        assert_eq!(err.kind(), InvalidRequest);
        assert_eq!(err.request_id(), Some("req_011CfipNVgzYTtkh327SVBkd"));
        assert_eq!(
            err.to_string(),
            "tools.0.custom.input_schema.type: Input should be 'object' \
             (provider: anthropic, request: req_011CfipNVgzYTtkh327SVBkd)"
        );
    }

    #[test]
    fn the_error_type_decides() {
        for (kind, expected) in [
            ("invalid_request_error", InvalidRequest),
            ("not_found_error", InvalidRequest),
            ("request_too_large", ContextOverflow),
            ("authentication_error", Auth),
            ("permission_error", Auth),
            ("rate_limit_error", RateLimited),
            ("overloaded_error", Overloaded),
            ("timeout_error", Timeout),
            ("api_error", Provider),
            ("billing_error", Provider),
        ] {
            let body = json!({ "type": "error", "error": { "type": kind, "message": "x." } });
            let got = status_error(400, &body.to_string(), None, None, PROVIDER);
            assert_eq!(got.kind(), expected, "{kind}");
            let got = stream_error(&body["error"], PROVIDER);
            assert_eq!(got.kind(), expected, "{kind}");
            assert_eq!(got.to_string(), "x (provider: anthropic)");
        }
    }

    #[test]
    fn a_too_long_prompt_is_a_context_overflow() {
        let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 213462 tokens > 200000 maximum"},"request_id":"req_1"}"#;
        let err = status_error(400, body, None, None, PROVIDER);
        assert_eq!(err.kind(), ContextOverflow);
        assert_eq!(err.request_id(), Some("req_1"));
    }

    #[test]
    fn the_header_supplies_a_missing_request_id_and_retry_after_is_kept() {
        let err = status_error(
            429,
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Number of requests too high"}}"#,
            Some(Duration::from_secs(3)),
            Some("req_from_header"),
            PROVIDER,
        );
        assert_eq!(err.kind(), RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
        assert_eq!(err.request_id(), Some("req_from_header"));
    }

    #[test]
    fn an_unreadable_body_falls_back_to_the_status() {
        for (status, expected) in [
            (400, InvalidRequest),
            (404, InvalidRequest),
            (413, ContextOverflow),
            (401, Auth),
            (403, Auth),
            (408, Timeout),
            (504, Timeout),
            (429, RateLimited),
            (500, Provider),
            (502, Overloaded),
            (503, Overloaded),
            (529, Overloaded),
            (418, Provider),
        ] {
            let err = status_error(status, "<html>bad gateway</html>", None, None, PROVIDER);
            assert_eq!(err.kind(), expected, "status {status}");
            assert_eq!(
                err.to_string(),
                format!("http status {status} (provider: anthropic)")
            );
        }
    }

    #[test]
    fn a_stream_error_event_is_classified_like_the_same_http_error() {
        let data = json!({
            "type": "error",
            "error": { "type": "overloaded_error", "message": "Overloaded" }
        });
        let err = stream_error(&data["error"], PROVIDER);
        assert_eq!(err.kind(), Overloaded);
        assert_eq!(err.to_string(), "overloaded (provider: anthropic)");
    }

    #[test]
    fn an_unknown_error_type_is_a_provider_error() {
        let data =
            json!({ "type": "error", "error": { "type": "error", "message": "test error" } });
        assert_eq!(
            stream_error(&data["error"], PROVIDER).kind(),
            ErrorKind::Provider
        );
        let err = status_error(
            402,
            r#"{"error":{"type":"billing_error","message":"Invalid credit card"}}"#,
            None,
            None,
            PROVIDER,
        );
        assert_eq!(err.kind(), Provider);
    }

    #[test]
    fn messages_are_tidied_without_breaking_acronyms() {
        assert_eq!(tidy("Overloaded"), "overloaded");
        assert_eq!(tidy("API key is invalid."), "API key is invalid");
        assert_eq!(tidy("  Prompt is too long. "), "prompt is too long");
        assert_eq!(tidy("É"), "É");
        assert_eq!(tidy(""), "");
    }
}
