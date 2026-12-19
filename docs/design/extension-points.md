# Extension points

The traits that users and ecosystem crates implement. Once published, every one of them is the
hardest kind of surface to change. A required method can never be added, and a guarantee, once
given, can never be taken back. This document fixes each one: why it exists, its exact shape, what
the library promises about how it is called, and how it may grow.

The rules that apply to all of them come from [stability.md](stability.md):

1. **Few required methods.** Every method added later has a default. A new capability is a new
   trait (`Embedder`), never a new required method on an old one.
2. **`Send` futures.** A future returned from a public trait is `Send`, so a run can move between
   threads on any executor.
3. **Owned arguments, no lifetimes in signatures.** Arguments are moved in (`Request`, `ToolCall`,
   `Vec<M>`), so an implementation can keep them across `.await` points without borrowing.
4. **Object safety where the library stores the trait.** `Provider`, `Middleware` and `Embedder`
   return the library's own stream and future types, so they are object-safe. `Tool` and `Hooks`
   return `impl Future` because that is easier to write. The library stores those behind an internal
   erased wrapper, and users never see `Box`, `Pin` or `dyn`.
5. **Timing is contract.** When a method is called, how often, in which order and with what
   concurrency is part of its signature. Changing any of these is a breaking change, so a new timing
   means a new method.

| Trait | Module | Implemented by | Required | Object-safe | Stored as |
| --- | --- | --- | --- | --- | --- |
| `Provider` | `agent::provider` | vendors, gateways, test doubles | `stream` | yes | `Arc<dyn Provider>` in `Model` |
| `Embedder` | `agent::provider` | vendors with an embeddings API | `embed` | yes | — (signature only in this version) |
| `Middleware` | `agent::ai::middleware` | users, ecosystem crates | `call` | yes | the `Model` chain |
| `Tool` | `agent::core` | `#[tool]`, users | `spec`, `call` | no (`impl Future`) | an internal erased tool |
| `ToolSet` | `agent::core` | `#[tools]`, `Tools` | `add_to` | — (consumed) | expanded into `Tools` |
| `Hooks<M>` | `agent::core` | platform users | — (all defaulted) | no (`impl Future`) | an internal erased hooks |
| `AppMessage` | `agent::core` | platform users | `to_llm` | — (a bound) | `M` in `Agent<M>` |
| `Transport` | `agent::ai::http` | — (internal) | `post` | yes | `Arc<dyn Transport>` |

## Provider

The one trait every model source implements (spec v1, [protocol-v1.md](protocol-v1.md)).

```rust
pub trait Provider: Send + Sync + 'static {
    fn stream(&self, req: Request) -> EventStream;
}
```

- **Timing.** The library calls `stream` once per model call, from the task that polls the run. The
  returned stream is polled by the consumer; nothing is spawned. Dropping the stream cancels the
  call.
- **Concurrency.** `stream` may be called again before an earlier stream ends: parallel sub-agents
  share one `Model`.
- **Obligations.** The provider only maps wire events to `StreamEvent`. The library normalizes the
  order, accumulates, counts usage and handles cancellation.
- **Evolution.** New capabilities get new traits (`Embedder`), detected by the protocol module that
  needs them. `Provider` keeps exactly one method.

## Embedder (signature only)

```rust
pub trait Embedder: Send + Sync + 'static {
    fn embed(&self, req: EmbedRequest) -> EmbedFuture;
}
```

- `EmbedRequest { model, inputs: Vec<String>, provider_options }` and
  `Embeddings { vectors: Vec<Vec<f32>>, usage }` are non-exhaustive spec types.
- `EmbedFuture` is the library's own future type, built with `EmbedFuture::new(async { .. })`. It has
  the same role as `EventStream`: it keeps the trait object-safe and keeps `Pin<Box<..>>` out of the
  signature.
- No protocol implements it in this version. The trait exists so that adding embeddings later needs
  no change to `Provider`.

## Middleware

Fixed in plan step 1.2 (channel C6, [communication.md](communication.md)).

```rust
pub trait Middleware: Send + Sync + 'static {
    fn call(&self, request: Request, next: Next) -> EventStream;
}
```

- **Timing.** `call` runs once per model call, before the provider, in the order the middleware
  were added, last added first. `next.run(..)` returns the normalized stream of everything below.
  A middleware may call `next.run` zero times (cache hit), once, or several times (retry, fallback).
- **Evolution.** One method, forever. Configuration lives in the value that implements it.

### Built-in middleware: methods on `Model`

