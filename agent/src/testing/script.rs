//! A `Faux` reply → the stream a conforming provider sends for it. Pure.

use serde_json::Value;

use crate::provider::{
    Content, Error, Executor, Meta, StopReason, StreamEvent, ToolCall, ToolCallId, Usage,
};

/// One scripted reply.
#[derive(Debug)]
pub(crate) enum Reply {
    Text(String),
    Calls(Vec<(String, Value)>),
    Fail(Error),
    Events(Vec<StreamEvent>),
}

/// The events of `reply`, its tool calls numbered from `first_call + 1`, and how many it used.
pub(crate) fn events(reply: Reply, first_call: usize) -> (Vec<Result<StreamEvent, Error>>, usize) {
    let start = StreamEvent::Start {
        meta: Meta::default().with_provider("faux").with_model("scripted"),
    };
    let end = |reason| {
        [
            StreamEvent::Usage(Usage::default()),
            StreamEvent::Stop {
                reason,
                state: None,
            },
        ]
    };
    match reply {
        Reply::Text(text) => {
            let mut out = vec![start];
            if !text.is_empty() {
                out.push(StreamEvent::TextDelta {
                    index: 0,
                    text: text.clone(),
                });
                out.push(StreamEvent::BlockDone {
                    index: 0,
                    content: Content::text(text),
                });
            }
            out.extend(end(StopReason::EndTurn));
            (out.into_iter().map(Ok).collect(), 0)
        }
        Reply::Calls(calls) => {
            let mut out = vec![start];
            for (at, (name, args)) in calls.iter().enumerate() {
                let index = u32::try_from(at).unwrap_or(u32::MAX);
                let id = ToolCallId::new(format!("call_{}", first_call + at + 1));
                out.extend([
                    StreamEvent::ToolCallStart {
                        index,
                        id: id.clone(),
                        name: name.clone(),
                        executor: Executor::Client,
                    },
                    StreamEvent::ToolCallDelta {
                        index,
                        json: args.to_string(),
                    },
                    StreamEvent::ToolCallEnd { index },
                    StreamEvent::BlockDone {
                        index,
                        content: Content::ToolCall(ToolCall::new(id, name.clone(), args.clone())),
                    },
                ]);
            }
            out.extend(end(StopReason::ToolUse));
            let used = calls.len();
            (out.into_iter().map(Ok).collect(), used)
        }
        Reply::Fail(error) => (vec![Err(error)], 0),
        Reply::Events(events) => (events.into_iter().map(Ok).collect(), 0),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::provider::order;

    #[test]
    fn every_reply_is_a_conforming_stream() {
        for reply in [
            Reply::Text("hi".into()),
            Reply::Text(String::new()),
            Reply::Calls(vec![
                ("a".into(), json!({ "x": 1 })),
                ("b".into(), json!({})),
            ]),
        ] {
            let (events, _) = events(reply, 0);
            let events: Vec<StreamEvent> = events.into_iter().map(Result::unwrap).collect();
            assert_eq!(order::check(&events), Ok(()), "{events:?}");
        }
    }

    #[test]
    fn tool_calls_are_numbered_across_the_script() {
        let (events, used) = events(Reply::Calls(vec![("a".into(), json!({}))]), 2);
        assert_eq!(used, 1);
        assert!(events.iter().any(|e| matches!(
            e,
            Ok(StreamEvent::ToolCallStart { id, .. }) if id.as_str() == "call_3"
        )));
    }
}
