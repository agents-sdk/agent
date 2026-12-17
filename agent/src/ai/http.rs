//! The HTTP shell. Protocols build requests and decode bodies purely; this module only moves bytes.
//!
//! `Transport` is internal for now. Making it public (so users can bring their own HTTP client, or
//! run on `wasm32`) is planned and will go through an RFC; nothing here leaks a client library's
//! types.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::provider::Error;

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A POST request.
pub(crate) struct HttpRequest {
    pub(crate) url: String,
    /// Lowercase names.
    pub(crate) headers: Vec<(String, Header)>,
    pub(crate) body: Vec<u8>,
}

/// A header value. Secret values are redacted in `Debug`.
#[cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        reason = "values are read by a real client or a recording, which need `reqwest`"
    )
)]
pub(crate) enum Header {
    Plain(String),
    Secret(ApiKey),
}

#[cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        reason = "values are read by a real client or a recording, which need `reqwest`"
    )
)]
impl Header {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Header::Plain(v) => v,
            Header::Secret(key) => key.expose(),
        }
    }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers: Vec<_> = self
            .headers
            .iter()
            .map(|(name, value)| match value {
                Header::Plain(v) => (name.as_str(), v.as_str()),
                Header::Secret(_) => (name.as_str(), "<redacted>"),
            })
            .collect();
        f.debug_struct("HttpRequest")
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// A response whose body is read chunk by chunk.
pub(crate) struct HttpResponse {
    pub(crate) status: u16,
    /// The `Retry-After` header, when given in seconds.
    pub(crate) retry_after: Option<Duration>,
    /// Every header that is text, names lowercase; what the stream reports as `Transport`.
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Box<dyn Body>,
}

/// A response body.
pub(crate) trait Body: Send {
    /// The next chunk, `Ok(None)` at the end.
    ///
    /// Cancellation safe for the purposes of this crate: a dropped call is never resumed.
    fn chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>>;
}

/// Sends requests.
pub(crate) trait Transport: Send + Sync + 'static {
    fn post(&self, request: HttpRequest) -> BoxFuture<'static, Result<HttpResponse, Error>>;
}

/// Reads a whole (error) body, up to a limit: error bodies are small, and an unbounded read of a
/// misbehaving server must not exhaust memory.
pub(crate) async fn read_to_string(body: &mut dyn Body, limit: usize) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < limit {
        match body.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) | Err(_) => break,
        }
    }
    bytes.truncate(limit);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An API key. Never printed.
#[derive(Clone)]
pub(crate) struct ApiKey(String);

impl ApiKey {
    pub(crate) fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

#[cfg(feature = "reqwest")]
pub(crate) mod reqwest_transport {
    use std::sync::OnceLock;

    use super::{Body, BoxFuture, HttpRequest, HttpResponse, Transport};
    use crate::provider::{Error, ErrorKind};

    #[derive(Clone, Debug)]
    pub(crate) struct ReqwestTransport {
        client: reqwest::Client,
    }

    impl ReqwestTransport {
        /// The process-wide client, so every model shares one connection pool.
        pub(crate) fn shared() -> Result<Self, Error> {
            static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
            CLIENT
                .get_or_init(|| {
                    // No timeouts: how long a call may take is the application's policy
                    // (`architecture.md`, "Mechanism, not policy"); plan 1.4 adds the mechanism.
                    reqwest::Client::builder()
                        .build()
                        .map_err(|e| e.to_string())
                })
                .clone()
                .map(|client| Self { client })
                .map_err(|e| {
                    Error::new(
                        ErrorKind::Network,
                        format!("failed to create the http client: {e}"),
                    )
                })
        }
    }

    impl Transport for ReqwestTransport {
        fn post(&self, request: HttpRequest) -> BoxFuture<'static, Result<HttpResponse, Error>> {
            let mut builder = self.client.post(&request.url).body(request.body);
            for (name, value) in &request.headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
            Box::pin(async move {
                let response = builder.send().await.map_err(|e| network_error(&e))?;
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(std::time::Duration::from_secs);
                let headers = response
                    .headers()
                    .iter()
                    .filter_map(|(name, value)| {
                        Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
                    })
                    .collect();
                Ok(HttpResponse {
                    status: response.status().as_u16(),
                    retry_after,
                    headers,
                    body: Box::new(ReqwestBody(response)),
                })
            })
        }
    }

    struct ReqwestBody(reqwest::Response);

    impl Body for ReqwestBody {
        fn chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
            Box::pin(async move {
                self.0
                    .chunk()
                    .await
                    .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                    .map_err(|e| network_error(&e))
            })
        }
    }

    fn network_error(e: &reqwest::Error) -> Error {
        let kind = if e.is_timeout() {
            ErrorKind::Timeout
        } else {
            ErrorKind::Network
        };
        // reqwest's Display includes the URL but never headers, so no key can leak here.
        Error::new(kind, lowercase(&e.to_string()))
    }

    fn lowercase(s: &str) -> String {
        let mut chars = s.chars();
        chars
            .next()
            .map(|c| c.to_lowercase().chain(chars).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_never_appear_in_debug_output() {
        let request = HttpRequest {
            url: "https://example.com".into(),
            headers: vec![
                (
                    "authorization".into(),
                    Header::Secret(ApiKey::new("Bearer sk-secret")),
                ),
                (
                    "content-type".into(),
                    Header::Plain("application/json".into()),
                ),
            ],
            body: Vec::new(),
        };
        let debug = format!("{request:?} {:?}", ApiKey::new("sk-secret"));
        assert!(!debug.contains("sk-secret"), "{debug}");
        assert!(debug.contains("application/json"));
    }
}
