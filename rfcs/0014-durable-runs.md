# RFC 0014: durable runs (journal and resume)

- Start date: 2026-12-18
- Status: accepted (plan 4.1: journal, checkpoints; plan 4.2: resume)
- Affects: public API (new `Hooks::journal`, `core::Entry`, `core::Checkpoint`, `Agent::resume`,
  `ToolCx::attempt`, `Event::Resumed`; `Tool::replay` is now read by `resume`), wire format
  (journal entries, checkpoints, the `resumed` event; wire v1)
- Prior art: pi `packages/durable` (intent committed before `execute()`, `replay: never | safe`,
  `interrupted` result, restart limit); LangGraph checkpointers (resume at task boundaries, in-flight
  tasks run again); AI SDK `WorkflowAgent` (`'use step'` tools retried as workflow steps); Temporal
  activities (at-least-once, idempotency enforced by the called service)

## Summary

The framework gets the mechanism a durable executor needs, and nothing more:

- **`Hooks::journal(entry)`**: an awaited hook the run calls at every durable boundary, so a call's
  intent is recorded before its code runs and its result before the run takes it;
- **`Checkpoint<M>`**: what a run needs to continue, a pure fold over journal entries;
- **`agent.resume(checkpoint)?`**: continues a run from a checkpoint. Finished calls are not run
  again; a call that started and did not finish runs again only if its tool is `Replay::Safe`; any
  other such call must be settled by the application first, or `resume` returns an error;
- **`ToolCx::attempt()`**: 1 on a call's first run, one more on each run after a resume.

Storage, leases, fencing, restart limits and the text of an "interrupted" result are policy. They
live in a durable crate outside this repository (AGENTS.md: resumable runs are out of scope). A
reference executor lives in `examples/`.

## Motivation

Per-turn commits (`Event::Committed`, `snapshot()`) already make the history durable at turn
boundaries. A crash inside a turn loses more than the model call: the turn's finished tool results
are gone, and running `run(history)` again asks the model again and runs every tool of the turn
again. For a tool that sent an email or charged a card, that is a second email or a second charge.

Every framework with durable execution closes this gap the same way (prior art above):

1. record a call's intent before it runs and its result before the loop continues;
2. on resume, keep finished results, run again only what is safe to run again, and hand the rest to
   the application;
3. promise at-least-once, never exactly-once: the in-doubt window between a side effect and its
   record cannot be closed by the framework, only by the system the effect lands in.

None of it can be built outside the core today. `Middleware` sees model calls only; events are not
awaited, so they cannot be written ahead of a tool's code; the `after_tool` hook can record results
but nothing records intent; and no entry point starts a run inside a turn.

## Design

```rust
/// One durable boundary of a run, in the order the run reaches them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Entry<M = Message> {
    /// Messages committed to the history (as `Event::Committed`), with the run's turn count and
    /// usage at that point (a turn's usage is counted before its commit).
    Committed { messages: Vec<M>, turn: u32, usage: Usage },
    /// The history replaced by `compact` (as `Event::Compacted`).
    Compacted(Vec<M>),
    /// A response that asked for client tools, after `repair` and approval, before any tool of the
    /// turn runs: the assistant message, every client call of the turn (as repaired and rewritten;
    /// denied calls' `Finished` follow), the usage so far. Only for turns where a call runs.
    Response { turn: u32, message: Message, calls: Vec<ToolCall>, usage: Usage },
    /// A call's code is about to run.
    Started { id: ToolCallId, attempt: u32 },
    /// A call's result, after `after_tool`, before the run takes it (denied calls included), and
    /// whether the tool asked to end the run.
    Finished { result: ToolResult, terminate: bool },
}

pub trait Hooks<M: AppMessage = Message> {
    /* existing */
    fn journal(&self, entry: Entry<M>) -> impl Future<Output = Result<(), Error>> + Send {
        async { Ok(()) }
    }
}

/// What a run needs to continue: the history and the open turn, if any. Pure.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Checkpoint<M = Message> { /* private */ }

impl<M: AppMessage> Checkpoint<M> {
    pub fn new(history: Vec<M>) -> Self;
    pub fn apply(self, entry: Entry<M>) -> Self;               // the fold
    pub fn history(&self) -> &[M];
    pub fn in_doubt(&self) -> Vec<(&ToolCall, u32)>;           // started, not finished; attempts
    pub fn settle(self, result: ToolResult) -> Self;           // the application's result for a call
}

impl<M: AppMessage> Agent<M> {
    pub fn resume(&self, checkpoint: Checkpoint<M>) -> Result<Run<M>, Error>;
}

impl ToolCx { pub fn attempt(&self) -> u32; }
```

### When `journal` is called

A new timing, so a new hook (AGENTS.md). The shell awaits it; the run does not go past the boundary
until every layer has returned.

| Entry | When | Concurrency |
| --- | --- | --- |
| `Committed`, `Compacted` | right before the event of the same name | sequential |
| `Response` | after the response ends, `repair` and approval, before the turn's first `Started` | once per turn with client calls |
| `Started` | in the tool task, after `ToolStart`, before the tool's code | concurrent across calls |
| `Finished` | in the tool task, after `after_tool`, before the result reaches the core; for denied calls, right after `Response` | concurrent across calls |

Layers run in order; the first `Err` ends the chain. An `Err` on `Started` means the call does not
run: its result is an error result carrying the error's message (the hook's text, not the
framework's), and `Finished` is journaled for it. An `Err` on any other entry fails the run with that
error and the partial content (principle 4).

