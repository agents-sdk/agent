# Modules

The module tree, what each module is responsible for and hides, how modules may depend on each other,
and the inventory of every public item. Enforced by `agent/tests/architecture.rs` and by the public-API
snapshot (`agent/tests/public-api.txt`) checked in CI.

## Tree

```
agent                      crate root: the names most users need (see "Root and prelude")
├── provider               spec v1: the types every provider, framework and gateway shares
├── ai                     unified model calls                                   feature `ai`
│   ├── (model, prompt, response)   Model, Prompt, Response, ResponseStream, TextStream
│   ├── middleware         Middleware, Next, from_fn (channel C6)
│   ├── providers          built-in providers (one directory each), profiles, catalog, ID resolution  (internal)
│   ├── protocols          the protocol table, `Endpoint`, the one HTTP shell    (internal)
│   ├── protocols/*        one module per wire protocol, pure                    (internal)
│   ├── accumulate         events → message, pure                                (internal)
│   ├── normalize          provider output → spec ordering, pure                 (internal)
│   ├── think_split        `<think>` text → reasoning blocks, pure               (internal) step 3.11
│   ├── sse                server-sent-events decoding, pure                     (internal)
│   ├── schema             Schema: a type's JSON Schema (tool arguments, `parse::<T>()`) — pure
│   └── http               the HTTP shell and Transport                          (internal; RFC 0004)
├── core                   the agent runtime                                     feature `core`
│   ├── event              Event, Summary, Outcome, the C3 fold — pure
│   ├── run_stream         RunStream (channel C3)
│   ├── tool_cx            ToolCx (channel C5)
│   ├── context            RunContext: values a run carries for tools and hooks — pure   step 3.6
│   ├── control            control messages (channel C4)                         (internal)
│   ├── delivery           Delivery, Undelivered: what became of a queued message — pure   step 3.8
│   ├── steering           Steering: the handle steer/interrupt/follow_up return          step 3.8
│   ├── observe            the run's clock: ModelCall, ToolStart, ToolDone events — shell  step 3.9
│   ├── agent              Agent, Run, RunFuture
│   ├── sub_agent          Agent::as_tool: an agent as another's tool
│   ├── message            AppMessage — pure
│   ├── tool               Tool, Output
│   ├── approval           Approval — pure
│   ├── hooks              Hooks; the layers an agent collects                  step 1.4, 3.7
│   ├── layers             how hook layers combine, one step per hook — pure    step 3.7
│   ├── turn               Turn, Decision: what finish_turn sees and answers — pure   step 3.1
│   ├── prepare            Upcoming, Prepared: what prepare sees and changes — pure    step 3.3
│   ├── history            turns(); the rule a replaced history keeps — pure          step 3.3
│   ├── step               Config, RunState, Input, Effect, step — pure          (internal)
│   └── drive              the async shell that interprets effects              (internal)
├── testing                Faux models, cassettes, event assertions              feature `testing`, steps 1.6, 2.3
├── conformance            the provider conformance suite                         feature `conformance`, step 1.7
├── mcp, ui_stream, otel   integrations, subscribers of the event stream         `unstable-*`, after G1
└── __private              items used only by macro output; hidden, no stability promise
agent-macros               #[tool], #[tools]; re-exported by `agent`, never depended on directly
```

The local module `agent::core` shadows the `core` crate inside this crate. Library code always writes
`std::…`; generated code writes `::core::…`.

## What each module hides

| Module | Interface | Hides |
| --- | --- | --- |
| `provider` | data types, `Provider`, `EventStream` | nothing on purpose: it *is* the contract; kept minimal |
| `ai` | `model(..)`, `Model`, `Prompt`, responses and streams | wire protocols, SSE, quirks, usage accounting, normalization, accumulation, HTTP, keys, profiles |
| `core` | `Agent`, run handles, `Event`, `Tool`, `Hooks` | the state machine, tool scheduling, queues, cancellation, task ownership, event reduction |
| `testing` | `Faux`, `Cassette`, assertions | recording and replay mechanics |
| `conformance` | `conformance!` | the invariant registry, runners, level computation |

## Dependency rules

Modules depend only downward. Integrations depend only on public items.

| Module | May use |
| --- | --- |
| `provider` | std, serde, serde_json, futures-core |
| `ai` | `provider` |
| `core` | `provider`, `ai` |
| `testing` | `provider`, `ai`, `core` (public items) |
| `conformance` | `provider`, `ai`, `testing` |
| `mcp`, `ui_stream`, `otel` | public items of everything above |

## Pure and shell code

Every source file is classified as **pure** or **shell** (or test). Pure files contain the decisions:
no async, no IO, no clock, no environment, no randomness, no shared mutable state. Shell files only
carry out what pure code decided. The architecture test holds an explicit list; a new file fails the
test until it is classified, so the decision is made in review.

