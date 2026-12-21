# OpenAI Codex on the ChatGPT backend

The profile, catalog entries and test data of `openai-codex`: OpenAI's Responses API as the ChatGPT
backend serves it to Codex — `POST https://chatgpt.com/backend-api/codex/responses` — through the
`openai-responses` protocol. Everything about this profile lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it. OpenAI's public API is the
[`openai`](../openai/README.md) profile, on Chat Completions.

A ChatGPT subscription or an API key pays for it. `OPENAI_CODEX_API_KEY` holds either an API key or
the access token of a ChatGPT login; a login's token expires, so an application fetches it for every
request (`Profile::built_in("openai-codex")?.key_from(..)`) and names the account in a
`chatgpt-account-id` header of each request.

## The wire, and who speaks it

- **Rig** speaks it in its `chatgpt` provider, a dialect of its OpenAI one
  (`crates/rig-core/src/providers/chatgpt/mod.rs`): the base URL
  `https://chatgpt.com/backend-api/codex`, the token of `CHATGPT_ACCESS_TOKEN`, an account of
  `CHATGPT_ACCOUNT_ID`, and the Responses route under what it calls the `Codex` contract —
  "Always-streamed Codex responses with optional content-type and envelope fields. Requests omit
  sampling controls, storage, metadata, and structured output."
  (`crates/rig-core/src/providers/openai/wire.rs`). Ten cassettes under
  `crates/rig-cassette/fixtures/cassettes/chatgpt/` hold fourteen recorded exchanges, all `200`.
- **pi-mono** speaks it in `packages/ai/src/api/openai-codex-responses.ts`, on a ChatGPT login
  ("OpenAI (ChatGPT Plus/Pro)"): the account is read from a claim of the token and sent as
  `chatgpt-account-id`; `originator` is `pi`; the transport is SSE or a WebSocket. It records
  nothing: its tests mock every reply.
- **The AI SDK** drives the Codex CLI, not the backend (`packages/harness-codex/src/codex-auth.ts`
  names the base URL and the CLI's sign-in document: an access token, an account and
  `OPENAI_API_KEY`). **aisdk**, **adk-rust** and **async-openai** have nothing of this backend.

rig@d9e6da6c, pi-mono@8c9aa787 and vercel-ai@a6c12c72, read on 2026-12-21. No commit of rig
between 0385440e and d9e6da6c touches its `chatgpt` provider or these cassettes.

## What the recordings and the implementations agree on, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /backend-api/codex/responses` | every recorded request; rig; pi |
| `store: false`, `stream: true`, `include: ["reasoning.encrypted_content"]` | every recorded request; pi sends the same three |
| `instructions` at the top level, empty when there is none | every recorded request |
| Tools as `{ type: "function", name, description, parameters, strict }` | every recorded request that declares a tool |
| `tool_choice` as `"required"`, as `{ type: "allowed_tools", mode, tools }` and as `{ type: "function", name }` | `required-tool-choice`, `allowed-tools-choice` and `named-tool-choice` requests |
| `reasoning: { effort, summary: "auto" }` | the `gpt-6-astra` requests; rig's option policy: the backend "needs an `auto` reasoning summary to stream reasoning text" |
| The events of the Responses API, from `response.created` to `response.completed` | every recorded reply |
| `response.metadata`, before the terminal event | the two replies of `reasoning_session_two_tool_calls_streaming.yaml`; kept as `Unknown` |
| A terminal response that lists no output: the items came in `response.output_item.done` | twelve of the fourteen replies |
| `input_tokens`, `input_tokens_details.cached_tokens`, `output_tokens`, `output_tokens_details.reasoning_tokens`, `total_tokens`; `cache_write_tokens` and an `attribution` object on `gpt-6-astra` | every recorded reply; `attribution` is not read |
| An event stream whatever the caller asked | the cassettes named `*_nonstreaming` hold `stream: true` requests and SSE replies |
| Fields the public API does not send: `obfuscation` on deltas, `safety_buffering`, `phase` on a message, `max_tool_calls`, `tool_usage` | the recorded replies; not read |

## Where they differ, and what this profile does

