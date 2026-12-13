//! Converse errors → `Error`. Pure.
//!
//! A failed response is `{"message": "…"}`; the name of the exception travels in the
//! `x-amzn-errortype` header, as `ValidationException:http://internal.amazon.com/coral/com.amazon.bedrock/`.
//! Inside a stream the same exception is a frame whose `:exception-type` names it, or an event
//! named after it. The name says more than the status, so it decides and the status only classifies
//! a response that carries none.

use std::time::Duration;

use super::PROVIDER;
use crate::provider::{Error, ErrorKind, Json};

/// Classifies a non-success HTTP response. `error_type` is the `x-amzn-errortype` response header
/// as it came; `request_id` the `x-amzn-requestid` one.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    error_type: Option<&str>,
    retry_after: Option<Duration>,
    request_id: Option<&str>,
) -> Error {
    let parsed: Option<Json> = serde_json::from_str(body).ok();
    let message = parsed
        .as_ref()
        .and_then(|json| {
            json["message"]
                .as_str()
                .or_else(|| json["Message"].as_str())
        })
        .unwrap_or("unknown error");
    let kind = error_type
        .map(name_of)
        .and_then(|name| kind_of(name, message))
        .unwrap_or_else(|| by_status(status));
    let err = Error::new(kind, tidy(message)).with_provider(PROVIDER);
    let err = match retry_after {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    };
    match request_id.filter(|id| !id.is_empty()) {
        Some(id) => err.with_request_id(id),
        None => err,
    }
}

/// Classifies an exception reported inside a stream: `name` is its `:exception-type`, or the type
/// of the event that carries it.
pub(crate) fn exception(name: Option<&str>, message: &str) -> Error {
    let kind = name
        .and_then(|name| kind_of(name, message))
        .unwrap_or(ErrorKind::Provider);
    let message = if message.is_empty() {
        "unknown error"
    } else {
        message
    };
    Error::new(kind, tidy(message)).with_provider(PROVIDER)
}

/// The exception's name, without the namespace the header appends to it.
fn name_of(header: &str) -> &str {
    header.split(':').next().unwrap_or(header)
}

/// The header spells the names as AWS documents them, a stream as a lower-case camel case, so the
/// case of the name is not read.
///
/// The overload is what AWS says to retry as it is: a server fault, a service that is down, a
/// model that is not ready, a stream that failed on the model's side. A quota that an account
/// resubmits against later is a rate limit, and not a request that was rejected.
fn kind_of(name: &str, message: &str) -> Option<ErrorKind> {
    let is = |exception: &str| name.eq_ignore_ascii_case(exception);
    let kind = if is("throttlingException") || is("serviceQuotaExceededException") {
        ErrorKind::RateLimited
    } else if is("accessDeniedException") {
        ErrorKind::Auth
    } else if is("validationException") {
        if is_context_overflow(message) {
            ErrorKind::ContextOverflow
        } else {
            ErrorKind::InvalidRequest
        }
    } else if is("resourceNotFoundException") {
        ErrorKind::InvalidRequest
    } else if is("modelTimeoutException") {
        ErrorKind::Timeout
    } else if is("internalServerException")
        || is("serviceUnavailableException")
        || is("modelNotReadyException")
        || is("modelStreamErrorException")
    {
        ErrorKind::Overloaded
    } else {
        return None;
    };
    Some(kind)
}

/// "Input is too long for requested model".
fn is_context_overflow(message: &str) -> bool {
    message
        .to_ascii_lowercase()
        .contains("input is too long for requested model")
}

fn by_status(status: u16) -> ErrorKind {
    match status {
        // Too many bytes for the request whatever the body says: a conversation that does not fit.
        413 => ErrorKind::ContextOverflow,
        400 | 404 | 405 | 409 | 415 | 422 => ErrorKind::InvalidRequest,
        401 | 403 => ErrorKind::Auth,
        408 | 504 => ErrorKind::Timeout,
        429 => ErrorKind::RateLimited,
        502 | 503 => ErrorKind::Overloaded,
        // A 500 is a server fault; it is neither a timeout nor an overload.
        _ => ErrorKind::Provider,
    }
}

/// Messages start lowercase and carry no trailing period. An acronym keeps its capital.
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

    #[test]
    fn the_exception_decides() {
        for (name, kind) in [
            ("throttlingException", ErrorKind::RateLimited),
            ("ThrottlingException", ErrorKind::RateLimited),
            ("ServiceQuotaExceededException", ErrorKind::RateLimited),
            ("accessDeniedException", ErrorKind::Auth),
            ("validationException", ErrorKind::InvalidRequest),
            ("ValidationException", ErrorKind::InvalidRequest),
            ("resourceNotFoundException", ErrorKind::InvalidRequest),
            ("modelTimeoutException", ErrorKind::Timeout),
            ("internalServerException", ErrorKind::Overloaded),
            ("serviceUnavailableException", ErrorKind::Overloaded),
            ("modelStreamErrorException", ErrorKind::Overloaded),
            ("modelNotReadyException", ErrorKind::Overloaded),
            ("modelErrorException", ErrorKind::Provider),
            ("somethingNewException", ErrorKind::Provider),
        ] {
            assert_eq!(
                exception(Some(name), "Something happened.").kind(),
                kind,
                "{name}"
            );
        }
        assert_eq!(exception(None, "oops").kind(), ErrorKind::Provider);
    }

    #[test]
    fn a_too_long_input_is_a_context_overflow() {
        assert_eq!(
            exception(
                Some("validationException"),
                "Input is too long for requested model."
            )
            .kind(),
            ErrorKind::ContextOverflow
        );
    }

    #[test]
    fn the_status_classifies_a_response_without_a_name() {
        for (status, kind) in [
            (400, ErrorKind::InvalidRequest),
            (404, ErrorKind::InvalidRequest),
            (401, ErrorKind::Auth),
            (408, ErrorKind::Timeout),
            (429, ErrorKind::RateLimited),
            (500, ErrorKind::Provider),
            (503, ErrorKind::Overloaded),
        ] {
            assert_eq!(
                status_error(status, "not json", None, None, None).kind(),
                kind
            );
        }
        assert_eq!(
            status_error(503, "", None, None, None).to_string(),
            "unknown error (provider: bedrock)"
        );
    }

    #[test]
    fn the_name_in_the_header_wins_over_the_status() {
        let err = status_error(
            400,
            r#"{"message":"Too many requests."}"#,
            Some("ThrottlingException:http://internal.amazon.com/coral/com.amazon.bedrock/"),
            Some(Duration::from_secs(2)),
            Some("req-1"),
        );
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
        assert_eq!(err.request_id(), Some("req-1"));
        assert_eq!(
            err.to_string(),
            "too many requests (provider: bedrock, request: req-1)"
        );
    }

    #[test]
    fn messages_are_tidied() {
        assert_eq!(
            exception(None, "  The model did not answer.  ").to_string(),
            "the model did not answer (provider: bedrock)"
        );
        assert_eq!(
            exception(None, "API key is not valid").to_string(),
            "API key is not valid (provider: bedrock)"
        );
    }
}
