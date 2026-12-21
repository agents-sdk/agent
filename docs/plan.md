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
   - **skeleton code**: the public types and traits with their final signatures and docs, plus a
     minimal implementation;
   - **contract tests**: tests that pin the contract (ordering rules, state transitions, wire formats,
     auto traits), not tests of incidental behavior.
3. **Breadth comes later.** More protocols, more profiles, catalog data, integrations, performance work
   and polish wait until after G1, unless a step needs one of them to validate a contract.
4. **A step is done** when its acceptance criteria hold and its status below is ticked in the same PR.
   If a step changes the design, the design document changes in the same PR.
5. **Deviations** from this plan are made by editing this document first.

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
| Extension points: `Hooks`, `ToolSet` / `Tools` / `tool::from_fn`, stateless `Agent::run` with history as events, built-in middleware (`retry`, `fallback`, `cache`, `budget`, `timeout`), `Embedder`, RFC 0004 draft | done (1.4) |
| Providers as directories, provider suite | done (#27) |
| Conformance, cassettes, macros, testing kit, reference apps, G1 package | done (M1, M2) |
| Core capabilities found missing against pi and the AI SDK | done (M3) |
| Durable runs: journal, resume, suspend at approval, reference executor | done (M4) |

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
- **Code:** the traits with final signatures; `tool::from_fn(name, description, schema, closure)`
  (a trait cannot carry the `Tool::new` constructor; `from_fn` mirrors `middleware::from_fn`);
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

## Milestone M3 — core capabilities

G1 reviews "the full public API on one protocol" (roadmap). Comparing the loop and the extension
mechanisms with pi and the AI SDK ([prior-art.md](review/prior-art.md)) shows that the API is not
full yet: an application cannot change the model, tools or reasoning per turn, decide when a run
stops, rewrite or post-process a tool call, keep data from a tool result out of the model's context,
pass per-request context to tools, or compose hooks from two libraries. M3 adds these before G1, so
the reviewers judge the core the framework will keep. The G1 package (2.5) is refreshed at the end.

Rules for M3, on top of "How to work through this plan":

- **Mechanisms only.** Each step adds a point where the application decides; none adds a default
  number or framework-written text (not AI SDK's default `isStepCount(20)`, not pi's tool-change
  system message). Where a decision needs a value, the hook returns it.
- **The pure core stays pure.** Every new hook is a new `Effect` the shell runs and an `Input` its
  answer comes back as; new transitions go into runtime.md's table with table-driven tests first.
- **A new timing is a new hook** (AGENTS.md); each states when it is called, how often and how
  concurrently, in extension-points.md.
- Provider-spec additions go through one RFC per step; public API changes through the RFC drafts
  named per step (0005–0009 are folded in where they belong).

### 3.1 Loop control

Borrowed from: pi `finishTurn` and result `terminate`, AI SDK `stopWhen` / `hasToolCall` /
`stoppedBy`, pi's rule for truncated responses.

- A `finish_turn` hook after every turn (assistant message and results committed) decides
  `Continue(messages)` or `Stop`; the common predicate is a method, `turn.called(name)`, never a
  default. `max_turns` stays as the safety net.
- A tool may ask to end the run (`Output::terminate`); the run ends after the turn when every
  result of the turn asks for it (pi's rule: one tool cannot cut off its siblings).
- **Fix:** a response that stopped at `MaxTokens` with tool calls runs none of them; each gets an
  error result with a documented mechanism message (today they run with possibly truncated
  arguments).
- `Summary` says why the run ended: the model finished, a `finish_turn` stop, a tool's terminate,
  `max_turns`, abort, failure.

Acceptance: transitions and the batch-terminate rule in the table; proptest that no run commits a
call without a result under any hook answers.

### 3.2 Request controls (RFC 0010, provider spec)

Borrowed from: pi-ai `thinkingLevel`, AI SDK v4 `reasoning`, `toolChoice`, `headers`, `stream-start`
warnings, `ModelCapabilities`.

- `Request` gains `reasoning` (an effort scale: none · minimal · low · medium · high · xhigh · max;
  unset means the provider's default), `tool_choice` (auto · none · required · one tool), common
  sampling fields both frameworks name (`top_p`, `seed`), and per-request `headers`.
- Each protocol maps them (openai-chat: `reasoning_effort`, `tool_choice`; anthropic-messages:
  thinking budget/effort, `tool_choice`) and **reports what it could not send** as a warning event
  instead of dropping it silently. It still validates nothing (protocol rule).
- Catalog: accepted reasoning efforts per model, with "unknown" distinct from "unsupported".
- Prompt-cache hints (`cache` breakpoints / retention) are evaluated here and, if they cannot be made
  portable across the two protocols, stay in `provider_options` with a note.

Acceptance: RFC accepted; request snapshots for both protocols; conformance invariants for
reasoning and tool choice at L2/L3; wire fixtures for the new fields (`"v": 1`, additive).

### 3.3 Turn preparation

Borrowed from: AI SDK `prepareStep`, pi `prepareRequest` / `prepareNextTurn`.

- One `prepare` hook before every model call returns changes: the history (from then on, as
  `compact`), and the model, system prompt, active subset of the registered tools, reasoning, tool
  choice and provider options **for that call only** — a hook that wants a change to last returns it
  each time, so the machine keeps no per-run copy of settings. `compact` stays, and runs first.
- A replaced history that separates a tool call from its result is refused with an
  `Event::Warning` (RFC 0009), and the run goes on with the history it had; `core::turns` gives
  turn ranges for compactions.
- `Event::TurnStart { turn, model }` so subscribers see which model a turn used.
- Changing tools is visible to the model only through the request's tool list; the framework writes
  no message about it.

Acceptance: model routing, lazy tools (activate a tool after a search tool ran) and "force a final
answer on the last turn" each as a test against `Faux`; compaction tests unchanged.

### 3.4 Tool call lifecycle

Borrowed from: pi `beforeToolCall` / `afterToolCall` / `prepareArguments`, AI SDK `needsApproval`,
`toolApproval`, `refineToolInput`, `repairToolCall`.

- Before a call: `approve` answers allow, deny with a reason, or **rewrite** the arguments (one
  hook, not a second `before_tool`: rewriting is a decision about the call, and a person editing
  arguments before approving is the same act). Per-tool approval marks (RFC 0005) select which calls
  reach it.
- `after_tool` per result: replace or trim the result (redaction, size limits) before the model sees
  it; the application decides any limit.
- `repair` for a call that names an unknown tool or whose arguments do not parse: return a fixed call
  (which may come from another model call) or nothing, in which case the error result goes to the
  model as today.
- Order and concurrency: calls of a turn are checked concurrently; for one call, repair → before →
  run → after.

Acceptance: transitions in the table; an approval bound to rewritten arguments is documented (the
rewrite happens before approval decides, not after).

### 3.5 Tool results and execution

Borrowed from: pi `details` / `structuredContent` / `isError` / `executionMode` / `replay`, AI SDK
`toModelOutput`, `toolCallConcurrency`, `onInputDelta`, `replay`.

- `Output` carries what the model reads (`content`) and, separately, `details: Json` for the
  application (UI, diffs, structured data), never sent to the model; it reaches subscribers on
  `Event::ToolResult` and is persisted with the history (wire format addition).
- A tool can report a failure without `Err` (`Output::error`) and keep its details;
  `ErrorKind::Tool` for a tool's own `Err` (RFC 0007).
- Per-tool `exclusive`: the call runs alone (no other call of the turn runs with it). An optional
  per-agent concurrency limit, off unless set.
- `replay: Never | Safe` tool metadata, unread by the core, for durable executors in other crates.
- `Event::ToolInput { id, delta }` while a call's arguments stream, so UIs can show them early.

Acceptance: the exclusivity rule as a table test; `details` round-trips through wire v1; an input
delta sequence for both protocols in the cassette suite.

### 3.6 Run context

Borrowed from: AI SDK `runtimeContext` and per-tool context.

- Typed per-run values (`prompt(..).context(value)`, `run(..).context(value)`) that tools read through
  `ToolCx` and hooks through their arguments, keyed by type, so `Agent` keeps one type parameter.
  The agent is shared; the context is per request (the signed-in user, a transaction).

Acceptance: two concurrent stateless runs of one agent see their own context; a missing context is a
typed `None`, never a panic.

Done: `RunContext` (`core::context`, pure), `Agent::context`, `Run::context`, `ToolCx::context`,
the context argument of `approve` / `repair` / `after_tool`, the `context` field of `Turn` and
`Upcoming`, sub-agent inheritance, `testing::call_with`. Never in wire, events or snapshots
([runtime.md](design/runtime.md#run-context)).

### 3.7 Composing hooks

Borrowed from: pi durable extensions (installed in order, first block wins), coding-agent extensions.

- `.hooks(h)` adds a layer instead of replacing; closures set with `.approve`, `.compact`, … are
  layers too. Composition rules per hook: `before_tool` — the first deny ends the chain, rewrites
  chain; `after_tool` and `prepare` — chain in order; `finish_turn` — any `Stop` stops.
- A bundle of tools, hooks and middleware is a function `fn(Agent) -> Agent` (documented pattern, no
  new trait) — revisit at G1 if reviewers want a named trait.

Acceptance: composition rules as table tests; two independent "libraries" each adding a hook in an
example.

Done: hooks are layers (`.hooks(h)` and each closure add one; nothing replaces). Rules per hook are
pure steps in `core::layers` with table tests; `before_tool` is `approve` since 3.4 (first `Deny`
ends, `Rewrite`s chain); `repair`: first repair wins; `compact` then `prepare`: chain, last setting
wins. Example: `examples/apps/policies.rs` (`protect` + `redact` over the coding app). The bundle stays
a documented `fn(Agent) -> Agent`; G1 may ask for a named trait.

### 3.8 Steering outcomes

Borrowed from: AI SDK `Steering` (`interrupt`, delivered / not-delivered outcome).

- `steer` returns a handle that resolves to delivered (at turn n) or not delivered with a reason
  (run finished, aborted, failed, removed by `prepare`).
- An `interrupt` option cancels the current model call if it has produced no output yet and makes it
  again with the message; running tools are never interrupted.

Acceptance: outcomes for every phase in the table; an interrupted call contributes no usage.

Done: `steer`, `interrupt` and `follow_up` return a `Steering` future resolving to a `Delivery`
(`Delivered { turn }`, `Appended`, `NotDelivered { Aborted | Failed }`); the core knows queued
messages by tickets and reports with `Effect::Report`. Changed from the plan:
- "removed by `prepare`" is not an outcome: the history is the application's (`M` has no equality,
  and a compacted message was still seen by the calls before);
- messages still queued when a run ends another way (stopped, terminated, turn limit) are committed
  after its last turn (`Appended`) instead of being dropped, as for an idle agent;
- an interrupted call's usage: whatever the provider reported before the drop counts (usually
  nothing, sometimes input tokens). Counting nothing would under-report cost (principle 4).

### 3.9 Observable runs

Borrowed from: pi `durationMs` / `timestamp` / `responseModel`, AI SDK model-call and
tool-execution start/end callbacks, `response-metadata`.

- Events for model-call start/end and tool-execution start/end, stamped by the shell (the core stays
  clock-free) with durations; response metadata: the model that actually answered, request and
  response IDs, HTTP status and rate-limit headers when the transport has them.
- Enough for an OpenTelemetry subscriber (post-G1) without new hooks; a sketch of that subscriber is
  part of the acceptance.

Done (RFC 0011): `Event::ModelCall(ModelCall)`, `Event::ToolStart`, `Event::ToolDone`, stamped by
`core::observe` (shell); `Meta::request_id` from the header the protocol names;
`StreamEvent::Transport(TransportInfo)` from the HTTP shell, kept in `Response::transport` and
`ModelCall`, never in history. No start event for model calls: `TurnStart` is one, and a span needs
only the call's start time, which `ModelCall` carries. Subscriber sketch: `examples/apps/spans.rs`
(GenAI semantic conventions), tested in `examples/tests/apps.rs`.

### 3.10 Credentials per request

Borrowed from: pi `getApiKey`.

- A profile's key can come from a function called per request (expiring OAuth tokens, rotation);
  the env variable stays the default source. Secrets stay in the redacting key type.

Done (RFC 0012): `Profile::key_from(f)` (called per request, retries included, before sending; an
error fails the request), public `ApiKey` (redacted), and `Profile::built_in(id)` so built-in
providers take a key from code. That last one replaces the never-built `Anthropic::new(key)` of
api.md: one entry point for every provider, no type per vendor.

### 3.11 Opt-in middleware

Borrowed from: AI SDK `extractReasoningMiddleware`, `defaultSettingsMiddleware`.

- `middleware::think_tags(tag)`: splits `<think>…</think>` text into reasoning blocks, for open models
  served behind OpenAI-compatible endpoints (DeepSeek, Qwen on vLLM / SGLang). If a provider always
  needs it, its profile can turn it on as a quirk.
- `middleware::defaults(request)`: fills unset request fields.

Done: `middleware::think_tags(tag)` (`.starts_inside()` for templates that write the opening tag),
built on a pure splitter (`ai::think_split`) with table tests and a chunking property; the same
splitter behind the openai-chat quirks `think_tags` / `think_starts_inside` (no built-in profile turns
them on; that is a provider pull request of its own). `middleware::defaults(request)` with a pure
`fill`. Both are functions used with `.with(..)`, not `Model` methods.

### 3.12 Refresh G1

Re-run the reference apps (2.4) on the M3 API, update the friction log, the API inventory and the
questions in `review/g1.md`; settle the RFC drafts 0005–0009 that M3 absorbed.

Done: apps re-measured (coding agent 12 → 4 framework-only lines; `compact` now uses `core::turns`),
two new apps logged (policies, spans: frictions P.1–P.5, S.1–S.4); `review/g1.md` snapshot, API on
one page, inventory, comparison, friction table and questions 13–18 updated; 0005, 0007, 0009 are
accepted, 0006 and 0008 stay drafts for G1.

**Not borrowed**, and why: default step limits (policy); framework text about tool changes (policy);
durable execution, sessions, task graphs (out of scope: other crates, built on `replay`,
`Committed`, `snapshot`; the journal and resume mechanism durable executors need is M4); UI message streams, code mode, tool search, MCP (integrations or ecosystem
crates, built on 3.3 and 3.5); HMAC-signed approvals (application); OpenTelemetry built in
(a subscriber, post-G1).

**Gate G1 — API review** (see the roadmap in `design/README.md`), after M3.

## Milestone M4 — durable runs (after G1)

M3 left durable execution out of scope (it is a crate of its own). That still holds for the executor:
storage, leases, fencing, restart limits. But the executor cannot be built on the current core: events
are not awaited, so nothing records a call's intent before its code runs, and no entry point starts a
run inside a turn. M4 adds that mechanism, following pi, LangGraph, the AI SDK and Temporal
(RFC 0014): record intent before a call runs and its result before the run takes it; on resume keep
finished results, run again only `Replay::Safe` calls, and hand the rest to the application.
At-least-once, never exactly-once; deduplication stays with the application and the systems it calls.

M4 started before G1 at the maintainer's decision (2026-12-18), so G1 reviews it with the rest of
the API.

Rules for M4, on top of M3's:

- **No policy in the core.** No attempt limit, no storage, no text for interrupted calls; recovery
  policy is the application's, through `Checkpoint::settle`.
- **Crash safety is a property, not an example.** Every step tests "crash at any boundary, resume"
  over generated runs.

### 4.1 Journal hook and checkpoints

Borrowed from: pi durable (intent committed before `execute()`), LangGraph checkpointers.

- `Hooks::journal(Entry)` called and awaited at the boundaries of RFC 0014 (`Committed`, `Compacted`,
  `Response`, `Started`, `Finished`); its timing goes into extension-points.md and runtime.md's hook
  table. An `Err` on `Started` keeps the call from running; on any other entry it fails the run.
- `Checkpoint<M>` as a pure fold over entries; wire v1 for entries and checkpoints, with fixtures.

Acceptance: table tests for every entry's position in the event order; folding a run's entries split
at any point equals folding them whole; no latency or allocation when no layer journals.

Done: `Hooks::journal` and `Agent::journal` (layers in order, the first `Err` ends the chain);
`Entry` (`Committed` with the run's turn and usage, `Compacted`, `Response`, `Started`, `Finished`)
from `Effect::Journal` in the pure core and from the tool task in the shell; `Input::Failed` for a
failed `Finished`; `Checkpoint` (fold, `history`, `turn`, `usage`, `in_doubt`, `settle`); journal
and checkpoint wire v1 with samples. Changed from the RFC draft: `Response` lists every call of the
turn and is followed by the denied calls' `Finished`; `Committed` carries the turn and usage, so a
checkpoint has the run's counters after a turn without tools too. "No allocation" holds without a
`Hooks` layer or a `journal` closure; any `Hooks` layer turns journaling on, as it does for the
other hooks (its default answers `Ok` at once).
### 4.2 Resume

Borrowed from: pi durable (`replay: never | safe`, interrupted calls), LangGraph (in-flight tasks run
again).

- `agent.resume(checkpoint)?`: checked synchronously (unsettled in-doubt `Replay::Never` calls and
  unknown tools are errors at startup), then the stateless run continues inside the open turn.
- `Checkpoint::in_doubt`, `Checkpoint::settle`, `ToolCx::attempt`; `Tool::replay` is read by resume.
- Transitions for a resumed turn in runtime.md's table.

Acceptance: property test: for a generated run, crash at every journal boundary, settle in-doubt
`Never` calls, resume; no `Never` call's code runs twice, every journaled result is kept, the final
history equals an uninterrupted run's given the same model answers.

Done: `Agent::resume(checkpoint) -> Result<Run>` (the stateless run, with the checkpoint's counters),
checked by the pure `core::resume::plan`; `Input::Resume`, `RunTools` with each call's attempt,
`ToolCx::attempt`, `Started { attempt }`; `Tool::replay` read by resume; `Event::Resumed { turns,
usage }` first, then the open turn's `ToolCall` / kept `ToolResult` events, so a resumed stream keeps
the run event rules (`run.turns` discounts `Resumed.turns`). `tests/resume.rs` crashes a two-turn,
three-call run at each of its journal entries (the hook hangs, the run is dropped), settles in-doubt
`send` calls by reconciliation, resumes, and checks the three properties. Changed from the RFC
draft: `Entry::Finished` carries `terminate` (else a resumed turn forgets a tool's request to end the
run); an unstarted call to an unknown tool runs (unknown-tool result) instead of refusing resume;
the open question about a resume event is answered with `Event::Resumed`.

### 4.3 Suspend at approval

Borrowed from: pi parked calls, AI SDK `needsApproval` in `WorkflowAgent`, LangGraph `interrupt`,
OpenAI Agents `RunState` interruptions.

- A run waiting for approval can end with its checkpoint and be resumed with the decision, hours or
  days later, with no process waiting. Its own RFC; it builds on 4.1 and 4.2.

Done (RFC 0015): `Approval::Suspend` (ends the `approve` layer chain like `Deny`); the turn's other
calls run, then `TurnDone`, `Event::Suspended(checkpoint)` and `Outcome::Suspended`, with the turn
uncommitted and queued messages reported `Undelivered::Suspended`; `Entry::Suspended { calls }`
after `Response`; `Checkpoint::{awaiting, decide}`; `resume` refuses undecided calls. A resumed run
with a journal records its open turn again before anything runs, which also puts RFC 0014's
settlements into the journal. A finished call leaves the checkpoint's `started` set (older samples
still read the same). Tests: table tests (suspension with a running call and a queued steer, all
suspended, re-journaling); `tests/suspend.rs` (decide `Allow` after storing the checkpoint as JSON,
`Deny`, `Rewrite` recorded in the history, undecided refused, the journal folds to the event's
checkpoint and holds the decision after resuming); wire samples for the event, entry and
checkpoint.

### 4.4 Reference executor

- `examples/apps/durable.rs`: a file journal, write-ahead, a pi-like policy (interrupted result for
  `Never` calls, a restart limit for `Safe` ones), the run ID in the run context for idempotency keys.
- A guide page in `website/` (production section).

Acceptance: the example kills itself at a boundary and resumes in a test (`examples/tests/apps.rs`).

Done: `examples/apps/durable.rs` (`FileJournal`: the starting checkpoint on the first line, one entry
per line, `sync_data` before the run goes on; `load` drops a last line cut off mid-write and refuses
any other bad line; `Recovery { restart_limit, safe }` settles calls that may not run again with an
"interrupted" result and replay-safe ones past the limit; `RunId` in the run context and
`idempotency_key`; two demo tools: `send`, replay-safe because its outbox keeps one message per key,
and `pay`, not) and the `durable` binary (start with a task, run again without one to resume).
`examples/tests/apps.rs` kills the run at every journal entry in turn, loads the file, applies the
rule, resumes, and checks one payment and one message each; plus the torn-line and recovery-rule
cases. The website's new production page "Durable runs" holds the journal, resume, idempotency,
suspension and the executor; "Persistence" points to it. The framework needed no change.

## After G1 — listed, not planned here

Planned in a revision of this document once G1 passes: remaining core protocols (OpenAI Responses,
Gemini, Bedrock) and hosted variants; the first batch of compatible-endpoint profiles; catalog data
(prices stay out: the framework holds none); middleware behavior beyond the signatures; integrations (MCP, AI SDK UI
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
- [x] 1.4 Extension points
- [x] 1.5 Protocol framework
- [x] 1.6 Wire formats
- [x] 1.7 Conformance framework
- [x] 1.8 Standards in CI
- [x] 1.9 RFC baseline
- [x] Skeleton review (in docs/review/g1.md § 6)
- [x] 2.1 Second protocol: Anthropic Messages
- [x] 2.2 `#[tool]` / `#[tools]`
- [x] 2.3 Testing kit
- [x] 2.4 Reference apps (minimal)
- [x] 2.5 G1 review package
- [x] 3.1 Loop control
- [x] 3.2 Request controls (RFC 0010)
- [x] 3.3 Turn preparation
- [x] 3.4 Tool call lifecycle
- [x] 3.5 Tool results and execution
- [x] 3.6 Run context
- [x] 3.7 Composing hooks
- [x] 3.8 Steering outcomes
- [x] 3.9 Observable runs
- [x] 3.10 Credentials per request
- [x] 3.11 Opt-in middleware
- [x] 3.12 Refresh G1
- [ ] Gate G1
- [x] 4.1 Journal hook and checkpoints (RFC 0014)
- [x] 4.2 Resume (RFC 0014)
- [x] 4.3 Suspend at approval (RFC 0015)
- [x] 4.4 Reference executor
