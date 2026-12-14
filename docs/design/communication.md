# Communication

How the parts of the framework talk to each other. Each channel defines what its caller can rely
on for ordering, cancellation and terminal results. Queue choice and producer polling are internal
implementation choices.

## The mechanism: an owned, consumer-driven pipe

The prototype uses an internal *pipe* for several channels. It has any number of senders, one
receiver and an optional producer future driven by that receiver. This is the current
implementation of those channels.

```
          senders (clonable, internal)              receiver (one owner)
  producer future ──send──►  ┌───────────┐  ──next()──►  consumer
  tool tasks      ──send──►  │   queue   │
  other handles   ──send──►  └───────────┘
              ▲                                            │
              └──────── polled by the receiver ────────────┘
```

The prototype pipe and stream wrappers use these rules:

1. **Consumer-driven.** The producer future is polled when, and only when, the receiver is polled.
   Nothing is spawned; any executor works; a channel nobody reads does no work.
2. **One owner, drop = cancel.** The receiver owns the producer. Dropping the receiver drops the
   producer, which drops everything it awaits (HTTP requests, tool calls, sub-runs). Senders observe
   it (`is_closed`, `closed().await`) and stop. There is no other cancellation mechanism.
3. **FIFO per sender.** The current pipe uses an unbounded queue. A producer can queue multiple
   items within one poll. Protocol clients can rely on the delivery semantics of their channel.
4. **Terminal errors.** C2 and C3 report an error if their upstream ends without a terminal item.
   C2 attaches its delivered partial content and reported usage.
5. **Explicit abort.** C2 and C3 return a snapshot when consumed by `abort(self)`. C2 folds only
   delivered events. C3's delivered summary and the run's committed state can be at different
   points. A completed terminal result already delivered to the caller keeps its outcome.

## The channels

```
 user ──C4 control──►┐                                  ┌──C5── tools
                     ▼                                  ▼
               agent::core run ──C3 Event stream──► user
                     │ Request                ▲ ResponseStream (C2)
                     ▼                        │
               Model ──C6 middleware chain──► Provider ──C1 EventStream──► Model
                                                │
                                              C7 Transport (HTTP)
```

| # | Channel | Direction | Items | Receiver (public type) | Producer | Terminal item | Fold |
| --- | --- | --- | --- | --- | --- | --- | --- |
| C1 | provider → ai | one response | `Result<StreamEvent, Error>` | `EventStream` | the provider's `EventStream::new` future | `Stop` or `Err` | — |
| C2 | ai → caller | one response, normalized | `Result<StreamEvent, Error>` | `ResponseStream`, `TextStream` | C1 + normalizer | `Stop` or `Err` | delivered events → `Response` |
| C3 | core → caller | one run | `Result<Event, Error>` | `RunStream` | the run's drive future | `Event::Done` | events → `Summary` |
| C4 | caller → core | control of a run | `Steer`, `FollowUp` (internal) | the run (mailbox) | `Agent` handles (`steer`, `follow_up`) | — | — |
| C5 | core ↔ tool | one tool call | arguments in; progress out | the run's C3 pipe | `ToolCx` (`progress`) | the tool's `Output` | — |
| C6 | model ↔ middleware | one response | `Request` down, `EventStream` up | `Next` | `Middleware::call` | as C1 | — |
| C7 | ai ↔ network | one HTTP exchange | request bytes; body chunks | `Transport` (internal) | the HTTP client | end of body | — |

### C1 — provider → ai: `EventStream`

The provider maps wire events and supplies their identities and one terminal item, following
the [provider contract](protocol-v1.md#stream-events-and-ordering). The provider's owned future is
dropped on cancellation.

### C2 — ai → caller: `ResponseStream`

C1 passed through the normalizer. Blocks may interleave by index. The SDK supplies missing
bookkeeping and surfaces structurally invalid sequences as errors. `ResponseStream` folds the events
delivered to the caller into a `Response`; partial errors and `abort()` use that fold. `TextStream`
is a view of C2 that yields only text.

### C3 — core → caller: `RunStream` and `Event`

The run's outward channel and, by design principle 6, the **only** outward interface of a run: UI,
logging, persistence and observability all consume it. Items are `Event`s:

| Event | Meaning |
| --- | --- |
| `Text`, `Thinking` | a piece of the assistant's text or reasoning |
| `ToolCall` | the model asked for a tool call (before approval) |
| `ToolProgress` | a running tool reported progress (from C5) |
| `ToolResult` | a tool call finished; what the model will see |
| `TurnDone` | one model call finished, with that turn's usage |
| `Done` | the run finished; carries the `Summary`; always last |
| `Raw` | provider data this version does not recognize; no stability promise |

Ordering: per turn, `Text`/`Thinking`/`ToolCall` in model order, then `ToolCall`'s
`ToolProgress`/`ToolResult` (results of concurrent tools in completion order), then `TurnDone`;
exactly one `Done`, last. `RunStream` folds events into a `Summary`; `abort()` returns it with
`Outcome::Aborted`.

### C4 — caller → core: control

`Agent` is a cloneable handle; `steer` and `follow_up` from any task send into the run's mailbox (a
pipe whose receiver is the run). The run reads the mailbox at defined points only (the lifecycle in
`runtime.md` says which), so control never races the state machine: control messages become `Input`s
of `step` like everything else. Abort is not a message: it is dropping (or `abort()`ing) the `RunStream`
(rule 2). Approval is not a channel either: it is the `approve` hook, awaited by the run.

### C5 — core ↔ tool: `ToolCx`

A tool receives its arguments and an owned `ToolCx`. `ToolCx::progress` sends `Event::ToolProgress`
into the run's C3 pipe (a sender clone). `ToolCx::is_cancelled` / `cancelled()` observe the same pipe's
receiver: when the run is dropped, every tool sees it. A tool's future is also simply dropped on
cancellation (rule 2); `cancelled()` exists for work a tool hands to threads or processes of its own.
Concurrent tool calls of one turn are futures owned by the run, polled by its drive future: no task is
spawned.

### C6 — model ↔ middleware: `Middleware` and `Next`

`Model::with(middleware)` wraps the model's provider. A middleware receives the `Request` and a `Next`;
`next.run(request)` returns the downstream `EventStream`, **already normalized**, so middleware sees
spec ordering. A middleware returns an `EventStream`: the downstream one, a transformed one, or one
from `EventStream::new` when it needs to wait or retry. Middleware never changes the `Model` type.
Retry, fallback, cache and budget are middlewares of this shape.

### C7 — ai ↔ network: `Transport`

Internal (RFC 0004 decides whether it becomes public). A protocol builds request bytes purely and
decodes body chunks purely; the transport only moves bytes. Its future lives inside the C1 producer,
so dropping C1 drops the HTTP request.

## Thread safety

| Item | Guarantee |
| --- | --- |
| receivers (`EventStream`, `ResponseStream`, `TextStream`, `RunStream`) | `Send + Unpin + 'static` (not `Sync`: one owner) |
| `EventSender`, `ToolCx` | `Send + Sync + 'static` |
| handles (`Model`, `Agent`) | `Clone + Send + Sync + 'static` |
| items (`StreamEvent`, `Event`, `Response`, `Summary`) | `Clone + Debug + Send + Sync + 'static` |

## Contract tests

For each channel: dropping the receiver drops the producer (observed by a guard and by
`is_closed`); an error item ends the channel and carries the partial fold; a missing terminal item is
an error; `abort()` returns the fold of what was delivered. Plus the auto-trait assertions above.