Each built-in is a plain method that adds one middleware. None is on by default
([architecture.md](architecture.md#mechanism-not-policy)), and none chooses a number for the
application:

| Method | What it does | What the application decides |
| --- | --- | --- |
| `.retry(Retry)` | calls again after a failure that happened before any content arrived; the error must be one `Retry` names | attempts (`Retry::attempts(n)`), the wait between them (`.backoff(d)`; none unless set), whether `retry_after` is honored, which `ErrorKind`s count (rate limit, overload, network by default — what *can* be retried, not how often) |
| `.fallback(Model)` | calls the other model when this one fails before any content arrived | which model, and the order (call it again to chain) |
| `.timeout(Timeout)` | fails the call with `ErrorKind::Timeout`, and the content so far, when a limit passes | `Timeout::new().first_event(d).idle(d).total(d)`, any combination; no value is built in |
| `.budget(Budget)` | counts the usage of every call made through this handle and its clones, and refuses calls once the budget is spent (`ErrorKind::BudgetExceeded`) | `Budget::tokens(n)` or `Budget::usd(x)` (the latter counts only costs that a provider or a pricing middleware reported) |
| `.cache(impl Cache)` | answers a request it has seen with the events stored for it, and stores what a call that ended cleanly produced | the store: the `Cache` trait has `get` and `put` keyed by the request (stable within a process); `MemoryCache` is the in-process store, unbounded, and the application decides when to drop it. A store that must wait is a custom `Middleware` |

Two more built-ins change what a call says rather than how it is made. Both are functions in
`ai::middleware` added with `.with(..)`, since nothing in them deserves a method on every `Model`:

| Middleware | What it does | What the application decides |
| --- | --- | --- |
| `think_tags(tag)` | splits reasoning a model writes inline as `<tag>…</tag>` into reasoning blocks (open models behind OpenAI-compatible servers); `.starts_inside()` when the chat template wrote the opening tag. A profile can do the same with the `think_tags` quirk when its endpoint always needs it | the tag; whether to use it at all |
| `defaults(Request)` | fills the settings a request leaves unset (system, token limit, sampling, seed, reasoning, tool choice, stop sequences, headers by name, `provider_options` keys at any depth); a setting the call has wins; the defaults' model, messages, tools and output schema are ignored | every value |

"Before any content arrived" means before the first `TextDelta`, `ReasoningDelta` or `ToolCallStart`.
After that point a second call cannot be joined to the first one, so the error stands and carries
the partial content.

Waiting (`backoff`, `timeout`) needs a timer, and the core does not depend on a runtime. The timer
comes with the `tokio` feature, which `reqwest` enables. Without it, `Retry::backoff` and `.timeout`
are not available. A runtime-neutral `Timer` is an open question for the Transport RFC.

## Tool and ToolSet

```rust
pub trait Tool: Send + Sync + 'static {
    fn spec(&self) -> ToolSpec;
    fn call(&self, args: Json, cx: ToolCx) -> impl Future<Output = Result<Output, Error>> + Send;
}

pub trait ToolSet {
    fn add_to(self, tools: Tools) -> Tools;
}

pub fn tool::from_fn<A, F, Fut>(name, description, schema: JsonSchema, f: F) -> impl Tool
where A: DeserializeOwned, F: Fn(A, ToolCx) -> Fut + Send + Sync + 'static,
      Fut: Future<Output = Result<Output, Error>> + Send + 'static;
```

- **`spec`** is read when the tool is registered and when a request is built. It must return the same
  value every time.
- **`call`**: once per client tool call the model makes, after the response that holds the call is
  complete and approved. All calls of a turn run concurrently, with no limit. Results are emitted in
  the order calls finish and committed in the order the model asked for them. The future is dropped
  if the run is cancelled.
- **Errors are defined away.** `Err`, arguments that do not deserialize, and an unknown tool name all
  become an error result that the model sees. Only the model's failure fails a run.
- **`ToolSet`** is how a group of tools that share state is added in one call. `#[tools] impl Fs`
  implements it, and so does `Tools`. `Agent::tools(set)` and `Tools::tools(set)` take one.
- **`Tools`** is the collection value (a cheap `Clone`) that holds tools for an agent or a run. When
  two tools have the same name, the one added later wins.
- **`tool::from_fn`** follows `middleware::from_fn` (a trait cannot carry a `Tool::new` constructor). The description and the schema are required
  arguments, because a tool without them never reaches a model. A schema derived from the argument
  type comes with the macros (plan 2.2): `WeatherArgs::schema()` produces the `JsonSchema` passed
  here, so the signature does not change.
- **Marked for approval (RFC 0005).** `tool.needs_approval()` and `tool.needs_approval_if(|args| ..)`
  are defaulted methods returning the same tool, marked. Once any tool of an agent is marked, the
  `approve` hook sees only marked calls whose rule holds; an agent with no marked tool asks about
  every call, as before. A marked call on an agent without an `approve` hook is denied with a
  documented mechanism message. The mark is the application's, not the model's: it is not sent.
- **How calls run.** `tool.exclusive()` / `#[tool(exclusive)]`: a call runs alone (`is_exclusive()`).
  `tool.replayable()` / `#[tool(replay = "safe")]`: whether a call cut off by a crash may run again
  (`replay()`, `Replay::Never` unless set); a run never reads it, `Agent::resume` does (RFC 0014). In a `#[tools]` set the same
  attributes go on the method: `#[tool(needs_approval)]`, `#[tool(exclusive)]`.
- **Two audiences for a result.** `Output::with_details(json)` keeps data for the application (UI,
  diffs, structured results): it reaches `Event::ToolResult` and the history as
  `ToolResult::details`, and no protocol sends it. `Output::error(msg)` is a failure that keeps its
  details, which `Err` cannot. A tool's own `Err` has `ErrorKind::Tool` (RFC 0007).
- **Ending the run.** `Output::terminate()` asks to end the run after the turn; it takes effect only
  when every call of the turn asks and no `finish_turn` decision says otherwise.
- **Evolution.** New optional behavior (for example, whether a tool may run concurrently with
  others) is a new method with a default.

## Hooks

The points where an application intervenes in a run. Every method has a default that does nothing,
so implementing `Hooks` means overriding only what is needed. A new hook is a new defaulted method.

```rust
pub trait Hooks<M: AppMessage = Message>: Send + Sync + 'static {
    fn approve(&self, call: ToolCall, context: RunContext) -> impl Future<Output = Approval> + Send { async { Approval::Allow } }
    fn compact(&self, history: Vec<M>) -> impl Future<Output = Option<Vec<M>>> + Send { async { None } }
    fn prepare(&self, upcoming: Upcoming<M>) -> impl Future<Output = Option<Prepared<M>>> + Send { async { None } }
    fn repair(&self, call: ToolCall, problem: String, context: RunContext) -> impl Future<Output = Option<ToolCall>> + Send { async { None } }
    fn after_tool(&self, call: ToolCall, result: ToolResult, context: RunContext) -> impl Future<Output = Option<ToolResult>> + Send { async { None } }
    fn finish_turn(&self, turn: Turn) -> impl Future<Output = Option<Decision<M>>> + Send { async { None } }
    fn journal(&self, entry: Entry<M>) -> impl Future<Output = Result<(), Error>> + Send { async { Ok(()) } }
}
```

| Hook | Called | How often | Concurrency | Effect of the result |
| --- | --- | --- | --- | --- |
| `approve` | after a response with client tool calls is complete, before any tool of that turn runs | once per client tool call | the calls of a turn concurrently | `Deny { reason }` becomes the call's error result, `reason` verbatim |
| `compact` | before every model call, on the history that request will be built from | once per model call | sequential: the model call waits for it | `None` keeps the history; `Some(h)` replaces it from then on and is emitted as `Event::Compacted(h)` |
| `repair` | after a response ends, for each client call that names no tool of the agent or whose arguments are not a JSON object | once per such call | concurrent; the turn waits for all | `None` leaves the call (it fails, the model sees why); `Some(c)` replaces it, keeping its ID, in the turn and the history |
| `after_tool` | right after a call ran or failed (not denied or truncated calls), before its `ToolResult` event | once per call | concurrent | `None` keeps the result; `Some(r)` replaces it, keeping the call's ID, for the model and the subscribers |
| `prepare` | before every model call, after `compact`, on the upcoming call (turn number, history, model, tool names) | once per model call | sequential: the model call waits for it | `None` changes nothing; `Prepared` may replace the history (from then on, as `compact`) and set the model, system prompt, tool subset, reasoning, tool choice and provider options of **this call only** |
| `finish_turn` | after a turn is committed and `Event::TurnDone` is emitted, before queued messages are taken | once per turn | sequential: the run waits for it | `None` keeps the loop's rule; `Stop` ends the run (`Outcome::Stopped`); `Continue(ms)` makes another model call after committing `ms`; `max_turns` applies |
| `approve` answering `Suspend` | (RFC 0015) the call waits for a decision outside the run; the turn's other calls run, then the run ends `Suspended` with `Event::Suspended(checkpoint)` | — | — | `Checkpoint::decide` takes the decision; `Agent::resume` goes on |
| `journal` | at every durable boundary, before the run goes past it: `Committed` / `Compacted` right before the event of that name; `Response` after `repair` and approval, before the turn's first call starts (only for turns where a call runs), followed by the denied calls' `Finished`; `Started` in the tool task after `ToolStart`, before the tool's code; `Finished` after `after_tool`, before the result reaches the run | once per boundary | commits, compactions and responses sequential, nothing else of the run is polled meanwhile; `Started` / `Finished` concurrent across calls, in order per call | `Ok` goes on; `Err` on `Started` keeps the call from running (its result is an error result with the error's message, journaled as `Finished`); `Err` on any other entry fails the run with that error |

A `Hooks` value is one layer. An agent keeps every layer it is given (`.hooks(h)` and each closure
shortcut), in order, and combines their answers per hook
([runtime.md](runtime.md#layers)); the defaults above are the answers that leave other layers' as they
are, so a layer overrides only the hooks it needs.

`approve`, `repair` and `after_tool` receive the run's `RunContext` (the values the application set
with `Agent::context` and `Run::context`); `Turn` and `Upcoming` carry it as a field. A hook that
needs it reads it; one that does not ignores the argument.

- `Turn` (number, assistant message, tool results in request order, usage, whether every call asked
  to end the run) is plain data; `turn.called(name)` covers the common "stop when this tool is
  called" predicate without a helper module.
- A history replaced by `compact` or `prepare` must keep the history rule (each client call answered
  before the next assistant message, each result answering an earlier call); one that breaks it is
  refused with `Event::Warning` and the run goes on with the history it had. `core::turns(&history)`
  gives turn ranges, so a compaction can keep or drop whole turns.
- Changing tools reaches the model only as the request's tool list; the framework writes no message
  about it. A call to a registered tool that was not offered still runs.
- `journal` is for durable executors in other crates (RFC 0014): its entries fold into a
  `Checkpoint` (`Checkpoint::apply`), a pure value with wire v1, which `Agent::resume` continues.
  The framework stores nothing and retries nothing; the hook decides where entries go and what a
  failure means, and `Checkpoint::settle` is where the executor's recovery policy goes.
- `Agent::approve(closure)`, `Agent::repair`, `Agent::after_tool`, `Agent::compact`,
  `Agent::prepare`, `Agent::finish_turn` and `Agent::journal` each add a layer with one hook; `Agent::hooks(impl Hooks)`
  adds a layer with all of them. Nothing replaces an earlier layer; layers combine per hook
  ([runtime.md](runtime.md#layers)).
- Only an implemented `approve` produces the `Approving` phase. With the default, no approval is asked
  for, which is the same as having no hook.
- A hook that panics is a bug in the application. The panic propagates to whoever polls the run.

## AppMessage

Fixed in plan step 1.3.

```rust
pub trait AppMessage: From<Message> + Clone + Debug + Send + Sync + 'static {
    fn to_llm(&self) -> Option<&Message>;
}
```

- **Timing.** `to_llm` is called on every history entry each time a request is built, and on nothing
  else.
- `From<Message>` is how the run records what the model and the tools produced.

## Events, commits and the stateless run

Persistence subscribes to the event stream, like everything else does (principle 6). A run reports
every change it makes to the history:

```rust
pub enum Event<M = Message> {
    // … Text, Thinking, ToolCall, ToolProgress, ToolResult, TurnDone, Done, Raw (plan 1.2, 1.3)
    Committed(Vec<M>),       // appended to the history: the prompt, a turn, queued steering
    Compacted(Vec<M>),       // the history was replaced by `compact` or `prepare`
}
```

The history after a run is a fold over its events: start from the history the run was given, append
every `Committed`, and replace on every `Compacted`. `Event`, `RunStream`, `Run` and `RunFuture` take
the message type as their one defaulted parameter.

The stateless run is the primitive. `Agent` is a thin layer over it:

```rust
impl<M: AppMessage> Agent<M> {
    pub fn run(&self, history: Vec<M>) -> Run<M>;        // stateless: the given history, nothing stored
    pub fn prompt(&self, message: impl Into<M>) -> Run<M>; // stateful: the stored history + message
}
```

- `run(history)` uses the agent's configuration (model, system prompt, tools, hooks, turn limit) on
  the history it is given. It neither reads nor writes the agent's stored history, takes no lock, and
  any number can run at once. The history should end with the message to answer. The application
  stores what the events report.
- `prompt(message)` is `run(stored + message)` whose events also update the stored history, plus the
  one-active-run rule and the steering mailbox. It is written against the same events an application
  would subscribe to, so it is not a callback into the run.

## Transport (internal)

```rust
pub(crate) trait Transport: Send + Sync + 'static {
    fn post(&self, request: HttpRequest) -> BoxFuture<'static, Result<HttpResponse, Error>>;
}
```

The HTTP client behind every built-in protocol (`reqwest` by default). It stays internal until
[RFC 0004](../../rfcs/0004-public-transport.md) settles three things: the public request and response
types (which must not be `http` crate types, by rule 3), how a body is streamed without `Pin` in the
signature, and where a runtime-neutral timer comes from. Until then, an application that needs its own
HTTP stack implements `Provider`.
