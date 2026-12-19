//! The real HTTP path (reqwest) against a local server that streams canned bodies in small pieces.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

use crate::ai::Model;
use crate::ai::http::reqwest_transport::ReqwestTransport;
use crate::ai::protocols::shell;
use crate::ai::providers;
use crate::provider::{
    Content, Effort, ErrorKind, Json, Message, ModelId, Provider, Request, Role, StopReason,
    StreamEvent, ToolResult, Usage,
};

const TEXT: &str = include_str!("../../../../testdata/cohere/text.recorded.sse");
const PLAN_AND_CALL: &str = include_str!("../../../../testdata/cohere/plan-and-call.recorded.sse");
const CUT: &str = include_str!("../../../../testdata/cohere/cut.sse");

const SSE: &str = "content-type: text/event-stream\r\n";
const JSON: &str = "content-type: application/json\r\n";

struct Captured {
    head: String,
    body: Json,
}

enum Reply {
    /// Status line, then `headers` (the content type among them) and the body written in
    /// `piece`-byte writes.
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

/// Answers one connection per reply, in order, and sends each request on the channel.
async fn serve(replies: Vec<Reply>) -> (String, mpsc::UnboundedReceiver<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        for reply in replies {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let _ = tx.send(read_request(&mut socket).await);
            match reply {
                Reply::Body {
                    status,
                    headers,
                    body,
                    piece,
                } => {
                    let head = format!("HTTP/1.1 {status}\r\n{headers}connection: close\r\n\r\n");
                    socket.write_all(head.as_bytes()).await.unwrap();
                    for chunk in body.as_bytes().chunks(piece) {
                        socket.write_all(chunk).await.unwrap();
                        socket.flush().await.unwrap();
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
                Reply::Hang { prefix, closed } => {
                    let head = format!("HTTP/1.1 200 OK\r\n{SSE}connection: close\r\n\r\n");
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

/// What `agent::model("cohere/command-a-03-2025")` builds — the compiled-in profile and catalog —
/// with the environment pointing `COHERE_BASE_URL` at `url` (the base URL carries the version).
fn connect(url: &str) -> (Arc<dyn Provider>, Model) {
    let id = ModelId::parse("cohere/command-a-03-2025").unwrap();
    let resolved = providers::resolve(&id, &|name| match name {
        "COHERE_BASE_URL" => Some(format!("{url}/v2")),
        "COHERE_API_KEY" => Some("cohere-test".to_owned()),
        _ => None,
    })
    .unwrap();
    let info = resolved.info.clone();
    let provider = shell::connect(resolved, Arc::new(ReqwestTransport::shared().unwrap()));
    let model = Model::catalogued(Arc::clone(&provider), id, info);
    (provider, model)
}

/// Runs one request through the provider and returns its events.
async fn collect(provider: Arc<dyn Provider>, req: Request) -> Vec<StreamEvent> {
    let mut stream = provider.stream(req);
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    events
}

#[tokio::test]
async fn a_text_reply_streams_over_http() {
    let (url, mut requests) = serve(vec![Reply::Body {
        status: "200 OK",
        headers: "content-type: text/event-stream\r\nx-debug-trace-id: trace_1\r\n",
        body: TEXT.to_owned(),
        piece: 7,
    }])
    .await;
    let reply = connect(&url)
        .1
        .prompt("What is the capital of France?")
        .await
        .unwrap();
    assert_eq!(reply.text(), "The capital of France is Paris.");
    // rig reads Cohere's request id from this header; the reply's own id came in `message-start`.
    assert_eq!(reply.message.meta.request_id.as_deref(), Some("trace_1"));
    assert_eq!(
        reply.message.meta.response_id.as_deref(),
        Some("321d178c-2c12-44d3-ae42-2f5510f6b1cc")
    );
    // 507 input tokens, 448 of them read from the cache. The 12 billed units are no tokens.
    assert_eq!(reply.usage, Usage::new(59, 10).with_cache(448, 0));
    assert_eq!(reply.stop, StopReason::EndTurn);

    let request = requests.recv().await.unwrap();
    assert!(
        request.head.starts_with("post /v2/chat "),
        "{}",
        request.head
    );
    assert!(request.head.contains("authorization: bearer cohere-test"));
    assert!(request.head.contains("content-type: application/json"));
    assert_eq!(request.body["model"], "command-a-03-2025");
    assert_eq!(request.body["stream"], true);
    assert_eq!(
        request.body["messages"],
        serde_json::json!([{ "role": "user", "content": "What is the capital of France?" }])
    );
}

#[tokio::test]
async fn a_tool_call_round_trip_sends_the_plan_and_the_result() {
    let again = || Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: PLAN_AND_CALL.to_owned(),
        piece: 64,
    };
    let (url, mut requests) = serve(vec![again(), again()]).await;
    let (provider, model) = connect(&url);
    let first = model.prompt("what is 2 - 5?").await.unwrap();
    assert_eq!(first.stop, StopReason::ToolUse);
    let [Content::Reasoning(plan), Content::ToolCall(call)] = first.message.content.as_slice()
    else {
        panic!("{:?}", first.message.content)
    };
    // The plan the API streamed before its call, and the call with its fragments made whole.
    assert_eq!(
        plan.text,
        "I will use the subtract tool to calculate 2 - 5."
    );
    assert_eq!(call.name, "subtract");
    assert_eq!(call.args, serde_json::json!({ "x": 2, "y": 5 }));
    let call_id = call.id.as_str().to_owned();
    assert_eq!(call_id, "subtract_d41p5xnhmncp");
    assert_eq!(first.usage, Usage::new(1406, 56).with_cache(112, 0));
    assert!(
        requests
            .recv()
            .await
            .unwrap()
            .head
            .starts_with("post /v2/chat ")
    );

    // What an agent sends next: the user's message, the reply with its plan and its call, the
    // tool's result under the call's id.
    let req = Request::new(ModelId::parse("cohere/command-a-03-2025").unwrap())
        .with_message(Message::user("what is 2 - 5?"))
        .with_message(first.message)
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(call_id, "-3"))],
        ));
    collect(Arc::clone(&provider), req).await;
    let request = requests.recv().await.unwrap();
    assert_eq!(
        request.body["messages"],
        serde_json::json!([
            { "role": "user", "content": "what is 2 - 5?" },
            {
                "role": "assistant",
                "tool_plan": "I will use the subtract tool to calculate 2 - 5.",
                "tool_calls": [{
                    "id": "subtract_d41p5xnhmncp",
                    "type": "function",
                    "function": { "name": "subtract", "arguments": "{\"x\":2,\"y\":5}" },
                }],
            },
            { "role": "tool", "tool_call_id": "subtract_d41p5xnhmncp", "content": "-3" },
        ])
    );
}

#[tokio::test]
async fn documents_go_out_as_written_and_an_effort_the_api_takes_narrowly_is_reported() {
    let (url, mut requests) = serve(vec![Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: TEXT.to_owned(),
        piece: 64,
    }])
    .await;
    let documents = serde_json::json!([
        { "id": "zephyria.txt", "data": { "text": "The capital of Zephyria is Zephyrion." } },
    ]);
    let req = Request::new(ModelId::parse("cohere/command-a-reasoning-08-2025").unwrap())
        .with_message(Message::user("What is the capital of Zephyria?"))
        .with_reasoning(Effort::Medium)
        .with_provider_options("cohere", serde_json::json!({ "documents": documents }));
    let events = collect(connect(&url).0, req).await;
    assert!(matches!(events[0], StreamEvent::Start { .. }));
    let warned: Vec<Option<&str>> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Warning(warning) => Some(warning.setting.as_deref()),
            _ => None,
        })
        .collect();
    // The API takes thinking off, on, or on with a budget: `medium` went out as on, and is said to.
    assert_eq!(warned, [Some("reasoning")]);
    // The warning is told before any content arrives, so a UI can show it with the reply.
    let warning = events
        .iter()
        .position(|event| matches!(event, StreamEvent::Warning(_)));
    let first_content = events.iter().position(|event| {
        matches!(
            event,
            StreamEvent::TextDelta { .. } | StreamEvent::ReasoningDelta { .. }
        )
    });
    assert!(
        matches!((warning, first_content), (Some(w), Some(c)) if w < c),
        "{events:?}"
    );

    let request = requests.recv().await.unwrap();
    assert_eq!(request.body["model"], "command-a-reasoning-08-2025");
    assert_eq!(
        request.body["thinking"],
        serde_json::json!({ "type": "enabled" })
    );
    assert_eq!(request.body["documents"], documents);
}

