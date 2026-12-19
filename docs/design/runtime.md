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
| `approval` | which tool calls go through the `approve` hook: none, all, or the calls of tools marked `needs_approval` whose rule holds (then, without a hook, they are denied) |
| `repairing` | whether the `repair` hook sees calls that cannot run as written |
| `exclusive` | the tools whose calls run alone (`Tool::exclusive`, `#[tool(exclusive)]`) |
| `tool_concurrency` | the most calls running at once; none unless the application sets `.tool_concurrency(n)` |
| `preparing` | whether the `compact` and `prepare` hooks run before every model call |
| `deciding` | whether the `finish_turn` hook decides after every turn |

Its state: the history the run sees (the agent's history at start, plus what the run commits), the
current **phase**, the response being received (an accumulator, `ai::accumulate`), the tool calls of
the current turn, their results and which of them asked to end the run, queued steering and follow-up
messages, turns made, and usage.

## Phases

```
              Start                        Stop with client tool calls
   Idle ──► (Preparing)  ──► Calling ─────────────────────────┬──────────────┐
                           ▲  │ Stop, no tool calls              │ approval?    │ no
                           │  ▼                                  ▼              ▼
                           │ end of turn ◄── all results ── RunningTools ◄── Approving
                           │   │                                                 (all decided)
                           │   ▼ finish_turn hook?
                           │ (Deciding)
                           └───┤ continue: the hook said so, or tools ran, or steering / follow-up queued
                               ▼
                             Done   (Completed · Stopped · Terminated · MaxTurns · Aborted · Failed)
```

## Inputs and effects

```rust
enum Input<M> {
    Start(Vec<M>),                     // messages to commit first: the prompt, or none (stateless run)
    Prepared(Option<Prepared<M>>),     // compact + prepare: changes to the next call, if any
    Model(StreamEvent),                // one event of the current model response (normalized, C2)
    ModelFailed(Error),                // the model call failed
    ToolFinished(ToolCallId, ToolDone),  // the result, and whether the tool asked to end the run
    Decided(Option<Decision<M>>),        // the finish_turn hook's answer
    Repaired(ToolCallId, Option<ToolCall>), // the repair hook's answer for one call
    Approval(ToolCallId, Approval),
    Progress(ToolCallId, Json),        // from a running tool's ToolCx (C5)
    Failed(Error),                     // a hook the run cannot go on without failed (journal)
    Resume(Option<Resumed>),           // Agent::resume: the checkpoint's open turn, if any
    Steer(M),                          // from the mailbox (C4)
    FollowUp(M),                       // from the mailbox (C4)
    Abort,
}

enum Effect<M> {
    CallModel(Request, Option<Model>), // to this model instead of the agent's, when prepare chose one
    Prepare(Upcoming<M>),              // run compact, then prepare, on the upcoming call
    Repair(Vec<(ToolCall, String)>),   // run the repair hook for each, with what is wrong with it
    AskApproval(Vec<ToolCall>),        // run the approve hook for each, concurrently
    RunTools(Vec<ToolCall>),           // run each tool, concurrently, no limit
    FinishTurn(Turn),                  // run the finish_turn hook on the finished turn
    Emit(Event<M>),                    // send on the run's channel (C3); history changes are
                                       // Event::Committed and Event::Compacted
    Journal(Entry<M>),                 // run the journal hook and wait; only with a journal hook
    Finish(Summary),
    Fail(Error),
}
```

## Transition table

| Phase | Input | Next phase | Effects |
| --- | --- | --- | --- |
| Idle | `Start(ms)` | Preparing, or Calling without `compact` / `prepare` | `Emit(Committed(ms))` unless empty, then `Prepare(upcoming)` or *call* |
| Preparing | `Prepared(p)` | Calling | *call* with `p` |
| Idle (counters from the checkpoint) | `Resume(None)` | as after `Start` | `Emit(Resumed { turns, usage })`, then `Prepare(upcoming)` or *call* |
| Idle (counters from the checkpoint) | `Resume(Some(open))` | RunningTools, or *end of turn* if every call has a result | `Emit(Resumed { turns − 1, usage })`; `Emit(ToolCall)` for each call of the turn, each followed by `Emit(ToolResult)` if it has a result; the others queued with their attempts; *schedule* |

*call* with changes `p`: if `p` replaces the history and the new history keeps the rule (every client
call answered before the next assistant message, every result answering an earlier call), history =
it and `Emit(Compacted)`; if it breaks the rule, `Emit(Warning)` with the mechanism message
`REFUSED_HISTORY` and the history stays. Then build the request from the history, the agent's system
prompt and tools, and `p`'s system prompt, tool subset, reasoning, tool choice and provider options
(this call only; unknown tool names: `Emit(Warning)`), `Emit(TurnStart { turn, model })`, and
`CallModel(request, p.model)`.
| Calling | `Model(TextDelta)` | Calling | `Emit(Text)` |
| Calling | `Model(ReasoningDelta)` | Calling | `Emit(Thinking)` |
| Calling | `Model(BlockDone` with a tool call`)` | Calling | `Emit(ToolCall)` |
| Calling | `Model(Unknown)` | Calling | `Emit(Raw)` |
| Calling | `Model(Start, Usage, other)` | Calling | — (accumulated) |
| Calling | `Model(Stop { MaxTokens })`, client tool calls | *end of turn* | `Emit(ToolResult)` for each call: an error result with the truncation message, none runs |
| Calling | `Model(Stop)`, client tool calls, a `repair` hook, and some call names no tool or has arguments that are not an object | Repairing | `Repair(those calls, problem)` |
| Repairing | `Repaired(id, c)` | Repairing until all answered, then *dispatch* | `c` (ID kept) replaces the call in the turn and its message |
| Calling | `Model(Stop)`, client tool calls, approval on | Approving | `AskApproval(calls)` (see *dispatch*) |
| Calling | `Model(Stop)`, client tool calls, approval off | RunningTools | *schedule* |
| Calling | `Model(ToolCallDelta)` of a call that started | Calling | `Emit(ToolInput { id, delta })` |
| Calling | `Model(Stop)`, no client tool calls | *end of turn* | |
| Calling | `ModelFailed(e)` | Done | `Fail(e)` |
| Approving | `Approval(id, Allow)` | Approving | — |
| Approving | `Approval(id, Deny)` | Approving | `Emit(ToolResult)` (an error result whose text is the application's reason, verbatim) |
| Approving | `Approval(id, Suspend)` | Approving | — (the call waits for a decision outside the run) |
| Approving | last decision arrives | RunningTools; *end of turn* if none allowed and none suspended; *suspend* if none allowed and some suspended | the allowed calls are queued; *schedule* |
| RunningTools | last result arrives, some calls suspended | Done | *suspend* |
| RunningTools | `ToolFinished(id, r)` | RunningTools | `Emit(ToolResult)`; remember whether `r` asked to end the run; *schedule* |
| RunningTools | `Progress(id, data)` of a call still running | RunningTools | `Emit(ToolProgress)` |
| RunningTools | last result arrives | *end of turn* | |
| Deciding | `Decided(d)` | see *end of turn*, step 4 | |
| Preparing, Calling, Repairing, Approving, RunningTools, Deciding | `Steer(m)` | unchanged | queued |
| Preparing, Calling, Repairing, Approving, RunningTools, Deciding | `FollowUp(m)` | unchanged | queued |
| any but Done | `Abort` | Done | `Finish` (`Aborted`) |
| any but Done | `Failed(e)` | Done | `Fail(e)` |
| Done | anything | Done | — |
| any | an input that does not fit the phase (a stale tool result, a decision for an unknown call) | unchanged | — |

**End of turn** (a rule, not a phase):

1. `Emit(Committed)` the assistant message, followed by one tool message holding this turn's results
   in the order the model asked for them (so history never holds a tool call without its result);
2. `Emit(TurnDone { usage })` with the turn's usage;
3. with a `finish_turn` hook: `FinishTurn(turn)` and wait in Deciding for its answer; without one, the
   answer is `None`;
4. decide whether to continue:
   - `Some(Stop)`: `Finish` (`Stopped`);
   - `Some(Continue(ms))`: continue, committing `ms` first;
   - `None`, and the turn had client tool calls that **all** asked to end the run: `Finish`
     (`Terminated`). A denied, unknown, failed or truncated call never asks, so one tool cannot cut off
     its siblings;
   - `None` otherwise: continue if tools ran, or steering is queued, or (no tools) follow-ups are
     queued; else `Finish` (`Completed`);
5. if continuing and `turns == max_turns`: `Finish` (`MaxTurns`);
6. if continuing: `Emit(Committed)` the `Continue` messages and the queued steering messages, in that
   order (or, when no tools ran and there are none, the follow-ups), then `Prepare` or *call* as
   after `Start`.

`Finish` and `Fail` are always the last effect; after them the machine is Done. For `Finish` the
shell closes the mailbox, emits what was still queued in it as one more `Committed` (so a message sent
at the moment the run finished is neither lost nor half-applied), then sends `Event::Done(summary)`.
For `Fail` it sends an `Err`.

**Journaling.** With a `journal` hook, every `Emit(Committed(ms))` is preceded by
`Journal(Committed { ms, turn, usage })` (the turn's usage counted first) and every
`Emit(Compacted(h))` by `Journal(Compacted(h))`. When the last decision lets at least one call run,
`Journal(Response { turn, message, calls, usage })` (every client call of the turn, as repaired and
rewritten) comes before *schedule*, followed by `Journal(Finished(r))` for each denied call. The tool
task journals `Started` before the tool's code and `Finished` after `after_tool`; a failed `Finished`
comes back as `Failed(e)`. The shell runs `Journal` to completion before the next effect; an error
fails the run. The commit of what was left in the mailbox at `Finish` is journaled by the shell, with
the summary's turn and usage. Folding the entries (`Checkpoint::apply`) gives the history the events
give, plus the open turn (RFC 0014).

**Suspend** (RFC 0015, a rule, not a phase): `Emit(TurnDone { usage })` with the turn's usage,
`Emit(Suspended(checkpoint))` with the history, counters and the open turn (its results, its
waiting calls), then `Finish` (`Suspended`). The turn is not committed, `finish_turn` is not called,
and queued messages are reported `NotDelivered { Suspended }` instead of committed. With a journal,
`Journal(Suspended { calls })` follows the turn's `Response`. `Checkpoint::decide` applies a decision
outside the run; `resume` refuses a checkpoint with an undecided call, and a resumed run with a
journal records its open turn again (`Response`, a `Finished` per kept result) before anything runs,
so decisions and settlements made outside the run are in the journal.

**Resume.** `Agent::resume(checkpoint)` checks the open turn synchronously (pure,
`core::resume`): a finished or settled call keeps its result; a call never started runs as attempt
1; a call started and not finished runs again as the next attempt if its tool is `Replay::Safe`;
any other such call makes `resume` return `InvalidRequest` naming it. The resumed turn has no model
call: its decisions were made and its `Response` journaled before the crash. It ends as any turn
does; its `TurnDone` reports no usage, counted before the crash. `RunTools` carries each call's
attempt, which reaches the tool as `ToolCx::attempt` and the journal as `Started { attempt }`.

**The history is a fold over the events**: the history a run was given, with every `Committed`
appended and every `Compacted` replacing it. Persistence, `Agent`'s in-memory history and tests all
read it this way.

## Rules that follow from the table

- **Steering** is applied before the next model call of the run: after the current turn's tools have
  finished, never in the middle of a response. A steer that arrives during the last turn makes the run
  continue.
- **Follow-ups** are applied only when the run would otherwise complete.
- **Interrupt** is a steer that may also restart the call in flight. In *Calling* with no content
  started yet (no text, reasoning or tool-call block), the call is dropped, the message committed, and
  the call prepared and made again as the same turn (`TurnStart` with the same number again). During
  *Preparing*, the hooks' answer is discarded and the call prepared again with the message. In every
  other phase (output started, tools, approval, repair, `finish_turn`) it is an ordinary steer:
  running tools and hooks are never interrupted. Usage the dropped call already reported (often its
  input tokens) still counts, so the run's usage is never under-reported.
- **Every queued message gets an outcome** (`Delivery`), reported where it happens:
  `Delivered { turn }` when it is committed before model call `turn`; `Appended` when no prompt was
  running or the run ended (completed, stopped, terminated, at its turn limit) with it still queued,
  in which case it is committed after the last turn, as for an idle agent; `NotDelivered { Aborted }`
  when the run is dropped first, `NotDelivered { Failed }` when it fails first. The core knows each
  message by a ticket the shell gives it (`Effect::Report(tickets, delivery)`); the channel back to the
  sender stays in the shell.
- **History is committed per turn**, assistant message and tool results together. Aborting loses at
  most the turn in progress, whose partial content is still in the `Summary` returned by `abort()`.
- **Concurrency**: one turn's tool calls (and approvals) run concurrently, as futures owned by the run.
  Results are emitted in completion order and committed in request order.
- ***dispatch***: with marked tools, a call whose tool is not marked, or whose rule does not hold,
  is allowed without asking; one that needs approval on an agent without an `approve` hook gets an
  error result with the mechanism message `APPROVAL_REQUIRED`. The rest go to `AskApproval`; once
  every call is decided, the allowed ones run. A `Rewrite(args)` decision runs the call with `args`
  and replaces them in the turn's message, so the history records what ran.
- ***schedule***: start queued calls in the model's order with one `RunTools` for those that may
  start now: none while an exclusive call runs; an exclusive call only when nothing runs; never
  more than `tool_concurrency`. A call that cannot start holds back the ones after it, so calls start
  in order. Without exclusive tools or a limit, every allowed call starts at once, as before.
- **Per call, in order**: repair → approve → run → `after_tool`. A repaired or rewritten call keeps
  its ID; `Event::ToolCall` was already sent with the model's version, and `Committed` carries the
  one that ran.
- **A response cut off by the output limit runs none of its tool calls.** Their arguments may be
  truncated JSON that still parses; each gets an error result with the documented mechanism message
  (`TRUNCATED_CALL`), so the model sees why, and the run continues.
- **Stopping is the application's decision.** The loop's own rule (go on while tools ran) is the
  default; `finish_turn` and `Output::terminate` change it per turn, and the `Summary` says which
  ended the run. The framework sets no turn count.
- **Errors defined away**: an unknown tool name or a tool returning `Err` becomes an error
  `ToolResult` the model sees; a denied call likewise. Only a failed model call fails the run.
- **One prompt per agent at a time.** `prompt` while another prompt is active fails with
  `InvalidRequest`; use `steer`, `interrupt` or `follow_up` to talk to the active one. With no
  active prompt they append to the history (`Delivery::Appended`), so the next run sees them. Stateless runs
  (`Agent::run`) take no part in this rule.
- **Abort** is dropping the `RunStream` (channel C3, rule 2). The `Abort` input exists so that the pure
  machine can express it in tests. Messages still queued in an aborted run are dropped with it, and
their senders learn it (`NotDelivered { Aborted }`).

## Run events

What every run emits keeps these rules; `testing::Transcript::assert_valid` checks them, and each
can fail (`testing::rules` tests a run broken in each way):

| Rule | Requires |
| --- | --- |
| `run.done` | exactly one `Done`, the last event; none when the run fails (the stream ends with `Err`) |
| `run.calls` | a client tool call is made once |
| `run.results` | each `ToolResult` answers a call made before it, once; a `Completed` or `MaxTurns` run answers every call (an aborted one may not) |
| `run.progress` | `ToolProgress` only for a call that is running: made, not yet answered |
| `run.turns` | one `TurnDone` per turn the summary counts, less the `turns` of a `Resumed` (counted before the crash) |

Progress a tool reports is delivered before its result even when the tool reports and returns within
one poll: the shell holds the finished call back until the progress it sent on the way is out.

### Observed events

`ModelCall`, `ToolStart` and `ToolDone` (RFC 0011) are sent by the shell (`core::observe`), which
keeps the only clock; the core never sees them. A model call is reported when it ends: at `Stop`
(after its content events, before the turn's tools, `Committed` and `TurnDone`), at its failure, or
when the run drops it (an interrupt reports the dropped call and the new one with the same turn).
`ToolStart` comes when the call's task starts, after approval and scheduling; `ToolDone` right before
its `ToolResult`. Together they carry what a tracing subscriber needs (`examples/apps/spans.rs`);
there is no tracing hook.

## The shell

The machine above is `core::step` (pure). `core::drive` is the only code that runs it: it feeds inputs
from five sources and carries out effects, deciding nothing itself.

| Source | Becomes | Notes |
| --- | --- | --- |
| the mailbox (C4) | `Steer`, `FollowUp` | polled first, so a busy model stream never starves control |
| the model's `ResponseStream` (C2, normalized) | `Model(event)`, `ModelFailed(err)` | one per `CallModel` |
| tool progress (C5) | `Progress(id, data)` | |
| tool-call futures | `ToolFinished(id, result)` | all of a turn's calls at once; the framework sets no limit |
| hook futures | `Approval(id, decision)`, `Prepared(changes)`, `Decided(decision)` | asked for only when the agent has the hook |

All of these are owned by the drive future, which is the producer of the run's `RunStream` pipe:
nothing is spawned, and dropping the stream drops every call in flight (`communication.md`, rule 2).

## Agent and Run

The stateless run is the primitive; `Agent` is a thin layer over it
([extension-points.md](extension-points.md#events-commits-and-the-stateless-run)).

- `Agent::new(model)` keeps `Message`s; `Agent::app(model)` keeps an application type
  `M: AppMessage`, whose `to_llm` decides what reaches the model. Builder methods (`system`, `tool`,
  `tools`, `max_turns`, `hooks`, `approve`, `compact`, `prepare`, `finish_turn`) configure the handle they are called on;
  clones share the conversation.
- `agent.run(history)` runs the configuration on a history the application owns. It reads and writes
  nothing of the agent's, and the application stores what the `Committed` and `Compacted` events say.
- `agent.prompt(m)` is `run(stored + m)` whose events are also folded into the stored history, the
  same way an application would fold them, plus the one-prompt rule and the steering mailbox. The
  prompt claims the agent when `prompt` is called and releases it when its stream ends or is
  dropped. A `Run` dropped before it was polled never claims anything.
- `.await` on a `Run` gives the `Summary`; `.stream()` gives the `RunStream`.

## Run context

A `RunContext` holds values keyed by type: what a run works *for* (the signed-in user, a tenant, a
transaction, a database pool), which the shared `Agent` cannot hold because one agent serves many
requests at once. `Agent::context(v)` adds a value to every run; `Run::context(v)` adds one to this
run and replaces a value of the same type. The run takes its context when it is first polled.

- Tools read it through `ToolCx::context()`; `approve`, `repair` and `after_tool` receive it as an
  argument; `Turn` and `Upcoming` carry it, so `finish_turn` and `prepare` see it too. `compact` does
  not: it works on history alone.
- `get::<T>()` is `Option<&T>`; `require::<T>()` is an error of kind `Tool`, so a tool that `?`s a
  missing value returns an error result the model sees, never a panic.
- A sub-agent's run inherits the calling run's context, over the sub-agent's own.
- The context is mechanism data for the application. It is never sent to the model, never in an
  event, never in the wire format or a snapshot; a restored run gets its context again from the
  application. Its `Debug` shows type names only.
- Keyed by type, not a type parameter: `Agent` keeps one type parameter (`M`), and tools written
  for one application's context compose with tools written for another's.

## Hook points

Every hook is a method of `Hooks` with a default; each also has a closure shortcut on `Agent`. Timing is contract ([extension-points.md](extension-points.md#hooks)).

| Hook | When | Concurrency |
| --- | --- | --- |
| `repair` | `Repair`: once per call that names no tool or whose arguments are not an object, after the response ends, before approval | concurrent across calls |
| `approve` | `AskApproval`: once per client tool call of a turn that needs approval (every call, or with marked tools only theirs), before any tool of it runs; `Allow`, `Deny`, or `Rewrite(args)` | concurrent across calls |
| `after_tool` | inside the tool task: once per call that ran or failed, right after it, before its `ToolResult` event | concurrent across calls |
| `compact` | `Prepare`: before every model call, on the history that call would be built from | once, sequential |
| `prepare` | `Prepare`: after `compact`, on the upcoming call with the history `compact` returned | once, sequential |
| `finish_turn` | `FinishTurn`: after every turn's `TurnDone`, before queued messages are taken | once per turn, sequential |
| `journal` | `Journal`: before every `Committed` / `Compacted` event and before a turn's first call starts; inside the tool task before the tool's code (`Started`) and after `after_tool` (`Finished`) | sequential for run-level entries; concurrent across calls for `Started` / `Finished` |
| context transform (`AppMessage::to_llm`) | while building each request | — |

### Layers

An agent's hooks are layers, run in the order they were added: `.hooks(h)` adds a layer with every
method, each closure (`.approve(f)`, `.prepare(f)`, …) a layer with one. Adding never replaces. Within
one call of a hook the layers run sequentially; the concurrency in the table above is across calls.
The combination rules are pure steps (`core::layers`) covered by table tests:

| Hook | How layers combine |
| --- | --- |
| `approve` | in order; each layer sees the call as rewritten so far; the first `Deny` or `Suspend` ends the chain; otherwise `Rewrite` with the last arguments if any layer rewrote, else `Allow` |
| `repair` | in order; the first layer that repairs the call ends the chain |
| `after_tool` | in order; each layer sees the result the ones before it left (the call's ID is kept) |
| `compact` | every layer in order, each on the history the ones before it left |
| `prepare` | after every `compact`; in order, each seeing the call with the earlier changes applied; per setting, the last layer that set it wins |
| `finish_turn` | in order; any `Stop` stops and ends the chain; the messages of every `Continue` are committed, in layer order |
| `journal` | every layer in order, each with the same entry; the first `Err` ends the chain and is the answer |

A bundle of tools and hooks is a function `fn(Agent) -> Agent`; no trait. Installation order is the
application's: a cheap policy installed before a person's approval spares the person the question.

## Sub-agents

`agent.as_tool(name, description)` wraps a run of another agent as a tool. The tool's one argument is
`task`, a string (the description, as for every tool, is the caller's to write). Each call is a
stateless `run(vec![task])` of the sub-agent, so calls are independent and may overlap; the sub-run is
a future owned by the parent run's tool call, so dropping the parent cancels it, and its run context
is the parent run's. Every event of the
sub-run is forwarded as progress (channel C5), so it reaches the parent's subscribers as
`Event::ToolProgress { id, data }` with `data` the event in agent event wire v1; the sub-run's final text
is the tool's result, and a failed sub-run is an error result the parent's model sees.

## Snapshots

`agent.snapshot()` returns a `Snapshot<M> { history, queued }`: the committed history (whole turns)
and the steering and follow-ups sent to the active prompt that it has not taken yet, in sending order.
Configuration is code, not state. A run in progress is not captured: per-turn commits mean the history
is always consistent, and what a run has already taken from its mailbox is committed with its turn.

`Agent::new(model).restore(snapshot)` sets the conversation to `history` followed by `queued`, the
same thing steering an idle agent does with a message. Restore before prompting; a prompt already
running keeps the history it started with.

A snapshot is data with snapshot wire v1 when `M` is serializable (protocol-v1 § wire v1). The library
stores nothing: where and when snapshots are written is the application's (mechanism, not policy).
An application that persists continuously folds `Event::Committed` / `Event::Compacted` instead.
