# Design

These documents are the design of `agent`. They are the source of truth for what the code should do;
when code and design disagree, one of them is a bug. Changing anything here that touches the public API,
the provider spec, or a stability surface requires an RFC (see [process](engineering.md#rfcs)).

| Document | Contents |
| --- | --- |
| [architecture.md](architecture.md) | layers, modules, features, the agent loop as a pure state machine |
| [communication.md](communication.md) | the seven channels (C1–C7) and the one mechanism behind them: ownership, cancellation, errors, ordering |
| [extension-points.md](extension-points.md) | the traits users and ecosystem crates implement: shapes, call timing, concurrency, object safety, evolution; built-in middleware; events as the history; the stateless run |
| [runtime.md](runtime.md) | the agent run lifecycle: phases, the transition table, turns, tools and approval, steering, abort, hook points |
| [modules.md](modules.md) | module tree, dependency rules, pure/shell files, root and prelude, public API inventory |
| [protocol-v1.md](protocol-v1.md) | the provider spec: messages, stream events, usage, `Provider`, errors, model IDs, wire format |
| [../review/prior-art.md](../review/prior-art.md) | pi and the AI SDK compared with `agent`: the loop, tools, extension mechanisms, the model layer |
| [../review/g1.md](../review/g1.md) | the G1 review package: the API on one page, a comparison, the friction log, the questions for reviewers |
| [conformance.md](conformance.md) | the conformance suite: invariant registry, scenarios, levels and sealing, versioning, runners, proving a level |
| [api.md](api.md) | the user-facing API: models, tools, running agents, hooks, middleware, testing, defaults |
| [providers.md](providers.md) | provider coverage: core protocols, profiles and quirks, capability levels, model catalog |
| [stability.md](stability.md) | stability surfaces, the API and protocol pre-mortem, one-way decisions, the 2.0 plan |
| [engineering.md](engineering.md) | correctness system, API freeze process, crate standards, governance, release |

The order in which this is built is in [`../plan.md`](../plan.md).

## Vision

Writing an agent in Rust: `cargo add agent` is the default nobody has to think about. Other Rust agent
frameworks, model gateways and vendor SDKs are willing to depend on `agent::provider` as a shared type
layer.

North-star metric: the number of crates on crates.io that depend on `agent` directly (reverse
dependencies). Downloads are inflated by CI and transitive use; someone writing `agent` into their own
`Cargo.toml` is the closest measure of "most used".

| Metric | Meaning | First public release | 1 year | 2 years |
| --- | --- | --- | --- | --- |
| Direct dependents | north star | — | half of Rig's at that time | first among Rust agent crates |
| Monthly downloads | adoption | — | same order as Rig | above Rig |
| Providers at L3+ | correctness coverage | 4 protocols + 10 compatible endpoints | 30 | 50+ |
| Community providers | spec adoption | 0 | 10 | 30 |
| Time to first agent | `cargo new` → agent with a tool running | < 5 min | < 5 min | < 5 min |
| Default-feature cold build | "feels standard" | ≤ Rig with equal features | same | same |
| First issue response | trust | < 3 days | < 2 days | < 2 days |
| External maintainers | bus factor | 1 | 3 | 5+ |

Targets are proposals, not research data. Measure Rig, aisdk and ADK-Rust as a baseline before the first
release and recalibrate; publish this table quarterly.

## Positioning

**The standard agent framework for Rust: the foundation layer, made the most stable and the easiest to
use, with correctness that can be verified in public.**

It covers the foundation-layer capabilities of the Vercel AI SDK (versioned provider spec, structured
output, tool approval, middleware, UI stream protocol), Rig (Rust-idiomatic API, embeddings, typed
extraction, WASM), pi (unified-layer correctness: abort with partial results, streamed tool arguments,
cross-model handoff, cost tracking; runtime semantics: fine-grained events, steering) and higher-level
frameworks (sub-agents, human in the loop, guardrails). Heavier capabilities are left to separate
crates.

Differentiation does not come from feature count but from doing the foundation layer properly:

- **Most stable** — spec first, strict semver; stable and `unstable-*` modules are clearly separated.
- **Easiest to use** — few concepts, clear errors, no tricks.
- **Verifiable correctness** — a published conformance suite and a public provider × model matrix.
- **Functional core** — the agent loop is a pure state machine; replay, approval and abort fall out of it.

### Target users (in priority order)

1. People writing agent applications in Rust: CLI/TUI agents, desktop apps (Tauri), high-concurrency
   services that need a single binary and low memory.
2. Teams building harnesses or platforms in Rust who need a stable base and add their own persistence,
   governance and sandboxing on top.
3. Provider authors: model vendors and in-house gateways, who depend on `agent` with default features
   off.
4. Users of other languages (later), through bindings to the same core.

Agents are mostly I/O bound. Users without a need for performance, embedding or single-binary
distribution will stay on TypeScript, so these are the users to serve.

## Core design principles

1. **Stability and ease of use over elegance.** Only patterns Rust users already know. Any design that
   lengthens compiler errors, breaks IDE navigation or moves an error to request time is rejected, even
   if it is shorter.
2. **Foundation layer only.** `provider` (spec) → `ai` (unified calls) → `core` (agent runtime), plus
   tools, testing and a few light integrations. Heavy capabilities are separate crates.
3. **Spec and implementation are separate.** The spec module is as small as possible; changes go
   through RFCs.
4. **Failure still has a result.** Abort, errors and timeouts return partial content, a stop reason and
   the usage known so far.
5. **Not tied to a runtime.** The core does not hard-depend on tokio and the HTTP client is replaceable,
   so the crate can run on WASM and other runtimes.
6. **Events are the only outward interface.** UI, logging, persistence and observability all subscribe
   to the same event stream.

## Scope

How capabilities are assigned: used by nearly every application and tied to model protocols → core;
needed by some applications with light dependencies → feature; protocol or requirements still moving →
`unstable-*`; heavy dependencies or a product category of its own → not in this project.

| Capability | Where | Notes |
| --- | --- | --- |
| text, streaming, structured output, multimodal input (image / PDF) | core | |
| tool calls, agent loop, approval, steering, `as_tool` | core | |
| model middleware: retry, fallback, cache, cost cap | core | plain methods + `Middleware`; never changes the `Model` type |
| embeddings, prompt-cache control | core | |
| context compaction | core hook + default implementation | required for long sessions |
| `snapshot` / `restore` | core | the basis for persistence built on top |
| MCP client, AI SDK UI stream, OTel GenAI | feature (`unstable-*` first) | |
| Batch API | feature | cheaper offline jobs |
| realtime voice, A2A | unstable, after 1.0 | protocols still moving |
| vector-store backends, document loading, retrieval pipelines | not in this project | separate crates |
| workflow / pipeline orchestration, handoff | not in this project | plain Rust + `as_tool` covers most cases |
| session storage, resumable runs, long-term memory | not in this project | build on `snapshot` and the event stream |
| evals, image generation, speech | not in this project | reassess after 1.0 |
| terminal agents, TUIs, built-in tool sets | not in this project | only as `examples/` |
| prompt template engines | not in this project | prompts are Rust strings and types |

We do not aim for a provider *count*; we aim for the number of providers at L3.

## Roadmap and gates

Dates are suggestions; gates matter more. A phase does not start until the previous gate passes,
especially G0 and G1.

| Phase | Time | Work | Gate to leave |
| --- | --- | --- | --- |
| Preparation | month 0–1 | open-source name and IP confirmed; GitHub org, brand, governance files; placeholder release | **G0** compliance: may be open-sourced under the chosen name |
| Prototype | month 1–3 | full public API on one protocol; 5 reference apps; verify the `#[tool]` companion type, call shapes and `Model` cost; written review by 3–5 external Rust developers | **G1** API review passed: errors readable, IDE works |
| Public preview 0.1 | month 3–6 | 4 core protocols at L3+, 10 compatible-endpoint profiles; conformance suite and public matrix; reference apps published as examples; design article; measured competitor baseline | **G2** first 3 external users trying it in real projects |
| 0.x expansion | month 6–12 | 30 providers at L3; middleware, MCP, UI stream, OTel; Rig adapter; docs site and cookbook; 2–3 external maintainers | **G3** freeze: 3 external production projects, 2 consecutive releases with no breaking-change proposals |
| 1.0 | ~month 12 | core modules 1.0; semver promise in force; cargo-semver-checks and deprecation process live | |
| After 1.0 | month 12–24 | 50+ providers at L3, 30 community providers; Python bindings; `unstable-*` graduates one by one | |

Stop-loss rules:

| Gate | If it fails |
| --- | --- |
| G0 compliance | do not open-source; make it internal or reconsider under whose name |
| G1 API review | revise item by item from the review and review again; after two failed rounds, redesign the API |
| G2 external users | 3 months after the preview with no external users: stop adding capabilities, interview 3 potential users, decide whether positioning or reach is the problem |
| G3 freeze | postpone 1.0 but do not stay in 0.x indefinitely; publish a firm 1.0 date |
