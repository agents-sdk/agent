//! [`Defaults`]: request settings that apply where a call sets none.

use super::{Middleware, Next};
use crate::provider::{EventStream, Json, Request};

/// Fills the settings a request leaves unset from a request of defaults: the system prompt,
/// `max_output_tokens`, `temperature`, `top_p`, `seed`, `reasoning`, `tool_choice`, stop sequences
/// (when the request has none), headers (those it does not set, by name in any case) and
/// `provider_options` (keys it does not set, at any depth). The defaults' model, messages, tools and
/// output schema are ignored: they are the call itself, not settings of it. A setting the request
/// has always wins.
///
/// ```
/// use agent::ai::middleware;
/// use agent::provider::{ModelId, Request};
/// use agent::testing::Faux;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let faux = Faux::new().say("ok").say("ok");
/// let base = faux.model();
/// let house = Request::new(base.id().clone()).with_temperature(0.2).with_max_output_tokens(800);
/// let model = base.with(middleware::defaults(house));
///
/// model.prompt("hi").await?;                       // temperature 0.2, 800 tokens
/// model.prompt("hi").temperature(1.0).await?;      // temperature 1.0 wins, 800 tokens
/// let sent = faux.requests();
/// assert_eq!((sent[0].temperature, sent[0].max_output_tokens), (Some(0.2), Some(800)));
/// assert_eq!((sent[1].temperature, sent[1].max_output_tokens), (Some(1.0), Some(800)));
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
pub struct Defaults {
    defaults: Request,
}

/// [`Defaults`] from a request of defaults.
///
/// ```
/// use agent::provider::{ModelId, Request};
///
/// let house = Request::new(ModelId::parse("openai/gpt-5")?).with_seed(7);
/// let middleware = agent::ai::middleware::defaults(house);
/// # let _ = middleware;
/// # Ok::<(), agent::Error>(())
/// ```
#[must_use]
pub fn defaults(defaults: Request) -> Defaults {
    Defaults { defaults }
}

impl Middleware for Defaults {
    fn call(&self, request: Request, next: Next) -> EventStream {
        next.run(fill(request, &self.defaults))
    }
}

/// `request` with every unset setting taken from `defaults`. Pure.
fn fill(mut request: Request, defaults: &Request) -> Request {
    fn or<T: Clone>(set: &mut Option<T>, default: Option<&T>) {
        if set.is_none() {
            *set = default.cloned();
        }
    }
    or(&mut request.system, defaults.system.as_ref());
    or(
        &mut request.max_output_tokens,
        defaults.max_output_tokens.as_ref(),
    );
    or(&mut request.temperature, defaults.temperature.as_ref());
    or(&mut request.top_p, defaults.top_p.as_ref());
    or(&mut request.seed, defaults.seed.as_ref());
    or(&mut request.reasoning, defaults.reasoning.as_ref());
    or(&mut request.tool_choice, defaults.tool_choice.as_ref());
    if request.stop.is_empty() {
        request.stop.clone_from(&defaults.stop);
    }
    // Defaults go first: a header the request sets comes later and replaces a same-named one.
    let mut headers: Vec<(String, String)> = defaults
        .headers
        .iter()
        .filter(|(name, _)| {
            !request
                .headers
                .iter()
                .any(|(set, _)| set.eq_ignore_ascii_case(name))
        })
        .cloned()
        .collect();
    headers.append(&mut request.headers);
    request.headers = headers;
    fill_json(&mut request.provider_options, &defaults.provider_options);
    request
}

/// Adds the keys of `default` that `set` lacks, at any depth. A value that is not an object is
/// a setting, and is kept.
fn fill_json(set: &mut Json, default: &Json) {
    match (set, default) {
        (Json::Object(set), Json::Object(default)) => {
            for (key, value) in default {
                match set.get_mut(key) {
                    Some(existing) => fill_json(existing, value),
                    None => {
                        set.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (set @ Json::Null, default) => *set = default.clone(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code")]

    use serde_json::json;

    use super::*;
    use crate::provider::{Effort, ModelId};

    fn request() -> Request {
        Request::new(ModelId::parse("a/b").unwrap())
    }

    #[test]
    fn unset_settings_come_from_the_defaults_and_set_ones_win() {
        let defaults = request()
            .with_system("house style")
            .with_temperature(0.2)
            .with_seed(7)
            .with_reasoning(Effort::Low)
            .with_stop("END")
            .with_header("X-Team", "infra")
            .with_header("x-trace", "default")
            .with_provider_options(
                "openai",
                json!({ "store": false, "metadata": { "app": "a", "env": "prod" } }),
            );
        let call = request()
            .with_temperature(1.0)
            .with_header("X-Trace", "call")
            .with_provider_options("openai", json!({ "metadata": { "env": "dev" } }));
        let sent = fill(call, &defaults);
        assert_eq!(sent.system.as_deref(), Some("house style"));
        assert_eq!(sent.temperature, Some(1.0), "the call's own setting wins");
        assert_eq!((sent.seed, sent.reasoning), (Some(7), Some(Effort::Low)));
        assert_eq!(sent.stop, ["END"]);
        assert_eq!(
            sent.headers,
            [
                ("X-Team".to_owned(), "infra".to_owned()),
                ("X-Trace".to_owned(), "call".to_owned())
            ]
        );
        assert_eq!(
            sent.provider_options,
            json!({ "openai": { "store": false, "metadata": { "app": "a", "env": "dev" } } })
        );
    }

    #[test]
    fn the_call_itself_is_never_a_default() {
        let defaults = request()
            .with_message(crate::provider::Message::user("injected"))
            .with_stop("END");
        let call = request().with_stop("STOP");
        let sent = fill(call, &defaults);
        assert!(sent.messages.is_empty());
        assert_eq!(sent.model.as_str(), "a/b");
        assert_eq!(sent.stop, ["STOP"], "stop sequences are one setting");
    }

    #[test]
    fn no_defaults_change_nothing() {
        let call = request().with_top_p(0.9).with_header("a", "1");
        assert_eq!(fill(call.clone(), &request()), call);
    }
}
