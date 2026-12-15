# Stability

Goal: a framework-level stable API and protocol, so that later evolution needs only minor releases.

## Stability surfaces

Breaking changes do not only come from function signatures. Each surface below has dependents and needs
its own promise and its own check.

| Surface | Who depends on it | Cost of breaking it | How it is promised | Guarded by (CI job → check) |
| --- | --- | --- | --- | --- |
| User API (`Agent`, `Model`, `#[tool]`, `Event`) | application developers | compile failures, upgrade cost | semver + cargo-semver-checks + public-API diff | `public-api` (diff of `tests/public-api.txt`); `check` → `tests/public_api.rs` (type allowlist, pub-item counts); `semver`; `docs` |
| Protocol types (`agent::provider`: `Message`, `Content`, `StreamEvent`, `Usage`, `ToolSpec`, `Provider`) | provider authors, other frameworks, gateways | the whole provider ecosystem must re-release | same, evolving slowest; changes go through RFCs | `public-api`; `semver`; `check` → `tests/public_api.rs`; RFC review |
| Protocol semantics (event order, usage accounting, stop-reason mapping, abort behavior) | everyone | same signatures, different behavior — the hardest to notice | spec document + versioned conformance suite | `check` → `provider::order` tests, the conformance suite (`conformance::check` broken-provider cases, `tests/conformance.rs`), the provider suite |
| Serialization (message history, snapshots) | user data stored in databases | old data can no longer be read | format version + old-format samples kept forever | `check` → `tests/wire_v1.rs` (samples in `testdata/wire/v1`) |
| What is sent to the model (tool schemas, default parameters, system-prompt assembly) | behavior of agents in production | no error, but the model behaves differently | snapshot tests of generated output | `check` → insta snapshots (`providers/*/tests/snapshots`, protocol request snapshots) |
| Profile TOML, model catalog, model-ID syntax | contributors, enterprise gateways, user config | configuration stops working | schema version + additions only | `check` → `schema_v1_samples` (`testdata/profile/v1`, `testdata/catalog/v1`), the provider suite |
| Cassette format | user and community tests | test assets become useless | record raw HTTP bytes + format version | `check` → `tests/cassette_v1.rs` (samples in `testdata/cassette/v1`) |
| Feature names, auto traits (`Send` / `Sync`) | every downstream crate | compile failures, often accidental | features additive only; auto traits locked by assertions | `check` → `tests/auto_traits.rs`; `features` (every combination compiles); `public-api` |

Crate standards have jobs too: `msrv` (the declared `rust-version` builds the library), `wasm`
(`provider` and `ai` compile for `wasm32`), `deny` (licenses, advisories, banned crates), `build-time`
(cold and incremental builds of default features, head against base, over 10% fails) and `dco`
(every commit signed off). The toolchain is pinned in `rust-toolchain.toml` and bumped in a pull
request of its own. `semver` reports until the first release of this codebase is published, and
blocks from then on.

## Pre-mortem: protocol

Assume it is 2029, 1.x shipped, but a 2.0 was forced and the ecosystem split. Why?

