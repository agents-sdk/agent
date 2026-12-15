# RFC 0001: provider spec v1

- Start date: 2026-12-15
- Status: accepted (baseline)
- Affects: provider spec (`agent::provider`), wire format, conformance suite, profile and catalog schemas

## Summary

Records the provider spec as of the end of milestone M1 as the v1 baseline: the types every provider
produces and consumes, their semantics, their serialized form, and the suite that defines them
executably. It is a baseline RFC: it proposes nothing new, it makes the existing design the
reference that later RFCs change. The normative text is [protocol-v1.md](../docs/design/protocol-v1.md),
[providers.md](../docs/design/providers.md) and [conformance.md](../docs/design/conformance.md).

## Motivation

The spec is the part of the project with the most dependents (provider authors, gateways, other
frameworks) and the slowest evolution. AGENTS.md requires every addition to `agent::provider` to go
through an RFC. The types were designed before the RFC process existed, and plan steps 1.5–1.7 added
to them (`Level`, `ModelInfo.level`, serialization of `StreamEvent` and `Usage`); this RFC is the record
those additions are measured against.

## Design

**Structural rules.** Every public enum is `#[non_exhaustive]` with an `Unknown` variant that keeps
unrecognized data; every public struct is `#[non_exhaustive]` and built through constructors; public
signatures use only `std`, `serde` 1.x and `serde_json` 1.x (`Json`), plus the spec's own
`EventStream`, `JsonSchema` and `Error`; every type is `Clone + Debug + Send + Sync + 'static`.

**Types.**

| Area | Types |
| --- | --- |
| messages | `Message`, `Role`, `Content` (`Text`, `Reasoning`, `Media`, `ToolCall`, `ToolResult`, `Unknown`), `Meta`, `ProviderState`, `ToolCallId` |
| requests | `Request`, `ToolSpec`, `JsonSchema`, `ModelId` (`<provider or profile>/<model>`) |
| responses | `StreamEvent` (`Start`, `TextDelta`, `ReasoningDelta`, `ToolCallStart/Delta/End`, `BlockDone`, `Usage`, `Stop`, `Unknown`), `StopReason`, `Usage` |
| providers | `Provider` (one required method, `stream`), `EventStream`, `ModelInfo`, `Level`, `Embedder` (signature) |
| errors | `Error` with `kind() -> ErrorKind`, `partial()`, `retry_after()`, `provider()`, `request_id()` |
| version | `SPEC_VERSION = 1` |

**Semantics.**

- Event order: `Start` first, exactly one `Stop` last; deltas per `index` contiguous and closed by
  `BlockDone`; tool-call deltas between `ToolCallStart` and `ToolCallEnd`; `Usage` never decreases,
  the last is final; an abort ends with `Stop { Aborted }` and a prefix of the streamed content.
- Usage: `input` excludes cache reads and writes; `output` includes reasoning; `cost` only when the
  provider reports it or a pricing middleware sets it.
- `ToolCall.executor` separates client-run from provider-run tools; `ProviderState` is read only by
  its producer. Cancelling is dropping the stream.
- Capability levels L1–L5 (`Level`) rate a provider × model pair; `ModelInfo.level` carries the
  rating, backed by a recording.

**Serialization.** Messages, stream events, agent events, snapshots and cassettes have wire format v1:
`"v": 1`, lenient read (unknown types kept as `Unknown` / `Raw`), strict write, samples kept forever
under `agent/testdata/`.

**Profiles and catalog.** Profile schema v1 and catalog schema v1 (`schema = 1`), the
`agent/providers/<id>/` directory as the unit of a provider, quirks as the only place vendor
differences live.

**Conformance.** The suite versioned with `SPEC_VERSION`: invariant registry with stable IDs, sealed
levels (L1 and L2 today), one runner over live or recorded models, `conformance!` for third parties.

## Stability impact

This RFC defines the surfaces; changes to any of them after it are additions only (new variants, new
fields, new traits, new invariants at unsealed levels) and each needs its own RFC. Removing or
changing the meaning of anything listed here is a new spec version.

## Alternatives

- **Derive-based serialization.** Rejected: `#[serde(other)]` only supports unit variants, so unknown
  content could not be kept; hand-written wire code with samples keeps old data readable forever.
- **A provider trait with many methods (`complete`, `stream`, `embed`, …).** Rejected: every new
  method breaks or burdens implementors. One required method; new capabilities are new traits.
- **Typed vendor options in the spec.** Rejected: vendor fields leak into the most stable module.
  Vendor options go through namespaced `provider_options` JSON; typed structs live in protocol modules.
- **Prices in the catalog.** Rejected (PR #10): prices change weekly and differ by contract; `cost` is
  set by the provider or by an application's pricing middleware.
- **Levels as self-declared metadata.** Rejected: a level counts only when a recording reaches it.

## Unresolved questions

- Abort and cancellation as conformance invariants: they need the runner to drop a stream mid-way;
  part of sealing L3.
- Realtime and voice: a later trait, not a change to `Provider`; shape undecided.
- The xAI `cost_in_usd_ticks` field is read by name in the `openai-chat` response mapper; it should
  become a quirk (a protocol pull request of its own).
- `Embedder` has a signature and no implementation; the first embedding protocol may refine
  `EmbedRequest` before it is used.
