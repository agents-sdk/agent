//! Guide: typed output with `parse::<T>()`.

#![allow(
    clippy::print_stdout,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unused_async,
    clippy::needless_pass_by_value,
    reason = "a guide program: it prints, panics on errors that cannot happen, and its stand-in tools return at once"
)]

use agent::Schema;
use serde::Deserialize;

/// A recipe. Doc comments become descriptions in the schema the model sees.
#[derive(Debug, Deserialize, Schema)]
struct Recipe {
    /// The dish's name
    name: String,
    /// Minutes from start to table
    minutes: u32,
    ingredients: Vec<Ingredient>,
    /// Steps in order
    steps: Vec<String>,
}

#[derive(Debug, Deserialize, Schema)]
struct Ingredient {
    name: String,
    /// Amount with its unit, for example "2 tbsp"
    amount: String,
}

#[tokio::main]
async fn main() -> agent::Result<()> {
    let model = agent::model("openai/gpt-5-mini")?;
    let recipe = model
        .prompt("A quick tomato and egg stir-fry for two.")
        .parse::<Recipe>()
        .await?;

    println!("{} ({} min)", recipe.name, recipe.minutes);
    for ingredient in &recipe.ingredients {
        println!("- {} {}", ingredient.amount, ingredient.name);
    }
    for (n, step) in recipe.steps.iter().enumerate() {
        println!("{}. {step}", n + 1);
    }
    Ok(())
}
