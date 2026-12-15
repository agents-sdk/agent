//! Unified model calls: [`Model`], [`Prompt`], responses and streams.
//!
//! Hides from users: how each vendor streams, when it reports usage, how tool arguments arrive, how a
//! stream of events becomes a message, and how a provider that breaks the ordering rules is brought
//! back in line.

pub(crate) mod accumulate;
#[cfg(feature = "openai")]
mod catalog;
#[cfg(all(feature = "openai", feature = "reqwest"))]
mod http;
pub mod middleware;
mod model;
mod normalize;
#[cfg(feature = "openai")]
mod profiles;
mod prompt;
pub(crate) mod protocols;
mod response;
#[cfg(any(feature = "openai", feature = "anthropic", feature = "google"))]
mod sse;

pub use model::Model;
pub use prompt::{Prompt, PromptFuture};
pub use response::{Response, ResponseStream, TextStream};

/// Creates a model from its ID, `<provider>/<model>`, reading the API key from the environment.
///
/// Everything that can be checked without a network call is checked here, so a missing key or a
/// misspelled provider fails at startup rather than on the first request:
///
/// | provider | key | base URL (override) |
/// | --- | --- | --- |
/// | `hunyuan` | `TENCENT_TOKENHUB_API_KEY` | `HUNYUAN_BASE_URL` |
/// | `mistral` | `MISTRAL_API_KEY` | `MISTRAL_BASE_URL` |
/// | `openai` | `OPENAI_API_KEY` | `OPENAI_BASE_URL` |
/// | `deepseek` | `DEEPSEEK_API_KEY` | `DEEPSEEK_BASE_URL` |
/// | `qianfan` | `QIANFAN_API_KEY` | `QIANFAN_BASE_URL` |
/// | `xai` | `XAI_API_KEY` | `XAI_BASE_URL` |
/// | `openrouter` | `OPENROUTER_API_KEY` | `OPENROUTER_BASE_URL` |
/// | `minimax` | `MINIMAX_API_KEY` | `MINIMAX_BASE_URL` |
/// | `qwen` | `DASHSCOPE_API_KEY` | `DASHSCOPE_BASE_URL` |
/// | `doubao` | `ARK_API_KEY` | `ARK_BASE_URL` |
/// | `moonshot` | `MOONSHOT_API_KEY` | `MOONSHOT_BASE_URL` |
/// | `zhipu` | `ZHIPU_API_KEY` | `ZHIPU_BASE_URL` |
/// | `openai-chat` (any compatible endpoint) | `OPENAI_CHAT_API_KEY` (optional) | `OPENAI_CHAT_BASE_URL` (required) |
///
/// Calls made with the returned model need a Tokio runtime (the default HTTP client is built on it).
///
/// ```no_run
/// # async fn run() -> agent::Result<()> {
/// let model = agent::model("openai/gpt-5")?;
/// let reply = model.prompt("Hello").await?;
/// println!("{}", reply.text());
/// # Ok(()) }
/// ```
///
/// # Errors
///
/// - [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest): malformed ID, unknown provider,
///   or a required base URL is not set;
/// - [`ErrorKind::Auth`](crate::ErrorKind::Auth): the API key is not set;
/// - [`ErrorKind::Network`](crate::ErrorKind::Network): the HTTP client could not be created.
#[cfg(all(feature = "reqwest", feature = "openai"))]
pub fn model(id: &str) -> Result<Model, crate::Error> {
    use std::sync::Arc;

    let id = crate::provider::ModelId::parse(id)?;
    let resolved = profiles::resolve(&id, &|name| std::env::var(name).ok())?;
    let transport = http::reqwest_transport::ReqwestTransport::shared()?;
    let provider = protocols::openai_chat::OpenAiChat::new(
        Arc::new(transport),
        resolved.base_url,
        resolved.key.map(http::ApiKey::new),
        resolved.quirks,
    );
    Ok(Model::from_arc(Arc::new(provider), id))
}
