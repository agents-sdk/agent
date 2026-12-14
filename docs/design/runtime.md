# Runtime: the agent run lifecycle

How a run proceeds, defined as an explicit state machine. The machine is pure (`core::step`); an async
shell (`core::drive`) feeds it inputs and carries out its effects. Everything a run does is in the
transition table below; the shell decides nothing.

## Vocabulary

| Term | Meaning |
| --- | --- |
| **agent** | an `Agent<M>` handle: configuration (model, system prompt, tools, hooks, limits) plus the conversation history. Clones share the history. |
| **run** | one `agent.prompt(..)`: from the prompt until the model stops asking for tools (and nothing is queued). Read through its `RunStream` (channel C3). |
| **turn** | one model call within a run, plus the tool calls it asks for. |
| **commit** | appending messages to the agent's history. The only way a run changes the agent. |

## Configuration and state

The machine is a value. Its configuration is fixed when the run starts:

| Config | Meaning |
| --- | --- |
| `model` | the model ID requests are built for |
| `system` | the system prompt |
| `tools` | the tool declarations (`ToolSpec`) offered to the model |
| `max_turns` | safety limit (default from the defaults table in `api.md`) |
| `approval` | whether tool calls go through the `approve` hook |

Its state: the history the run sees (the agent's history at start, plus what the run commits), the
current **phase**, the response being received (an accumulator, `ai::accumulate`), the tool calls of
the current turn and their results, queued steering and follow-up messages, turns made, and usage.

## Phases

```
              Start                        Stop with client tool calls
   Idle ───────────────► Calling ──────────────────────────────┬──────────────┐
                           ▲  │ Stop, no tool calls              │ approval?    │ no
                           │  ▼                                  ▼              ▼
                           │ end of turn ◄── all results ── RunningTools ◄── Approving
                           │   │                                                 (all decided)
                           └───┤ continue: tools ran, or steering / follow-up queued
                               ▼
                             Done   (Completed · MaxTurns · Aborted · Failed)
```

## Inputs and effects

```rust
enum Input<M> {
    Start(M),                          // the prompt
    Model(StreamEvent),                // one event of the current model response (normalized, C2)
    ModelFailed(Error),                // the model call failed
    ToolFinished(ToolCallId, ToolResult),
    Approval(ToolCallId, Approval),
    Steer(M),                          // from the mailbox (C4)
    FollowUp(M),                       // from the mailbox (C4)
    Abort,
}

enum Effect<M> {
    CallModel(Request),
    AskApproval(Vec<ToolCall>),        // run the approve hook for each, concurrently
    RunTools(Vec<ToolCall>),           // run each tool, concurrently (limit from the defaults table)
    Commit(Vec<M>),                    // append to the agent's history
    Emit(Event),                       // send on the run's channel (C3)
    Finish(Summary),
    Fail(Error),
}
```

## Transition table

| Phase | Input | Next phase | Effects |
| --- | --- | --- | --- |
| Idle | `Start(m)` | Calling | `Commit([m])`, `CallModel` |
| Calling | `Model(TextDelta)` | Calling | `Emit(Text)` |
| Calling | `Model(ReasoningDelta)` | Calling | `Emit(Thinking)` |
| Calling | `Model(BlockDone` with a tool call`)` | Calling | `Emit(ToolCall)` |
| Calling | `Model(Unknown)` | Calling | `Emit(Raw)` |
| Calling | `Model(Start, Usage, other)` | Calling | — (accumulated) |
| Calling | `Model(Stop)`, aborted or client calls without a `ToolUse` stop | Done | retain the response in the summary, leave history unchanged for this turn |
| Calling | `Model(Stop)`, client tool calls, approval on | Approving | `AskApproval(calls)` |
| Calling | `Model(Stop)`, client tool calls, approval off | RunningTools | `RunTools(calls)` |
| Calling | `Model(Stop)`, no client tool calls | *end of turn* | |
| Calling | `ModelFailed(e)` | Done | `Fail(e)` |
| Approving | `Approval(id, Allow)` | Approving | — |
| Approving | `Approval(id, Deny)` | Approving | `Emit(ToolResult)` (an error result whose text is the application's reason, verbatim) |
| Approving | last decision arrives | RunningTools, or *end of turn* if none allowed | `RunTools(allowed)` |
| RunningTools | `ToolFinished(id, r)` | RunningTools | `Emit(ToolResult)` |
| RunningTools | last result arrives | *end of turn* | |
| Calling, Approving, RunningTools | `Steer(m)` | unchanged | queued |
| Calling, Approving, RunningTools | `FollowUp(m)` | unchanged | queued |
| any but Done | `Abort` | Done | `Finish` (`Aborted`) |
| Done | anything | Done | — |
| any | an input that does not fit the phase (a stale tool result, a decision for an unknown call) | unchanged | — |

**End of turn** (a rule, not a phase):

1. `Commit` the assistant message, followed by one tool message holding this turn's results in the
   order the model asked for them (so history never holds a tool call without its result);
2. `Emit(TurnDone { usage })` with the turn's usage;
3. decide whether to continue: tools ran, or steering is queued, or (no tools) follow-ups are queued;
4. if continuing and `turns == max_turns`: `Finish` (`MaxTurns`);
5. if continuing: `Commit` the queued steering messages (or, when no tools ran, the follow-ups), then
   `CallModel`;
6. otherwise: `Finish` (`Completed`).

`Finish` and `Fail` are always the last effect; after them the machine is Done. The shell sends
`Event::Done(summary)` for `Finish`, an `Err` for `Fail`.

## Rules that follow from the table

- **Steering** is applied before the next model call of the run: after the current turn's tools have
  finished, never in the middle of a response. A steer that arrives during the last turn makes the run
  continue.
- **Follow-ups** are applied only when the run would otherwise complete.
- **History is committed per turn**, assistant message and tool results together. Aborting loses at
  most the turn in progress, whose partial content is still in the `Summary` returned by `abort()`.
- **Concurrency**: one turn's tool calls (and approvals) run concurrently, as futures owned by the run.
  Results are emitted in completion order and committed in request order.
- **Errors defined away**: an unknown tool name or a tool returning `Err` becomes an error
  `ToolResult` the model sees; a denied call likewise. Only a failed model call fails the run.
- **Tool readiness**: only a `ToolUse` stop authorizes processing of completed client calls.
  Non-object arguments become tool errors before approval or execution. A duplicate client call ID
  is a provider-stream error. `Summary::model_stop` preserves the model's reason alongside the run
  outcome.
- **One run per agent at a time.** Starting a run while another is active fails with
  `InvalidRequest`; use `steer` or `follow_up` to talk to the active run. With no active run, `steer`
  and `follow_up` append to the history, so the next run sees them.
- **Abort** is dropping the `RunStream` (channel C3, rule 2). The `Abort` input exists so that the pure
  machine can express it (for the stateless `run` and for tests).

## The shell

The machine above is `core::step` (pure). `core::drive` is the only code that runs it: it feeds inputs
from four sources and carries out effects, deciding nothing itself.

| Source | Becomes | Notes |
| --- | --- | --- |
| the mailbox (C4) | `Steer`, `FollowUp` | polled first, so a busy model stream never starves control |
| the model's `ResponseStream` (C2, normalized) | `Model(event)`, `ModelFailed(err)` | one per `CallModel` |
| tool-call futures | `ToolFinished(id, result)` | all of a turn's calls at once; the framework sets no limit |
| approval futures | `Approval(id, decision)` | without an `approve` hook, every call is allowed |

All of these are owned by the drive future, which is the producer of the run's `RunStream` pipe:
nothing is spawned, and dropping the stream drops every call in flight (`communication.md`, rule 2).

## Agent and Run

`Agent` is a convenience over the run machinery: it keeps the history in memory and allows one active
run. Applications that own their state use the stateless `run(..)` (plan 1.4), the primitive `Agent`
is reduced to; nothing in the lifecycle above depends on `Agent`.

- `Agent::new(model)` keeps `Message`s; `Agent::app(model)` keeps an application type
  `M: AppMessage`, whose `to_llm` decides what reaches the model. Builder methods (`system`, `tool`,
  `max_turns`, `approve`) configure the handle they are called on; clones share the conversation.
- `agent.prompt(m)` returns a `Run`: `.await` gives the `Summary`, `.stream()` the `RunStream`. The
  run claims the agent when `prompt` is called and releases it when its drive future ends or is
  dropped. A `Run` dropped before it was polled never claims anything.
- When a run ends, messages still in its mailbox are appended to the history, exactly as if they had
  been sent with no active run.
- `Tool::call` returns a `Send` future and receives an owned `ToolCx`; `Output` is what the model sees.

## Hook points

`approve` is implemented with the run (it decides the `Approving` phase). The others are defined now
and implemented with the extension points (plan 1.4):

| Hook | When | Concurrency |
| --- | --- | --- |
| `approve` | `AskApproval`: once per client tool call of a turn | concurrent across calls |
| `compact` | before every `CallModel`, on the history to be sent | once, sequential |
| context transform (`AppMessage::to_llm`) | while building each request | — |

## Sub-agents

`agent.as_tool(name, description)` (plan 1.4) wraps a run of another agent as a tool. The sub-run is a
future owned by the parent run's tool call (so dropping the parent cancels it); its events are folded
into the tool's result and, as progress, into the parent's `ToolProgress` events.

## Snapshots

`snapshot()` captures the agent's history and any queued messages; configuration is code, not state.
Its serialized form (snapshot wire v1) is defined in plan 1.6. A run in progress is not captured:
per-turn commits mean the history is always consistent.
