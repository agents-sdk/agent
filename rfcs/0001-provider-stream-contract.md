# RFC 0001: Provider stream contract

- Start date: 2026-12-14
- Status: prototype, for G1 review
- Affects: public API, provider spec, run semantics

## Summary

`Provider::stream` accepts a portable model request and emits provider events. The SDK owns the
normalization at model and middleware consumption boundaries. The provider trait stays implementable
without depending on the agent loop, HTTP client, macros, or configuration registry.

## Design

- A provider emits at most one initial `Start` and one terminal item: `Stop` for a response or
  `Err` for a failure. It can omit block closures that the SDK can derive. EOF before a terminal
  item is a provider error. An initial failure can appear without `Start`.
- Events for different block indices may interleave. An index identifies one block and cannot be
  reused. Each block preserves its own delta order. The final message orders blocks by index.
  Explicit `BlockDone` is authoritative, including fields absent from deltas. The SDK supplies a
  missing `Start` and closes unfinished blocks before `Stop`. Structural violations surface as
  terminal errors rather than silently discarding data.
- Usage items are cumulative snapshots. Total input (including cache) and output may stay the same
  or increase. The cache breakdown may be revised. A decreasing total is a provider error.
- Failure and successful completion are distinct terminal items. Failure carries delivered partial
  content and reported usage when available. Cancellation by dropping a stream releases its
  producer. Explicit model-stream abort returns the delivered prefix synchronously. An already
  delivered `Stop` keeps its reason. Abort does not publish another event.
- A client tool may execute only after the model stops for tool use, the SDK has produced a complete
  call, and the arguments are a JSON object. The argument text of an invalid call is preserved.
  The agent returns a tool error to the model without invoking application code. Duplicate client
  IDs in one response are ambiguous and fail the model call before the agent schedules its tools.
- `Model::stream(request)` exposes the normalized call directly for gateways and other runtimes.
  The model handle supplies the request's model ID.

## Stability impact

The early prototype's contiguous-block convention is replaced by per-index ordering. A block
without explicit closure can now close at the response boundary. Captures of normalized event order
change accordingly. Wire v1 message shapes stay compatible. `Model::stream` and error usage
accessors extend the Rust API. The structural contract must pass downstream and transport-backed
tests before the protocol version is frozen.

## Alternatives

Serializing blocks would require holding later deltas behind earlier blocks whose end may be known
only at response completion. Requiring each provider to build a complete normalized response would
replicate SDK logic in external implementations. Per-index ordering keeps independent blocks
streamable and lets the SDK fill in common bookkeeping.

## Unresolved questions

The G1 review also needs an application-owned run example, a decision on the run-control contract,
and evidence for which optional capabilities need a portable negotiation mechanism.
