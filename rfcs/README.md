# RFCs

Changes to the public API or the provider spec start here. Copy `0000-template.md`, open a PR, and
allow at least two weeks of public discussion once the project is public.

## Status

An RFC is **draft** (open for discussion), **accepted** (the design follows it), **superseded** (by a
later RFC, which links it) or **withdrawn**. Accepted RFCs are not edited except to link the RFC that
supersedes them. **Baseline** RFCs record decisions made before the process existed; later RFCs change
them like any other.

| RFC | Title | Status |
| --- | --- | --- |
| [0001](0001-provider-spec-v1.md) | provider spec v1 | accepted (baseline) |
| [0002](0002-runtime-and-communication.md) | runtime and communication | accepted (baseline) |
| [0003](0003-extension-points.md) | extension points | accepted (baseline) |
| [0004](0004-public-transport.md) | a public `Transport` | draft |

Every one-way decision in [stability.md](../docs/design/stability.md#one-way-decisions-locked-before-10)
names the RFC that records it.

## Open questions

The unresolved questions of every RFC, in one place before milestone M2:

| From | Question | Settled in |
| --- | --- | --- |
| 0001 | abort and cancellation as conformance invariants | sealing L3 |
| 0001 | realtime and voice as a later trait | after 1.0 |
| 0001 | xAI `cost_in_usd_ticks` read by name in the `openai-chat` mapper; should be a quirk | a protocol PR |
| 0001 | `EmbedRequest` before the first embedding protocol | the first embedding protocol |
| 0002 | sub-agents (`as_tool`) and their nested events (`.describe(..)` landed in 2.2) | plan 2.4, reference app 5 (multi-agent research) |
| 2.2 | a tool's own failure has no `ErrorKind`; it is wrapped as `Provider`. An `ErrorKind::Tool` would be a spec addition | G1 review |
| 2.2 | one struct parameter nests (`{"query": {..}}`); a `#[tool(flatten)]` or "the only parameter is the arguments" rule | G1 review, from the reference apps |
| 0002 | an opt-in bound on queues for chatty tools | M2 benchmarks |
| 0002 | `Faux` and event assertions | plan 2.3 |
| 0003 | sealing traits not meant for outside implementation | before 1.0 |
| 0003 | a runtime-neutral timer | RFC 0004 |
| 0003 | per-turn hooks or events only | M2 reference apps |
| 0004 | public `Transport` types, body streaming, timer | RFC 0004 |
