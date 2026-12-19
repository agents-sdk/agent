//! # agent
//!
//! The standard framework for building AI agents in Rust.
//!
//! Layers, each depending only on the ones below it:
//!
//! - [`provider`] — the protocol spec: messages, stream events, the `Provider` trait.
//! - `ai` — unified model calls: `Model`, `Prompt`, responses and streams (feature `ai`).
//! - `core` — the agent runtime (feature `core`; in progress).
//!
//! Most programs only need [`prelude`]. The module map and the inventory of public items are in
//! `docs/design/modules.md`.

// docs.rs labels every item with the feature it needs.
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod provider;

#[cfg(feature = "ai")]
pub mod ai;

#[cfg(feature = "core")]
pub mod core;

#[cfg(feature = "testing")]
pub mod testing;

#[cfg(feature = "conformance")]
pub mod conformance;

pub use provider::{Error, ErrorKind, Message};

#[cfg(feature = "ai")]
pub use ai::{Model, Prompt, PromptFuture, Response, ResponseStream, Schema, TextStream};

#[cfg(all(feature = "reqwest", profiles))]
pub use ai::{ApiKey, Profile, model};

#[cfg(feature = "core")]
pub use core::{
    Agent, Approval, Event, Hooks, Output, Run, RunFuture, RunStream, Snapshot, Summary, Tool,
    ToolCx, ToolSet, Tools,
};

/// `Result` with this crate's [`Error`].
///
/// ```
/// fn first_word(model: &str) -> agent::Result<&str> {
///     model
///         .split('/')
///         .next()
///         .ok_or_else(|| agent::Error::new(agent::ErrorKind::InvalidRequest, "empty"))
/// }
/// assert_eq!(first_word("openai/gpt-5")?, "openai");
/// # Ok::<(), agent::Error>(())
/// ```
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Turns a function into a tool. The function stays as written; the macro adds one public item, a
/// unit struct named after it (`weather` → `WeatherTool`), registered with `.tool(WeatherTool)`.
///
/// - **Description** (required, a compile error without one): the function's `///` comment, or
///   `#[tool(description = "..")]`; `Tool::describe` overrides it at registration.
/// - **Name**: the function's name, or `#[tool(name = "..")]`.
/// - **Parameters** are the tool's arguments, each an owned type implementing
///   `serde::Deserialize` and [`Schema`]; a `///` comment on a parameter is its description;
///   `Option<T>` parameters are not `required`. A parameter of type [`ToolCx`] receives the call's
///   context (progress, cancellation, call ID) and is not an argument.
/// - **Returns** any `Serialize` value (a string as text, [`Output`] as it is, `()` as nothing,
///   anything else as JSON), or a `Result` of one: an `Err` (any `Display` error) goes back to the
///   model as the tool's result, as do arguments that do not deserialize.
/// - `async fn` or plain `fn`; not generic, not a method (see [`tools`]).
///
/// ```
/// use agent::{Agent, Tool, ToolCx, tool};
///
/// /// Look up the weather for a city
/// #[tool]
/// async fn weather(
///     /// City name, e.g. "Shanghai"
///     city: String,
///     days: Option<u8>,
///     cx: ToolCx,
/// ) -> agent::Result<String> {
///     cx.progress("looking it up");
///     Ok(format!("22°C in {city} for {} days", days.unwrap_or(1)))
/// }
///
/// let spec = WeatherTool.spec();
/// assert_eq!(spec.name, "weather");
/// assert_eq!(spec.description, "Look up the weather for a city");
/// assert_eq!(spec.parameters.as_json()["required"], serde_json::json!(["city"]));
/// # fn register(model: agent::Model) -> Agent { Agent::new(model).tool(WeatherTool) }
/// ```
#[cfg(feature = "macros")]
pub use agent_macros::tool;

/// Makes every method of an `impl` block a tool, and the type a [`ToolSet`]: the tools share the
/// value (behind an `Arc`), so state lives in the type. Added with `.tools(value)`; no public item
/// is generated.
///
/// Every method takes `&self` and follows the rules of [`tool`]; `#[tool(name = .., description
/// = ..)]` on a method names or describes it. Functions that are not tools go in another `impl`
/// block.
///
/// ```
/// use std::sync::Mutex;
/// use agent::{ToolSet, Tools, tools};
///
/// /// A notebook the agent reads and writes
/// struct Notes {
///     entries: Mutex<Vec<String>>,
/// }
///
/// #[tools]
/// impl Notes {
///     /// Add an entry; returns how many there are
///     fn add(&self, entry: String) -> usize {
///         let mut entries = self.entries.lock().unwrap();
///         entries.push(entry);
///         entries.len()
///     }
///
///     /// List every entry
///     #[tool(name = "list_entries")]
///     fn list(&self) -> Vec<String> {
///         self.entries.lock().unwrap().clone()
///     }
/// }
///
/// let tools = Tools::new().tools(Notes { entries: Mutex::new(Vec::new()) });
/// assert_eq!(tools.names(), ["add", "list_entries"]);
/// ```
#[cfg(feature = "macros")]
pub use agent_macros::tools;

