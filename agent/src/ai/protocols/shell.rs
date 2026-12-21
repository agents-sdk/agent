//! The one effectful shell of every protocol: send the request an [`Endpoint`] builds, feed the
//! response body to its decoder, forward what comes out. No decisions are made here, and nothing
//! here knows which protocol it carries.

use std::sync::Arc;

use super::Endpoint;
use crate::ai::Credential;
use crate::ai::http::{ApiKey, Header, HttpRequest, Transport, read_to_string};
use crate::ai::providers::{KeyHeader, Resolved};
use crate::provider::{
    Error, EventSender, EventStream, ModelInfo, Provider, Request, StreamEvent, TransportInfo,
    Warning,
};

/// Largest error body read; enough for any JSON error object.
const ERROR_BODY_LIMIT: usize = 64 * 1024;

/// The provider that sends a resolved profile's requests over `transport`: to its base URL, with
/// its key in the header its profile names, and the model's catalog entry for the protocol to read.
pub(crate) fn connect(resolved: Resolved, transport: Arc<dyn Transport>) -> Arc<dyn Provider> {
    let endpoint = resolved.endpoint;
    let url = format!(
        "{}{}",
        resolved.base_url.trim_end_matches('/'),
        endpoint.path()
    );
    let key = resolved.key.map(|credential| Auth {
        credential,
        header: resolved.key_header,
    });
    Arc::new(HttpProvider {
        transport,
        url,
        key,
        endpoint,
        info: resolved.info,
    })
}

struct HttpProvider {
    transport: Arc<dyn Transport>,
    url: String,
    key: Option<Auth>,
    endpoint: Arc<dyn Endpoint>,
    info: Option<ModelInfo>,
}

impl Provider for HttpProvider {
    fn stream(&self, req: Request) -> EventStream {
        let transport = Arc::clone(&self.transport);
        let endpoint = Arc::clone(&self.endpoint);
        let url = self.url.clone();
        let key = self.key.clone();
        let info = self.info.clone();
        EventStream::new(move |tx| async move {
            let model = req.model.model().to_owned();
            // The catalog entry is the connected model's; a request for another model goes without.
            let sent = Sent {
                url,
                key,
                info: info.as_ref().filter(|info| info.id == req.model),
            };
            if let Err(err) = run(&tx, transport.as_ref(), endpoint.as_ref(), sent, &req).await {
                let _ = tx.fail(err.with_model(model));
            }
        })
    }
}

/// Where a profile's key comes from, and the header it travels in.
#[derive(Clone)]
struct Auth {
    credential: Credential,
    header: KeyHeader,
}

impl Auth {
    /// The key's header for one request: its name and its value, secret. A fetched key is
    /// fetched here, for every request.
    ///
    /// Cancellation safe: dropping the future drops the fetch.
    async fn header(&self) -> Result<(String, ApiKey), Error> {
        let key = self.credential.key().await?;
        Ok(match &self.header {
            KeyHeader::Bearer => (
                "authorization".to_owned(),
                ApiKey::new(format!("Bearer {}", key.expose())),
            ),
            KeyHeader::Named(name) => (name.clone(), key),
        })
    }
}

/// Where and how one request goes.
struct Sent<'a> {
    url: String,
    key: Option<Auth>,
    info: Option<&'a ModelInfo>,
}

/// Cancellation: when the consumer drops the stream, this future is dropped mid-await, which drops
/// the in-flight request. Sends after that point are never attempted.
async fn run(
    tx: &EventSender,
    transport: &dyn Transport,
    endpoint: &dyn Endpoint,
    sent: Sent<'_>,
    req: &Request,
) -> Result<(), Error> {
    let body = endpoint.request_body(req, sent.info)?;
    let warnings = endpoint.warnings(req, &body);
    let mut headers = vec![(
        "content-type".to_owned(),
        Header::Plain("application/json".to_owned()),
    )];
    headers.extend(
        endpoint
            .headers(req)
            .into_iter()
            .map(|(name, value)| (name, Header::Plain(value))),
    );
    if let Some(auth) = &sent.key {
        let (name, key) = auth
            .header()
            .await
            .map_err(|e| e.with_provider(endpoint.provider()))?;
        // The key is the credential, whoever among the endpoint's headers claims its name.
        headers.retain(|(earlier, _)| !earlier.eq_ignore_ascii_case(&name));
        headers.push((name, Header::Secret(key)));
    }
    // The request's own headers come last and replace any earlier header of the same name.
    for (name, value) in &req.headers {
        headers.retain(|(earlier, _)| !earlier.eq_ignore_ascii_case(name));
        headers.push((name.clone(), Header::Plain(value.clone())));
    }
    let request = HttpRequest {
        url: sent.url,
        headers,
        body: serde_json::to_vec(&body).unwrap_or_default(),
    };
    let mut response = transport
        .post(request)
        .await
        .map_err(|e| e.with_provider(endpoint.provider()))?;

    let request_id = endpoint.request_id_header().and_then(|name| {
        response
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    });
    if !(200..300).contains(&response.status) {
        let text = read_to_string(response.body.as_mut(), ERROR_BODY_LIMIT).await;
        let err = endpoint.status_error(response.status, &text, response.retry_after);
        return Err(match request_id {
            Some(id) if err.request_id().is_none() => err.with_request_id(id),
            _ => err,
        });
    }

    let transport = std::mem::take(&mut response.headers).into_iter().fold(
        TransportInfo::new(response.status),
        |info, (name, value)| info.with_header(&name, value),
    );
    let mut after_start = AfterStart {
        request_id,
        transport: Some(transport),
        warnings,
    };
    let mut decoder = endpoint.decoder();
    loop {
        match response.body.chunk().await {
            Ok(Some(chunk)) => {
                if forward(tx, decoder.feed(&chunk), &mut after_start).is_err() {
                    return Ok(());
                }
            }
            Ok(None) => break,
            Err(err) => return Err(err.with_provider(endpoint.provider())),
        }
    }
    let _ = forward(tx, decoder.finish(), &mut after_start);
    Ok(())
}

/// Sends the decoder's output; the request's warnings go right after `Start`, the first event the
/// pipeline emits.
/// What the shell adds to the stream at `Start`: the request ID in its meta, then the transport's
/// view of the response, then the request's warnings.
struct AfterStart {
    request_id: Option<String>,
    transport: Option<TransportInfo>,
    warnings: Vec<Warning>,
}

fn forward(
    tx: &EventSender,
    items: Vec<Result<StreamEvent, Error>>,
    after: &mut AfterStart,
) -> Result<(), crate::provider::StreamClosed> {
    for item in items {
        match item {
            Ok(StreamEvent::Start { mut meta }) => {
                if meta.request_id.is_none() {
                    meta.request_id = after.request_id.take();
                }
                tx.send(StreamEvent::Start { meta })?;
                if let Some(transport) = after.transport.take() {
                    tx.send(StreamEvent::Transport(transport))?;
                }
                for warning in after.warnings.drain(..) {
                    tx.send(StreamEvent::Warning(warning))?;
                }
            }
            Ok(event) => tx.send(event)?,
            Err(err) => tx.fail(err)?,
        }
    }
    Ok(())
}
