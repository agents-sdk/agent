# Implementation plan

This is the working plan. Work proceeds through it in order; each step is one PR (or a few).
The design documents in [`docs/design/`](design/README.md) say *what* the framework is; this document
says *in which order* it gets built.

## How to work through this plan

1. **Top-down, contracts first.** The goal until gate G1 is the framework's skeleton: modules and their
   boundaries, the flows between them, the protocols and wire formats, the communication mechanisms,
   the extension points, and the standards that keep them stable. Behavior behind a contract is
   implemented only as far as needed to prove the contract works.
2. **Every step produces three things:**
   - a **design section** (new or updated file in `docs/design/`) describing the contract;
   - **skeleton code**: proposed public types and traits, with docs and enough implementation to
     test the contract across downstream consumers;
   - **contract tests**: tests that pin the contract (ordering rules, state transitions, wire formats,
     auto traits), not tests of incidental behavior.
3. **Breadth comes later.** More protocols, more profiles, catalog data, integrations, performance work
   and polish wait until after G1, unless a step needs one of them to validate a contract.
4. **A step is done** when its acceptance criteria hold and its status below is ticked in the same PR.
   If a step changes the design, the design document changes in the same PR.
5. **Deviations** from this plan are made by editing this document first.

### G1 contract review order

1. Exercise the model call contract before freezing extension traits or adding durable format
   promises. Run the same invariants against an independently implemented `Provider` and two
   different protocol stream shapes. Use [RFC 0001](../rfcs/0001-provider-stream-contract.md) as
   the starting contract. This pulls the core of 1.7 ahead of 1.4–1.6.
2. Exercise one run without an `Agent`-owned conversation. An application must be able to supply its
   history, observe the messages committed by each turn, and use its own storage. Use this path to
   settle run ownership and control semantics before finalizing `AppMessage` and public hooks.
3. Exercise the same tool contract from a regular application, using a hand-written tool and the
   generated companion type. Review the public APIs and conformance results before making
   long-lived wire, snapshot, profile or cassette format promises.

G1 requires all three downstream paths. Provider count and reference-app count are coverage
signals. The review checks whether downstream code can use the model contract or the runtime
independently and whether both paths agree on completion, errors and cancellation.

## Where we are