/// Derives [`Schema`](trait@Schema): the JSON Schema of what serde deserializes into the type.
/// Named as the trait is, as `serde::Deserialize` is; see the trait for an example.
#[cfg(feature = "macros")]
pub use agent_macros::Schema;

/// The names most programs need: `use agent::prelude::*;`.
pub mod prelude {
    pub use crate::provider::Provider;
    pub use crate::{Error, ErrorKind, Message, Result};

    #[cfg(feature = "ai")]
    pub use crate::{Model, Prompt, PromptFuture, Response, ResponseStream, Schema, TextStream};

    #[cfg(all(feature = "reqwest", profiles))]
    pub use crate::model;

    #[cfg(feature = "core")]
    pub use crate::{
        Agent, Approval, Event, Hooks, Output, RunStream, Summary, Tool, ToolCx, ToolSet, Tools,
    };

    #[cfg(feature = "macros")]
    pub use crate::{tool, tools};
}

/// Implementation details used by code generated by `agent-macros`.
/// Not part of the public API; no stability guarantees.
#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "macros")]
    pub use crate::ai::Schema;
    #[cfg(feature = "macros")]
    pub use crate::ai::schema::Field;
    #[cfg(feature = "macros")]
    pub use crate::core::{Output, Replay, Tool, ToolCx, ToolSet, Tools};

    /// A marked tool's approval rule, as `#[tool(needs_approval)]` writes it.
    #[cfg(feature = "macros")]
    pub type ApprovalRule = std::sync::Arc<dyn Fn(&Json) -> bool + Send + Sync>;

    /// The rule of `#[tool(needs_approval)]`: every call.
    #[cfg(feature = "macros")]
    #[must_use]
    pub fn always() -> ApprovalRule {
        std::sync::Arc::new(|_: &Json| true)
    }
    #[cfg(feature = "macros")]
    pub use crate::provider::{Error, Json, JsonSchema, ToolSpec};
    #[cfg(feature = "macros")]
    pub use serde;

    /// The schema of an object: tool arguments, or a derived struct.
    #[cfg(feature = "macros")]
    #[must_use]
    pub fn object(fields: Vec<Field>, description: Option<&str>, closed: bool) -> JsonSchema {
        crate::ai::schema::object(fields, description, closed)
    }

    /// The schema of a string that is one of `values`: a derived enum of unit variants.
    #[cfg(feature = "macros")]
    #[must_use]
    pub fn one_of(values: &[&str], description: Option<&str>) -> JsonSchema {
        crate::ai::schema::one_of(values, description)
    }

    /// A tool's arguments, or the error that goes back to the model as the tool's result.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest) naming the tool, when the
    /// model's arguments do not deserialize.
    #[cfg(feature = "macros")]
    pub fn parse_args<T: serde::de::DeserializeOwned>(tool: &str, args: Json) -> crate::Result<T> {
        serde_json::from_value(args).map_err(|e| {
            Error::new(
                crate::ErrorKind::InvalidRequest,
                format!("invalid arguments for `{tool}`: {e}"),
            )
        })
    }

    /// What a tool function returned, as its output: an `Output` as it is, `()` as no content, a
    /// string as text, anything else as its JSON.
    ///
    /// # Errors
    ///
    /// When the value does not serialize.
    #[cfg(feature = "macros")]
    pub fn output<T: serde::Serialize + 'static>(value: T) -> crate::Result<Output> {
        let any: &dyn std::any::Any = &value;
        if let Some(output) = any.downcast_ref::<Output>() {
            return Ok(output.clone());
        }
        if any.is::<()>() {
            return Ok(Output::new(Vec::new()));
        }
        if let Some(text) = any.downcast_ref::<String>() {
            return Ok(Output::text(text.clone()));
        }
        if let Some(text) = any.downcast_ref::<&'static str>() {
            return Ok(Output::text(*text));
        }
        serde_json::to_value(&value)
            .map(Output::json)
            .map_err(|e| Error::new(crate::ErrorKind::Decode, format!("tool output: {e}")))
    }

    /// A tool function's own error: an `agent::Error` as it is, any other by its message. Either way
    /// it goes back to the model as the tool's result.
    #[cfg(feature = "macros")]
    pub fn fail<E: std::fmt::Display + 'static>(error: E) -> Error {
        let any: &dyn std::any::Any = &error;
        match any.downcast_ref::<Error>() {
            Some(error) => error.clone(),
            None => Error::new(crate::ErrorKind::Tool, error.to_string()),
        }
    }

    /// Runs `future` to completion on a fresh Tokio current-thread runtime with every driver the
    /// build has: what `conformance!` expands to.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Provider`](crate::ErrorKind::Provider) when the runtime cannot be built.
    #[cfg(feature = "conformance")]
    pub fn block_on<F: std::future::Future>(future: F) -> crate::Result<F::Output> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|runtime| runtime.block_on(future))
            .map_err(|e| {
                crate::Error::new(crate::ErrorKind::Provider, format!("tokio runtime: {e}"))
            })
    }
}
