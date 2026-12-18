# Friction log (plans 2.4 and 3.12)

The reference apps are written against the public API only. This file records, per app, the lines
written only to satisfy the framework and every point where the API got in the way. It is an input to
the G1 review (`docs/plan.md` 2.5), not a to-do list: each entry says what was felt, and a candidate,
without deciding.

Lines are counted in `apps/*.rs` (the app logic); the binaries' terminal code is not counted.

## Re-measured on the M3 API (plan 3.12)

| App | Lines (2.4 → 3.12) | Framework-only lines (2.4 → 3.12) | What changed |
| --- | --- | --- | --- |
| 1 structured extraction | 73 → 73 | 3 → 3 | nothing in M3 touched it; 1.1 and 1.2 stand |
| 3 coding agent | 140 → 129 | 12 → 4 | per-tool approval (3.4, 3.5) removed the name filter and the `Arc` (9 lines); `core::turns` (3.3) replaced the hand-written turn rule; one line is new: `.approve(move \|call, _\| approve(call))`, which drops the run context (3.6) the app does not use |
| 5 multi-agent research | 65 → 65 | 8 → 8 | RFC 0008 (nested events) is still a draft for G1 |
| policies (new, 3.7) | 62 | 6 | two policy libraries layered over app 3 |
| spans (new, 3.9) | 110 | 0 | an OpenTelemetry subscriber built from events alone |

The four framework-only lines left in app 3: the second `impl` block for the helper `resolve` (2,
friction 3.4), the `compact` closure wrapper (1), and the context-dropping `approve` adapter (1, P.4).

## App 1: structured extraction (`apps/extract.rs`, 73 lines)

Framework-only lines: **3**: the `Schema` derive next to `Deserialize`, and the `use agent::Schema`.

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| 1.1 | Running many calls at once and keeping input order took 15 lines (semaphore, `JoinSet`, re-sort). The library leaves the number of calls in flight to the app (no default), which is right, but every batch app writes these lines. | `extract_all` | A cookbook recipe, not a library feature; or a `Model::batch(prompts, at_once)` *mechanism* taking the limit as a required argument. |
| 1.2 | `parse::<T>()` is strict: an answer in a Markdown code fence, which models without a native structured-output mode often write, is a `Decode` error. Not hit with `Faux`; expected live on endpoints whose quirk is `structured_output = "none"`. | — | Leave strict (repair is policy); document that such endpoints need a prompt or a middleware. Measure live in G1. |
| 1.3 | A failed document's raw answer is reachable (`Error::partial()`), which made the error handling one line. | — | (worked well) |
| 1.4 | The record type needs three derives (`Deserialize`, `Serialize`, `Schema`). Two are serde's and the app's own choice; `Schema` is the framework's. | `Contact` | Accept: one derive, no schema crate in the app's dependencies. |

## App 3: minimal coding agent (`apps/coding.rs`, 140 lines)

Framework-only lines: **12**: the `Arc` around the approval closure and the `async move` adapter
that filters by tool name (9), the separate `impl` block for the non-tool helper `resolve` (2), and
the `compact` closure wrapper (1).

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| 3.1 | Approval is all-or-nothing: the hook sees every call, so the app filters by name and wraps its own closure in an `Arc` to move it into each future. Most apps approve a few tools, not all. | `coding_agent` | Per-tool approval at registration (`.tool(WriteFileTool.needs_approval())`), or an `.approve` that takes the tool names. Both keep the hook. |
| 3.2 | Compaction has to know a protocol rule: a kept history must not separate a tool result from its call, so the app starts its tail at a user message. The rule is the library's knowledge, enforced nowhere. | `compact` | A pure helper that splits a history at turn boundaries (`history::turns(&[M])`), or a check that refuses a compacted history which breaks a call/result pair. |
| 3.3 | Tool parameters must be owned (`String`), which clippy's `needless_pass_by_value` (pedantic) flags when the method only reads them. | (app 5's `lookup` too) | The macro cannot add an `allow` to the user's function, which it leaves untouched. Document the `allow`; or take `&str` parameters by generating an owned field and borrowing it in the call. |
| 3.4 | Every method of a `#[tools]` block is a tool, so a private helper needs a second `impl` block. | `Workspace::resolve` | Accept (explicit), or `#[tool(skip)]`. |
| 3.5 | Tool errors as `Result<_, String>` read naturally: the `String` is what the model sees. | — | (worked well) |

