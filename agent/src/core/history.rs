//! Reading a history by turns, and the rule a replaced history must keep. Pure.

use std::collections::BTreeSet;
use std::ops::Range;

use super::message::AppMessage;
use crate::provider::{Content, Executor, Message, Role, ToolCallId};

/// The history split at turn boundaries: a turn starts at each user message the model sees, and
/// runs to the next one; entries before the first user message form a range of their own. A
/// compaction that keeps or drops whole ranges never separates a tool call from its result.
///
/// ```
/// use agent::Message;
/// use agent::core::turns;
///
/// let history = vec![
///     Message::user("first"),
///     Message::assistant("one"),
///     Message::user("second"),
///     Message::assistant("two"),
/// ];
/// assert_eq!(turns(&history), [0..2, 2..4]);
/// ```
#[must_use]
pub fn turns<M: AppMessage>(history: &[M]) -> Vec<Range<usize>> {
    let starts: Vec<usize> = history
        .iter()
        .enumerate()
        .filter(|(_, m)| m.to_llm().is_some_and(|m| m.role == Role::User))
        .map(|(at, _)| at)
        .collect();
    let mut bounds = Vec::new();
    if starts.first() != Some(&0) && !history.is_empty() {
        bounds.push(0);
    }
    bounds.extend(starts);
    bounds.push(history.len());
    bounds.dedup();
    bounds.windows(2).map(|w| w[0]..w[1]).collect()
}

/// Checks the rule every history keeps: each client tool call is answered before the next
/// assistant message, and each tool result answers a call before it. The reason when it does not.
pub(crate) fn check<M: AppMessage>(history: &[M]) -> Result<(), String> {
    let mut pending: BTreeSet<&ToolCallId> = BTreeSet::new();
    for message in history.iter().filter_map(AppMessage::to_llm) {
        if message.role == Role::Assistant {
            if let Some(id) = pending.first() {
                return Err(format!("the tool call `{}` has no result", id.as_str()));
            }
            pending.extend(client_calls(message));
            continue;
        }
        for content in &message.content {
            if let Content::ToolResult(result) = content {
                if !pending.remove(&result.call_id) {
                    return Err(format!(
                        "the tool result for `{}` has no call before it",
                        result.call_id.as_str()
                    ));
                }
            }
        }
    }
    match pending.first() {
        Some(id) => Err(format!("the tool call `{}` has no result", id.as_str())),
        None => Ok(()),
    }
}

fn client_calls(message: &Message) -> impl Iterator<Item = &ToolCallId> {
    message
        .tool_calls()
        .filter(|call| call.executor == Executor::Client)
        .map(|call| &call.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ToolCall, ToolResult};

    fn call(id: &str) -> Message {
        Message::new(
            Role::Assistant,
            vec![Content::ToolCall(ToolCall::new(
                id,
                "t",
                serde_json::json!({}),
            ))],
        )
    }

    fn result(id: &str) -> Message {
        Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(id, "r"))],
        )
    }

    #[test]
    fn a_complete_history_passes() {
        let history = [
            Message::user("go"),
            call("a"),
            result("a"),
            Message::assistant("done"),
        ];
        assert_eq!(check(&history), Ok(()));
    }

    #[test]
    fn a_call_without_its_result_is_refused() {
        assert!(check(&[Message::user("go"), call("a")]).is_err());
        assert!(check(&[call("a"), Message::assistant("x")]).is_err());
    }

    #[test]
    fn a_result_without_its_call_is_refused() {
        let error = check(&[Message::user("summary"), result("a")]).unwrap_err();
        assert!(error.contains("`a`"), "{error}");
    }

    #[test]
    fn provider_calls_need_no_result() {
        let mut m = call("ws");
        if let Content::ToolCall(c) = &mut m.content[0] {
            c.executor = Executor::Provider;
        }
        assert_eq!(check(&[Message::user("go"), m]), Ok(()));
    }

    #[test]
    fn turns_start_at_user_messages() {
        let history = [
            Message::system("s"),
            Message::user("1"),
            call("a"),
            result("a"),
            Message::user("2"),
        ];
        assert_eq!(turns(&history), [0..1, 1..4, 4..5]);
        assert!(turns::<Message>(&[]).is_empty());
    }
}