| Area | State |
| --- | --- |
| Provider spec v1 types (`Message`, `Content`, `StreamEvent`, `Usage`, `Request`, `Error`, `ModelId`, `Provider`) | done (#1) |
| `EventStream` (runtime-agnostic channel) | done (#1); producer form `EventStream::new` in #3 |
| wire v1 for messages, with fixtures | done (#1) |
| Accumulator (events → message), normalizer (spec ordering) | done (#1, #2) |
| OpenAI Chat Completions: request mapping, SSE decoding, response mapping, error classification | done (#2) |
| `Model` / `Prompt` / `Response` / streams, `agent::model`, HTTP shell, built-in profiles | done (#3) |
| Module map, public API inventory, architecture test, public-API snapshot | done (1.1) |
| Communication: one pipe mechanism, channels C1–C7, `RunStream`/`Event`, `ToolCx`, middleware chain | done (1.2) |
| Run lifecycle: pure `step`, `drive` shell, `Agent` / `Run`, `Tool` / `Output` / `Approval`, `AppMessage` | done (1.3) |
| Anthropic Messages protocol (pure core) | done (#6) |
| Hooks, built-in middleware, conformance, cassettes, macros | not started |

## Target architecture at a glance

```
                        user code
          ┌───────────────┬──────────────┬──────────────────┐
          │ prompt/stream │ control      │ extension points │
          ▼               ▼              ▼                  │
   ┌────────────────────────────────────────────────────┐   │
   │ agent::core   Agent · Run · Event · step (pure)     │◄──┤ Tool, Hooks, AppMessage
   │               shell: drives effects, owns tasks     │   │
   └───────┬────────────────────────────────▲───────────┘   │
     Request│                               │ResponseStream │
   ┌───────▼────────────────────────────────┴───────────┐   │
   │ agent::ai     Model · middleware chain · normalizer │◄──┤ Middleware
   │               protocols/* (pure) · http shell       │◄──┤ Transport (after RFC)
   └───────┬────────────────────────────────▲───────────┘   │
     Request│                               │EventStream    │
   ┌───────▼────────────────────────────────┴───────────┐   │
   │ agent::provider   spec v1 types · Provider trait    │◄──┘ Provider
   └────────────────────────────────────────────────────┘
   cross-cutting: wire formats · conformance · testing (Faux, cassettes) · integrations (subscribers)
```

Seven communication channels, each with one owner, one cancellation rule and one error rule:

| # | Channel | Carries | Mechanism |
| --- | --- | --- | --- |
| C1 | provider → ai | wire events of one response | `EventStream` (drop = cancel) |
| C2 | ai → core / user | normalized events of one response | `ResponseStream` |
| C3 | core → user | agent events of one run | run handle (`Event` stream) |
| C4 | user → core | steer, follow-up, abort, approval decisions | `Agent` handle methods / approval hook |
| C5 | core ↔ tools | arguments in; progress, cancellation, output back | `Tool::call` + `ToolCx` |
| C6 | ai ↔ middleware | a request down, a response stream up | `Middleware` chain on `Model` |
| C7 | ai ↔ network | HTTP requests and body chunks | `Transport` |

## Milestone M1 — the skeleton of contracts

### 1.1 Module map and public API inventory

Fix the module tree, what each module exposes, and how modules may depend on each other.

- **Design:** `docs/design/modules.md`, with the module tree, the dependency rules
  (`provider` ← `ai` ← `core`; integrations depend only on public items), and a public API inventory
  listing every public item per module, its stability tier and the design section that defines it.
  `architecture.md` links to it.
- **Code:** the module skeleton and a `prelude`. Items whose contract belongs to a later step are not
  stubbed as public items (a half-designed public type is worse than none); the inventory assigns each
  of them to its step instead.
- **Contract tests:** an architecture test that fails if a module imports from a layer above it;
  a public-API snapshot (`cargo public-api`) committed and checked in CI.
- **Done when:** every public item in code is in the inventory, and every planned item is assigned to
  a step.

### 1.2 Communication mechanisms

Specify channels C1–C7 uniformly, so that every flow in the framework is built from them.

- **Design:** `docs/design/communication.md`. For each channel: direction, payload types, who owns
  and drives it, ordering guarantees, back-pressure, cancellation (what dropping each side does), how
  errors travel and what partial results accompany them, and thread-safety (auto traits).
- **Code:** the channel types that do not exist yet: the run handle and its `Event` stream (C3), the
  control surface on `Agent` (C4), `ToolCx` (C5), the `Middleware`/`Next` pair (C6), the internal
  `Transport` boundary (C7, already present) — signatures and docs, minimal behavior.
- **Contract tests:** for each channel, drop-cancels and error-carries-partial tests; auto-trait
  assertions.
- **Done when:** no flow in later steps needs a channel that is not in this document.

### 1.3 Agent run lifecycle

Define the agent loop as an explicit state machine before implementing its details.

- **Design:** `docs/design/runtime.md`: run states and phases; the complete transition table
  (`state × Input → state × Effects`); the turn loop; the tool flow including approval and
  concurrency; steering and follow-up semantics (when queued input is applied); abort at every phase;
  error handling and partial results; where context transformation and compaction hook in;
  `snapshot()` / `restore` (what is captured, which wire format); how sub-agent runs nest (`as_tool`).
- **Code:** `agent::core` skeleton: `RunState`, `Input`, `Effect`, `step` covering the whole table
  (minimal behavior per transition), the async shell `drive` that interprets effects and owns every
  task, `Agent<M = Message>` with `new / system / tool / prompt / steer / follow_up`, the run
  handle (`.await` / `.stream()` / `abort()`), `Event`, `Summary`. The run needs tools and approval,
  so the `Tool` trait, `Output` and `Approval` get their final signatures here; `.tools(..)` (tool
  sets), `Tool::new` and the stateless `run(..)` stay in 1.4; snapshot code waits for 1.6 (this step
  fixes what a snapshot captures).
- **Contract tests:** table-driven `step` tests (input sequence → effect sequence) for every
  transition; properties: `step` never panics, at most one `Finish`, abort reachable from every state.
- **Done when:** a scripted model can drive a multi-turn run with parallel tool calls, approval,
  steering and abort, entirely through the pure `step` plus the shell.

### 1.4 Extension points

Fix every trait users or ecosystem crates implement. These are the hardest surfaces to change later.

- **Design:** `docs/design/extension-points.md`: for `Provider`, `Tool`, `Hooks`, `Middleware`,
  `AppMessage`, `Embedder`, `Transport`: purpose, required vs default methods, `Send` bounds on
  returned futures, object safety, call timing and concurrency guarantees, and how each may evolve
  (new methods with defaults; new capabilities as new traits).
- **Code:** the traits with final signatures; `Tool::new(name, description, closure)`;
  `Agent::tools` for tool sets; the stateless `run(..)` as the primitive, with `Agent` reduced to a
  thin layer over it (history in memory, one active run); each turn's committed messages on the event
  stream, so persistence is a subscriber and not a callback into `Agent`; timeouts as an explicit
  mechanism (no built-in values); `Hooks` with the `approve` and `compact` shortcuts on `Agent`;
  the built-in middleware method shapes (`retry`, `fallback`, `cache`, `budget`) on top of the
  `Middleware` trait fixed in 1.2; `AppMessage` for custom messages; `Embedder` signature only; `Transport` stays
  internal with an RFC draft for making it public.
- **Contract tests:** object-safety and auto-trait assertions; a hook-timing test per hook (called
  when, how often, in which order).
- **Done when:** every extension point in the design has its final signature, and nothing in later
  steps needs a new required method.

### 1.5 Protocol framework

Turn "OpenAI Chat Completions" into "a protocol", so that each further protocol is an implementation of
a known shape, and providers are configured, not coded.

- **Design:** update `providers.md` and `protocol-v1.md` with the internal protocol abstraction
  (encode request, decode stream, classify errors, cross-model conversion rules), the profile model
  (built-in, user TOML, runtime registration via `Profile`), profile schema v1, the model catalog schema
  (fields, sources, retired entries) and how capability levels are reported (`level()`).
- **Code:** an internal `Protocol` abstraction with `openai_chat` refactored onto it; profile registry
  with TOML loading (`schema = 1`, unknown keys warned and ignored); catalog types and loading
  (data minimal); `agent::model` resolving through the registry.
- **Contract tests:** profile schema fixtures (never deleted); a test that the generic decoder pipeline
  (SSE → protocol → normalizer) is protocol-independent.
- **Done when:** adding a protocol means implementing the abstraction and adding fixtures, with no
  change to `ai`'s public surface or to `core`.

### 1.6 Wire formats

Complete the serialized contracts.

- **Design:** extend the wire section of `protocol-v1.md`: events wire v1 (`StreamEvent` and agent
  `Event`), snapshot wire v1, cassette format v1 (raw HTTP request and SSE bytes plus metadata, keys
  redacted), profile schema v1 (from 1.5).
- **Code:** serialization for events and snapshots; `testing::Cassette` with a recording and a
  replaying transport.
- **Contract tests:** fixtures under `agent/testdata/wire/v1/{event,snapshot}` and `agent/testdata/cassette/v1`,
  read back on every run, never deleted.
- **Done when:** every type that crosses a process boundary (persisted, recorded, sent to a UI) has a
  versioned wire format with fixtures.

### 1.7 Conformance framework

Make the spec executable.

- **Design:** `docs/design/conformance.md`: the invariant registry (each invariant has an ID, the
  spec section it enforces and the capability level that requires it), how the suite is versioned with
  `SPEC_VERSION`, how levels L1–L5 are computed, and how results feed the public matrix.
- **Code:** `agent::conformance` with the registry and `conformance!(provider)`; the ordering checker
  moves here from the normalizer tests; cassette-driven and live-API runners.
- **Contract tests:** the suite run against `openai_chat` on cassettes; against a deliberately broken
  provider to prove each invariant can fail.
- **Done when:** a third-party provider can prove its level with one macro call.

### 1.8 Standards in CI

Automate the stability surfaces from `stability.md`.

- **Code/CI:** `cargo-semver-checks` (from the first published version), public-API diff with the
  third-party type allowlist, `cargo-deny`, build-time report on default features, `pub`-item count per
  module, the architecture test from 1.1, `rust-toolchain.toml` pinning the stable toolchain (bumped
  deliberately), DCO check.
- **Done when:** each row of the stability-surface table in `stability.md` names the CI job that
  guards it.

### 1.9 RFC baseline

Record the foundational decisions in the RFC process the project will use publicly.

- **Docs:** `rfcs/0001-provider-spec-v1.md`, `rfcs/0002-runtime-and-communication.md`,
  `rfcs/0003-extension-points.md`, `rfcs/0004-public-transport.md` (draft). Each summarizes the
  design sections and lists alternatives considered and open questions.
- **Done when:** every one-way decision in `stability.md` is traceable to an RFC.

**Checkpoint after M1 — skeleton review.** Every public signature exists with docs; every channel,
flow, wire format and extension point has a design section and contract tests. Open questions are
listed in one place before M2.

## Milestone M2 — validate the skeleton

Thin vertical slices that exercise the contracts end to end. They exist to find skeleton mistakes, not
to add breadth.

### 2.1 Second protocol: Anthropic Messages

Proves the protocol abstraction (1.5) and the cross-model conversion rules (thinking blocks,
signatures, `ProviderState`). Only as much of the protocol as the contracts need.

### 2.2 `#[tool]` / `#[tools]`

Implements the expansion contract from `api.md` (one public companion type, private arguments struct,
`__private` paths, required descriptions) with `trybuild` tests for its errors.

### 2.3 Testing kit

`Faux` scripted models and cassette replay assembled into the user-facing `agent::testing` API.

### 2.4 Reference apps (minimal)

Apps 1 (structured extraction), 3 (minimal coding agent) and 5 (multi-agent research) from
`engineering.md`, written against the public API only. Each records the lines written only to satisfy
the framework and every friction point.

### 2.5 G1 review package

The API inventory, the same-task comparison, the friction log from 2.4 and the open questions,
prepared for the external reviewers.

**Gate G1 — API review** (see the roadmap in `design/README.md`).

## After G1 — listed, not planned here

Planned in a revision of this document once G1 passes: remaining core protocols (OpenAI Responses,
Gemini, Bedrock) and hosted variants; the first batch of compatible-endpoint profiles; catalog data and
pricing; structured output (`parse::<T>()`); middleware implementations; integrations (MCP, AI SDK UI
stream, OTel) as subscribers of the event stream; the docs site, cookbook and templates; performance
work and benchmarks; a public `Transport`.

## Deferred details

Deliberately postponed. Do not spend time on them before their milestone, even when they come up:

- verifying vendor quirks against live APIs (needs keys; part of 1.7's live runner, then post-G1);
- catalog data and the weekly model-list sync (the framework ships no prices);
- retry, cache and budget behavior beyond their signatures;
- performance tuning (only benchmarks that guard the skeleton);
- macro error-message polish beyond what `trybuild` contracts require;
- any protocol, profile or integration not named in M1/M2.

## Status

- [x] 1.1 Module map and public API inventory
- [x] 1.2 Communication mechanisms
- [x] 1.3 Agent run lifecycle
- [ ] 1.4 Extension points
- [ ] 1.5 Protocol framework
- [ ] 1.6 Wire formats
- [ ] 1.7 Conformance framework
- [ ] 1.8 Standards in CI
- [ ] 1.9 RFC baseline
- [ ] Skeleton review
- [ ] 2.1 Second protocol: Anthropic Messages
- [ ] 2.2 `#[tool]` / `#[tools]`
- [ ] 2.3 Testing kit
- [ ] 2.4 Reference apps (minimal)
- [ ] 2.5 G1 review package
- [ ] Gate G1
