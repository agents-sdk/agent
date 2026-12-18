# AGENTS.md

Guidance for anyone (human or AI) working in this repository. Read it before changing code.

## What this project is

`agent` is meant to be **the standard framework for building AI agents in Rust**. It covers the
*foundation layer* of frameworks like the Vercel AI SDK, Rig and pi:

- a versioned provider spec (`agent::provider`),
- unified model calls and wire protocols (`agent::ai`),
- an agent runtime (`agent::core`),
- tools (`#[tool]`, `#[tools]`) and testing (`agent::testing`, `agent::conformance`).

Design priority: **stability and ease of use over clever syntax.** Use only patterns Rust users already
know (builders, `?`, `.await`, traits). Never adopt a design that lengthens compiler errors, breaks IDE
navigation, or moves an error from compile/startup time to request time, however short it looks.

### Out of scope

Do not add these to this repository. If they are ever needed, they become separate crates that depend on
`agent`:

- vector-store backends, document loaders, retrieval pipelines;
- workflow / pipeline engines, handoff;
- session storage, resumable runs, long-term memory;
- evals, image generation, speech;
- terminal agents, TUIs, built-in tool sets (reference apps live only in `examples/`).

The core provides the extension points these need: tools, context hooks, `snapshot()` / `restore`, and
the event stream.

Also out of scope: prompt template engines (prompts are Rust strings and types), and chasing a provider
*count* (the goal is the number of providers at L3).

## Design documents

[`docs/design/`](docs/design/README.md) is the source of truth for what the code should do. When code
and design disagree, one of them is a bug: fix the code, or change the design first (via an RFC when it
touches the public API, the provider spec or a stability surface). Read the relevant document before
working in an area:

| Working on | Read |
| --- | --- |
| module boundaries, features | [architecture.md](docs/design/architecture.md), [modules.md](docs/design/modules.md) |
| the agent loop: `Agent`, runs, turns, tools, steering, abort | [runtime.md](docs/design/runtime.md) |
| anything that sends, streams, cancels or reports between parts | [communication.md](docs/design/communication.md) |
| `agent::provider`, protocol implementations, serialization | [protocol-v1.md](docs/design/protocol-v1.md) |
| anything users call: `model`, `Agent`, `#[tool]`, hooks, middleware, `Event` | [api.md](docs/design/api.md) |
| any trait users or ecosystem crates implement | [extension-points.md](docs/design/extension-points.md) |
| protocols, profiles, quirks, catalog | [providers.md](docs/design/providers.md) |
| the conformance suite, invariants, levels | [conformance.md](docs/design/conformance.md) |
| any change that might break someone | [stability.md](docs/design/stability.md) |
| tests, CI, release, governance | [engineering.md](docs/design/engineering.md) |

