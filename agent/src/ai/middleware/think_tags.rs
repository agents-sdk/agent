//! [`ThinkTags`]: reasoning written inline as `<think>…</think>` becomes reasoning blocks.

use super::{Middleware, Next};
use crate::ai::think_split::ThinkSplit;
use crate::provider::{EventStream, Request};

/// Splits reasoning a model writes inside its text between `<tag>` and `</tag>` into reasoning
/// blocks, the way models with a reasoning field report it: for open models served behind
/// OpenAI-compatible endpoints (`DeepSeek` R1, `Qwen3` on `vLLM` or `SGLang`) that stream it as text.
/// Off unless added; a profile whose endpoint always needs it can turn it on with the `think_tags`
/// quirk instead.
///
/// Whitespace right after a tag is dropped; a text block's annotations are dropped when it is split.
/// Reasoning split out this way goes back to the endpoint only as the protocol sends reasoning
/// (Chat Completions: not at all, unless a quirk says so).
///
/// ```
/// use agent::ai::middleware;
/// use agent::provider::{Content, StopReason, StreamEvent};
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let model = Faux::new()
///     .events([
///         StreamEvent::TextDelta { index: 0, text: "<think>2 + 2 is 4</think>\n\nFour.".into() },
///         StreamEvent::Stop { reason: StopReason::EndTurn, state: None },
///     ])
///     .model()
///     .with(middleware::think_tags("think"));
/// let reply = model.prompt("What is 2 + 2?").await?;
/// assert_eq!(reply.text(), "Four.");
/// assert!(matches!(&reply.message.content[0], Content::Reasoning(r) if r.text == "2 + 2 is 4"));
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
pub struct ThinkTags {
    tag: String,
    starts_inside: bool,
}

/// [`ThinkTags`] for `<tag>…</tag>` (`"think"` for `<think>`). An empty tag changes nothing.
///
/// ```
/// let middleware = agent::ai::middleware::think_tags("think");
/// # let _ = middleware;
/// ```
#[must_use]
pub fn think_tags(tag: impl Into<String>) -> ThinkTags {
    ThinkTags {
        tag: tag.into(),
        starts_inside: false,
    }
}

impl ThinkTags {
    /// The response begins inside the reasoning: the model's chat template wrote the opening tag
    /// into the prompt, so only the closing one is streamed (`DeepSeek` R1, `Qwen3` in thinking mode).
    ///
    /// ```
    /// let middleware = agent::ai::middleware::think_tags("think").starts_inside();
    /// # let _ = middleware;
    /// ```
    #[must_use]
    pub fn starts_inside(mut self) -> Self {
        self.starts_inside = true;
        self
    }
}

impl Middleware for ThinkTags {
    fn call(&self, request: Request, next: Next) -> EventStream {
        let mut stream = next.run(request);
        let mut splitter = ThinkSplit::new(&self.tag, self.starts_inside);
        EventStream::new(|tx| async move {
            while let Some(item) = stream.next().await {
                let sent = match item {
                    Ok(event) => splitter
                        .apply(event)
                        .into_iter()
                        .try_for_each(|event| tx.send(event)),
                    Err(err) => tx.fail(err),
                };
                if sent.is_err() {
                    return;
                }
            }
        })
    }
}
