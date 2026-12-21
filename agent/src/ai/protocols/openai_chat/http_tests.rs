//! The real HTTP path (reqwest) against a local server that streams canned bodies in small pieces.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use super::configure;
use crate::ai::Model;
use crate::ai::http::reqwest_transport::ReqwestTransport;
use crate::ai::protocols::shell;
use crate::ai::providers::{KeyHeader, Resolved};
use crate::provider::{ErrorKind, ModelId};

const TEXT: &str = include_str!("../../../../testdata/openai_chat/text.sse");
const CUT: &str = include_str!("../../../../testdata/openai_chat/cut_off.sse");

struct Captured {
    head: String,
    body: serde_json::Value,
}

enum Reply {
    /// Status line + extra headers, then the body written in `piece`-byte writes.
    Body {
        status: &'static str,
        headers: &'static str,
        body: String,
        piece: usize,
    },
    /// Stream the first `prefix` bytes, then hang until the client goes away; report when it does.
    Hang {
        prefix: String,
        closed: oneshot::Sender<()>,
    },
}

/// Serves one connection and returns its base URL and the captured request.
async fn serve(reply: Reply) -> (String, oneshot::Receiver<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let captured = read_request(&mut socket).await;
        let _ = tx.send(captured);
        match reply {
            Reply::Body {
                status,
                headers,
                body,
                piece,
            } => {
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\n{headers}connection: close\r\n\r\n"
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                for chunk in body.as_bytes().chunks(piece) {
                    socket.write_all(chunk).await.unwrap();
                    socket.flush().await.unwrap();
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
            Reply::Hang { prefix, closed } => {
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(prefix.as_bytes()).await.unwrap();
                // A read returning 0 (or an error) means the client closed the connection.
                let mut buf = [0u8; 64];
                loop {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                let _ = closed.send(());
            }
        }
    });
    (url, rx)
}

async fn read_request(socket: &mut TcpStream) -> Captured {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = socket.read(&mut buf).await.unwrap();
        data.extend_from_slice(&buf[..n]);
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |v| v.trim().parse().unwrap());
            while data.len() < end + 4 + len {
                let n = socket.read(&mut buf).await.unwrap();
                data.extend_from_slice(&buf[..n]);
            }
            let body = serde_json::from_slice(&data[end + 4..end + 4 + len]).unwrap();
            return Captured { head, body };
        }
    }
}

fn model(base_url: &str) -> Model {
    let resolved = Resolved {
        base_url: base_url.to_owned(),
        key: Some("sk-test".into()),
        key_header: KeyHeader::Bearer,
        endpoint: configure("openai", None, &mut Vec::new()).unwrap(),
        info: None,
    };
    let provider = shell::connect(resolved, Arc::new(ReqwestTransport::shared().unwrap()));
    Model::from_arc(provider, ModelId::parse("openai/gpt-5").unwrap())
}

#[tokio::test]
async fn streams_a_response_over_http() {
    let (url, request) = serve(Reply::Body {
        status: "200 OK",
        headers: "",
        body: TEXT.to_owned(),
        piece: 7,
    })
    .await;
    let reply = model(&url).prompt("hi").system("be brief").await.unwrap();
    assert_eq!(reply.text(), "Hello, 世界!");
    assert_eq!((reply.usage.input, reply.usage.output), (12, 5));

    let request = request.await.unwrap();
    assert!(
        request.head.starts_with("post /v1/chat/completions "),
        "{}",
        request.head
    );
    assert!(request.head.contains("authorization: bearer sk-test"));
    assert_eq!(request.body["model"], "gpt-5");
    assert_eq!(request.body["stream"], true);
    assert_eq!(request.body["messages"][0]["content"], "be brief");
}

#[tokio::test]
async fn http_errors_are_classified_with_retry_after_and_model() {
    let (url, _) = serve(Reply::Body {
        status: "429 Too Many Requests",
        headers: "retry-after: 7\r\nx-request-id: req_429\r\n",
        body: r#"{"error":{"message":"Rate limit reached.","type":"rate_limit_error"}}"#.to_owned(),
        piece: 1024,
    })
    .await;
    let err = model(&url).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(7)));
    assert_eq!(err.request_id(), Some("req_429"));
    assert_eq!(err.provider(), Some("openai"));
    assert_eq!(err.model(), Some("gpt-5"));
    assert!(!err.to_string().contains("sk-test"));
}

