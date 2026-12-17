# RFC 0007: tool failures and results

- Start date: 2026-12-17
- Status: accepted, amended (plan 3.5)
- Affects: provider spec (`ErrorKind`, `ToolResult`)
- Answers: G1 question 3; friction X.1, X.3

## Summary

- Add `ErrorKind::Tool`: the error a tool function returned.
- Add `ToolResult::text(&self) -> String`: the result's text parts joined, as `Message::text()`.

## Motivation

- A tool's own failure has no kind; the macros wrap it as `ErrorKind::Provider`, which names the wrong
  party. Observability that groups errors by kind would count a tool bug as a vendor outage. The model
  sees only the message either way.
- Every test of the reference apps read a tool result's text through `format!("{:?}", content)`.

## Design

```rust
#[non_exhaustive]
pub enum ErrorKind { /* … */ Tool }            // "a tool returned this error; the model saw it"

impl ToolResult {
    /// The text parts of the result, joined; media and unknown parts are left out.
    pub fn text(&self) -> String;
}
```

- `__private::fail` (the macros) and `tool::from_fn` wrap a non-`agent::Error` failure as
  `ErrorKind::Tool`. An `agent::Error` a tool returns keeps its own kind (a tool that called a model
  and got `RateLimited` reports that).
- `ErrorKind::Tool` never ends a run: tool errors already go back to the model as results.
- Wire: `Error` is not serialized; the run events carry the message in the tool result. No wire change.

## Stability impact

Two additions to the provider spec (RFC 0001: additions only, each through an RFC). `ErrorKind` is
`#[non_exhaustive]`, so matching code keeps compiling.

## Alternatives

- **Keep `Provider`.** Misleading for observability.
- **`ErrorKind::Other`.** Says less than `Tool` and invites misuse.
- **`ToolResult::text()` returning `Option<&str>` for a single text part.** Results often have several;
  joining matches `Message::text()`.

## Unresolved questions

- None known.

## Amendment (plan 3.5)

Implemented with two changes. The text helper is `ToolResult::content_text()`: `ToolResult::text` is
already the constructor `ToolResult::text(call_id, text)`. And plan 3.5 adds
`ToolResult::details: Option<Json>` (data for the application, never sent to a model) and
`Output::error(..)` / `Output::with_details(..)`, so a failure can keep its details.
