//! Responses API error bodies and stream errors → `Error`. Pure.
//!
//! The HTTP error body is OpenAI's for every endpoint, so the Chat Completions classifier does that
//! work. What is specific to Responses lives here: the `error` event and the failed response inside
//! a stream, and the wording that says the context window was exceeded.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;

use crate::ai::protocols::openai_chat::{Quirks, error_object, status_error as classify_status};
use crate::provider::{Error, Json};

/// Classifies a non-success HTTP response. The body's error object refines the status when present.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    provider: &str,
) -> Error {
    let overflow = serde_json::from_str::<Json>(body)
        .ok()
        .filter(|parsed| exceeds_context(&parsed["error"]["message"]));
    let body = match overflow {
        Some(mut parsed) => {
            with_overflow_code(&mut parsed["error"]);
            Cow::Owned(parsed.to_string())
        }
        None => Cow::Borrowed(body),
    };
    classify_status(status, &body, retry_after, &Quirks::neutral(provider))
}

/// Classifies an `error` event or a `response.failed` event.
pub(crate) fn stream_error(event: &Json, provider: &str) -> Error {
    let failed = event["type"] == "response.failed";
    let detail = if failed {
        &event["response"]["error"]
    } else {
        &event["error"]
    };
    let mut object = match detail {
        detail if detail.is_object() => detail.clone(),
        // An `error` event names the failure in `code`; the error body spreads the same names over
        // `type` and `code`, so the shared classifier reads both.
        _ if !failed => json!({
            "message": event["message"],
            "type": event["code"],
            "code": event["code"],
            "param": event["param"],
        }),
        _ => json!({ "message": "the response failed" }),
    };
    with_overflow_code(&mut object);
    error_object(&object, provider, &BTreeMap::new())
}

/// "Your input exceeds the context window of this model." Some compatible endpoints say it without
/// the usual `code`, so it is added for the shared classifier.
fn exceeds_context(message: &Json) -> bool {
    message.as_str().is_some_and(|message| {
        message
            .to_ascii_lowercase()
            .contains("exceeds the context window")
    })
}

fn with_overflow_code(error: &mut Json) {
    if exceeds_context(&error["message"]) {
        error["code"] = json!("context_length_exceeded");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ErrorKind::*;
    use serde_json::json;

    /// A recorded response: `rig-cassette/fixtures/cassettes/openai/error_envelope/`
    /// `nonexistent_model_streaming_error_preserves_status_and_body.yaml`.
    const UNKNOWN_MODEL: &str = r#"{"error":{"code":"model_not_found","message":"The requested model 'gpt-4o-mini-nonexistent-rig-test' does not exist.","param":"model","type":"invalid_request_error"}}"#;

    #[test]
    fn statuses_and_bodies() {
        for (status, body, expected) in [
            (400, UNKNOWN_MODEL, InvalidRequest),
            (400, "", InvalidRequest),
            (
                401,
                r#"{"error":{"message":"Incorrect API key","type":"invalid_api_key"}}"#,
                Auth,
            ),
            (403, "forbidden", Auth),
            (404, "", InvalidRequest),
            (408, "", Timeout),
            (
                429,
                r#"{"error":{"message":"Rate limit reached","type":"rate_limit_error"}}"#,
                RateLimited,
            ),
            (
                429,
                r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota"}}"#,
                RateLimited,
            ),
            (
                503,
                r#"{"error":{"message":"The server had an error","type":"server_error"}}"#,
                Overloaded,
            ),
            (500, "", Overloaded),
            (504, "", Overloaded),
            (418, "", Provider),
        ] {
            let err = status_error(status, body, None, "openai");
            assert_eq!(err.kind(), expected, "status {status}: {body}");
            assert_eq!(err.provider(), Some("openai"));
        }
    }

    #[test]
    fn a_too_long_input_is_a_context_overflow_by_code_or_by_wording() {
        for body in [
            r#"{"error":{"message":"Your input exceeds the context window of this model.","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
            r#"{"error":{"message":"Your input exceeds the context window of this model. Please adjust your input and try again.","type":"invalid_request_error","param":null,"code":null}}"#,
        ] {
            let err = status_error(400, body, None, "openai");
            assert_eq!(err.kind(), ContextOverflow);
            assert!(
                err.to_string()
                    .starts_with("your input exceeds the context window"),
                "{err}"
            );
        }
    }

    #[test]
    fn a_content_filter_and_retry_after_are_kept() {
        let body = r#"{"error":{"message":"Invalid prompt: your prompt was flagged","type":"invalid_request_error","code":"content_filter"}}"#;
        assert_eq!(
            status_error(400, body, None, "openai").kind(),
            ContentFilter
        );
        let err = status_error(
            429,
            r#"{"error":{"message":"Rate limit reached","type":"rate_limit_error"}}"#,
            Some(Duration::from_secs(2)),
            "openai",
        );
        assert_eq!(err.kind(), RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
    }

    #[test]
    fn a_malformed_body_falls_back_to_the_status() {
        for (status, expected) in [(400, InvalidRequest), (401, Auth), (503, Overloaded)] {
            let err = status_error(status, "<html>bad gateway</html>", None, "openai");
            assert_eq!(err.kind(), expected);
            assert_eq!(
                err.to_string(),
                format!("http status {status} (provider: openai)")
            );
        }
    }

    #[test]
    fn an_error_event_is_classified_in_both_of_its_shapes() {
        // Documented: the fields are at the top level of the event.
        let top = json!({
            "type": "error",
            "sequence_number": 2,
            "code": "server_error",
            "message": "The server had an error while processing your request.",
        });
        let err = stream_error(&top, "openai");
        assert_eq!(err.kind(), Overloaded);
        assert_eq!(
            err.to_string(),
            "the server had an error while processing your request (provider: openai)"
        );

        // Captured: an early `insufficient_quota` arrived nested under `error`.
        let nested = json!({
            "type": "error",
            "sequence_number": 2,
            "error": { "type": "insufficient_quota", "code": "insufficient_quota", "message": "You exceeded your current quota" },
        });
        assert_eq!(stream_error(&nested, "openai").kind(), RateLimited);

        let limited =
            json!({ "type": "error", "code": "rate_limit_exceeded", "message": "Slow down" });
        assert_eq!(stream_error(&limited, "openai").kind(), RateLimited);
    }

    #[test]
    fn a_failed_response_is_its_error() {
        let failed = json!({
            "type": "response.failed",
            "response": { "status": "failed", "error": { "code": "insufficient_quota", "message": "You exceeded your current quota." } },
        });
        let err = stream_error(&failed, "openai");
        assert_eq!(err.kind(), RateLimited);
        assert_eq!(
            err.to_string(),
            "you exceeded your current quota (provider: openai)"
        );

        let silent =
            json!({ "type": "response.failed", "response": { "status": "failed", "error": null } });
        let err = stream_error(&silent, "openai");
        assert_eq!(err.kind(), Provider);
        assert_eq!(err.to_string(), "the response failed (provider: openai)");
    }

    #[test]
    fn an_overflow_reported_in_a_stream_is_a_context_overflow() {
        let event = json!({
            "type": "error",
            "code": null,
            "message": "Your input exceeds the context window of this model.",
        });
        assert_eq!(stream_error(&event, "openai").kind(), ContextOverflow);
    }
}