#[tokio::test]
async fn http_errors_are_classified_with_the_provider_and_the_model() {
    let (url, _) = serve(vec![Reply::Body {
        status: "401 Unauthorized",
        headers: JSON,
        body: r#"{"message":"This error indicates that the operation attempted to be performed is not allowed.","id":"9f3f1d52"}"#
            .to_owned(),
        piece: 1024,
    }])
    .await;
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert_eq!(err.provider(), Some("cohere"));
    assert_eq!(err.model(), Some("command-a-03-2025"));
    assert_eq!(
        err.to_string(),
        "this error indicates that the operation attempted to be performed is not allowed \
         (provider: cohere, model: command-a-03-2025)"
    );
    assert!(!err.to_string().contains("cohere-test"));

    let (url, _) = serve(vec![Reply::Body {
        status: "429 Too Many Requests",
        headers: "content-type: application/json\r\nretry-after: 7\r\nx-debug-trace-id: trace_429\r\n",
        body: r#"{"message":"Too many requests"}"#.to_owned(),
        piece: 1024,
    }])
    .await;
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(7)));
    assert_eq!(err.provider(), Some("cohere"));
    assert_eq!(err.request_id(), Some("trace_429"));
}

#[tokio::test]
async fn a_cut_connection_is_a_network_error_with_partial_content() {
    let (url, _) = serve(vec![Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: CUT.to_owned(),
        piece: 5,
    }])
    .await;
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert_eq!(
        err.partial().unwrap().text(),
        "The capital of France is Paris."
    );
}

#[tokio::test]
async fn dropping_the_stream_closes_the_connection() {
    // The recorded reply up to its first text delta.
    let events: Vec<&str> = TEXT.split("\n\n").collect();
    let up_to = events
        .iter()
        .position(|event| event.contains("event: content-delta"))
        .unwrap();
    let prefix = events[..=up_to]
        .iter()
        .fold(String::new(), |mut out, event| {
            out.push_str(event);
            out.push_str("\n\n");
            out
        });
    let (closed_tx, closed_rx) = oneshot::channel();
    let (url, _) = serve(vec![Reply::Hang {
        prefix,
        closed: closed_tx,
    }])
    .await;
    let mut text = connect(&url).1.prompt("hi").text_stream();
    assert_eq!(text.next().await.unwrap().unwrap(), "The");
    drop(text);
    tokio::time::timeout(Duration::from_secs(5), closed_rx)
        .await
        .expect("the connection was not closed after the stream was dropped")
        .unwrap();
}

#[tokio::test]
async fn connection_refused_is_a_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
}
