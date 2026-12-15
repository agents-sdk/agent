//! The one effectful shell of every protocol: send the request an [`Endpoint`] builds, feed the
//! response body to its decoder, forward what comes out. No decisions are made here, and nothing
//! here knows which protocol it carries.

use std::sync::Arc;

use super::Endpoint;
use crate::ai::http::{ApiKey, Header, HttpRequest, Transport, read_to_string};
use crate::provider::{Error, EventSender, EventStream, Provider, Request};

/// Largest error body read; enough for any JSON error object.
const ERROR_BODY_LIMIT: usize = 64 * 1024;

/// The provider that sends `endpoint`'s requests to `base_url` over `transport`, with `key` as a
/// bearer token when there is one.
pub(crate) fn connect(
    endpoint: Arc<dyn Endpoint>,
    transport: Arc<dyn Transport>,
    base_url: &str,
    key: Option<ApiKey>,
) -> Arc<dyn Provider> {
    let url = format!("{}{}", base_url.trim_end_matches('/'), endpoint.path());
    Arc::new(HttpProvider {
        transport,
        url,
        key,
        endpoint,
    })
}

struct HttpProvider {
    transport: Arc<dyn Transport>,
    url: String,
    key: Option<ApiKey>,
    endpoint: Arc<dyn Endpoint>,
}

impl Provider for HttpProvider {
    fn stream(&self, req: Request) -> EventStream {
        let transport = Arc::clone(&self.transport);
        let endpoint = Arc::clone(&self.endpoint);
        let url = self.url.clone();
        let key = self.key.clone();
        EventStream::new(move |tx| async move {
            let model = req.model.model().to_owned();
            if let Err(err) = run(&tx, transport.as_ref(), endpoint.as_ref(), url, key, &req).await
            {
                let _ = tx.fail(err.with_model(model));
            }
        })
    }
}

/// Cancellation: when the consumer drops the stream, this future is dropped mid-await, which drops
/// the in-flight request. Sends after that point are never attempted.
async fn run(
    tx: &EventSender,
    transport: &dyn Transport,
    endpoint: &dyn Endpoint,
    url: String,
    key: Option<ApiKey>,
    req: &Request,
) -> Result<(), Error> {
    let body = endpoint.request_body(req)?;
    let mut headers = vec![("content-type", Header::Plain("application/json".to_owned()))];
    if let Some(key) = key {
        headers.push((
            "authorization",
            Header::Secret(ApiKey::new(format!("Bearer {}", key.expose()))),
        ));
    }
    let request = HttpRequest {
        url,
        headers,
        body: serde_json::to_vec(&body).unwrap_or_default(),
    };
    let mut response = transport
        .post(request)
        .await
        .map_err(|e| e.with_provider(endpoint.provider()))?;

    if !(200..300).contains(&response.status) {
        let text = read_to_string(response.body.as_mut(), ERROR_BODY_LIMIT).await;
        return Err(endpoint.status_error(response.status, &text, response.retry_after));
    }

    let mut decoder = endpoint.decoder();
    loop {
        match response.body.chunk().await {
            Ok(Some(chunk)) => {
                if forward(tx, decoder.feed(&chunk)).is_err() {
                    return Ok(());
                }
            }
            Ok(None) => break,
            Err(err) => return Err(err.with_provider(endpoint.provider())),
        }
    }
    let _ = forward(tx, decoder.finish());
    Ok(())
}

fn forward(
    tx: &EventSender,
    items: Vec<Result<crate::provider::StreamEvent, Error>>,
) -> Result<(), crate::provider::StreamClosed> {
    for item in items {
        match item {
            Ok(event) => tx.send(event)?,
            Err(err) => tx.fail(err)?,
        }
    }
    Ok(())
}
