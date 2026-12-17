# Friction log (plan 2.4)

The reference apps are written against the public API only. This file records, per app, the lines
written only to satisfy the framework and every point where the API got in the way. It is an input to
the G1 review (`docs/plan.md` 2.5), not a to-do list: each entry says what was felt, and a candidate,
without deciding.

Lines are counted in `apps/*.rs` (the app logic); the binaries' terminal code is not counted.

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

Status (M3): 3.2 is answered by plan 3.3 (`core::turns` and the history check). 3.1 is answered by plan
3.4 (`tool.needs_approval()`) and 3.5 (`#[tool(needs_approval)]` inside a `#[tools]` set):
`coding_agent` now passes its `approve` closure straight through, without a name filter or an `Arc`. X.1 and X.3 are
answered by 3.5 (`ToolResult::content_text()`, `ErrorKind::Tool`).

## App 5: multi-agent research (`apps/research.rs`, 65 lines)

Framework-only lines: **8**: decoding a nested event from `ToolProgress` data (`nested`).

| # | Friction | Where | Candidate |
| --- | --- | --- | --- |
| 5.1 | A UI decodes each nested event itself (`serde_json::from_value::<Event>(data)`), and a tool's own progress data and a sub-agent's event look the same until decoded. | `nested` | `Event::nested(&self) -> Option<Event>` on `ToolProgress`; or a marker in the data. |
| 5.2 | Nested events carry the call ID, not the sub-agent's name; a UI maps IDs to names from the earlier `ToolCall`. | — | Accept (the `ToolCall` has it), or put the tool name in `ToolProgress`. |
| 5.3 | `as_tool` takes only `task`. A sub-agent that needs structured input (a list of sources) cannot say so. | — | `as_tool` with a `Schema` type for the arguments, rendered into the sub-agent's first message by a closure the caller writes. |
| 5.4 | Testing a team needed one `Faux` per agent, which made each agent's script readable. | tests | (worked well) |

## Across the apps

| # | Friction | Candidate |
| --- | --- | --- |
| X.1 | Tests read a tool result's text with `format!("{:?}", result.content)`: there is no text accessor on `ToolResult`. | `ToolResult::text()`, as `Message::text()`. |
| X.2 | The apps depend on `serde` (derives) and `serde_json` (`json!` in tests) directly. | Accept: both are allowed in public signatures and every Rust user has them. |
| X.3 | No `ErrorKind` fits a tool's own failure (it is wrapped as `Provider`; `rfcs/README.md`). Not visible in the apps, because the model sees only the message. | `ErrorKind::Tool`, via RFC. |
