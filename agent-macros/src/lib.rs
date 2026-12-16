//! Procedural macros for the `agent` crate. Depend on `agent`, not on this crate.
//!
//! Every expansion refers only to `::agent::__private`, generates exactly one public item per tool
//! (`WeatherTool`), and leaves the user's code as written, minus the doc comments on parameters,
//! which Rust does not allow to stay there.

mod attrs;
mod case;
mod schema;
mod tool;
mod tools;

use proc_macro::TokenStream;

/// Turns a function into a tool: adds a unit struct `<Name>Tool` implementing `agent::Tool`, and
/// leaves the function as it is. See `agent::tool` for the documentation.
#[proc_macro_attribute]
pub fn tool(attr: TokenStream, item: TokenStream) -> TokenStream {
    tool::expand(attr.into(), item.into()).into()
}

/// Makes every method of an `impl` block a tool, and the type an `agent::ToolSet`. See
/// `agent::tools` for the documentation.
#[proc_macro_attribute]
pub fn tools(attr: TokenStream, item: TokenStream) -> TokenStream {
    tools::expand(attr.into(), item.into()).into()
}

/// Derives `agent::Schema` for a struct of named fields, a newtype struct or an enum of unit
/// variants. See `agent::Schema` for the documentation.
#[proc_macro_derive(Schema, attributes(serde))]
pub fn derive_schema(item: TokenStream) -> TokenStream {
    schema::expand(item.into()).into()
}
