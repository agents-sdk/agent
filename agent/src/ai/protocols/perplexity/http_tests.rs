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
    Annotation, Content, ErrorKind, Json, Message, ModelId, Provider, Request, Role, StopReason,
    StreamEvent, ToolResult, Usage,
};

const WEB_SEARCH: &str =
    include_str!("../../../../testdata/perplexity/agent-web-search.recorded.sse");
const TOOL_CALL: &str = include_str!("../../../../testdata/perplexity/tool_call.sse");
const CUT: &str = include_str!("../../../../testdata/perplexity/cut.sse");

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

/// Answers one connection per reply, in order, and sends each request on the channel. The base URL
/// has no path: the endpoint appends its own.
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

/// What `agent::model("perplexity/low")` builds — the compiled-in profile and catalog — with the
/// environment pointing it at `url`.
fn connect(base_url: &str) -> (Arc<dyn Provider>, Model) {
    let id = ModelId::parse("perplexity/low").unwrap();
    let resolved = providers::resolve(&id, &|name| match name {
        "PERPLEXITY_BASE_URL" => Some(base_url.to_owned()),
        "PERPLEXITY_API_KEY" => Some("pplx-test".to_owned()),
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
async fn a_web_search_answer_streams_over_http() {
    let (url, mut requests) = serve(vec![Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: WEB_SEARCH.to_owned(),
        piece: 7,
    }])
    .await;
    let reply = connect(&url)
        .1
        .prompt("What is TypeScript?")
        .system("be brief")
        .await
        .unwrap();
    assert_eq!(
        reply.text(),
        "The official TypeScript website is **typescriptlang.org**; TypeScript is a strongly typed \
         programming language that builds on JavaScript and adds syntax for types.[7]"
    );
    let [reasoning, text] = reply.message.content.as_slice() else {
        panic!("{:?}", reply.message.content)
    };
    let Content::Reasoning(reasoning) = reasoning else {
        panic!("first block: {reasoning:?}")
    };
    assert_eq!(reasoning.text, "Searching the web...Found 10 results");
    let Content::Text(text) = text else {
        panic!("second block: {text:?}")
    };
    // The ten search results the answer drew on, each a citation.
    assert_eq!(text.annotations.len(), 10);
    let Annotation::Citation { url, title, .. } = &text.annotations[0] else {
        panic!("first annotation: {:?}", text.annotations[0])
    };
    assert_eq!(
        url.as_deref(),
        Some("https://en.wikipedia.org/wiki/TypeScript")
    );
    assert_eq!(title.as_deref(), Some("TypeScript - Wikipedia"));
    assert_eq!(
        reply.usage,
        Usage::new(3, 37).with_cache(3004, 0).with_cost(0.001_05)
    );
    assert_eq!(reply.stop, StopReason::EndTurn);

    let request = requests.recv().await.unwrap();
    assert!(
        request.head.starts_with("post /v1/agent "),
        "{}",
        request.head
    );
    assert!(request.head.contains("authorization: bearer pplx-test"));
    assert!(request.head.contains("content-type: application/json"));
    // A preset is not a model: nothing names `model`.
    assert_eq!(request.body["preset"], "low");
    assert!(request.body.get("model").is_none_or(Json::is_null));
    assert_eq!(request.body["stream"], true);
    assert_eq!(
        request.body["input"],
        serde_json::json!([
            { "type": "message", "role": "system", "content": "be brief" },
            { "type": "message", "role": "user", "content": "What is TypeScript?" },
        ])
    );
}

#[tokio::test]
async fn a_tool_call_round_trip_sends_the_call_and_its_result() {
    let again = || Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: TOOL_CALL.to_owned(),
        piece: 64,
    };
    let (url, mut requests) = serve(vec![again(), again()]).await;
    let (provider, model) = connect(&url);
    let first = model.prompt("weather in San Francisco?").await.unwrap();
    assert_eq!(first.stop, StopReason::ToolUse);
    assert!(
        requests
            .recv()
            .await
            .unwrap()
            .head
            .starts_with("post /v1/agent ")
    );

    // What an agent sends next: the user's message, the reply with its call, the tool's result.
    let req = Request::new(ModelId::parse("perplexity/low").unwrap())
        .with_message(Message::user("weather in San Francisco?"))
        .with_message(first.message)
        .with_message(Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(
                "call-123",
                "17°C, fog until noon",
            ))],
        ));
    collect(Arc::clone(&provider), req).await;
    let request = requests.recv().await.unwrap();
    assert_eq!(
        request.body["input"],
        serde_json::json!([
            { "type": "message", "role": "user", "content": "weather in San Francisco?" },
            { "type": "function_call", "call_id": "call-123", "name": "weather",
              "arguments": "{\"city\":\"San Francisco\"}" },
            { "type": "function_call_output", "call_id": "call-123", "name": "weather",
              "output": "17°C, fog until noon" },
        ])
    );
}

