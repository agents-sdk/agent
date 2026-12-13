//! generateContent error bodies and HTTP statuses → `Error`. Pure.
//!
//! Google uses one shape everywhere: `{"error": {"code", "message", "status", "details"}}` in a
//! failed response and as a data frame inside a stream that already began. The `status` is a
//! google.rpc code and says more than the HTTP status (a 400 may be a bad API key), so it decides
//! and the HTTP status only classifies a body that could not be read.

use std::time::Duration;

use crate::provider::{Error, ErrorKind, Json};

/// Classifies a non-success HTTP response. `request_id` is a response header that names the
/// request, used when the body carries none. `provider` is the name of the deployment that answered,
/// for the error.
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
            error["status"]
                .as_str()
                .and_then(|status| kind_of(status, error))
                .unwrap_or_else(|| by_status(status)),
            message_of(error).to_owned(),
        ),
        None => (by_status(status), format!("http status {status}")),
    };
    let err = Error::new(kind, tidy(&message)).with_provider(provider);
    // A `RetryInfo` detail says how long to wait when the header is missing.
    let err = match retry_after.or_else(|| detail.and_then(retry_delay)) {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    };
    let request_id = request_id.filter(|id| !id.is_empty());
    match request_id {
        Some(id) => err.with_request_id(id),
        None => err,
    }
}

/// Classifies the error object of a data frame inside a stream.
pub(super) fn stream_error(error: &Json, provider: &str) -> Error {
    let kind = error["status"]
        .as_str()
        .and_then(|status| kind_of(status, error))
        .unwrap_or(ErrorKind::Provider);
    let err = Error::new(kind, tidy(message_of(error))).with_provider(provider);
    match retry_delay(error) {
        Some(delay) => err.with_retry_after(delay),
        None => err,
    }
}

fn message_of(error: &Json) -> &str {
    error["message"].as_str().unwrap_or("unknown error")
}

/// The google.rpc status decides. `error` is the whole error object: a bad key is named by a detail,
/// not by the status it arrives with.
fn kind_of(status: &str, error: &Json) -> Option<ErrorKind> {
    match status {
        "INVALID_ARGUMENT" if has_reason(error, "API_KEY_INVALID") => Some(ErrorKind::Auth),
        "INVALID_ARGUMENT" | "NOT_FOUND" | "FAILED_PRECONDITION" | "OUT_OF_RANGE" => {
            Some(ErrorKind::InvalidRequest)
        }
        "UNAUTHENTICATED" | "PERMISSION_DENIED" => Some(ErrorKind::Auth),
        "RESOURCE_EXHAUSTED" => Some(ErrorKind::RateLimited),
        "DEADLINE_EXCEEDED" => Some(ErrorKind::Timeout),
        "UNAVAILABLE" => Some(ErrorKind::Overloaded),
        // A server fault: nothing in the request can be corrected, and it is not an overload.
        _ => None,
    }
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
        _ => ErrorKind::Provider,
    }
}

/// Whether an `ErrorInfo` detail carries `reason`.
fn has_reason(error: &Json, reason: &str) -> bool {
    error["details"].as_array().is_some_and(|details| {
        details.iter().any(|detail| {
            detail["reason"].as_str() == Some(reason)
                && detail["@type"]
                    .as_str()
                    .is_some_and(|kind| kind.ends_with("google.rpc.ErrorInfo"))
        })
    })
}

