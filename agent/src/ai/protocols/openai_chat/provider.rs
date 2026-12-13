//! The effectful shell for Chat Completions: send the request, feed body chunks to the pure
//! `StreamDecoder`, forward what comes out. No decisions are made here.

use std::sync::Arc;

use super::{Quirks, StreamDecoder, request_body, status_error};
use crate::ai::http::{ApiKey, Header, HttpRequest, Transport, read_to_string};
use crate::provider::{Error, EventSender, EventStream, Provider, Request};

/// Largest error body read; enough for any JSON error object.
const ERROR_BODY_LIMIT: usize = 64 * 1024;

pub(crate) struct OpenAiChat {
    transport: Arc<dyn Transport>,
    base_url: String,
    key: Option<ApiKey>,
    quirks: Arc<Quirks>,
}

impl OpenAiChat {
    pub(crate) fn new(
        transport: Arc<dyn Transport>,
        base_url: impl Into<String>,
        key: Option<ApiKey>,
        quirks: Quirks,
    ) -> Self {
        Self {
            transport,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            key,
            quirks: Arc::new(quirks),
        }
    }
}

impl Provider for OpenAiChat {
    fn stream(&self, req: Request) -> EventStream {
        let transport = Arc::clone(&self.transport);
        let quirks = Arc::clone(&self.quirks);
        let url = format!("{}/chat/completions", self.base_url);
        let key = self.key.clone();
        EventStream::new(move |tx| async move {
            let model = req.model.model().to_owned();
            if let Err(err) = run(&tx, transport.as_ref(), &quirks, url, key, &req).await {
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
    quirks: &Quirks,
    url: String,
    key: Option<ApiKey>,
    req: &Request,
) -> Result<(), Error> {
    let body = request_body(req, quirks)?;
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
        .map_err(|e| e.with_provider(quirks.provider.clone()))?;

    if !(200..300).contains(&response.status) {
        let text = read_to_string(response.body.as_mut(), ERROR_BODY_LIMIT).await;
        return Err(status_error(
            response.status,
            &text,
            response.retry_after,
            &quirks.provider,
        ));
    }

    let mut decoder = StreamDecoder::new(quirks);
    loop {
        match response.body.chunk().await {
            Ok(Some(chunk)) => {
                let (next, items) = decoder.feed(&chunk);
                decoder = next;
                if forward(tx, items).is_err() {
                    return Ok(());
                }
            }
            Ok(None) => break,
            Err(err) => return Err(err.with_provider(quirks.provider.clone())),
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
