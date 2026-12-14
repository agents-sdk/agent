//! The real HTTP path (reqwest) against a local server that streams canned bodies in small pieces.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use super::{OpenAiChat, Quirks};
use crate::ai::Model;
use crate::ai::http::ApiKey;
use crate::ai::http::reqwest_transport::ReqwestTransport;
use crate::provider::{ErrorKind, ModelId, StopReason};

const TEXT: &str = include_str!("../../../../testdata/openai_chat/text.sse");
const CUT: &str = include_str!("../../../../testdata/openai_chat/cut_off.sse");
const INTERLEAVED: &str =
    include_str!("../../../../testdata/openai_chat/interleaved_tool_calls.sse");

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
    let provider = OpenAiChat::new(
        Arc::new(ReqwestTransport::shared().unwrap()),
        base_url,
        Some(ApiKey::new("sk-test")),
        Quirks::openai(),
    );
    Model::from_arc(Arc::new(provider), ModelId::parse("openai/gpt-5").unwrap())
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
async fn preserves_interleaved_tool_arguments_over_http() {
    let (url, _) = serve(Reply::Body {
        status: "200 OK",
        headers: "",
        body: INTERLEAVED.to_owned(),
        piece: 97,
    })
    .await;
    let reply = model(&url).prompt("hi").await.unwrap();
    assert_eq!(reply.stop, StopReason::ToolUse);
    let calls: Vec<_> = reply
        .message
        .tool_calls()
        .map(|call| (call.id.as_str(), &call.args))
        .collect();
    assert_eq!(
        calls,
        [
            ("call_a", &serde_json::json!({"key": 1})),
            ("call_b", &serde_json::json!({"key": 2})),
        ]
    );
}

#[tokio::test]
async fn http_errors_are_classified_with_retry_after_and_model() {
    let (url, _) = serve(Reply::Body {
        status: "429 Too Many Requests",
        headers: "retry-after: 7\r\n",
        body: r#"{"error":{"message":"Rate limit reached.","type":"rate_limit_error"}}"#.to_owned(),
        piece: 1024,
    })
    .await;
    let err = model(&url).prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(7)));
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
