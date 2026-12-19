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
| [0005](0005-per-tool-approval.md) | per-tool approval | accepted, amended (plan 3.4) |
| [0006](0006-tool-arguments.md) | tool arguments: a struct as the arguments, borrowed parameters | draft (G1 question 2) |
| [0007](0007-tool-failures-and-results.md) | `ErrorKind::Tool`, `ToolResult::content_text()`, `details` | accepted, amended (plan 3.5) |
| [0008](0008-sub-agents.md) | sub-agents: typed input and nested events | draft (G1 questions 4, 7) |
| [0009](0009-history-turns.md) | history turns for compaction | accepted, amended (plan 3.3) |
| [0010](0010-request-controls.md) | request controls: reasoning effort, tool choice, `top_p`, `seed`, headers, warnings | accepted (plan 3.2) |
| [0011](0011-observable-runs.md) | observable runs: timed model-call and tool events, request IDs, transport info | accepted (plan 3.9) |
| [0012](0012-credentials-per-request.md) | credentials per request: `Profile::key_from`, `ApiKey`, `Profile::built_in` | accepted (plan 3.10) |
| [0013](0013-opt-in-middleware.md) | opt-in middleware: `think_tags`, `defaults`; openai-chat `think_tags` quirks | accepted (plan 3.11) |
| [0014](0014-durable-runs.md) | durable runs: `Hooks::journal`, `Checkpoint`, `Agent::resume`, `ToolCx::attempt` | accepted (plan 4.1, 4.2) |
| [0015](0015-suspend-at-approval.md) | suspend at approval: `Approval::Suspend`, `Event::Suspended`, `Checkpoint::decide` | accepted (plan 4.3) |

RFCs 0005–0009 answer G1 questions from the reference apps' friction log. Milestone M3 settled 0005
(3.4), 0007 (3.5) and 0009 (3.3) and added 0010–0013; those are accepted, and G1 may still change
them. 0006 (tool arguments) and 0008 (sub-agents) stay drafts for the reviewers: each is accepted,
changed or withdrawn at G1. Questions 5, 6 and 8–12 have no draft: the proposal there is to keep the
current design, and the review decides.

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
| 0002 | sub-agents' input and nested events | RFC 0008 (G1) |
| 2.2 | a tool's own failure has no `ErrorKind` | RFC 0007 (accepted, plan 3.5) |
| 2.2 | one struct parameter nests (`{"query": {..}}`) | RFC 0006 (G1) |
| 0002 | an opt-in bound on queues for chatty tools | M2 benchmarks |
| 0002 | `Faux` and event assertions | plan 2.3 |
| 0003 | sealing traits not meant for outside implementation | before 1.0 |
| 0003 | a runtime-neutral timer | RFC 0004 |
| 0003 | per-turn hooks or events only | plan 3.1 / 3.3: `finish_turn` and `prepare` hooks |
| 3.12 | a layer-added approval rule for policy libraries (friction P.2) | G1 |
| 3.12 | `ToolResult::with_text`, `StopReason::as_str()` (friction P.5, S.3) | G1, spec additions |
| 0004 | public `Transport` types, body streaming, timer | RFC 0004 |
| 0015 | suspending at other points (mid-tool input, `finish_turn`) | its own RFC, if needed |
| 0015 | whether a stateful `Agent` takes a resumed run's commits into its conversation | G1 |
| 0014 | resuming sub-agents with their parent | after RFC 0008 |