| | Rig | pi-mono | Here |
| --- | --- | --- | --- |
| The system prompt | every system message lifted into `instructions`; "You are ChatGPT, a helpful AI assistant." when there is none | a leading `developer` item in `input`, no `instructions` (GPT-6.2+ caches it better, its issue #12273) | the protocol's: leading system messages are `instructions`, a later one stays where it is. The recorded form |
| `max_output_tokens`, `temperature` | left out: "the Codex backend takes no `max_output_tokens`, `temperature` or structured output" | sent when asked, the limit at 16 | sent when asked: nothing is dropped silently |
| Structured output (`text.format`) | left out | grammar tools, no `text.format` | sent when asked |
| `text.verbosity` | — | `"low"` by default | only when asked |
| `tool_choice`, `parallel_tool_calls` | as asked | `"auto"` and `true` by default | only when asked |
| `strict` on a tool | written: `false`, `true` once | written: `null`, `true` | not written |
| `originator`, user agent | `rig` | `pi` | `agent`, the quirk |
| `OpenAI-Beta: responses=experimental` | not sent | sent on SSE | not sent |
| The account | `ChatGPT-Account-Id`, of `CHATGPT_ACCOUNT_ID` | `chatgpt-account-id`, of the token | a header of the request |
| The session | a `session-id` header | `session-id`, `x-client-request-id` headers and `prompt_cache_key` | `prompt_cache_key` in `provider_options`; a header of the request |
| A replayed assistant message | the item as it came: `id`, `status`, parts | the same | `role` and the text: the public API's shortest form |
| A reasoning item, and the calls after it | the calls with their item `id` and `status` in three of the four recorded replays of a call, without in one | the same, for a call of the same model: "OpenAI tracks which item IDs are paired with rs_xxx reasoning items" | the reasoning item with its id and encrypted content; the calls after it with no item id, which this version keeps nowhere |

## Catalog sources

pi's catalog is the only one (`packages/ai/catalog/providers/openai-codex.ts`): the windows "the
defaults /backend-api/codex/models returns", checked there in November 2026 and for GPT-6.3 Astra in
December 2026, and an output limit of 128,000. rig names the same ids and states no window for them.
pi leaves `gpt-5.5` and `gpt-5.3-codex-spark` out of its list: the backend rejects them with "not
supported when using Codex with a ChatGPT account". `gpt-5.4` is here for one fact: the backend
answered for it in ten of rig's fourteen requests.

## Test data

Under `tests/streams/`, fourteen recorded bodies, one per recorded reply of
`crates/rig-cassette/fixtures/cassettes/chatgpt/` (rig, MIT):

| File | What it holds | Cassette |
| --- | --- | --- |
| `text.recorded.sse` | "ACK-1"; 28 input tokens, 7 output | `codex_sessions/streamed_phase_round_trips_on_follow_up.yaml`, first reply |
| `text-on-follow-up.recorded.sse` | "ALPHA-17", the reply to a history with an assistant item; 49 in, 8 out | the same, second reply |
| `tool-call-then-history.recorded.sse` | one call (`lookup_harbor_label`, `{}`) | `codex_sessions/long_history_replay_nonstreaming.yaml`, first reply |
| `text-after-history.recorded.sse` | the answer after that call: "Your favorite color is teal, …"; 171 in, 20 out | the same, second reply |
| `parallel-tool-calls-with-attribution.recorded.sse` | two calls (`get_weather` for Tokyo and for Paris) with no argument deltas; `response.metadata`; the terminal response lists both | `codex_sessions/reasoning_session_two_tool_calls_streaming.yaml`, first reply |
| `reasoning-then-text.recorded.sse` | a reasoning summary ("**Computing 153**"), then the comparison; 292 in, 168 out, 54 of them reasoning | the same, second reply |
| `nested-arguments.recorded.sse` | one call with nested arguments (an itinerary of activities) | `codex_tool_args/nested_arguments_roundtrip_nonstreaming.yaml`, first reply |
| `text-after-nested-call.recorded.sse` | "Confirmation code: SAKURA-77." | the same, second reply |
| `unicode-arguments.recorded.sse` | arguments with "Grüße aus 東京" | `codex_tool_args/unicode_arguments_streaming.yaml` |
| `zero-argument-tool-call.recorded.sse` | one call (`ping`, `{}`) | `codex_tool_args/zero_argument_tool_call_nonstreaming.yaml` |
| `strict-tool-call.recorded.sse` | one call (`add`, `{ "x": 7, "y": 5 }`) to a request that marked its tool `strict` | `codex_behaviors/strict_tools_opt_in_roundtrip.yaml` |
| `allowed-tools-choice.recorded.sse` | one call (`add`) under `allowed_tools` | `codex_tool_choice/specific_multiple_functions_use_allowed_tools.yaml` |
| `named-tool-choice.recorded.sse` | one call (`subtract`) under a named function | `codex_tool_choice/specific_single_function_targets_named_tool.yaml` |
| `required-tool-choice.recorded.sse` | one call (`ping`, `{}`) under `tool_choice: "required"` | `streaming_tools/tool_call_completed_response_without_output.yaml` |

The request each reply answered is the cassette's own; they were compared by hand with what the
protocol builds for the same conversation (the table above).

No failure of the backend was recorded, and neither reference documents one. `tests/errors/` holds
two bodies written after pi's `parseErrorResponse` and its tests: `429-usage-limit-reached.json`
(`code`, `message`, `plan_type`, `resets_at`) and `429-rate-limit-exceeded.json`.

## Open questions

- **`max_output_tokens`, `temperature` and structured output.** rig leaves them out, pi sends the
  first two, nothing is recorded. The profile sends what a request asks; if the backend refuses one,
  the refusal comes back as the API's error.
- **Which headers are required.** No recording kept a request's headers. `originator` is sent
  because pi says the backend expects it; `OpenAI-Beta`, the session headers and the user agent are
  not, because rig's recordings answer without them and nothing says they are needed.
- **A second variable for the account.** A profile has one `auth`; the account of a ChatGPT login
  goes in a `chatgpt-account-id` header of each request (`Request::with_header`), which a middleware
  can add to every call. Whether schema v1 should name the variable is for `docs/design/`.
- **The system prompt between other items.** pi's catalog marks these models as taking a system
  message mid-conversation; no recording has one.
- **A reasoning item, and the calls after it.** No recording replays a reasoning item. pi keeps the
  item id of a call of the same model, because OpenAI pairs the two, and leaves it out otherwise;
  this version keeps a call's `call_id` alone, so the reasoning item goes back and the call after it
  is not named as an item. Whether the backend accepts that is not known.
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  the backend.

## The feature

The profile speaks `openai-responses`, which the `openai` feature compiles in — a default feature:
`agent::model("openai-codex/gpt-6-astra")` needs nothing added.
