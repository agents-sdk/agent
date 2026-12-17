# RFC 0006: tool arguments

- Start date: 2026-12-17
- Status: draft
- Affects: public API (`#[tool]`, `#[tools]` expansion), what is sent to the model (tool schemas)
- Answers: G1 question 2; friction 3.3

## Summary

Two changes to how `#[tool]` maps parameters to arguments:

1. **A struct as the arguments.** `#[tool(args)]` on the one parameter of a tool makes that parameter's
   type the arguments object, instead of a property of it.
2. **Borrowed parameters.** `&str`, `&[T]` and `&T` parameters are accepted; the macro deserializes an
   owned value and lends it to the call.

## Motivation

- A tool taking `query: Query` takes `{"query": {..}}` today: every argument is one level deeper than
  the type suggests, and applications that already have an arguments struct (shared with an HTTP API,
  say) cannot use it as is. Rig and the AI SDK both take an arguments object whose fields are the
  arguments.
- Tool parameters must be owned. A function that only reads its `String` trips
  `clippy::needless_pass_by_value` (pedantic), and the macro cannot add an `allow` to a function it
  promises to leave untouched (research app, `lookup`).

## Design

```rust
/// Search the notes
#[tool]
async fn search(#[tool(args)] query: Query) -> Vec<String> { .. }   // takes { "text": .., "maxResults": .. }

/// Look up notes about a topic
#[tool]
fn lookup(topic: &str) -> Vec<String> { .. }                       // takes { "topic": .. }
```

- `#[tool(args)]` is allowed on exactly one parameter, and then on no other non-`cx` parameter (a
  compile error otherwise). Its type's `Schema` must be an object; the derive's object schema
  qualifies, and a non-object schema is a compile-time-checked bound (`Schema` gains an associated
  `const OBJECT: bool = false`, true for derived structs). The attribute is removed from the function,
  as parameter doc comments are.
- Borrowed parameters: for `&str` the argument field is `String`, for `&[T]` it is `Vec<T>`, for `&T`
  it is `T`; the call passes `&field`. The schema is the owned type's. Lifetimes other than elided ones
  remain a compile error.
- The default (each parameter a property) does not change.

## Stability impact

Additive for the macro; existing tools expand and are declared exactly as before (tool-declaration
snapshots unchanged). `Schema::OBJECT` is an associated constant with a default.

## Alternatives

- **Infer: a tool with one struct parameter takes it as the arguments.** Shorter, but adding a second
  parameter would silently change the declaration of the first, which breaks every model prompt that
  learned it. Explicit wins.
- **`#[serde(flatten)]`-style merge of several struct parameters.** Rarely needed; can come later.
- **Keep owned-only and document the clippy `allow`.** Costs every user of `clippy::pedantic` a line
  per tool.

## Unresolved questions

- The attribute's name: `#[tool(args)]` vs `#[args]`.
