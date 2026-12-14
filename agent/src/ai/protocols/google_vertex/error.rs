//! Vertex AI error bodies → `Error`. Pure.
//!
//! Vertex AI answers a failed request in Google's envelope, whatever made the model:
//! `{"error": {"code", "message", "status"}}`. A body in the Messages API's own shape is read by its
//! error type, in case one arrives that way. Inside a stream each protocol reports its errors, and
//! the cores read them.

use std::time::Duration;

use super::PROVIDER;
use crate::ai::protocols::{anthropic, google};
use crate::provider::{Error, Json};

/// Classifies a non-success HTTP response. `request_id` is a response header that names the
/// request, used when the body carries none.
pub(crate) fn status_error(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    request_id: Option<&str>,
) -> Error {
    let in_the_messages_shape = serde_json::from_str::<Json>(body)
        .is_ok_and(|json| json["type"] == "error" && json["error"].is_object());
    if in_the_messages_shape {
        anthropic::status_error(status, body, retry_after, request_id, PROVIDER)
    } else {
        google::status_error(status, body, retry_after, request_id, PROVIDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ErrorKind::{self, *};
    use serde_json::json;

    const GOOGLE_ENVELOPE: &str = r#"{"error":{"code":429,"message":"Resource has been exhausted.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"34s"}]}}"#;
    const MESSAGES_ENVELOPE: &str = r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"},"request_id":"req_1"}"#;

    #[test]
    fn a_failed_request_is_read_in_whichever_shape_it_came() {
        let google_shaped = status_error(429, GOOGLE_ENVELOPE, None, None);
        assert_eq!(google_shaped.kind(), RateLimited);
        assert_eq!(google_shaped.retry_after(), Some(Duration::from_secs(34)));
        assert_eq!(google_shaped.provider(), Some(PROVIDER));
        assert_eq!(
            google_shaped.to_string(),
            "resource has been exhausted (provider: google-vertex)"
        );

        let messages_shaped = status_error(529, MESSAGES_ENVELOPE, None, None);
        assert_eq!(messages_shaped.kind(), Overloaded);
        assert_eq!(messages_shaped.request_id(), Some("req_1"));
        assert_eq!(messages_shaped.provider(), Some(PROVIDER));
    }

    #[test]
    fn what_cannot_be_read_is_classified_by_its_status() {
        for (status, kind) in [
            (400, InvalidRequest),
            (401, Auth),
            (403, Auth),
            (404, InvalidRequest),
            (413, ContextOverflow),
            (429, RateLimited),
            (500, Provider),
            (503, Overloaded),
        ] {
            let err = status_error(status, "<html>bad gateway</html>", None, None);
            assert_eq!(err.kind(), kind, "{status}");
            assert_eq!(err.provider(), Some(PROVIDER), "{status}");
        }
        // A retry-after header is kept whatever the body says.
        let err = status_error(429, GOOGLE_ENVELOPE, Some(Duration::from_secs(2)), None);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(2)));
    }

    #[test]
    fn the_json_of_a_messages_reply_is_not_mistaken_for_an_error() {
        // A body that merely holds a `type` is a reply that should not have failed, not an error.
        let err = status_error(500, r#"{"type":"message","role":"assistant"}"#, None, None);
        assert_eq!(err.kind(), Provider);
    }
}