A turn whose calls are all denied, or cut off by the output limit, has no `Response`: its
`Committed` holds everything. A run aborted mid-turn leaves its turn open in the journal; the
executor knows from the outcome that it was aborted and does not resume it.

The journal holds no tokens and no stream deltas: a model call cut off by a crash is made again on
resume. Its usage is unknown and not counted.

### Checkpoints

`Checkpoint` is a fold (functional rules: state is a fold over events): `Committed` appends,
`Compacted` replaces, `Response` opens a turn, `Started` / `Finished` update its calls, and the
`Committed` that closes the turn closes it. A store needs only to append entries and fold them on
resume, or to keep the folded value. Folding any prefix of a run's entries gives a checkpoint
`resume` accepts (the crash property tested in step 4.2).

Configuration and the run context are code, not state, as for `Snapshot`. Steering and follow-ups
that were queued and not taken are not journaled: their senders' `Steering` futures die with the
process, and the senders send again.

### Resume

`agent.resume(checkpoint)` is the stateless `run` started inside the open turn, or `run(history)`
when no turn is open. It checks the checkpoint synchronously, so a bad checkpoint fails at startup,
never at request time:

| Call in the open turn | On resume |
| --- | --- |
| finished, or settled | its result is kept; not run |
| in the turn's calls, never started | runs as usual (scheduling, `exclusive`, `tool_concurrency`) |
| started, not finished, tool is `Replay::Safe` | runs again; `cx.attempt()` is one more than the journaled attempt |
| started, not finished, tool is `Replay::Never` or the agent has no such tool | `resume` returns `ErrorKind::InvalidRequest` naming the call, unless settled |

A call that never started and names a tool the agent does not have runs as in any run: it gets the
unknown-tool result. (The draft refused it; but the model may have called a tool that never existed,
and the uninterrupted run would have answered it the same way.)

The resumed run's first event is `Event::Resumed { turns, usage }`: the turns finished and the usage
counted before the crash, which the summary includes. Then come the open turn's `ToolCall` events,
each followed by its `ToolResult` if it has one, so the stream a new subscriber sees keeps the run
event rules. The resumed turn's `TurnDone` reports no usage; it was counted before the crash.

Then the turn ends as any turn does: `Committed`, `TurnDone`, `finish_turn`, the next model call. The
turn counter and usage continue from the checkpoint, so `max_turns` and the summary count the whole
run.

`settle` is where every recovery policy goes, outside the core: pi's `interrupted` error result, a
restart limit (settle a `Safe` call after n attempts instead of running it again), a reconciliation
query that finds the effect happened and settles with what it returned.

### Idempotency

The framework does not deduplicate. It keeps the inputs for the application to do it with: the
call's ID is stable across attempts (it is journaled with the `Response`), and the executor knows the
run's identity, which it can put in the run context. A tool builds its idempotency key from both and
passes it to the system it calls (an `Idempotency-Key` header, a unique constraint), and it reads
`cx.attempt()` to look before acting on a later attempt.

## Stability impact

- Additive Rust API: a defaulted `Hooks` method, two new types, one `Agent` method, one `ToolCx`
  method. `Entry` and `Checkpoint` are `#[non_exhaustive]`, `Clone + Debug + Send + Sync + 'static`.
- Wire format: journal entries and checkpoints get wire v1 (`{"v": 1, ..}`) when `M` is
  serializable, with fixtures in `agent/testdata/wire/v1/`. A journal written by one version is read
  by every later one; that makes the entry set as sticky as the event set.
- Semantics: `Tool::replay` changes from "the run never reads it" to "`resume` reads it". Nothing
  changes for a run that is never resumed. `journal` adds no latency when no layer implements it.
- No defaults are added: no attempt limit, no text, no storage.

## Alternatives

- **An effect executor extension point** (the executor runs `CallModel` / `RunTools` itself). More
  powerful, but it exposes `Effect`, a private type that changes with every hook, and lets an executor
  break the run's ordering rules. Every competitor's durable layer needs only "before a call runs" and
  "after it ran"; a hook gives that without opening the state machine.
- **Journal the whole `Input` sequence** (event sourcing, architecture.md). Exact replay, but the
  journal grows with every token, and replaying needs every hook to give the same answers again.
  Recording at tool boundaries gives the same guarantee for side effects at a tiny fraction of the
  writes.
- **Fold events instead of a hook.** Events are not awaited and arrive after the fact: they cannot
  record intent before a tool's code runs. A subscriber that persists `Committed` keeps turn-level
  durability, as today.
- **Retry by default, Temporal-style.** Wrong for tools that send or pay. `Replay::Never` stays the
  default, and an unsettled in-doubt call stops `resume` instead of guessing.
- **A text the framework writes for interrupted calls.** That puts framework text in what the model
  sees (principle 7). `settle` lets the executor write it.
- **`Replay::Keyed` / `Reconcile` variants.** For the core they behave like `Safe` and `Never`; the
  difference is a policy the executor applies with `settle`. They can be added later (the enum is
  non-exhaustive) if executors converge on them.

## Unresolved questions

- **Suspend at approval** (pi's parked calls, AI SDK `needsApproval` in workflows, LangGraph
  `interrupt`, OpenAI Agents `RunState` interruptions): ending a run while it waits for a decision and
  resuming with the decision. It uses the same checkpoint; it needs its own RFC (plan step 4.3).
- **Sub-agents.** A sub-agent call is one tool call (`Replay::Never` unless marked). Journaling the
  sub-run so that resuming the parent resumes the child, as pi does, waits for RFC 0008.
