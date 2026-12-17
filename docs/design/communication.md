# Communication

How the parts of the framework talk to each other. There are seven channels (C1–C7); all of them are
built from **one mechanism** with **one set of rules**, so that cancellation, errors and ordering
behave the same everywhere and a reader learns them once.

## The mechanism: an owned, consumer-driven pipe

Every channel is a *pipe* (`provider::pipe`, internal): a queue with any number of senders and exactly
one receiver. A pipe may carry a *producer*: an async block that feeds it.

```
          senders (clonable, internal)              receiver (one owner)
  producer future ──send──►  ┌───────────┐  ──next()──►  consumer
  tool tasks      ──send──►  │   queue   │
  other handles   ──send──►  └───────────┘
              ▲                                            │
              └──────── polled by the receiver ────────────┘
```

Five rules hold for every channel:

1. **Consumer-driven.** The producer future is polled when, and only when, the receiver is polled.
   Nothing is spawned; any executor works; a channel nobody reads does no work.
2. **One owner, drop = cancel.** The receiver owns the producer. Dropping the receiver drops the
   producer, which drops everything it awaits (HTTP requests, tool calls, sub-runs). Senders observe
   it (`is_closed`, `closed().await`) and stop. There is no other cancellation mechanism.
3. **Ordered, unbounded, in-process.** Items arrive in send order per sender. Queues are unbounded:
   producers are paced by the network or by the model, and every channel's consumer is the next stage
   of the same run, so back-pressure comes from the consumer not polling the producer (rule 1), not
   from queue limits.
4. **Errors are terminal and carry what was received.** An `Err` item ends the channel. Every
   receiver that accumulates state attaches it: `Error::partial()` holds the content received so far.
   A channel that ends without its terminal event is an error, not a silent success.
5. **Aborting returns the partial result.** Each public receiver has `abort(self)`, which drops the
   producer (rule 2) and returns the state folded from the items seen so far, marked as aborted.
   Receivers can do this synchronously because **receiver state is a fold over the items they have
   delivered**: nothing is fetched from the cancelled producer.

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
| C1 | provider → ai | one response | `Result<StreamEvent, Error>` | `EventStream` | the provider's `EventStream::new` future | `Stop` | — (providers do not accumulate) |
| C2 | ai → caller | one response, normalized | `Result<StreamEvent, Error>` | `ResponseStream`, `TextStream` | C1 + normalizer | `Stop` | events → `Response` |
| C3 | core → caller | one run | `Result<Event, Error>` | `RunStream` | the run's drive future | `Event::Done` | events → `Summary` |
| C4 | caller → core | control of a run | `Steer`, `Interrupt`, `FollowUp` (internal); `Delivery` back | the run (mailbox) | `Agent` handles (`steer`, `interrupt`, `follow_up`) | — | — |
| C5 | core ↔ tool | one tool call | arguments in; progress out | the run's progress pipe | `ToolCx` (`progress`) | the tool's `Output` | — |
| C6 | model ↔ middleware | one response | `Request` down, `EventStream` up | `Next` | `Middleware::call` | as C1 | — |
| C7 | ai ↔ network | one HTTP exchange | request bytes; body chunks | `Transport` (internal) | the HTTP client | end of body | — |

### C1 — provider → ai: `EventStream`

The spec channel (`protocol-v1.md`). A provider writes `EventStream::new(|tx| async move { .. })` and
only translates wire events. Ordering is the spec's; the library restores it if the provider breaks it
(C2). Cancellation: the provider's future is dropped mid-await.

### C2 — ai → caller: `ResponseStream`

C1 passed through the normalizer, so every consumer sees spec ordering whatever the provider sent.
`ResponseStream` folds events into a `Response`; `Error::partial()` and `abort()` come from that fold.
`TextStream` is a view of C2 that yields only text.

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

`Agent` is a cloneable handle; `steer`, `interrupt` and `follow_up` from any task send into the run's
mailbox (a pipe whose receiver is the run). Each message carries a one-item channel back to its sender,
the `Steering` handle the call returned, on which the run reports its `Delivery` once. The run reads the mailbox at defined points only (the lifecycle in
`runtime.md` says which), so control never races the state machine: control messages become `Input`s
of `step` like everything else. When the run finishes it closes the mailbox: what was still queued is
committed, and a send after that fails, so the `Agent` appends the message to its history instead;
nothing is lost between the two. Abort is not a message: it is dropping (or `abort()`ing) the `RunStream`
(rule 2). Approval is not a channel either: it is the `approve` hook, awaited by the run.

### C5 — core ↔ tool: `ToolCx`

A tool receives its arguments and an owned `ToolCx`. `ToolCx::progress` sends its data into the run's
progress pipe; the run turns it into `Event::ToolProgress` while the call is running (the `Progress`
input of `step`). `ToolCx` does not depend on the run's message type. `ToolCx::is_cancelled` /
`cancelled()` observe the same pipe's receiver: when the run is dropped, every tool sees it. A tool's future is also simply dropped on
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