| # | Failure story | Root cause | Countermeasure (in the design) |
| --- | --- | --- | --- |
| P1 | New content kinds (citations, encrypted reasoning, server-side tool results, audio output) each force a major release of `Content` / `StreamEvent` | closed enums; or `#[non_exhaustive]` structs that provider authors cannot construct | all public enums `#[non_exhaustive]` with an `Unknown { kind, raw }` variant; structs `#[non_exhaustive]` with constructors/builders; fields only added |
| P2 | Adding a required method to `Provider` (embeddings, batch, billing) breaks every third-party implementation | the trait carried capability declarations | one required method, `stream`; new methods always have defaults; capabilities described by data (`ModelInfo`, `Request` fields); separate capabilities get separate traits |
| P3 | `schemars::Schema`, `futures::BoxStream`, `reqwest::Error` in public signatures; their major releases (schemars 0.8 → 1.0 is precedent) force ours | dependency release cadence is not ours | only `std`, `serde` 1.x, `serde_json` 1.x in signatures; own `JsonSchema`, `EventStream`, `Error`; `futures_core::Stream` only as an impl; checked by a public-API allowlist in CI |
| P4 | Semantic drift: whether `input` includes cache hits, whether usage comes at the start or end, the stop reason after abort — each protocol differs; a minor release "fixes" the accounting and users' billing breaks | the spec defined types but not meanings | per-field accounting rules in the spec; the conformance suite is the executable definition, versioned; changing promised semantics is breaking |
| P5 | `provider_options` is either an untyped map (users depend on vendor fields, changes untraceable) or every vendor's typed options are in the spec (spec moves at vendor speed) | the extension point sat in the wrong layer | the spec has only namespaced pass-through JSON; typed `anthropic::Options` etc. live in protocol modules and serialize into it |
| P6 | New paradigms (server-executed tools, stateful sessions with `previous_response_id`, multimodal output, realtime voice) break the "request → one-way stream → client runs tools" assumption | the spec was the lowest common denominator of today | `ToolCall.executor`; opaque `ProviderState`; bidirectional `Content`; realtime voice later as a new trait |
| P7 | Users store history; we rename a field or change enum tagging; old data no longer reads; `#[serde(other)]` only supports unit variants, so unknown content errors | serialization equal to the Rust types | wire v1 defined separately and versioned; read leniently, write strictly; samples kept and verified forever; migration functions, old read paths never removed |
| P8 | Two model-ID syntaxes (`anthropic/…` and `openai-chat:…`); renamed or retired models break user strings | syntax undefined; catalog overwritten | one syntax `<provider or profile>/<model>`; catalog additions only; `retired` entries; aliases permanent |
| P9 | A new quirk makes older versions reject new profiles; shared gateway configs force everyone to upgrade at once | closed quirk enum, no version | `schema = 1`; neutral defaults; unknown quirks warned and ignored unless marked `required` |
| P10 | Cassettes stored our events and had to be re-recorded whenever the event model changed | recorded a derivative instead of the input | record raw HTTP request and SSE bytes + format version; events are re-parsed by current code, so recordings become semantic regression detectors |

## Pre-mortem: user API

| # | Failure story | Root cause | Countermeasure (in the design) |
| --- | --- | --- | --- |
| A1 | An internal `Rc` makes `Agent` / `Prompt` / `EventStream` non-`Send`; every `tokio::spawn` breaks; semver-checks may miss it | auto traits are implicitly public | compile-time assertions for every public type; documented as API |
| A2 | `prompt()` returned `Prompt<'a>` borrowing `&Agent`; moving it to a background task requires `'static` — breaking | a lifetime exposed to save a clone | `Agent` is an `Arc` handle; `Prompt` / `EventStream` own their data and are `'static`; no lifetime parameters on public types |
| A3 | `Tool` used `async fn call`; multi-threaded runtimes later need `Send` futures; adding the bound is breaking and `dyn Tool` is unusable | async fns in public traits cannot gain bounds later | `fn call(..) -> impl Future<Output = ..> + Send` from 1.0; users go through the macro and never see it; type erasure is internal |
| A4 | `Agent<M>` later needs storage or runtime type parameters; every annotation breaks | configuration expressed as type parameters | at most one defaulted type parameter (`Agent<M = Message>`); configuration as values; `Model` erased |
| A5 | Changing default `max_turns`, retries, timeouts, temperature, or `#[tool]` schema order / `Option` handling compiles fine but changes production behavior | defaults and generated output not treated as API | one documented defaults table, changed only in majors; `insta` snapshots of `ToolSpec` and request bodies |
| A6 | Users depend on macro-generated `WeatherArgs` or internal paths; mismatched `agent-macros` and `agent` versions produce references to missing items | macro output had no boundary | one public item (`WeatherTool`); everything else private; only `::agent::__private::*`; exact version pin; attribute keys only added |
| A7 | Users parse vendor events from `Event::Raw`; a vendor change looks like our breaking change | the promise boundary was unclear | `Raw` carries a provider tag and raw JSON, documented as unstable; promote heavily used fields to variants |
| A8 | `compact` moves from "before every request" to "when the window overflows": same signature, different behavior | timing was not part of the contract | timing, order and concurrency of every hook documented and tested; changing timing is breaking — add another hook instead |
| A9 | `unstable-mcp` is renamed to `mcp` on graduation and old configs break; or non-additive features conflict between two dependents | features treated as internal detail | features only added; graduated names keep the old one as an alias; all features additive; CI compiles every combination |

## One-way decisions locked before 1.0