Status (M3): 3.2 is answered by plan 3.3 (`core::turns` and the history check); `compact` now keeps
whole turns with `core::turns` instead of its own rule. 3.1 is answered by plan 3.4
(`tool.needs_approval()`) and 3.5 (`#[tool(needs_approval)]` inside a `#[tools]` set): `coding_agent`
passes its `approve` closure through, without a name filter or an `Arc`. X.1 and X.3 are answered by
3.5 (`ToolResult::content_text()`, `ErrorKind::Tool`). 3.3, 3.4 and 1.1 are open; 3.3 is RFC 0006.

## App 5: multi-agent research (`apps/research.rs`, 65 lines)

Framework-only lines: **8**: decoding a nested event from `ToolProgress` data (`nested`).

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| 5.1 | A UI decodes each nested event itself (`serde_json::from_value::<Event>(data)`), and a tool's own progress data and a sub-agent's event look the same until decoded. | `nested` | `Event::nested(&self) -> Option<Event>` on `ToolProgress`; or a marker in the data. |
| 5.2 | Nested events carry the call ID, not the sub-agent's name; a UI maps IDs to names from the earlier `ToolCall`. | — | Accept (the `ToolCall` has it), or put the tool name in `ToolProgress`. |
| 5.3 | `as_tool` takes only `task`. A sub-agent that needs structured input (a list of sources) cannot say so. | — | `as_tool` with a `Schema` type for the arguments, rendered into the sub-agent's first message by a closure the caller writes. |
| 5.4 | Testing a team needed one `Faux` per agent, which made each agent's script readable. | tests | (worked well) |

## App: policy libraries (`apps/policies.rs`, 62 lines; plan 3.7)

Two libraries, `protect` (an `approve` layer) and `redact` (an `after_tool` layer), each a
`fn(Agent) -> Agent`, installed over the coding agent. Framework-only lines: **6**: the `async move`
adapters of the two closures (2), and rebuilding a redacted `ToolResult` to keep its `is_error` (4).

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| P.1 | Layers composed as documented: installing a policy never removed the app's own `approve`. | — | (worked well) |
| P.2 | `protect` can guard only the calls that reach approval, which are the tools the app marked. A policy library cannot stop a read of `.env`, because reads are not marked. | `protect` | Accept (approval is the app's choice of tools); or an approval rule a layer can add (`Agent::needs_approval_if(rule)`) so a policy marks calls itself. |
| P.3 | Order matters and is the installer's: installed after the app, `protect` lets the person be asked first, then denies. | `coding.rs` | Accept and document (done in runtime.md § Layers). |
| P.4 | The `approve` closure takes `(call, context)`; an app that does not use the run context writes an adapter. | `coding_agent` | Accept: one argument shape for every per-call hook. |
| P.5 | Changing a result's text means rebuilding the `ToolResult` and copying `is_error` by hand. | `redact` | `ToolResult::with_text(..)` keeping the other fields (a spec addition, RFC). |

## App: telemetry spans (`apps/spans.rs`, 110 lines; plan 3.9)

An OpenTelemetry subscriber sketch: run events folded into `chat {model}` and `execute_tool {name}`
spans named by the GenAI semantic conventions. Framework-only lines: **0**.

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| S.1 | Every span's start and end come from the events; no hook and no clock in the subscriber. | — | (worked well) |
| S.2 | There is no event for the start of a run, so a parent span has no start time of its own (the sketch has no parent span). | — | Accept (the first `ModelCall.started` is close), or `TurnStart` with a time. |
| S.3 | `gen_ai.response.finish_reasons` wants the stop reason's name; `StopReason` has no `as_str()`, so the sketch prints `Debug`. | `on` | `StopReason::as_str()` returning the wire name. |
| S.4 | A tool span's error flag comes from the `ToolResult` that follows `ToolDone`, so the subscriber patches a finished span. | `on` | Accept, or `is_error` on `ToolDone`. |

## Across the apps

| # | Friction | Candidate |
| --- | --- | --- |
| X.1 | Tests read a tool result's text with `format!("{:?}", result.content)`: there is no text accessor on `ToolResult`. | `ToolResult::text()`, as `Message::text()`. |
| X.2 | The apps depend on `serde` (derives) and `serde_json` (`json!` in tests) directly. | Accept: both are allowed in public signatures and every Rust user has them. |
| X.3 | No `ErrorKind` fits a tool's own failure (it is wrapped as `Provider`; `rfcs/README.md`). Not visible in the apps, because the model sees only the message. | `ErrorKind::Tool`, via RFC. |
