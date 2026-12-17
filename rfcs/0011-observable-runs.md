# RFC 0011: observable runs

- Start date: 2026-12-17
- Status: accepted (plan step 3.9)
- Affects: provider spec (`Meta`, `StreamEvent`, new `TransportInfo`), public API (`Response`, `Event`,
  new `core::ModelCall`), wire format (messages, stream and agent events)
- Prior art: [`docs/review/prior-art.md`](../docs/review/prior-art.md): pi's `durationMs` / `timestamp`
  / `responseModel`; the AI SDK's model-call and tool-execution start/end callbacks and
  `response-metadata`

## Summary

A run reports what an observer needs, as events:

- `Event::ModelCall(ModelCall)` when a model call ends (completed, failed, or dropped): turn,
  requested model, the response's `Meta` (the model that actually answered, response and request
  IDs), the transport's view (HTTP status, headers), usage, stop reason, start time, duration, time to
  first output;
- `Event::ToolStart { id, at }` and `Event::ToolDone { id, duration }` around a tool call's execution;
- `Meta::request_id`, read by the HTTP shell from the header the protocol names (`request-id`,
  `x-request-id`) and added to errors that lack one;
- `StreamEvent::Transport(TransportInfo { status, headers })`, sent by the HTTP shell right after
  `Start`; `Response::transport` keeps it.

## Motivation

Logging, cost tracking and tracing (OpenTelemetry's GenAI conventions) need per-call timing, the
model that answered (aliases resolve to dated models), request IDs for support, and rate-limit
headers. Today none of it reaches the application, and principle 6 says events are the only outward
interface: a tracing hook would be a second one.

## Design

```rust
pub struct Meta { /* existing */ pub request_id: Option<String> }        // persisted with messages

#[non_exhaustive]
pub struct TransportInfo { pub status: u16, pub headers: Vec<(String, String)> }  // names lowercase
pub enum StreamEvent { /* existing */ Transport(TransportInfo) }        // after Start; not persisted

#[non_exhaustive]
pub struct ModelCall {
    pub turn: u32, pub model: ModelId, pub meta: Meta, pub transport: Option<TransportInfo>,
    pub usage: Usage, pub stop: Option<StopReason>,                      // None: failed or dropped
    pub started: SystemTime, pub duration: Duration, pub first_output: Option<Duration>,
}
pub enum Event<M> {
    /* existing */
    ModelCall(ModelCall),
    ToolStart { id: ToolCallId, at: SystemTime },
    ToolDone { id: ToolCallId, duration: Duration },
}
```

- **Clock.** The core stays clock-free: `core::observe` in the shell stamps what passes through it.
  A model call starts when the shell sends it and ends at `Stop`, at its failure, or when the run
  drops it (an interrupt makes the call again; both are reported, with the same turn). A tool call
  starts when its task starts (after approval and scheduling) and ends when the task returns,
  `after_tool` included.
- **Order.** `ModelCall` comes after the call's content events and before the turn's tool runs,
  `Committed` and `TurnDone`; `ToolStart` before that call's `ToolProgress`; `ToolDone` right before
  its `ToolResult`.
- **What is persisted.** `Meta::request_id` is history, like `response_id`. Transport details are not:
  they live in the stream event, `Response::transport` and `ModelCall`, never in a `Message`.
- **Headers.** Every text header, names lowercase; `set-cookie` is never kept. Cassettes record no
  response headers (they can name accounts); replayed calls report the status only. The framework
  parses no vendor's rate-limit headers: which ones matter is the application's.
- **Wire.** `meta.request_id`; stream event `transport` (`status`, `headers` as `[name, value]`
  pairs); agent events `model_call` (`turn`, `model`, `meta`, `usage`, `started_ms`, `duration_ms`,
  optional `transport`, `stop`, `first_output_ms`), `tool_start` (`id`, `at_ms`), `tool_done` (`id`,
  `duration_ms`). Instants are integer milliseconds since the Unix epoch; durations are milliseconds
  with a fraction. Samples in `testdata/wire/v1/{stream_event/transport.json, event/observed.json}`.

## Alternatives

- **Hooks** (`on_model_call_start`, …), as the AI SDK has: a second outward interface, and hooks
  run inside the loop where a slow exporter would slow the run. Events are folded outside it.
- **Timestamps on every event**: most events need none, and the wire format would grow for all of
  them; spans need start and end of calls only.
- **Status and headers in `Meta`**: `Meta` is persisted with every assistant message; transport
  details would bloat histories and snapshots.

## Acceptance

`agent/tests/observe.rs` (order, timing, meta, transport, failures), `tests/steering.rs` (a dropped
call is reported), `examples/apps/spans.rs`: a sketch of an OpenTelemetry subscriber built from the
events alone, tested in `examples/tests/apps.rs`.
