//! Guide: keys from code, and keys fetched for every request.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use std::sync::{Arc, RwLock};

use agent::{ApiKey, Error, ErrorKind, Profile};

/// A token the application refreshes on its own schedule (an OAuth client, a vault lease, …).
#[derive(Clone, Default)]
struct TokenCache(Arc<RwLock<String>>);

impl TokenCache {
    async fn current(&self) -> Result<ApiKey, Error> {
        let token = self
            .0
            .read()
            .map_err(|_| Error::new(ErrorKind::Auth, "token cache poisoned"))?;
        if token.is_empty() {
            return Err(Error::new(ErrorKind::Auth, "no token yet"));
        }
        Ok(ApiKey::new(token.as_str()))
    }
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    // 1. The key from the environment (ANTHROPIC_API_KEY): the usual case.
    let from_env = agent::model("anthropic/claude-sonnet-5-5")?;

    // 2. A fixed key from code, for example read from your secret store at startup.
    let fixed = Profile::built_in("anthropic")?
        .key(std::env::var("MY_ANTHROPIC_KEY").unwrap_or_default())
        .model("claude-sonnet-5-5")?;

    // 3. A key fetched for every request: expiring tokens without rebuilding anything.
    let tokens = TokenCache::default();
    *tokens.0.write().unwrap() = "token-from-your-oauth-flow".into();
    let cache = tokens.clone();
    let fetched = Profile::built_in("openai")?
        .key_from(move || {
            let cache = cache.clone();
            async move { cache.current().await }
        })
        .model("gpt-5")?;

    for model in [from_env, fixed, fetched] {
        println!("{} ready", model.id());
    }
    Ok(())
}
