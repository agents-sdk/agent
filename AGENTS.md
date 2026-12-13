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

## Layout

```
agent/          the framework (single user-facing crate)
  src/provider  protocol spec v1 — always enabled, near-zero dependencies
  src/ai        unified calls + protocols/ + middleware/
  src/core      agent runtime: pure state machine + async shell
  src/testing   Faux model, cassette replay, event assertions
  src/conformance  provider conformance suite
agent-macros/   proc macros, re-exported by `agent`; never depended on directly
examples/       runnable reference apps
rfcs/           design changes to the public API and the provider spec
```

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
| Serialization (messages, events, snapshots) | wire format `"v": 1`; read leniently, write strictly; fixtures in `fixtures/wire/v1/` are never deleted |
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
   (stream accumulation, quirks, cost, schema generation). Provider authors only map events.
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
pub(crate) enum Input<M> { Prompt(M), Model(StreamEvent), ToolFinished(ToolCallId, Output),
                           Approval(ToolCallId, Approval), Steer(M), FollowUp(M), Abort }
pub(crate) enum Effect { CallModel(Request), RunTools(Vec<ToolCall>), AskApproval(ToolCall),
                         Emit(Event), Finish(Summary) }
pub(crate) fn step<M: AppMessage>(state: RunState<M>, input: Input<M>) -> (RunState<M>, Vec<Effect>);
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
