//! [`call`]: one tool call outside a run.

use crate::core::{Output, Tool, ToolCx};
use crate::provider::pipe::pipe;
use crate::provider::{Error, Json, ToolCallId};

/// Calls `tool` once with `args`, as a run would, outside any run: for testing a tool by itself.
/// The call ID is `test_call`; progress the tool reports is dropped (a run turns it into
/// `Event::ToolProgress`, which a [`Transcript`](super::Transcript) keeps), and the call is never
/// cancelled.
///
/// ```
/// use agent::testing;
/// use agent::tool;
/// use serde_json::json;
///
/// /// Add two numbers
/// #[tool]
/// fn add(a: i64, b: i64) -> i64 {
///     a + b
/// }
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let output = testing::call(&AddTool, json!({ "a": 2, "b": 3 })).await.unwrap();
/// assert_eq!(output, agent::Output::text("5"));
/// assert!(testing::call(&AddTool, json!({ "a": "two" })).await.is_err());
/// # }
/// ```
///
/// # Errors
///
/// What the tool returns: its own error, or arguments that do not deserialize.
pub async fn call(tool: &impl Tool, args: Json) -> Result<Output, Error> {
    // The receiver lives as long as the call, so the tool sees a run that is not cancelled.
    let (progress, _receiver) = pipe();
    tool.call(args, ToolCx::new(ToolCallId::new("test_call"), progress))
        .await
}