Current phase: **prototype** (see the [roadmap](docs/design/README.md#roadmap-and-gates)). Build the
full public API on one protocol first; do not add protocols, integrations or polish ahead of gate G1
(API review).

**Work follows [`docs/plan.md`](docs/plan.md), step by step.** Each step delivers a design section, the
skeleton code with final signatures, and contract tests; tick its status in the same PR. Focus on the
framework level (modules, flows, protocols, wire formats, communication channels, extension points,
standards); details listed under "Deferred details" wait for their milestone.

## Core design principles

1. **Stability and ease of use over elegance.** See above; when in doubt, choose the boring design.
2. **Foundation layer only.** `provider` → `ai` → `core`, plus tools, testing and light integrations.
3. **Spec and implementation are separate.** `agent::provider` stays as small as possible.
4. **Failure still has a result.** Abort, errors and timeouts return partial content, a stop reason and
   the usage known so far.
5. **Not tied to a runtime.** The core does not hard-depend on tokio; the HTTP client is replaceable;
   `provider` and `ai` compile on `wasm32`.
6. **Events are the only outward interface.** UI, logging, persistence and observability subscribe to
   the same event stream.
7. **Mechanism, not policy.** This is a framework, not an application. It provides mechanisms
   (loops, channels, hooks, extension points) and leaves policy to the application: no invented limits
   or numbers (turns, concurrency, timeouts, budgets are off unless set), no framework-written text in
   what the model sees beyond documented mechanism messages, no reading of user locations (config
   directories, files), no presentation decisions (progress and results are data). Before adding a
   default, ask: "is there a value every application would agree on?" If not, there is no default.
   See [architecture.md](docs/design/architecture.md#mechanism-not-policy).

## API rules

Details and examples in [api.md](docs/design/api.md).

- **Models are created explicitly and validated immediately**: `agent::model("provider/model")?` (key
  from the environment) or `Profile::built_in("anthropic")?.key(key).model(..)?` (`.key_from(f)` for a key
  fetched per request). `Agent::new` takes a `Model`, never a string.
- **Two call shapes, each explicit**: `.await` returns the result, `.stream()` returns events,
  `.text_stream()` returns text. No value is both awaitable and iterable.
- `prompt` accepts `impl Into<Message>` for `&str`, `String` and `Message` only. Multimodal input is an
  explicit `Message::user(..).image(..)`, never tuples.
- Typed output is `.parse::<T>()`; docs and examples always write the turbofish.
- **Tools**: `#[tool]` leaves the function untouched and generates a companion type (`weather` →
  `WeatherTool`, registered with `.tool(WeatherTool)`). `#[tools] impl` makes every method a tool.
  A tool without a description is a compile error; descriptions come from doc comments, then
  `#[tool(description = ..)]`, then `.describe(..)` at registration. `Option<T>` parameters are not
  `required`. `cx: ToolCx` is an optional, owned parameter. Without macros:
  `tool::from_fn(name, description, schema, closure)`; groups of tools implement `ToolSet`.
- The loop runs until the model stops calling tools; `.max_turns(n)` is only a safety net.
- No `build()`, `Arc::new` or `Box` for users: `Agent` and `Model` are cheap `Clone` handles.
  Conversation state lives in the `Agent`.
- `Model` is type-erased: middleware is plain methods (`.retry`, `.fallback`, `.cache`, `.budget`) or
  `.with(middleware::from_fn(..))` / the one-method `Middleware` trait. Middleware never changes a type.
- Hooks: closures for common cases (`.approve`, `.compact`), the `Hooks` trait for everything. The
  timing, order and concurrency of each hook is part of the contract; a new timing means a new hook.
- Sub-agents are `agent.as_tool(name, description)`; their events arrive in the parent run as
  `Event::ToolProgress` for the call, each one's `data` the sub-agent's event in agent event wire v1.
- Platform users get `Agent<M: AppMessage>`, the stateless `agent.run(history)` (every history
  change is an `Event::Committed` / `Event::Compacted`; persistence subscribes) and `snapshot()` /
  `restore`. `Agent::prompt` is a thin layer over `run`.
- Errors: match on `e.kind()`; `e.partial()` returns what was generated before the failure.

## Protocol rules

Details in [protocol-v1.md](docs/design/protocol-v1.md).

- `Provider` has one required method, `fn stream(&self, req: Request) -> EventStream`; cancelling is
  dropping the stream. Providers only map wire events to `StreamEvent`; accumulation, partial JSON,
  usage and cancellation are the library's job. Protocols map; they do not re-implement vendor value
  rules (limits, budgets, accepted media types) and write no text of their own into requests.
- Event order: `Start` first, exactly one `Stop` last; deltas per `index` contiguous and closed by
  `BlockDone`; every `ToolCallStart` has a `ToolCallEnd`; `Usage` never decreases and the last is final;
  abort still ends with `Stop { reason: Aborted }` and a prefix of the streamed content.
- Usage: `input` excludes cache reads/writes; `output` includes reasoning; `cost` is set only when
  the provider reports it or a pricing middleware sets it — the framework holds no prices.
- `ToolCall.executor` distinguishes client-run from provider-run tools; `ProviderState` is an opaque
  continuation token only its producer reads.
- Vendor-specific options only through namespaced `provider_options` JSON; typed option structs live in
  the protocol modules.
- A provider is one directory, `agent/providers/<id>/` (profile, catalog, sources, test data), found
  by `build.rs`. A provider pull request touches only its directory: no shared list, test or document.
  The provider suite tests every directory from its data; the snapshots it writes are reviewed.
- New vendor behavior becomes a **quirk** of the protocol, in a pull request of its own, never a
  vendor-specific special case in code.
  "Supported" means passing the conformance suite at a stated level ("spec v1 · L3").

## Layout

```
Cargo.toml      virtual workspace: shared package metadata, lints, members
deny.toml       cargo-deny: licenses, advisories, banned crates, sources
agent/          the framework (single user-facing crate)
  src/provider  protocol spec v1 — always enabled, near-zero dependencies
  src/ai        unified calls + protocols/ + middleware/
  src/core      agent runtime: pure state machine + async shell
  src/testing   Faux model, cassette replay, event assertions
  src/conformance  provider conformance suite
  tests/        integration tests; tests/public-api.txt is the public-API snapshot
  providers/    one directory per built-in provider: provider.toml and models.toml are compiled in
                (and published); README.md and tests/ (bodies, failures, snapshots) are not
  testdata/     wire fixtures (testdata/wire/v1) and protocol-level recordings; never published
agent-macros/   proc macros, re-exported by `agent`; never depended on directly
examples/       reference apps: a workspace member (`publish = false`), run with
                `cargo run -p examples --example <name>`
docs/design/    the design
rfcs/           design changes to the public API and the provider spec
website/        the user guide (Astro Starlight, deployed to Vercel); its complete programs are
                examples/guide/*.rs, compiled with the workspace
```

Published packages ship only `src/`, `build.rs`, the providers' `provider.toml` and `models.toml`,
`README.md` and `LICENSE` (`include` in each `Cargo.toml`).
Test data, snapshots and docs stay in the repository.

Modules depend only downward: `provider` ← `ai` ← `core`. Every feature combination must compile on
its own; features are additive and are never renamed or removed (a graduated `unstable-*` feature keeps
its old name as an alias).

## Stability rules

Breaking changes do not only come from signatures. Each of these is a stability surface and must be
treated as public API:

| Surface | Rule |
| --- | --- |
| Rust API | semver; `cargo-semver-checks` and a public-API diff on every PR |
| Protocol types (`agent::provider`) | additions only; every addition goes through an RFC |
| Protocol semantics (event order, usage accounting, stop reasons, abort) | defined by the spec doc and the versioned conformance suite; changing them is a breaking change |
| Serialization (messages, events, snapshots) | wire format `"v": 1`; read leniently, write strictly; fixtures in `agent/testdata/wire/v1/` are never deleted |
| What is sent to the model (tool schemas, request bodies, defaults) | locked by `insta` snapshots; any snapshot change must be explained in the PR |
| Profile TOML, model catalog, cassettes | carry a schema/format version; unknown keys are warned about and ignored; samples are never deleted |
| Auto traits, feature names | asserted at compile time / additive only |

### Rules for public items

1. Every public enum is `#[non_exhaustive]`. Protocol enums carry an `Unknown { provider, kind, raw }`
   variant that preserves unrecognized data instead of erroring.
2. Every public struct is `#[non_exhaustive]` and built through constructors or builders. Fields are
   added, never renamed.
3. Public signatures may only contain types from `std`, `serde` 1.x and `serde_json` 1.x (`Json` =
   `serde_json::Value`). Schemas, streams and errors are our own types (`JsonSchema`, `EventStream`,
   `Error`). `futures_core::Stream` is only offered as a trait impl, never in a signature.
4. Traits have as few required methods as possible (`Provider` has exactly one: `stream`). New methods
   always have default implementations; new capabilities get new traits (`Embedder`).
5. Futures returned from public traits (`Tool::call`, middleware, hooks) are `Send`, from 1.0 onward.
6. Public types have no lifetime parameters and at most one type parameter, which has a default
   (`Agent<M = Message>`). Configuration is passed as values, not types.
7. Guaranteed auto traits, asserted at compile time:
   - `Agent`, `Model`: `Clone + Send + Sync + 'static` (`Arc` handles)
   - `Prompt`, `EventStream`, run handles: `Send + Unpin + 'static`
   - data types (`Message`, `Event`, `Usage`, …): `Clone + Debug + Send + Sync + 'static`
   - `Error`: `std::error::Error + Send + Sync + 'static`
8. Errors are one opaque `agent::Error` with `kind() -> ErrorKind` (non-exhaustive), plus
   `retry_after()`, `partial()`, `provider()`, `request_id()`.
9. Model IDs have exactly one syntax: `<provider or profile>/<model>`. Everything after the first `/`
   is the model name. Catalog entries are never deleted; retired models are marked `retired`.
10. Default values (max turns, concurrency, timeouts, schema generation rules, …) are documented in one
    table and change only in a major release.
11. Macros generate exactly one public item per tool (`WeatherTool`). Everything else they generate is
    private and refers only to `::agent::__private`, which is `#[doc(hidden)]` and unstable. `agent`
    pins `agent-macros` with `=`.
12. `Event::Raw` carries provider JSON with no stability promise. Frequently used raw fields should be
    promoted to real variants.

## Engineering principles

Two principles; everything else follows from them.

- **Functional core, imperative shell.** All decision logic (message accumulation, tool scheduling,
  cross-model conversion, state reduction) is pure: values in, values out, no network, clock or
  randomness. Side effects live in a thin shell that only executes what the core decides.
- **Deep modules** (Ousterhout). Interfaces as small as possible, hiding as much complexity as possible.
  A module's value = complexity it absorbs − what users must learn to use it.

Priority when trading off: correctness > simple interface > simple implementation > performance.
Performance wins only with benchmark data.

### Deep-module rules

1. No pass-through layers. A function that only forwards its arguments is deleted or given real work.
2. Push complexity down. If the library or the user could do something, the library does it
   (stream accumulation, quirks, schema generation). Provider authors only map events.
3. Kill configuration with good defaults. Every new option must answer "why is the default not good
   enough?"
4. Define errors out of existence. Abort returns a message with `StopReason::Aborted`, not `Err`;
   unknown models run on protocol defaults; invalid tool arguments go back to the model as a tool result.
5. Information hiding. No wire-protocol type or field name leaves `ai::protocols`; vendor-specific
   options only enter through namespaced `provider_options`.
6. One concept per module. If a module's first doc sentence needs "and", reconsider the split.
7. Public surface has a budget. CI reports `pub` item counts per module; every new `pub` item needs a
   reason in review.
8. Split functions by responsibility, not length. One 80-line function that does one thing beats ten
   8-line functions that must be read together.

### Functional rules

- **Value semantics.** Domain types are `Clone + PartialEq + Debug`; share with `Arc<str>` / `Arc<[T]>`.
  No `Mutex`, `RefCell` or `Cell` in the domain layer; interior mutability only in the shell.
- **Make illegal states unrepresentable.** Use enums, not combinations of `bool` / `Option`. IDs are
  newtypes (`ToolCallId`, `ModelId`), never bare `String`.
- **State is a fold over events.** Accumulated messages, usage and agent state are
  `events.fold(init, reduce)` with a pure `reduce`.
- **Decisions are data.** The core returns `Effect` values; the shell interprets them.
- **Bounded effects.** Network, clock, ID generation, randomness and the async runtime appear only in
  shell modules; the core receives time and IDs as arguments. Enforced with clippy
  `disallowed_methods` / `disallowed_types` and architecture tests.
- **Ownership is immutable update.** Transitions are `fn step(state, input) -> (state, Vec<Effect>)`,
  moving values in and out.
- **Closed sets are enums, open sets are traits.** Traits only for user extension points (`Provider`,
  `Tool`, `Hooks`, `Middleware`, `AppMessage`). No trait hierarchies; at most ~3 required methods.
- Prefer expressions, but use a `for` loop when it reads better.

The agent loop is a pure state machine:

```rust
pub(crate) enum Input<M> { Start(Vec<M>), Compacted(Option<Vec<M>>), Model(StreamEvent),
                           ModelFailed(Error), ToolFinished(ToolCallId, ToolResult),
                           Approval(ToolCallId, Approval), Progress(ToolCallId, Json),
                           Steer(M), FollowUp(M), Abort }
pub(crate) enum Effect<M> { CallModel(Request), Compact(Vec<M>), AskApproval(Vec<ToolCall>),
                            RunTools(Vec<ToolCall>), Emit(Event<M>), Finish(Summary), Fail(Error) }
pub(crate) fn step<M: AppMessage>(state: RunState<M>, input: Input<M>) -> (RunState<M>, Vec<Effect<M>>);
```

## Code style

- `rustfmt` with default settings. `clippy::pedantic` on; exceptions go in an explicit allow list with a
  reason. Library code denies `unwrap_used`, `expect_used`, `panic`, `todo`, `dbg_macro`, `print_stdout`.
- `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`. Every public item has a runnable example.
- Naming follows the Rust API Guidelines: no `get_` prefix; `as_` / `to_` / `into_` for conversions;
  `is_` / `has_` for booleans. Fixed vocabulary: Model, Message, Tool, Agent, Run, Event, prompt,
  steer, follow_up, abort. New terms need a justification in review.
- Each module splits into a pure core and an effectful shell. Module roots hold only docs and
  re-exports. One topic per file.
- Visibility is private by default; write `pub(crate)` explicitly. Public struct fields are either all
  public (plain data) or all private (invariants).
- Errors: internal `thiserror` enums; no `anyhow` in the library. Messages start lowercase, no trailing
  period, and carry provider, model and request ID.
- Async lives only in the shell. The library never spawns unowned tasks: every task is owned by a run
  and dropping it cancels. Document cancellation safety on every async shell function.
- Generics: public signatures use `impl Trait` or defaulted generics; `dyn`, `Box`, `Pin` stay internal.
- Macros: prefer declarative macros; proc macros only for `#[tool]` / `#[tools]`. Expansions must be
  readable (`cargo expand`) and errors must point at user code (`trybuild` tests).
- Dependencies: a new dependency needs a "why not write it ourselves" in the PR. TLS via rustls; no
  OpenSSL by default.
- Comments explain *why*, not *what*. Module docs say what the module hides from users. Every `TODO`
  references an issue.

## Crate standards

Checked in CI; details in [engineering.md](docs/design/engineering.md#crate-standards).

- **MSRV**: declared in `rust-version` (currently 1.85), at least 6 months behind stable; raised only in
  a minor release and noted in the changelog.
- **Dependency budget**: default features have a published cap on direct dependencies; `cargo-deny`
  checks licenses, advisories and duplicates. `agent::provider` depends only on `serde`,
  `futures-core`, `thiserror`.
- **Build-time budget**: a regression over 10% in cold or incremental build time of default features
  blocks the merge. The macro crate enables only the `syn` features it needs.
- **Secrets**: API keys live in a dedicated type, redacted in `Debug` and logs; recordings strip auth
  headers automatically.
- **Platforms**: Linux, macOS, Windows; `provider` and `ai` compile on `wasm32`.
- **Fuzzing and benchmarks**: stream parsing and partial JSON have fuzz targets; stream parsing and
  agent-loop overhead have published benchmarks.
- **Docs**: docs.rs builds with all features and marks the feature each item needs.
- **Neutrality**: no default vendor; examples rotate vendors.
- **Defaults** (max turns, tool concurrency, timeouts, schema rules, …) live in one table in
  [api.md](docs/design/api.md#stability-contract-auto-traits-and-defaults). Do not introduce a default
  anywhere else.

## Testing

| Layer | What | How |
| --- | --- | --- |
| Pure core | `step`, `reduce`, cross-model conversion | table-driven tests (input sequence → effect sequence) + `proptest` |
| Protocols | wire mapping | cassette replay + `insta` snapshots + chunk-split fuzzing |
| Public API | usage and errors as users see them | doctests, compiled examples, `trybuild` compile-fail tests |
| End to end | real vendor behavior | conformance suite against real APIs (nightly / weekly) |

Typical invariants: folding an event sequence split at any point equals folding it whole; content after
abort is a prefix of what was streamed; A → B → A cross-model conversion loses no user-visible text;
`step` never panics and emits at most one `Finish`.

Discipline: don't mock our own code (the core is pure; external dependencies use `Faux` or cassettes);
coverage is not a metric, invariant and cassette counts are; flaky tests are quarantined or deleted the
same day. Any provider bug report first becomes a conformance case or a cassette, then gets fixed.

## Commits and PRs

- Conventional Commits (release-plz generates the changelog from them). One PR does one thing.
- Sign off every commit (`git commit -s`, DCO). No CLA.
- Changes to the public API or the provider spec need an RFC in `rfcs/` (at least two weeks of public
  discussion once the project is public).

PR checklist:

- [ ] Is every new `pub` item necessary? Does the change make a module deeper or wider?
- [ ] Any new pass-through layer or option? Could a better default replace it?
- [ ] Does core code now touch IO, clocks, randomness or shared mutable state?
- [ ] Can a new error be defined away? Are illegal states unrepresentable?
- [ ] Do wire-protocol details leak outside `ai::protocols`?
- [ ] Any change to a stability surface (semantics, wire format, snapshots, defaults, auto traits, features)?
- [ ] Is there an invariant test or cassette for it?
- [ ] Are compile time, dependency count and `pub` item count changes acceptable?
- [ ] Are docs, examples and the changelog updated?
