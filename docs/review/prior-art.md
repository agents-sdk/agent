# Prior art: pi and the AI SDK

A comparison of the core loop and the extension mechanisms of two TypeScript frameworks against
`agent`, made to decide what the core still lacks. It feeds milestone M3 of [the plan](../plan.md).

Sources, read on 2026-12-17:

- **pi** (`badlogic/pi-mono` at `e7eafca`, packages 1.10.0): `packages/agent` (the loop:
  `agent-loop.ts`, `types.ts`, `agent.ts`), `packages/ai` (`types.ts`, `api/`), `packages/durable`
  (README: extensions, hooks), `packages/coding-agent/src/core/extensions/types.ts`.
- **AI SDK** (`vercel/ai` at `a31efcf`, `ai` 7.1.9): `packages/ai/src/generate-text`
  (`prepare-step.ts`, `stop-condition.ts`, `stopped-by.ts`, `steering.ts`,
  `tool-call-repair-function.ts`, `tool-approval-configuration.ts`), `packages/ai/src/agent`
  (`tool-loop-agent-settings.ts`), `packages/provider-utils/src/types/tool.ts`,
  `packages/provider/src` (language model v4 call options and stream parts, middleware,
  `model-capabilities.ts`).

## 1. The loop

All three run the same loop: call the model, run the client tool calls, append the results, repeat
until the model stops calling tools. They differ in where an application can step in.

| Point in the loop | pi (`agent`) | AI SDK | `agent` today |
| --- | --- | --- | --- |
| before each model call: change messages | `transformContext`, `prepareRequest` (context) | `prepareStep` → `messages` (carries forward) | `compact` (history only) |
| before each model call: change model, reasoning level, tools | `prepareRequest` / `prepareNextTurn` (model, thinking level, context incl. tools) | `prepareStep` → `model`, `activeTools`, `toolChoice`, `instructions`, provider options | — (fixed at run start) |
| after each turn: stop or continue | `finishTurn` → `end` / `continue` | `stopWhen` (predicates over all steps: `isStepCount`, `hasToolCall`) | `max_turns` only |
| a tool ends the run | result `terminate` (all calls of the batch must set it) | `hasToolCall(name)`; a tool without `execute` stops the loop | — |
| why the run stopped | `stopReason` of the last message | `stoppedBy`: model · stop-condition · tool-without-execute · approval | `Outcome`: Completed · MaxTurns · Aborted · Failed |
| truncated output (`length`) with tool calls | every call fails ("may carry truncated arguments") | continues only on allowed finish reasons | **runs them** (bug) |
| steering | queue polled at turn boundaries; `one-at-a-time` / `all` modes | `steering.send(msg, { interrupt })`; outcome per message: delivered at step n, or not delivered + reason | `steer` / `follow_up` queues; no outcome, no interrupt |
| errors | provider errors are an assistant message with `stopReason: "error"` | thrown; `onStepError` | `Err` with `partial()` |

Conclusions:

- **One per-turn preparation point is the most-used extension point in both.** AI SDK's
  `prepareStep` and pi's `prepareRequest`/`prepareNextTurn` let one function choose, per model call,
  the messages, the model, the reasoning level and the tools. Our `compact` is the messages-only case
  of it. Tool search / lazy tools, model routing (cheap model first), "force a final answer on the
  last turn" and compaction are all applications of this one point.
- **Stopping is a decision, not a number.** Both let the application decide after each turn
  (`finishTurn`, `stopWhen`), and both let a tool end the run. `max_turns` stays as the safety net.
- **Rules worth copying verbatim:** fail every tool call of a response cut off by the output limit
  (pi); report why a run stopped (AI SDK `stoppedBy`); report whether a steering message was
  delivered (AI SDK).
- **Not worth copying:** AI SDK's default `stopWhen: isStepCount(20)` (a default number, which our
  principle 7 rules out, and it even logs a warning when hit); pi's framework-written system message
  that declares tool changes to the model (text the framework writes into what the model sees).

## 2. Tools

| Capability | pi | AI SDK | `agent` today |
| --- | --- | --- | --- |
| block a call | `beforeToolCall` → `block`, `reason` | `needsApproval` per tool, `toolApproval` per agent (approved / denied / user-approval, with reason) | `approve` hook (all calls) |
| rewrite arguments | `prepareArguments` (compat shim), `beforeToolCall` in durable | `experimental_refineToolInput` | — |
| replace the result | `afterToolCall` (content, details, isError, terminate) | — (`toModelOutput` maps output → model input) | — |
| repair a bad call (unknown tool, invalid input) | `missingToolError` (text only) | `repairToolCall` (may call a model, returns a fixed call) | error result to the model |
| result for the model vs for the app | `content` (model) + `details` / `structuredContent` (app, not sent) | `output` (app) + `toModelOutput` (model) | `Output.content` only |
| failure without throwing | `isError: true` with content kept | — | `Err` → error result |
| concurrency | `parallel` / `sequential` per agent and **per tool** | `toolCallConcurrency` (default unlimited) | all concurrent, no limit |
| input streaming | `toolcall_delta` in message updates | `onInputStart` / `onInputDelta` / `onInputAvailable` per tool | `Event::ToolCall` when complete |
| dynamic / lazy tools | `context.tools` replaceable per turn | `activeTools`, `deferLoading` + tool search | fixed per run |
| per-request context for tools | closures | `runtimeContext`, per-tool `contextSchema` | `#[tools]` `&self` only |
| re-run after a crash | `replay: never \| safe` | `replay: never \| safe` | — |