| Kind | Files (today) |
| --- | --- |
| pure | `provider/{error,event,ids,message,model,order,request,wire}.rs`, `ai/{accumulate,normalize,sse,think_split}.rs`, `ai/providers/{mod,catalog,profile,registry}.rs`, `ai/protocols/{mod,endpoint,quirk,pipeline}.rs`, `ai/protocols/*/{mod,request,response,error,quirks}.rs`, `ai/schema.rs`, `core/{approval,context,delivery,event,layers,message,snapshot,step,wire}.rs`, `testing/{tape,script,rules}.rs`, `conformance/{registry,scenario,check,report}.rs` |
| shell | `lib.rs`, `provider/{mod,pipe,stream}.rs`, `ai/{mod,model,profile,prompt,response,http,key,time}.rs`, `ai/middleware/{mod,budget,cache,defaults,fallback,retry,think_tags,timeout}.rs`, `provider/embed.rs`, `ai/protocols/shell.rs`, `core/{mod,agent,control,drive,hooks,observe,run,run_stream,steering,tools,tool_cx}.rs`, `testing/{mod,cassette,faux,transcript,call}.rs`, `conformance/{mod,run}.rs` |
| test | `**/*_tests.rs`, and everything after `#[cfg(test)]` in a file |

## Root and prelude

The crate root re-exports only what most programs name: today `Error`, `ErrorKind`, `Message`,
`Result`, `Model`, `model`, `Profile`, `Prompt`, `PromptFuture`, `Response`, `ResponseStream`, `TextStream`,
`Event`, `RunStream`, `Snapshot`, `Summary`, and the `tool` / `tools` macros; later `Agent` and `Tool`. Everything else stays in its module.

`agent::prelude` holds the root names plus the traits needed for method syntax (`Provider`; later
`Tool`, `AppMessage`). `use agent::prelude::*;` is the only import examples need.

## Features → modules

