//! Unified model calls: [`Model`], [`Prompt`], responses and streams.
//!
//! Hides from users: how each vendor streams, when it reports usage, how tool arguments arrive, how a
//! stream of events becomes a message, and how a provider that breaks the ordering rules is brought
//! back in line.

pub(crate) mod accumulate;
// The HTTP shell runs on a real client (`reqwest`) or on a cassette (`testing`).
#[cfg(all(feature = "openai", any(feature = "reqwest", feature = "testing")))]
pub(crate) mod http;
pub mod middleware;
mod model;
mod normalize;
#[cfg(all(feature = "openai", feature = "reqwest"))]
mod profile;
mod prompt;
pub(crate) mod protocols;
// Profiles are TOML, read by the protocols that have profiles; `openai-chat` is the first.
#[cfg(feature = "openai")]
pub(crate) mod providers;
mod response;
#[cfg(any(feature = "openai", feature = "anthropic", feature = "google"))]
mod sse;
#[cfg(feature = "tokio")]
mod time;

pub use model::Model;
#[cfg(all(feature = "openai", feature = "reqwest"))]
pub use profile::Profile;
pub use prompt::{Prompt, PromptFuture};
pub use response::{Response, ResponseStream, TextStream};

/// Creates a model from its ID, `<provider>/<model>`, reading the API key from the environment.
///
/// Everything that can be checked without a network call is checked here, so a missing key or a
/// misspelled provider fails at startup rather than on the first request. The built-in providers,
/// one directory of `agent/providers/` each, and the variables they read:
///
#[doc = include_str!(concat!(env!("OUT_DIR"), "/providers.md"))]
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
    let resolved = providers::resolve(&id, &|name| std::env::var(name).ok())?;
    let transport = http::reqwest_transport::ReqwestTransport::shared()?;
    let provider = protocols::shell::connect(
        resolved.endpoint,
        Arc::new(transport),
        &resolved.base_url,
        resolved.key.map(http::ApiKey::new),
    );
    Ok(Model::catalogued(provider, id, resolved.info))
}
