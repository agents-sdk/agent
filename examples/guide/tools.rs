//! Guide: tools as functions, as a set of methods, and without macros.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use std::collections::BTreeMap;

use agent::provider::JsonSchema;
use agent::{Agent, Output, Schema, ToolCx, tool, tools};
use serde::Deserialize;
use serde_json::json;

/// Units a temperature can be in.
#[derive(Deserialize, Schema)]
#[serde(rename_all = "lowercase")]
enum Unit {
    Celsius,
    Fahrenheit,
}

/// Look up the current weather for a city
#[tool]
async fn weather(
    /// City name, for example "Shanghai"
    city: String,
    /// Defaults to Celsius
    unit: Option<Unit>, // `Option` parameters are not required
    cx: ToolCx, // not an argument: the call's context
) -> Result<String, String> {
    cx.progress(json!({ "status": "looking up", "city": city }));
    let degrees = match unit {
        Some(Unit::Fahrenheit) => "72°F",
        _ => "22°C",
    };
    // An `Err` goes back to the model as the tool's result; the run goes on.
    if city.is_empty() {
        return Err("give me a city name".into());
    }
    Ok(format!("{city}: {degrees}, light rain"))
}

/// A notebook the agent can read and write. Every method of the block is a tool.
struct Notes {
    notes: std::sync::Mutex<BTreeMap<String, String>>,
}

#[tools]
impl Notes {
    /// Save a note under a title
    fn save(&self, title: String, text: String) -> String {
        self.notes.lock().unwrap().insert(title.clone(), text);
        format!("saved `{title}`")
    }

    /// Read a note by its title
    fn read(&self, title: String) -> Result<String, String> {
        self.notes
            .lock()
            .unwrap()
            .get(&title)
            .cloned()
            .ok_or_else(|| format!("no note named `{title}`"))
    }
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    // Without macros: a name, a description, a JSON Schema and a closure.
    let clock = agent::core::tool::from_fn(
        "now",
        "The current time in UTC",
        JsonSchema::new(json!({ "type": "object", "properties": {} })),
        |_args: serde_json::Value, _cx| async { Ok(Output::text("2026-12-18T03:00:00Z")) },
    );

    let agent = Agent::new(agent::model("anthropic/claude-sonnet-5-5")?)
        .tool(WeatherTool)
        .tools(Notes {
            notes: std::sync::Mutex::default(),
        })
        .tool(clock);

    let done = agent
        .prompt("Note today's Shanghai weather with the time, then read the note back.")
        .await?;
    println!("{}", done.text());
    Ok(())
}
