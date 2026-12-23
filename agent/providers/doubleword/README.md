# Doubleword

The profile, catalog entries and test data of `doubleword`: OpenAI's Chat Completions as
Doubleword's API serves it — `POST https://api.doubleword.ai/v1/chat/completions` — through the
`openai-chat` protocol. Everything about this provider lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it.

A key in `DOUBLEWORD_API_KEY` pays for it, sent as a bearer. Of the six references only rig speaks
to Doubleword; its recordings are what this directory is built on. The same API speaks
`/v1/responses` and `/v1/embeddings`, and a profile says one protocol: neither is this profile's
(see [Open questions](#open-questions)).

## The wire, and who speaks it

- **Rig** speaks it in its `doubleword` provider, a dialect of its OpenAI one
  (`crates/rig-core/src/providers/doubleword.rs`, and `DOUBLEWORD` in
  `crates/rig-core/src/providers/openai/wire/dialects.rs`): the base URL `https://api.doubleword.ai/v1`,
  or `DOUBLEWORD_BASE_URL`; the key of `DOUBLEWORD_API_KEY`; `Accept: text/event-stream` on a call
  that streams and `*/*` on one that does not. `reasoning_effort` was recorded as `"none"` and
  `"low"`. Every pass-through option is refused on this dialect
  ("unverified"); rig's own `seed`, `stop`, `top_p` and `response_format` go out as the protocol's
  fields. It marks the reasoning count of the dialect as one not to trust
  (`reliable_reasoning_count: false`: "Qwen3.5 replies report more reasoning tokens than
  completion tokens, while `total_tokens` counts only the completion"). Forty-one cassettes under
  `crates/rig-cassette/fixtures/cassettes/doubleword/` hold seventy recorded exchanges: sixty-three
  on `/v1/chat/completions` — fifty-nine answered `200` (thirty-nine as JSON, twenty as a stream), a
  `403`, two `400`s and a `404` — four on `/v1/embeddings` and three on `/v1/responses`. The two
  recorded models are `Qwen/Qwen3.5-9B`, whose replies name their server
  (`system_fingerprint: vllm-0.23.0-ed3ef83f`), and `Qwen/Qwen3.5-397B-A17B-FP8`.
- **The Vercel AI SDK**, **pi-mono**, **aisdk**, **adk-rust** and **async-openai** have nothing of it.

rig@ead37ab1, read on 2026-12-21.

## What the recordings hold, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /v1/chat/completions` on OpenAI's wire: a `system` message, user messages as text, tools as `{ type: "function", function: { name, description, parameters } }` | every recorded chat request; snapshot `request-full` |
| `max_tokens` as the output limit, on both models | thirty-five recorded requests; `max_tokens_field` |
| `tool_choice` as `"none"`, `"required"` or `{ type: "function", function: { name } }`; `response_format` as `{ json_schema: { name, schema } }` and as `{ type: "json_object" }`, each answered `200` on both models | `conformance/tool_choice_modes`, `corpus_matrix`, `structured_output`, `typed_prompt_tools`, `request_parameter_matrix`; snapshot `request-structured-output` |
| A tool call replayed as an assistant message with `tool_calls: [{ id, type: "function", function: { name, arguments } }]` and its `reasoning_content`; its result as a `tool` message with `tool_call_id` | `history_survival_matrix`, `tools`, `typed_prompt_tools`; snapshot `request-parallel-tool-results` |
| The reasoning of a closed turn sent back too: the third request of a conversation carries it under its first assistant message | `history_survival_matrix`, fourth and sixth requests; `send_reasoning = "always"` |
| `stream: true` with `stream_options: { include_usage: true }` | all twenty recorded streams |
| The reasoning in `delta.reasoning_content`, repeated in `delta.reasoning_details` as `{ format: "unknown", index: 0, text, type: "reasoning.text" }` | every recorded reply to a request without `reasoning_effort: "none"` but one; `reasoning_details` is not read |
| A tool call opens with `id`, `type`, `index` and `function.name`, goes on with empty `arguments` deltas, then the pieces; parallel calls by `index` | the recorded streams with calls |
| The chunk that carries `finish_reason` comes twice, the second adding `usage` and sometimes `service_tier`; then `data: [DONE]` | all twenty recorded streams; one `Stop` |
| `usage`: `prompt_tokens` with the cached tokens inside it, `completion_tokens` with the reasoning inside it, `total_tokens` the two added; `prompt_tokens_details.cached_tokens` the same number as `cache_read_input_tokens`; `completion_tokens_details.reasoning_tokens`; `cache_creation_input_tokens` always `0` | every recorded reply; read as `Usage`, the cache reads out of `input` |
| A unary reply's `id` is `resp_` and a UUID, a stream's `gen-<seconds>-<20 characters>`; a tool call's `id` is `call_` and 24 hex characters, or `chatcmpl-tool-` and 16; `created` is `0` | every recorded reply; `Start`'s meta, the call ids |
| `system_fingerprint: vllm-0.23.0-ed3ef83f` on the small model, `service_tier: "default"` on some replies | not read |
| `403 { code: "forbidden" }`, `400 { message: "Invalid request" }`, `404 { code: "model_not_found" }`, each `type: "invalid_request_error"` | `error_matrix`; snapshots `error-403-forbidden` (`Auth`), `error-400-invalid-request` and `error-404-model-not-found` (`InvalidRequest`) |

## Where rig and this profile differ

| | Rig | Here |
| --- | --- | --- |
| The system prompt | content parts, `[{ type: "text", text }]` | a string, as the protocol writes it |
| An assistant message sent back | `reasoning_details` beside `reasoning_content`; no `content` on a message that calls tools | `reasoning_content` only; `content: null` |
| The reasoning count | left out of the usage for the whole dialect | read as sent: on `Qwen/Qwen3.5-9B` two recorded replies say `reasoning_tokens` above `completion_tokens` |
| Options passed through | refused as unverified | sent under `provider_options.doubleword`; none recorded |
| The routes | chat, embeddings and Responses | chat only |

## Catalog sources

rig's constants (`doubleword.rs`) name twelve chat models and an embedding one, and state no
limits; no recording states one either. That two models reason is what their recorded replies say;
whether a model takes images is stated nowhere, so nothing is said. Nothing says which route
serves the other ten: the two recorded replies of `openai/gpt-oss-20b` are on `/v1/responses`.

## Test data

Under `tests/streams/`, nine recorded bodies of
`crates/rig-cassette/fixtures/cassettes/doubleword/` (rig, MIT), each as the route sent it.

| File | What it holds | Cassette |
| --- | --- | --- |
| `text-with-system-fingerprint.recorded.sse` | `done`; 17 in, 2 out; the small model under `reasoning_effort: "none"` | `finish_reason_matrix/streaming_natural_stop.yaml` |
| `reasoning-cut-at-the-limit.recorded.sse` | sixteen reasoning deltas and nothing else, then `length`; 4865 in, 4752 of them read from the cache, 16 out | `prompt_caching/streaming_probe.yaml`, second reply |
| `tool-call-without-text.recorded.sse` | one call (`ping`, `{ "parameters": "{}" }`); 273 in, 26 out | `finish_reason_matrix/streaming_tool_calls.yaml` |
| `parallel-tool-calls-without-reasoning.recorded.sse` | two calls (`lookup_harbor_label`, `lookup_orchard_label`, both `{}`) around a newline of text; 430 in, 384 of them cached, 36 out; the server wrote 46 blank lines before the first event | `corpus_matrix/serving_serial_concurrency_one.yaml`, first reply |
| `text-after-tool-results.recorded.sse` | the answer after both results; 497 in, 14 out | the same, second reply |
| `reasoning-then-tool-call-after-a-tool-result.recorded.sse` | reasoning, then one call (`final_result`); 647 in, 95 out, 37 of them reasoning | `conformance/streaming_structured_after_tool.yaml`, second reply |
| `text-without-reasoning.recorded.sse` | `Paris`; 385 in, 2 out | `corpus_matrix/causal_completion_streamed.yaml`, third reply |
| `reasoning-then-parallel-tool-calls.recorded.sse` | reasoning, then two calls (`lookup_record` for `alpha` and `beta`); 416 in, 132 out, 74 of them reasoning | `history_survival_matrix/streaming.yaml`, first reply |
| `reasoning-then-text-after-tool-results.recorded.sse` | reasoning, then the report; 811 in, 55 out, 20 of them reasoning | the same, fourth reply |

Under `tests/errors/`, the four recorded failures of `error_matrix/` are three
(`403-forbidden.json`, `400-invalid-request.json`, `404-model-not-found.json`): the two `400`s
have the same body.

The request each reply answered is the cassette's own; they were compared by hand with what the
protocol builds for the same conversation (the first table).

## Open questions

- **A reasoning count above the output.** Two of the seventeen recorded replies of
  `Qwen/Qwen3.5-9B` report `reasoning_tokens` above `completion_tokens` (1333 against 1077, 74
  against 69) while `total_tokens` stays the sum of the prompt and the completion. Which count is
  wrong is not said; rig leaves the count out for the whole dialect. This profile reads both as
  sent, so on that model `Usage.reasoning` can exceed `Usage.output`. Saying so needs a quirk the
  protocol does not have.
- **Which route serves the other ten models.** `models.toml` lists them by name only.
- **The Responses route.** rig recorded three unary replies of `openai/gpt-oss-20b` on
  `/v1/responses`: `service_tier: "flex"` (a call waits for the tier) and `"priority"`, `store:
  false`, and no ciphertext in the reasoning items by rig's word. That route waits for the
  `openai-responses` protocol to be nameable by a profile.
- **Embeddings.** Four recorded exchanges of `Qwen/Qwen3-Embedding-8B`; not a profile's.
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  the route.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("doubleword/Qwen/Qwen3.5-397B-A17B-FP8")` needs nothing added.
