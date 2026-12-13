//! Procedural macros for the `agent` crate. Depend on `agent`, not on this crate.

use proc_macro::TokenStream;

/// Turns an `async fn` into a tool. Not implemented yet: currently returns the item unchanged.
#[proc_macro_attribute]
pub fn tool(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// Turns every method of an `impl` block into a tool. Not implemented yet: currently returns the item unchanged.
#[proc_macro_attribute]
pub fn tools(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}