These cannot change within 1.x. All are already in the design; the prototype only calibrates details.
Each is recorded in a baseline RFC; changing one needs a new RFC that supersedes it.

| Decision | Choice | Where | RFC |
| --- | --- | --- | --- |
| model-ID syntax and catalog lifecycle (P8) | `<provider or profile>/<model>`; additions only; `retired` | [protocol-v1](protocol-v1.md#model-ids) | [0001](../../rfcs/0001-provider-spec-v1.md) |
| variant sets of content and events (P1) | `Content`, `StreamEvent`, `StopReason`, `Event` all `non_exhaustive` + `Unknown` / `Raw` | [protocol-v1](protocol-v1.md#messages-and-content) | [0001](../../rfcs/0001-provider-spec-v1.md), [0002](../../rfcs/0002-runtime-and-communication.md) (`Event`) |
| room for new paradigms (P6) | `ToolCall.executor`; opaque `ProviderState`; bidirectional `Content`; realtime voice as a later trait | [protocol-v1](protocol-v1.md#messages-and-content) | [0001](../../rfcs/0001-provider-spec-v1.md) |
| serialization (P7) | wire v1: versioned, lenient read, strict write, samples never deleted | [protocol-v1](protocol-v1.md#wire-v1-serialization-format) | [0001](../../rfcs/0001-provider-spec-v1.md) |
| usage accounting and event order (P4) | per-field accounting table; order rules asserted by the conformance suite | [protocol-v1](protocol-v1.md#usage-accounting) | [0001](../../rfcs/0001-provider-spec-v1.md) |
| trait shapes and `Send` (P2, A3) | `Provider` requires only `stream`; new capabilities = new traits; `Tool::call` returns a `Send` future | [protocol-v1](protocol-v1.md#provider-trait), [api](api.md#macro-expansion) | [0001](../../rfcs/0001-provider-spec-v1.md) (`Provider`), [0003](../../rfcs/0003-extension-points.md) |
| auto traits and lifetimes (A1, A2, A4) | compile-time assertions; no lifetime parameters; at most one defaulted type parameter | [api](api.md#stability-contract-auto-traits-and-defaults) | [0001](../../rfcs/0001-provider-spec-v1.md), [0003](../../rfcs/0003-extension-points.md) |
| defaults (A5) | one defaults table, changed only in majors; request-body snapshots | [api](api.md#stability-contract-auto-traits-and-defaults) | [0002](../../rfcs/0002-runtime-and-communication.md) |
| third-party types allowlist (P3) | `std`, `serde` 1.x, `serde_json` 1.x; own `EventStream`, `JsonSchema`, `Error` | [protocol-v1](protocol-v1.md#structural-rules) | [0001](../../rfcs/0001-provider-spec-v1.md) |
| macro output boundary (A6) | only `WeatherTool` public; hidden `__private`; exact macro version pin | [api](api.md#macro-expansion) | [0003](../../rfcs/0003-extension-points.md) |

## Automated gates

| Check | Guards | When |
| --- | --- | --- |
| cargo-semver-checks | signature-level breakage | every PR |
| cargo public-api diff + third-party type allowlist | public surface changes, foreign-type leaks | every PR |
| auto-trait assertions | `Send` / `Sync` / `'static` | compile time |
| format samples read back (every historical version of messages, snapshots, profiles, cassettes) | serialization compatibility | every PR; samples never deleted |
| `ToolSpec` and request-body snapshots | what is sent to the model | every PR |
| conformance suite (versioned) | protocol semantics | recordings every PR; real APIs on schedule |
| all feature combinations compile | additive features | nightly |

## If a 2.0 is ever needed

- **The semver trick.** After releasing 2.0, publish a final 1.x that depends on 2.0 and re-exports the
  unchanged protocol types. Crates on 1.x and 2.0 then share the same `Message` and `Provider`, and the
  ecosystem does not split. This only works if the protocol types are identical across the two majors —
  another reason the protocol layer is more conservative than the user API.
- **Cost of a single crate.** Protocol types and user API share a crate, so a user-API major also makes
  provider authors re-release. The semver trick mitigates this. If before 2.0 the two layers turn out to
  evolve at very different speeds, consider splitting `agent::provider` into its own crate re-exported
  by `agent`. This is a reserved option, not a plan.
- **Deprecation.** Anything to be removed carries `#[deprecated]` with a replacement for at least one
  full minor cycle and is removed only in the next major.
