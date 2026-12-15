# RFC 0002: runtime and communication

- Start date: 2026-12-15
- Status: accepted (baseline)
- Affects: public API (`agent::core`, `agent::ai` streams), runtime semantics, defaults

## Summary

Records the agent runtime and the communication mechanism as of the end of milestone M1 as the
baseline later RFCs change. The normative text is [runtime.md](../docs/design/runtime.md),
[communication.md](../docs/design/communication.md) and [architecture.md](../docs/design/architecture.md).

## Motivation

How a run behaves — when the model is called, when tools run, what an abort returns, in which order
events arrive — is a stability surface with the same weight as signatures: same types, different
behavior, is the hardest break to notice. These decisions predate the RFC process; this RFC makes them
the reference.

## Design

**The loop is a pure state machine.** `step(state, input) -> (state, Vec<Effect>)` with
`Input` (`Start`, `Compacted`, `Model`, `ModelFailed`, `ToolFinished`, `Approval`, `Progress`, `Steer`,
`FollowUp`, `Abort`) and `Effect` (`CallModel`, `Compact`, `AskApproval`, `RunTools`, `Emit`, `Finish`,
`Fail`). Phases: Idle → (Compacting) → Calling → (Approving) → RunningTools → end of turn → Calling or
Done. A thin async shell executes effects; no network, clock, randomness or IDs in the core.

**Runs.**

- A run lasts until the model stops calling tools and nothing is queued; `.max_turns(n)` is only a
  safety net and is off unless set. No framework default for turns, tool concurrency, timeouts or
  budgets (mechanism, not policy).
- Two call shapes: `.await` returns the result (`IntoFuture`); `.stream()` returns events. No value
  is both.
- `Agent::run(history)` is the stateless primitive; `prompt` is a thin layer folding the run's events
  into the stored history, with one active prompt per agent and a steering mailbox
  (`steer`, `follow_up`).
- History changes are events: `Event::Committed`, `Event::Compacted`. History is a fold over them.
  `snapshot()` / `restore` give the conversation as data (snapshot wire v1).
- Failure still has a result: abort, errors and timeouts return partial content, a stop reason and
  usage so far; `Error::partial()`.

**Communication.** Seven channels (C1 provider → ai, C2 ai → caller, C3 core → caller, C4 caller →
core, C5 core ↔ tool, C6 model ↔ middleware, C7 ai ↔ network), one mechanism: an owned,
consumer-driven pipe with five rules:

1. consumer-driven: nothing is spawned, any executor works;
2. one owner, drop = cancel: there is no other cancellation mechanism;
3. ordered, unbounded, in-process: back-pressure comes from not polling;
4. errors are terminal and carry what was received;
5. aborting returns the partial result, folded from what was delivered.

**Runtime neutrality.** The core does not depend on Tokio; the HTTP client is replaceable inside the
crate; `provider` and `ai` compile on `wasm32`. Tokio enters only through optional features
(`tokio` for timers, `reqwest`, `conformance`).

## Stability impact

The transition table, the hook timings, the channel rules and the event order of `Event` are
semantics: changing them is a breaking change even when signatures stay. New inputs, effects, events
and hooks are additions; a new timing is a new hook, never a changed one.

## Alternatives

- **Spawned tasks and channels (`tokio::spawn`, `mpsc`).** Rejected: ties the core to a runtime,
  makes cancellation a protocol instead of a drop, and leaks tasks that outlive their run.
- **Callbacks instead of events** for UI, logging and persistence. Rejected: events are the only
  outward interface (principle 6); callbacks fix timing in signatures and cannot be serialized.
- **A value that is both awaitable and a stream.** Rejected: ambiguous in docs and in errors; two
  explicit shapes instead.
- **Framework defaults for turns and concurrency (50, 8).** Rejected in PR #8: no value every
  application agrees on.
- **Stateful runs only.** Rejected: platforms that store history themselves need `run(history)`;
  `prompt` is built on it, not the other way round.

## Unresolved questions

- `as_tool` sub-agents and `.describe(..)` at registration are designed and deferred to plan 2.2;
  nested events in `Event::ToolResult` may need a variant of their own.
- Whether the unbounded queues need an opt-in bound for very chatty tools (measured in M2 benchmarks).
- The `Faux` scripted model and event assertions (`agent::testing`, plan 2.3).