/// The wait of a `RetryInfo` detail, written like `34.4s` or `500ms`.
fn retry_delay(error: &Json) -> Option<Duration> {
    let delay =
        error["details"]
            .as_array()?
            .iter()
            .find_map(|detail| match detail["@type"].as_str() {
                Some(kind) if kind.ends_with("google.rpc.RetryInfo") => {
                    detail["retryDelay"].as_str()
                }
                _ => None,
            })?;
    let delay = delay.trim();
    let seconds = match delay.strip_suffix("ms") {
        Some(digits) => digits.parse::<f64>().ok()? / 1000.0,
        None => delay.strip_suffix('s')?.parse::<f64>().ok()?,
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Duration::try_from_secs_f64(seconds).ok()
}

/// Messages start lowercase and carry no trailing period. An acronym ("API key not valid") keeps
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
    use crate::ai::protocols::google::PROVIDER;
    use crate::provider::ErrorKind::{self, *};
    use serde_json::json;
    use std::time::Duration;

    /// A recorded response: `rig-cassette/fixtures/cassettes/gemini/error_envelope/nonexistent_model_streaming_error_preserves_status_and_body.yaml`.
    const NOT_FOUND: &str = include_str!("../../../../testdata/google/error_not_found.json");

    /// A recorded response: `…/gemini/models/list_models_rejected_key_reports_api_error_with_context.yaml`.
    const BAD_KEY: &str = include_str!("../../../../testdata/google/error_api_key.json");

    /// A recorded response: vercel-ai `packages/google/src/__fixtures__/google-429-retry-info.json`.
    const RATE_LIMIT: &str = r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":"GenerateRequestsPerMinutePerProjectPerModel-FreeTier"}]},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"34.4s"}]}}"#;

    fn body(status: &str, message: &str) -> String {
        json!({ "error": { "code": 400, "message": message, "status": status } }).to_string()
    }

    #[test]
    fn recorded_error_responses() {
        let err = status_error(404, NOT_FOUND, None, None, PROVIDER);
        assert_eq!(err.kind(), InvalidRequest);
        assert_eq!(
            err.to_string(),
            "models/gemini-nonexistent-rig-test is not found for API version v1beta, or is not \
             supported for generateContent. Call ModelService.ListModels to see the list of \
             available models and their supported methods (provider: google)"
        );

        // A bad key arrives as a 400; its detail is what makes it an authentication failure.
        let err = status_error(400, BAD_KEY, None, None, PROVIDER);
        assert_eq!(err.kind(), Auth);
        assert_eq!(
            err.to_string(),
            "API key not valid. Please pass a valid API key (provider: google)"
        );
        assert_eq!(err.retry_after(), None);
    }

    #[test]
    fn the_rpc_status_decides() {
        for (status, http, expected) in [
            ("INVALID_ARGUMENT", 400, InvalidRequest),
            ("NOT_FOUND", 404, InvalidRequest),
            ("FAILED_PRECONDITION", 400, InvalidRequest),
            ("OUT_OF_RANGE", 400, InvalidRequest),
            ("UNAUTHENTICATED", 401, Auth),
            ("PERMISSION_DENIED", 403, Auth),
            ("RESOURCE_EXHAUSTED", 429, RateLimited),
            ("DEADLINE_EXCEEDED", 504, Timeout),
            ("UNAVAILABLE", 503, Overloaded),
            ("INTERNAL", 500, Provider),
            ("UNKNOWN", 500, Provider),
            ("ABORTED", 409, InvalidRequest),
            ("A_STATUS_THIS_VERSION_DOES_NOT_KNOW", 507, Provider),
        ] {
            let err = status_error(
                http,
                &body(status, "Something happened."),
                None,
                None,
                PROVIDER,
            );
            assert_eq!(err.kind(), expected, "{status}");
            assert_eq!(err.provider(), Some(PROVIDER));
            assert_eq!(
                err.to_string(),
                format!("something happened (provider: {PROVIDER})"),
                "{status}"
            );
        }
    }

    #[test]
    fn the_http_status_classifies_what_cannot_be_read() {
        for (http, expected) in [
            (400, InvalidRequest),
            (401, Auth),
            (403, Auth),
            (404, InvalidRequest),
            (408, Timeout),
            (413, ContextOverflow),
            (429, RateLimited),
            (500, Provider),
            (502, Overloaded),
            (503, Overloaded),
            (504, Timeout),
        ] {
            for body in [
                "",
                "<html>Bad Gateway</html>",
                r#"{"error": "nope"}"#,
                r#"{"error": {"message": "x"}}"#,
            ] {
                let err = status_error(http, body, None, None, PROVIDER);
                assert_eq!(err.kind(), expected, "{http} {body}");
                assert_eq!(err.provider(), Some(PROVIDER));
            }
        }
        assert_eq!(
            status_error(502, "<html>Bad Gateway</html>", None, None, PROVIDER).to_string(),
            "http status 502 (provider: google)"
        );
    }

    #[test]
    fn retry_after_comes_from_the_header_then_the_body() {
        let recorded = status_error(429, RATE_LIMIT, None, None, PROVIDER);
        assert_eq!(recorded.kind(), RateLimited);
        assert_eq!(recorded.retry_after(), Some(Duration::from_millis(34_400)));

        // The header says the same thing sooner; it wins.
        let header = Duration::from_secs(2);
        let err = status_error(429, RATE_LIMIT, Some(header), None, PROVIDER);
        assert_eq!(err.retry_after(), Some(header));

        let err = status_error(
            503,
            &body("UNAVAILABLE", "The service is currently unavailable."),
            Some(Duration::from_millis(1500)),
            None,
            PROVIDER,
        );
        assert_eq!(err.retry_after(), Some(Duration::from_millis(1500)));
    }

    #[test]
    fn retry_delays_are_read_in_both_units() {
        for (text, expected) in [
            ("1s", Duration::from_secs(1)),
            ("34.4s", Duration::from_millis(34_400)),
            ("0.5s", Duration::from_millis(500)),
            ("500ms", Duration::from_millis(500)),
            ("0s", Duration::ZERO),
        ] {
            let error = json!({ "details": [{ "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": text }] });
            assert_eq!(retry_delay(&error), Some(expected), "{text}");
        }
        // Not a delay: nothing is guessed.
        for text in ["", "soon", "5", "-1s", "1m", "1.5"] {
            let error = json!({ "details": [{ "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": text }] });
            assert_eq!(retry_delay(&error), None, "{text}");
        }
        assert_eq!(
            retry_delay(
                &json!({ "details": [{ "@type": "type.googleapis.com/google.rpc.QuotaFailure" }] })
            ),
            None
        );
        assert_eq!(retry_delay(&json!({})), None);
    }

    #[test]
    fn a_request_id_is_kept() {
        let err = status_error(404, NOT_FOUND, None, Some("req_1"), PROVIDER);
        assert_eq!(err.request_id(), Some("req_1"));
        assert_eq!(
            status_error(404, NOT_FOUND, None, Some(""), PROVIDER).request_id(),
            None
        );
    }

    #[test]
    fn messages_are_tidy() {
        for (wire, expected) in [
            (
                "API key not valid. Please pass a valid API key.",
                "API key not valid. Please pass a valid API key",
            ),
            (
                "Request contains an invalid argument.",
                "request contains an invalid argument",
            ),
            ("The model is overloaded..", "the model is overloaded"),
            ("  Spaced out.  ", "spaced out"),
            ("", ""),
        ] {
            assert_eq!(tidy(wire), expected, "{wire:?}");
            assert_eq!(
                status_error(500, &body("INTERNAL", wire), None, None, PROVIDER).to_string(),
                format!("{expected} (provider: google)"),
                "{wire:?}"
            );
        }
    }

    #[test]
    fn an_error_inside_a_stream_is_classified_the_same_way() {
        let err = stream_error(
            &json!({ "code": 429, "message": "Resource has been exhausted.", "status": "RESOURCE_EXHAUSTED", "details": [{ "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "12s" }] }),
            PROVIDER,
        );
        assert_eq!(err.kind(), RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(12)));
        assert_eq!(
            err.to_string(),
            "resource has been exhausted (provider: google)"
        );

        let err = stream_error(
            &json!({ "code": 400, "message": "API key not valid. Please pass a valid API key.", "status": "INVALID_ARGUMENT", "details": [{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "API_KEY_INVALID" }] }),
            PROVIDER,
        );
        assert_eq!(err.kind(), Auth);

        // A status this version does not know is still an error, of the provider's making.
        let err = stream_error(
            &json!({ "code": 500, "message": "Internal error encountered." }),
            PROVIDER,
        );
        assert_eq!(err.kind(), Provider);
        assert_eq!(
            err.to_string(),
            "internal error encountered (provider: google)"
        );
        assert_eq!(
            stream_error(&json!({}), PROVIDER).to_string(),
            "unknown error (provider: google)"
        );
    }
}