#[tokio::test]
async fn a_cut_connection_is_a_network_error_with_partial_content() {
    let (url, _) = serve(Reply::Body {
        status: "200 OK",
        headers: "",
        body: CUT.to_owned(),
        piece: 5,
    })
    .await;
    let err = model(&url).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert_eq!(err.partial().unwrap().text(), "This answer never");
}

#[tokio::test]
async fn dropping_the_stream_closes_the_connection() {
    let first = TEXT.split("\n\n").take(2).collect::<Vec<_>>().join("\n\n") + "\n\n";
    let (closed_tx, closed_rx) = oneshot::channel();
    let (url, _) = serve(Reply::Hang {
        prefix: first,
        closed: closed_tx,
    })
    .await;
    let mut text = model(&url).prompt("hi").text_stream();
    assert_eq!(text.next().await.unwrap().unwrap(), "Hello");
    drop(text);
    tokio::time::timeout(Duration::from_secs(5), closed_rx)
        .await
        .expect("the connection was not closed after the stream was dropped")
        .unwrap();
}

#[tokio::test]
async fn connection_refused_is_a_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    drop(listener);
    let err = model(&url).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
}

#[tokio::test]
async fn request_headers_go_last_and_warnings_follow_start() {
    use crate::provider::{Message, Request, StreamEvent};

    let (url, request) = serve(Reply::Body {
        status: "200 OK",
        headers: "",
        body: TEXT.to_owned(),
        piece: 64,
    })
    .await;
    let resolved = Resolved {
        base_url: url,
        key: Some("sk-test".into()),
        key_header: KeyHeader::Bearer,
        endpoint: configure("openai", None, &mut Vec::new()).unwrap(),
        info: None,
    };
    let provider = shell::connect(resolved, Arc::new(ReqwestTransport::shared().unwrap()));
    // The provider options take the seed out again, so the protocol reports it.
    let req = Request::new(ModelId::parse("openai/gpt-5").unwrap())
        .with_message(Message::user("hi"))
        .with_seed(7)
        .with_header("x-trace-id", "t1")
        .with_header("Authorization", "Bearer sk-tenant")
        .with_provider_options("openai", serde_json::json!({ "seed": null }));
    let mut stream = provider.stream(req);
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    assert!(matches!(events[0], StreamEvent::Start { .. }));
    assert!(matches!(&events[1], StreamEvent::Transport(t) if t.status == 200));
    assert!(
        matches!(&events[2], StreamEvent::Warning(w) if w.setting.as_deref() == Some("seed")),
        "{events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, StreamEvent::Warning(_)))
            .count(),
        1
    );

    let request = request.await.unwrap();
    assert!(request.head.contains("x-trace-id: t1"), "{}", request.head);
    assert!(request.head.contains("authorization: bearer sk-tenant"));
    assert!(
        !request.head.contains("sk-test"),
        "the request's header replaced the key's"
    );
}

/// A provider behind a profile with the given quirks, its key `sk-test`.
fn enveloped(base_url: &str, quirks: &str) -> Arc<dyn crate::provider::Provider> {
    let resolved = Resolved {
        base_url: base_url.to_owned(),
        key: Some("sk-test".into()),
        key_header: KeyHeader::Bearer,
        endpoint: configure("gateway", Some(quirks.parse().unwrap()), &mut Vec::new()).unwrap(),
        info: None,
    };
    shell::connect(resolved, Arc::new(ReqwestTransport::shared().unwrap()))
}

