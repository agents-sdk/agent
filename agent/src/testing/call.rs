//! [`call`]: one tool call outside a run.

use crate::core::{Output, RunContext, Tool, ToolCx};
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
    call_with(tool, args, RunContext::new()).await
}

/// [`call`] in a run whose context is `context`: for a tool that reads the signed-in user or a
/// database from [`ToolCx::context`].
///
/// ```
/// use agent::core::RunContext;
/// use agent::{ToolCx, testing, tool};
/// use serde_json::json;
///
/// struct User(&'static str);
///
/// /// Who is signed in
/// #[tool]
/// fn whoami(cx: ToolCx) -> agent::Result<String> {
///     Ok(cx.context().require::<User>()?.0.to_owned())
/// }
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let context = RunContext::new().with(User("ada"));
/// let output = testing::call_with(&WhoamiTool, json!({}), context).await.unwrap();
/// assert_eq!(output, agent::Output::text("ada"));
/// assert!(testing::call(&WhoamiTool, json!({})).await.is_err(), "no user without a context");
/// # }
/// ```
///
/// # Errors
///
/// What the tool returns: its own error, or arguments that do not deserialize.
pub async fn call_with(tool: &impl Tool, args: Json, context: RunContext) -> Result<Output, Error> {
    // The receiver lives as long as the call, so the tool sees a run that is not cancelled.
    let (progress, _receiver) = pipe();
    tool.call(
        args,
        ToolCx::new(ToolCallId::new("test_call"), progress, context),
    )
    .await
}
