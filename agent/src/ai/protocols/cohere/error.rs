//! Native chat API error bodies → `Error`. Pure.
//!
//! The API documents one shape for every failure, `{ message, id }`, and the statuses it answers
//! with; rig recorded a 404 in that shape on Cohere's compatibility route ("model '…' not found").
//! No failure of the native route was recorded. The wording of the message says what a failure is
//! when it names one; otherwise the status does.

use std::time::Duration;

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
        Some(message) => {
            // The body is the more specific, except that it must not turn an authentication or a
            // rate limit into something milder.
            match classify(&message).filter(|_| !matches!(status, 401 | 403 | 429)) {
                Some(kind) => (kind, lowercase_first(&message)),
                None => (by_status, lowercase_first(&message)),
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

/// The message of an error body, in the shapes seen: `{ message }` (the documented one), and the
/// `{ error }` or `{ detail }` a proxy in front of the API may answer with.
fn error_object(body: &Json) -> Option<String> {
    let message = match &body["error"] {
        Json::String(message) => Some(message.clone()),
        Json::Object(_) => body["error"]["message"].as_str().map(str::to_owned),
        _ => None,
    }
    .or_else(|| body["message"].as_str().map(str::to_owned))
    .or_else(|| body["detail"].as_str().map(str::to_owned))?;
    (!message.trim().is_empty()).then_some(message)
}

/// What the wording of a message says about the failure, when it names one.
fn classify(message: &str) -> Option<ErrorKind> {
    let lower = message.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    Some(
        if says(&[
            "too many tokens",
            "context window",
            "context length",
            "prompt is too long",
        ]) {
            ErrorKind::ContextOverflow
        } else if says(&["rate limit", "too many requests"]) {
            ErrorKind::RateLimited
        } else if says(&[
            "deny-listed",
            "deny listed",
            "content filter",
            "safety system",
        ]) {
            ErrorKind::ContentFilter
        } else if says(&[
            "api key",
            "api token",
            "unauthorized",
            "forbidden",
            "not allowed",
        ]) {
            ErrorKind::Auth
        } else if says(&["timed out", "timeout"]) {
            ErrorKind::Timeout
        } else if says(&["internal server error", "overloaded", "service unavailable"]) {
            ErrorKind::Overloaded
        } else if says(&[
            "not found",
            "not well formed",
            "invalid request",
            "validation",
        ]) {
            ErrorKind::InvalidRequest
        } else {
            return None;
        },
    )
}

/// What an HTTP status says about a failure when the message names nothing.
///
/// The statuses are the API's own: `498` is a deny-listed token, `499` a request the client
/// cancelled, `501` a feature not implemented.
fn kind_of_status(status: u16) -> ErrorKind {
    match status {
        400 | 404 | 405 | 409 | 413 | 415 | 422 | 501 => ErrorKind::InvalidRequest,
        401 | 403 => ErrorKind::Auth,
        408 | 504 => ErrorKind::Timeout,
        429 => ErrorKind::RateLimited,
        498 => ErrorKind::ContentFilter,
        500 | 502 | 503 => ErrorKind::Overloaded,
        _ => ErrorKind::Provider,
    }
}

/// Error messages start lowercase and carry no trailing period.
fn lowercase_first(s: &str) -> String {
    let trimmed = s.trim().trim_end_matches('.');
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect::<String>(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(status: u16, body: &str) -> ErrorKind {
        status_error(status, body, None, "cohere").kind()
    }

    #[test]
    fn a_status_without_a_readable_body_names_the_failure() {
        for (status, expected) in [
            (400, ErrorKind::InvalidRequest),
            (401, ErrorKind::Auth),
            (403, ErrorKind::Auth),
            (404, ErrorKind::InvalidRequest),
            (408, ErrorKind::Timeout),
            (422, ErrorKind::InvalidRequest),
            (429, ErrorKind::RateLimited),
            (498, ErrorKind::ContentFilter),
            (499, ErrorKind::Provider),
            (500, ErrorKind::Overloaded),
            (501, ErrorKind::InvalidRequest),
            (503, ErrorKind::Overloaded),
            (504, ErrorKind::Timeout),
            (530, ErrorKind::Provider),
        ] {
            let err = status_error(status, "<html>503</html>", None, "cohere");
            assert_eq!(err.kind(), expected, "{status}");
            assert_eq!(
                err.to_string(),
                format!("http status {status} (provider: cohere)")
            );
            assert_eq!(err.retry_after(), None);
        }
        assert_eq!(
            status_error(429, "", Some(Duration::from_secs(3)), "cohere").retry_after(),
            Some(Duration::from_secs(3))
        );
    }

    #[test]
    fn the_recorded_404_of_the_compatibility_route_is_an_invalid_request() {
        // rig@6099c374c9 `crates/rig-cassette/fixtures/cassettes/cohere/errors/…yaml`, verbatim.
        let err = status_error(
            404,
            r#"{"id":"a9a94239-15e6-469e-93de-b3557cb3b5b2","message":"model 'command-does-not-exist' not found, make sure the correct model ID was used and that you have access to the model."}"#,
            None,
            "cohere",
        );
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(
            err.to_string(),
            "model 'command-does-not-exist' not found, make sure the correct model ID was used and \
             that you have access to the model (provider: cohere)"
        );
    }

    #[test]
    fn the_wording_of_the_message_names_the_failure() {
        for (status, body, expected) in [
            (
                400,
                r#"{"message":"Invalid token: prompt is too long: 250000 tokens > 200000 maximum."}"#,
                ErrorKind::ContextOverflow,
            ),
            (
                422,
                r#"{"message":"The request contains a deny-listed token."}"#,
                ErrorKind::ContentFilter,
            ),
            (
                498,
                r#"{"message":"invalid token"}"#,
                ErrorKind::ContentFilter,
            ),
            (
                500,
                r#"{"message":"internal server error"}"#,
                ErrorKind::Overloaded,
            ),
            (
                503,
                r#"{"message":"Service unavailable: too many concurrent users"}"#,
                ErrorKind::Overloaded,
            ),
            (
                504,
                r#"{"message":"The request to the server timed out."}"#,
                ErrorKind::Timeout,
            ),
            (
                400,
                r#"{"message":"invalid request: max_tokens must be positive"}"#,
                ErrorKind::InvalidRequest,
            ),
            // Nothing named: the status stands.
            (
                400,
                r#"{"message":"something else"}"#,
                ErrorKind::InvalidRequest,
            ),
            (
                500,
                r#"{"message":"something else"}"#,
                ErrorKind::Overloaded,
            ),
        ] {
            assert_eq!(kind(status, body), expected, "{body}");
        }
        // The message cannot turn an authentication or a rate limit into something milder.
        assert_eq!(
            kind(401, r#"{"message":"too many tokens"}"#),
            ErrorKind::Auth
        );
        assert_eq!(
            kind(429, r#"{"message":"invalid request"}"#),
            ErrorKind::RateLimited
        );
    }

    #[test]
    fn the_shapes_a_proxy_answers_with_are_read_too() {
        for (status, body, expected, message) in [
            (
                401,
                r#"{"message":"No API key provided."}"#,
                ErrorKind::Auth,
                "no API key provided",
            ),
            (
                429,
                r#"{"message":"Too many requests"}"#,
                ErrorKind::RateLimited,
                "too many requests",
            ),
            (
                401,
                r#"{"error":"Unauthorized"}"#,
                ErrorKind::Auth,
                "unauthorized",
            ),
            (
                400,
                r#"{"error":{"message":"bad request: messages is missing"}}"#,
                ErrorKind::InvalidRequest,
                "bad request: messages is missing",
            ),
            (
                422,
                r#"{"detail":"Unprocessable entity"}"#,
                ErrorKind::InvalidRequest,
                "unprocessable entity",
            ),
        ] {
            let err = status_error(status, body, None, "cohere");
            assert_eq!(err.kind(), expected, "{body}");
            assert_eq!(
                err.to_string(),
                format!("{message} (provider: cohere)"),
                "{body}"
            );
        }
        // A message that is not a string, or blank, leaves the status alone.
        assert_eq!(
            kind(404, r#"{"message":null,"id":"x"}"#),
            ErrorKind::InvalidRequest
        );
        assert_eq!(kind(500, r#"{"message":"   "}"#), ErrorKind::Overloaded);
        assert_eq!(kind(401, "not json"), ErrorKind::Auth);
    }
}
