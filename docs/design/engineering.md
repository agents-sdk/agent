# Engineering, process and governance

## Correctness system

Correctness is the moat that is hardest to copy, so it is a product in its own right: runnable,
reusable, publicly visible.

Conformance tests assert invariants, not text (model output is nondeterministic; protocol behavior must
not be). The invariants are listed in [protocol-v1.md](protocol-v1.md#stream-events-and-ordering); in
addition, a request produced by a cross-model switch must be accepted by the target provider (no 400).

| Method | Input | Frequency | Finds |
| --- | --- | --- | --- |
| cassette replay | recorded raw HTTP / SSE bytes (keys redacted) | every PR | parsing and conversion regressions |
| chunk-split fuzzing | the same recordings, cut at random byte positions | every PR | stream-parsing bugs at chunk boundaries (the most common kind) |
| property tests | randomly generated message histories | every PR | cross-model conversion edge cases |
| real APIs | real endpoints | core nightly, compatible endpoints weekly | vendor-side changes |

- The cassette format is public and stable; community providers and users' own tests use it.
  `agent::testing::Cassette` is the same format.
- Case first, then fix: every provider-related issue first becomes a conformance case or a recording,
  then gets fixed. The number of cases is the thickness of the moat.
- Public capability matrix: the docs site generates provider × model × level with history; regressions
  open issues automatically.

### CI jobs

`.github/workflows/ci.yml`; [stability.md](stability.md#stability-surfaces) maps each surface to its job.

| Job | Runs | Blocks |
| --- | --- | --- |
| `check` (Linux, macOS, Windows) | fmt, clippy, every test (wire, cassette, schema samples, snapshots, architecture, auto traits, public-API allowlist and pub-item counts, conformance cassettes, doctests) | yes |
| `msrv` | `cargo +<rust-version> check` of the library | yes |
| `features` | `cargo hack --feature-powerset` | yes |
| `wasm` | `provider` and `ai` with the protocols on `wasm32-unknown-unknown` | yes |
| `public-api` | `cargo public-api` against `tests/public-api.txt` | yes |
| `semver` | `cargo semver-checks` against the base branch | after the first release |
| `deny` | `cargo deny check` | yes |
| `docs` | docs.rs build, `-D warnings` | yes |
| `build-time` | `ci/build-time.sh`: cold and incremental builds of default features, head against base, median of 3 | yes, over 10% (and over 1 s, below which it is runner noise) |
| `dco` | `ci/dco.sh`: a matching `Signed-off-by` on every non-merge commit | yes |

The toolchain is `rust-toolchain.toml`, a fixed stable release bumped in a pull request of its own;
the MSRV is the separate `msrv` job. Everything in `check` runs locally with the commands in
CONTRIBUTING.md.

## API validation and freeze

An API is hard to change once frozen, so freezing takes five steps:

1. **Prototype** the full public API on one protocol, focusing on: whether the `#[tool]` companion type
   works well in the IDE and in errors, whether the `IntoFuture` call shape is intuitive, and the cost of
   the type-erased `Model`.
2. **Five reference apps** covering the main use cases, each recording lines written only to satisfy the
   framework and other friction:
   1. structured-extraction CLI (`parse::<T>()`, batching)
   2. support service with tools (axum + AI SDK UI frontend)
   3. minimal coding agent (toolbox, approval, context compaction)
   4. document Q&A (retrieval as a tool; the app chooses its vector store)
   5. multi-agent research (`as_tool`, nested events)
3. **External review** by 3–5 Rust developers who maintain well-known crates, in writing, against the
   Rust API Guidelines checklist.
4. **Errors and IDE experience**: `trybuild` compile-fail tests ensure macro errors point at user code
   and read like plain language; rust-analyzer completion and navigation work on macro output.
5. **Freeze conditions**: at least 3 external projects in production; 2 consecutive releases with no
   breaking-change proposals; the checklist fully passes. Then the core modules release 1.0.

After 1.0: cargo-semver-checks in CI; breaking changes only through RFCs, with old APIs deprecated for at
least one minor release first.

## Crate standards

A generic name gets compared with `regex`, `http` and `tokio`. These hold before the first public
release and are checked in CI.

| Area | Standard |
| --- | --- |
| License | MIT |
| MSRV | declared in `rust-version`; at least 6 months behind latest stable; raised only in minor releases and noted in the changelog; a separate MSRV CI job |
| Versioning | cargo-semver-checks; public enums and structs `#[non_exhaustive]`; traits not meant for outside implementation are sealed |
| Dependency budget | a published cap on direct dependencies of default features; TLS via rustls, no OpenSSL by default; cargo-deny for licenses, advisories, duplicate versions |
| Build-time budget | CI records cold and incremental build times of default features; a regression over 10% blocks the merge; the macro crate enables only the `syn` features it needs |
| Safety | `#![forbid(unsafe_code)]`; no `unwrap` / `expect` in library code; fuzz targets for stream parsing and partial JSON |
| Secrets | API keys held in a dedicated type, redacted in `Debug` and logs; auth headers stripped from recordings automatically |
| Docs | `#![deny(missing_docs)]`; at least one runnable example per public item; docs.rs builds with all features and marks the feature each item needs |
| Platforms | Linux / macOS / Windows CI; `provider` and `ai` compile on `wasm32` |
| Performance | benchmarks for stream parsing and agent-loop overhead, results published |
| Security response | `SECURITY.md`, a private disclosure channel; advisories also filed with RustSec |
| Release | release-plz generates the changelog; before 1.0, a minor roughly every 6 weeks, on a public schedule |

## RFCs

Changes to `agent::provider` or the public API go through an RFC in `rfcs/` with at least two weeks of
public discussion. Everything else goes through normal PR review. Until the public preview, only checks
that cost nothing (automated CI) are enforced; RFCs, quarterly metrics and the maintainer structure start
after the preview.

## Governance

Nobody wants to bet a foundational dependency on one person; the structure exists before the first
public release, even if it starts with one person.

| Area | Practice |
| --- | --- |
| Hosting | an independent GitHub org matching the brand; crates.io owners are an org team plus at least 2 people; 2FA required; trusted publishing, no long-lived tokens in CI |
| Maintainers | core group (public API and provider spec), protocol owners (one per core protocol), profile owners (one per vendor); goal of 3 external core maintainers in year one |
| Decisions | provider module and public API changes via RFC; everything else via PR review |
| Contributions | DCO (sign-off on commits), no CLA |
| Code of conduct | the Rust Code of Conduct |
| Neutrality | no default vendor; examples rotate vendors; sponsorships are public and buy no ranking in the matrix and no API privileges |
| Funding | GitHub Sponsors / Open Collective; ask vendors for test credits and CI resources; public accounts |

## Ecosystem strategy: become everyone's dependency

"Most used" ultimately means "most depended on". The proven path is that of `http` and `tower`: become
the shared foundation first, then the first choice.

- `agent::provider` as the shared type layer: almost no dependencies with default features off, always
  the most stable part. Pitch to vendors, gateways and frameworks: implement `Provider` once, be callable
  from every application using `agent`, and earn a conformance badge.
- Two-way adapters with existing frameworks (Rig, async-openai): their users can use `agent` providers
  without migrating, and vice versa. Infiltrate from below instead of replacing head-on.
- Reverse exposure: any model or agent can be served as an MCP server or an OpenAI-compatible HTTP
  endpoint.
- Integrations where Rust apps live: axum (with the AI SDK UI stream), Tauri (desktop template),
  Leptos / Dioxus (Rust frontend examples).
- Vendors maintain their own profiles or community providers; those reaching L5 are marked "certified".
- Migration guides from Rig, aisdk and async-openai.
- Other-language bindings after 1.0; Python first.

## Docs, brand, community

| Entry point | Contents |
| --- | --- |
| docs.rs | complete API reference; concept overview on each module page; an example for every public item |
| Getting started | an agent with a tool running in 5 minutes |
| Guides | models, tools, agents, events, intervention points, testing, deployment — organized by concept |
| Cookbook | 30+ copyable recipes (approval, compaction, fallback, cost cap, MCP, axum streaming, …) |
| Provider matrix | generated, with history |
| Design principles | the reasoning behind every decision; the shared basis for discussions and RFCs (this directory) |
| Templates | `cargo generate` templates: application / provider / toolbox |

- The crate name `agent` is generic and hard to search; give the docs site, org and community a
  memorable, searchable brand name ("<brand>, crate `agent`").
- Docs, RFCs and issue templates are English first, Chinese second. Look for international design
  partners and reviewers.
- GitHub Discussions as the main forum. New vendor profiles are natural good first issues; a monthly
  provider status report.