| Feature | Enables |
| --- | --- |
| (always) | `provider`, root re-exports of `provider` types |
| `ai` | `ai` without any protocol |
| `openai`, `anthropic`, `google` | that protocol inside `ai` |
| `reqwest` | the default HTTP client; with a protocol, `agent::model` |
| `core` | `core` |
| `macros` | `#[tool]`, `#[tools]`, `#[derive(Schema)]` (brings `core` and serde's derive) |
| `testing`, `conformance` | those modules |
| `unstable-mcp`, `unstable-ui-stream`, `unstable-otel` | those modules (after G1) |

## Public API inventory

Every public item, where it lives, and where its contract is defined. **Present** items exist in code
and in the public-API snapshot. **Planned** items are assigned to the plan step that introduces them;
names marked *provisional* are settled in that step. A public item that is in code but not here fails
review.

### Present

| Item | Module | Kind | Tier | Contract |
| --- | --- | --- | --- | --- |
| `Message`, `Role`, `Meta`, `ProviderState` | `provider` | data | stable | protocol-v1 § Messages |
| `Content`, `Text`, `Annotation`, `Media`, `MediaSource`, `Reasoning`, `ToolCall`, `ToolResult`, `Executor`, `Unknown` | `provider` | data | stable | protocol-v1 § Messages |
| `StreamEvent`, `StopReason`, `Usage` | `provider` | data | stable | protocol-v1 § Stream events, § Usage |
| `Request`, `ToolSpec`, `JsonSchema` | `provider` | data | stable | protocol-v1 § Provider trait |
| `ModelId`, `ToolCallId` | `provider` | id | stable | protocol-v1 § Model IDs |
| `Error`, `ErrorKind` | `provider` (root) | error | stable | protocol-v1 § Errors |
| `Provider`, `ModelInfo` | `provider` | trait, data | stable | protocol-v1 § Provider trait |
| `Effort`, `ToolChoice`, `Warning`; `ModelInfo::efforts` | `provider` | data | stable | protocol-v1 § Request controls (RFC 0010) |
| `Level` | `provider` | data | stable | protocol-v1 § Capability levels |
| `EventStream`, `EventSender`, `StreamClosed` | `provider` | channel C1 | stable | protocol-v1 § Provider trait; communication (1.2) |
| `Json`, `SPEC_VERSION` | `provider` | alias, const | stable | protocol-v1 |
| `Model`, `Prompt`, `PromptFuture` | `ai` (root) | handle, builder | stable | api § Models and input |
| `Response`, `ResponseStream`, `TextStream` | `ai` (root) | data, channel C2 | stable | api § Models and input; communication (1.2) |
| `model` | `ai` (root) | fn | stable | api § Models and input; providers § Model catalog |
| `Model::{info, level}` | `ai` | accessors | stable | protocol-v1 § Capability levels; providers § Model catalog |
| `Profile` (`from_toml`, `built_in`, `id`, `warnings`, `key`, `key_from`, `base_url`, `model`) | `ai` (root) | builder | stable | providers § The profile model, § Profile schema v1 |
| `ApiKey` (`new`; redacted `Debug`) | `ai` (root) | data | stable | providers § The profile model |
| `Model::with`; `Middleware`, `Next`, `from_fn` | `ai`, `ai::middleware` | channel C6 | stable | communication § C6 |
| `Model::{retry, fallback, cache, budget, timeout}`; `Retry`, `Budget`, `Cache`, `MemoryCache`, `Timeout` (`tokio`) | `ai`, `ai::middleware` | middleware | stable | extension-points § Built-in middleware |
| `think_tags`, `ThinkTags` (`starts_inside`), `defaults`, `Defaults` | `ai::middleware` | middleware | stable | extension-points § Built-in middleware |
| `Embedder`, `EmbedRequest`, `Embeddings`, `EmbedFuture` | `provider` | trait, data | stable (no implementation yet) | extension-points § Embedder |
| `Event<M = Message>`, `Summary`, `Outcome` | `core` (root: `Event`, `Summary`) | data | stable | communication § C3; extension-points § Events |
| `RunStream<M = Message>` | `core` (root) | channel C3 | stable | communication § C3 |
| `ToolCx` | `core` (root) | channel C5 | stable | communication § C5 |
| `Agent<M = Message>` (`run`, `prompt`), `Run<M = Message>`, `RunFuture` | `core` (root) | handle, run handle | stable | runtime § Agent and Run; api § Running an agent |
| `AppMessage` | `core` | trait | stable | extension-points § AppMessage |
| `Tool`, `Output`, `ToolSet`, `Tools`, `tool::from_fn`, `Tool::describe` | `core` (root: `Tool`, `Output`, `ToolSet`, `Tools`) | trait, data, fn | stable | extension-points § Tool and ToolSet |
| `Prompt::parse::<T>()` | `ai` | method | stable | api § Models and input |
| `Agent::as_tool` | `core` | method | stable | runtime § Sub-agents |
| `Schema` (trait and derive), `#[tool]`, `#[tools]` | `ai` (root) and `agent-macros` (re-exported at the root) | trait, macros | stable | api § Macro expansion |
| `Hooks<M = Message>` | `core` (root) | trait | stable | extension-points § Hooks |
| `Upcoming<M = Message>`, `Prepared<M = Message>`, `turns` | `core` | data, fn | stable | extension-points § Hooks; runtime § Transition table |
| `Turn`, `Decision<M = Message>` | `core` | data | stable | extension-points § Hooks; runtime § Transition table |
| `Approval` (`Allow`, `Deny`, `Rewrite`) | `core` (root) | data | stable | runtime § Transition table |
| `Tool::{exclusive, is_exclusive, replayable, replay}`, `Replay`; `Output::{error, with_details}`; `ToolResult::{details, content_text}`; `ErrorKind::Tool` | `core`, `provider` | trait methods, data | stable | extension-points § Tool and ToolSet (RFC 0007) |
| `Tool::{needs_approval, needs_approval_if}` | `core` | trait methods (defaulted) | stable | extension-points § Tool and ToolSet (RFC 0005) |
| `Snapshot<M = Message>`, `Agent::{snapshot, restore}` | `core` (root: `Snapshot`) | data, methods | stable | runtime § Snapshots; protocol-v1 § wire v1 |
| `Entry<M = Message>`, `Checkpoint<M = Message>`, `Hooks::journal`, `Agent::{journal, resume}`, `ToolCx::attempt`, `Event::Resumed`; `Approval::Suspend`, `Outcome::Suspended`, `Undelivered::Suspended`, `Event::Suspended`, `Checkpoint::{awaiting, decide}` | `core` | data, hook, methods | unstable until G1 (RFC 0014, 0015) | runtime § Journaling; protocol-v1 § Journal entries |
| `Serialize` / `Deserialize` for `StreamEvent`, `Usage`, `Event<M>`, `Summary`, `Snapshot<M>`, `Entry<M>`, `Checkpoint<M>` | `provider`, `core` | trait impls | stable | protocol-v1 § wire v1 |
| `Cassette` (`new`, `from_json`, `to_json`, `replay`, `record`, `unplayed`) | `testing` | test double | stable | protocol-v1 § Cassette format v1 |
| `Faux` (`new`, `say`, `call`, `calls`, `fail`, `events`, `model`, `requests`, `unplayed`), `Transcript` (`of`, `events`, `error`, `summary`, `text`, `tool_calls`, `tool_results`, `history`, `assert_valid`), `call` | `testing` | test doubles | stable | api § Errors and testing; runtime § Run events |
| `conformance!`, `run`, `Report`, `Entry`, `Verdict`, `Invariant`, `invariants` | root (`conformance!`), `conformance` | macro, fn, data | stable | conformance |
| `Result` | root | alias | stable | — |
| `prelude` | root | module | stable | this document |

### Planned

| Item | Module | Step | Note |
| --- | --- | --- | --- |
| `Transport` | `ai` | RFC 0004 | internal until the RFC |
| `mcp`, `ui_stream`, `otel` | root modules | after G1 | `unstable-*` |