#[tokio::test]
async fn the_headers_a_profile_asks_for_reach_the_wire_as_the_request_has_it() {
    use crate::provider::{Content, Media, Message, Request, Role, ToolCall, ToolResult};

    const QUIRKS: &str = r#"
initiator_header = "X-Initiator"

[request_headers]
"X-Title" = "agent"
"Authorization" = "Bearer sk-of-the-profile"

[headers_with_image]
"X-Image" = "yes"
"#;

    /// Sends `req` through a profile with `QUIRKS`; the captured request's head, lowercased.
    async fn sent(req: Request) -> String {
        let (url, request) = serve(Reply::Body {
            status: "200 OK",
            headers: "",
            body: TEXT.to_owned(),
            piece: 64,
        })
        .await;
        let mut stream = enveloped(&url, QUIRKS).stream(req);
        while let Some(event) = stream.next().await {
            event.unwrap();
        }
        request.await.unwrap().head
    }

    let id = ModelId::parse("gateway/gpt-5").unwrap();

    // A request of the user's.
    let head = sent(Request::new(id.clone()).with_message(Message::user("hi"))).await;
    assert!(head.contains("x-title: agent"), "{head}");
    assert!(head.contains("x-initiator: user"), "{head}");
    assert!(!head.contains("x-image:"), "{head}");
    assert!(
        head.contains("authorization: bearer sk-test") && !head.contains("sk-of-the-profile"),
        "the key replaces the profile's header of its name: {head}"
    );
    assert_eq!(head.matches("authorization:").count(), 1, "{head}");

    // The model's turn goes on, and a tool result carries an image.
    let head = sent(
        Request::new(id)
            .with_message(Message::user("what is it?"))
            .with_message(Message::new(
                Role::Assistant,
                vec![Content::ToolCall(ToolCall::new(
                    "call_1",
                    "look",
                    serde_json::json!({}),
                ))],
            ))
            .with_message(Message::new(
                Role::Tool,
                vec![Content::ToolResult(ToolResult::new(
                    "call_1",
                    vec![Content::Image(Media::url(
                        "image/png",
                        "https://example.com/a.png",
                    ))],
                ))],
            )),
    )
    .await;
    assert!(head.contains("x-initiator: agent"), "{head}");
    assert!(head.contains("x-image: yes"), "{head}");
}

#[tokio::test]
async fn the_response_reports_its_request_id_and_headers() {
    let (url, _) = serve(Reply::Body {
        status: "200 OK",
        headers: "x-request-id: req_7\r\nx-ratelimit-remaining-requests: 41\r\nset-cookie: s=1\r\n",
        body: TEXT.to_owned(),
        piece: 64,
    })
    .await;
    let reply = model(&url).prompt("hi").await.unwrap();
    assert_eq!(reply.message.meta.request_id.as_deref(), Some("req_7"));
    let transport = reply.transport.unwrap();
    assert_eq!(transport.status, 200);
    assert_eq!(
        transport.header("x-ratelimit-remaining-requests"),
        Some("41")
    );
    assert_eq!(
        transport.header("set-cookie"),
        None,
        "cookies are never kept"
    );
}

fn model_with_key(base_url: &str, key: crate::ai::Credential) -> Model {
    let resolved = Resolved {
        base_url: base_url.to_owned(),
        key: Some(key),
        key_header: KeyHeader::Bearer,
        endpoint: configure("openai", None, &mut Vec::new()).unwrap(),
        info: None,
    };
    let provider = shell::connect(resolved, Arc::new(ReqwestTransport::shared().unwrap()));
    Model::from_arc(provider, ModelId::parse("openai/gpt-5").unwrap())
}

#[tokio::test]
async fn a_fetched_key_is_fetched_for_every_request() {
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::ai::key::{ApiKey, Credential};

    let fetched = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&fetched);
    let credential = Credential::fetched(move || {
        let n = count.fetch_add(1, Ordering::SeqCst) + 1;
        async move { Ok(ApiKey::new(format!("token-{n}"))) }
    });
    for expected in ["token-1", "token-2"] {
        let (url, request) = serve(Reply::Body {
            status: "200 OK",
            headers: "",
            body: TEXT.to_owned(),
            piece: 64,
        })
        .await;
        model_with_key(&url, credential.clone())
            .prompt("hi")
            .await
            .unwrap();
        let head = request.await.unwrap().head;
        assert!(
            head.contains(&format!("authorization: bearer {expected}")),
            "{head}"
        );
    }
    assert_eq!(fetched.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_key_that_cannot_be_fetched_fails_the_request_before_it_is_sent() {
    use crate::ai::key::Credential;
    use crate::provider::Error;

    let (url, request) = serve(Reply::Body {
        status: "200 OK",
        headers: "",
        body: TEXT.to_owned(),
        piece: 64,
    })
    .await;
    let credential =
        Credential::fetched(|| async { Err(Error::new(ErrorKind::Auth, "token expired")) });
    let err = model_with_key(&url, credential)
        .prompt("hi")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert_eq!(err.provider(), Some("openai"));
    assert!(err.to_string().contains("token expired"));
    // Nothing reached the server.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), request)
            .await
            .is_err()
    );
}