Conclusions:

- **A tool call has a lifecycle with three points**: before (allow, deny, rewrite), after (replace or
  trim the result), and repair (fix a call that does not parse). Our `approve` is the first point,
  without rewrite. RFC 0005 (per-tool approval) and RFC 0007 (`ErrorKind::Tool`) fit inside it.
- **Two audiences for a result.** Both separate what the model reads from what the application keeps
  (UI rendering, structured data, diffs). We only have the model's half.
- **Exclusive tools are a mechanism, not a policy.** A per-tool "runs alone" flag (pi) says something
  about the tool, not about the application; a global concurrency limit stays off unless set.
- **Per-run context** (the user of this request, a transaction) has no home today; the AI SDK added
  `runtimeContext` for it, typed per tool.
- `replay` is metadata the core never reads but durable executors need; both frameworks carry it.

## 3. Extension mechanisms

| | pi | AI SDK | `agent` today |
| --- | --- | --- | --- |
| model call wrapper | `streamFn`, `onResponse`, `onProviderStreamEvent`; durable `beforeProviderRequest` (body) | middleware: `transformParams`, `wrapGenerate`, `wrapStream`, `overrideProvider`/`ModelId` | middleware `call(request, next) -> EventStream` (covers transform + wrap) |
| built-in middleware | — | `extractReasoningMiddleware` (`<think>` tags), `extractJsonMiddleware`, `defaultSettingsMiddleware`, `simulateStreamingMiddleware`, `addToolInputExamplesMiddleware` | retry, fallback, cache, budget, timeout |
| loop hooks | config callbacks (one each) | callbacks: `onStart`, `onStepStart`, `onLanguageModelCallStart/End`, `onToolExecutionStart/End`, `onStepFinish`, `onEnd` | `Hooks` (`approve`, `compact`), one value |
| bundles | durable `defineExtension({ tools, sections, hooks, wraps, tasks })`, installed in order; coding-agent extensions subscribe to ~40 event types | — (settings objects) | `ToolSet` for tools only |
| observation | event stream (`agent_start` … `tool_execution_end`) with durations | callbacks + OpenTelemetry spans | event stream |

Conclusions:

- Our single-method middleware already covers the AI SDK's `transformParams` + `wrap*` split; keep it.
  Worth adding as opt-in middleware: **`<think>`-tag extraction** (open models behind
  OpenAI-compatible servers, e.g. DeepSeek, Qwen on vLLM/SGLang) and **default settings**.
- **Hooks must compose.** pi installs several extensions in order with defined rules (the first
  `block` wins, results chain); `.hooks()` today replaces the previous value, so two libraries cannot
  each contribute a hook. A bundle of tools + hooks + middleware needs no new trait in Rust: a function
  `fn(Agent) -> Agent` is the bundle, once hooks compose.
- **Observability needs timing in the events.** Both report model-call and tool-execution start/end
  with durations and the provider's request/response IDs; an OpenTelemetry subscriber (post-G1) can
  only be built on such events. The shell owns the clock, so it stamps them.

## 4. The model layer

| | pi-ai | AI SDK provider v4 | `agent::provider` v1 |
| --- | --- | --- | --- |
| reasoning effort | `thinkingLevel`: off · minimal · low · medium · high · xhigh · max, mapped per API | `reasoning`: provider-default · none · minimal · low · medium · high · xhigh · max | provider options only |
| tool choice | `auto` · `none` | `auto` · `none` · `required` · a tool | — |
| sampling | `temperature`, `samplingParams` passthrough | `topP`, `topK`, `seed`, penalties, … | `temperature`, `stop` |
| prompt caching | `cacheRetention`, `sessionId` | provider options | — |
| per-request headers | `before_provider_headers` | `headers` | — |
| unsupported settings | diagnostics on the message | `stream-start` `warnings` | dropped silently by protocols |
| credentials | `getApiKey(provider)` per call (expiring OAuth tokens) | provider settings | fixed key per profile |
| response details | `responseModel`, `responseId`, `durationMs`, `timestamp` | `response-metadata` (id, modelId, timestamp, headers) | `Meta` (provider, model, response_id) |
| capabilities | catalog | `ModelCapabilities` (`unknown` ≠ unsupported; reasoning efforts) | catalog `level` |

Conclusions:

- **Reasoning effort is now a portable request field in both**, with nearly the same scale. It is a
  provider-spec addition (RFC), mapped by each protocol (Anthropic: thinking budget / effort; OpenAI
  chat: `reasoning_effort`), with the accepted values in the catalog.
- **`tool_choice`** is missing and is needed for "force a final answer" and forced extraction.
- **Warnings instead of silent drops**: a protocol that cannot express a setting says so in the
  stream. This keeps "protocols do not re-implement vendor value rules" honest: they still do not
  validate, but they report what they could not send.
- **Credentials resolved per request** are a mechanism (OAuth, rotating keys); the profile keeps its
  env-var default.

## 5. What `agent` already does better

Kept as is: a pure, table-tested state machine (neither framework has one); per-turn commits so
history never holds a call without its result; `Committed`/`Compacted` events as the single source for
persistence; cancellation by drop; no default limits; conformance levels for providers; the provider
spec as a separately versioned, minimal contract.