#[tokio::test]
async fn a_tool_the_api_runs_itself_goes_in_the_body_and_an_unsendable_setting_is_warned_about() {
    let (url, mut requests) = serve(vec![Reply::Body {
        status: "200 OK",
        headers: SSE,
        body: WEB_SEARCH.to_owned(),
        piece: 64,
    }])
    .await;
    let req = Request::new(ModelId::parse("perplexity/low").unwrap())
        .with_message(Message::user("What is TypeScript?"))
        .with_stop("###")
        .with_provider_options(
            "perplexity",
            serde_json::json!({
                "tools": [{ "type": "web_search", "search_context_size": "low" }],
            }),
        );
    let events = collect(connect(&url).0, req).await;
    assert!(matches!(events[0], StreamEvent::Start { .. }));
    let warned: Vec<Option<&str>> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Warning(warning) => Some(warning.setting.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(warned, [Some("stop")]);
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
    assert_eq!(
        request.body["tools"],
        serde_json::json!([{ "type": "web_search", "search_context_size": "low" }])
    );
    assert!(request.body.get("stop").is_none());
}

#[tokio::test]
async fn http_errors_are_classified_with_the_provider_and_the_model() {
    let (url, _) = serve(vec![Reply::Body {
        status: "401 Unauthorized",
        headers: JSON,
        body:
            r#"{"error":{"message":"Invalid API key","type":"authentication_error","code":null}}"#
                .to_owned(),
        piece: 1024,
    }])
    .await;
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Auth);
    assert_eq!(err.provider(), Some("perplexity"));
    assert_eq!(err.model(), Some("low"));
    assert_eq!(
        err.to_string(),
        "invalid API key (provider: perplexity, model: low)"
    );
    assert!(!err.to_string().contains("pplx-test"));

    let (url, _) = serve(vec![Reply::Body {
        status: "429 Too Many Requests",
        headers: "content-type: application/json\r\nretry-after: 7\r\nx-request-id: req_429\r\n",
        body: r#"{"error":{"message":"Rate limit reached","type":"rate_limit_error","code":"rate_limit_exceeded"}}"#
            .to_owned(),
        piece: 1024,
    }])
    .await;
    let err = connect(&url).1.prompt("hi").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(err.retry_after(), Some(Duration::from_secs(7)));
    assert_eq!(err.provider(), Some("perplexity"));
    // No reference names the header the API answers a request ID with, so none is read.
    assert_eq!(err.request_id(), None);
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
    assert_eq!(err.partial().unwrap().text(), "The");
}

#[tokio::test]
async fn dropping_the_stream_closes_the_connection() {
    // The recorded reply up to its first text delta.
    let events: Vec<&str> = WEB_SEARCH.split("\n\n").collect();
    let up_to = events
        .iter()
        .position(|event| event.contains("response.output_text.delta"))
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
