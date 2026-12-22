# Venice AI

The profile, catalog entries and test data of `venice`: OpenAI's Chat Completions as Venice's API
serves it — `POST https://api.venice.ai/api/v1/chat/completions` — through the `openai-chat`
protocol. Everything about this provider lives in this directory; see [`../README.md`](../README.md)
for the layout and how the suite reads it.

A key in `VENICE_API_KEY` pays for it, sent as a bearer. Of the six references only rig speaks to
Venice; its recordings are what this directory is built on. The same API serves images
(`/api/v1/image/generate`), speech and transcription (`/api/v1/audio/…`) and embeddings
(`/api/v1/embeddings`), and a profile says one protocol: none of them is this profile's (see
[Open questions](#open-questions)).

The route says what a request cost, `cost: { usd, diem }`, beside the usage of its reply; the
protocol reads it into `Usage.cost`.

## The wire, and who speaks it

- **Rig** speaks it in its `venice` provider, a dialect of its OpenAI one
  (`crates/rig-core/src/providers/venice/`, and `VENICE` in
  `crates/rig-core/src/providers/openai/wire/dialects.rs`): the base URL `https://api.venice.ai/api/v1`,
  or `VENICE_BASE_URL`; the key of `VENICE_API_KEY`; `Accept: text/event-stream` on a call that
  streams and `*/*` on one that does not. What is Venice's own is typed in `extension.rs`: the
  `venice_parameters` block of a request (`disable_thinking`, `strip_thinking_response`,
  `character_slug`, `enable_web_search`, `enable_web_citations`, …), `prompt_cache_key`, and what
  the reply echoes of the block, with `cost` in dollars and in Diem. Turning reasoning off is
  `disable_thinking`, not `reasoning_effort`: none was recorded. Forty-three cassettes under
  `crates/rig-cassette/fixtures/cassettes/venice/` hold seventy-three recorded exchanges:
  sixty-three on `/api/v1/chat/completions` — sixty-two answered `200` (forty-one as JSON, twenty-one
  as a stream) and a `404` — four on `/api/v1/embeddings`, three on `/api/v1/image/generate`, one
  on `/api/v1/audio/speech`, one on `/api/v1/audio/transcriptions` and one on `GET /api/v1/models`.
  Three models were recorded: `mistral-small-3-2-24b-instruct` (forty requests), `qwen3-5-9b`
  (fifteen) and `qwen3-235b-a22b-thinking-2507` (seven).
- **aisdk** names Venice only as a model provider of others (`openrouter/nano-gpt/huggingface`
  `capabilities.rs`). **The Vercel AI SDK**, **pi-mono**, **adk-rust** and **async-openai** have
  nothing of it.

rig@ead37ab1, read on 2026-12-22.

## What the recordings hold, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /api/v1/chat/completions` on OpenAI's wire: a `system` message, user messages as text, tools as `{ type: "function", function: { name, description, parameters } }` | every recorded chat request; snapshot `request-full` |
| `max_tokens` as the output limit, on all three models | forty-one recorded requests; `max_tokens_field` |
| `tool_choice` as `"none"`, `"required"` or `{ type: "function", function: { name } }`; `response_format` as `{ json_schema: { name, schema } }`, answered `200` | `conformance`, `corpus_matrix`, `structured_output`, `typed_prompt_tools`; snapshot `request-structured-output` |
| `venice_parameters` and `prompt_cache_key` as fields of the request body | thirteen and three recorded requests; snapshot `request-full`, through `provider_options` |
| A tool call replayed as an assistant message with `tool_calls: [{ id, type: "function", function: { name, arguments } }]` and its `reasoning_content`; its result as a `tool` message with `tool_call_id` | `history_survival_matrix`, `reasoning_matrix`, `tools`; snapshot `request-parallel-tool-results` |
| The reasoning of a closed turn sent back too | `prompt_caching/cache_key_stable.yaml`, third request; `send_reasoning = "always"` |
| `stream: true` with `stream_options: { include_usage: true }` | all twenty-one recorded streams |
| The reasoning in `reasoning_content`, `null` where there is none and on every delta that carries text beside it | every recorded reply; the streams `reasoning-*` |
| A tool call opens with `id`, `type`, `index` and `function.name`, then the pieces of `arguments` | the recorded streams with calls; a call's `id` is ten characters on the Mistral model, `chatcmpl-tool-` and sixteen hex on the thinking one |
| The chunk with `finish_reason` comes once, with the last delta; the next carries `usage` and `cost` and no choice; then `data: [DONE]` | all twenty-one recorded streams; one `Stop` |
| `usage`: `prompt_tokens`, `completion_tokens`, `total_tokens` their sum; `prompt_tokens_details.cached_tokens`, the same number as a top-level `cache_read_input_tokens`; `completion_tokens_details.reasoning_tokens` on the small Qwen | every recorded reply; read as `Usage`, the cache reads out of `input` |
| `cost: { diem: 0, usd }` on the reply and on the usage chunk: what the request cost | every recorded reply; `Usage.cost` |
| The reply names the model asked for; `service_tier` is `"default"` on the Mistral and the thinking model and absent on the small Qwen; a `venice_parameters` echo with the values applied and `web_search_citations` | every recorded reply; the model in `Start`'s meta, the rest not read |
| Two shapes of message, by the model: `content`, `name`, `reasoning_content`, `role`, `tool_calls` against `annotations`, `audio`, `content`, `function_call`, `reasoning_content`, `reasoning_encrypted`, `refusal`, `role` | the small Qwen's is the second; the extra fields are not read |
| With web search on, the text ends in `^2,7,8^` markers and the echo lists the sources | `venice_parameters/web_search_on.yaml`; not read |
| `404 { "error": "Specified model not found: …" }`, the error as a string | `error_envelope`; snapshot `error-404-model-not-found` (`InvalidRequest`, with the message) |

## Where rig and this profile differ

| | Rig | Here |
| --- | --- | --- |
| The system prompt | content parts, `[{ type: "text", text }]` | a string, as the protocol writes it |
| An assistant message sent back | no `content` on a message that calls tools | `content: null` |
| `reasoning_effort` | by the catalogue's `reasoningEffortOptions` | the protocol's `Effort`; none recorded |
| Options passed through | typed, the Venice ones only | whatever `provider_options.venice` holds, sent as fields of the body |
| The routes | chat, images, speech, transcription, embeddings | chat only |

## Catalog sources

The catalogue rig recorded (`model_listing/list_models_smoke.yaml`, `GET /api/v1/models`) lists a
hundred and eight models, each with `context_length`, `model_spec.maxCompletionTokens`, the
`capabilities` that say whether it reasons and takes images, and prices in Diem and in dollars. The
catalog carries the first three and the two abilities, in the listing's order; no price, as the
format has none and the route reports its cost on the reply. rig's constants
(`venice/completion.rs`) name eleven of the models; the three whose replies are recorded are in the
listing too, one of them (`qwen3-235b-a22b-thinking-2507`) not named by rig.

## Test data

Under `tests/streams/`, nine recorded bodies of
`crates/rig-cassette/fixtures/cassettes/venice/` (rig, MIT), each as the route sent it.

| File | What it holds | Cassette |
| --- | --- | --- |
| `text.recorded.sse` | `ready`, `stop`; 975 in, 2 out | `corpus_matrix/host_custom_at_start_streamed.yaml` |
| `text-cut-at-the-limit.recorded.sse` | text, then `length`; 978 in, 16 out | `turn_termination_matrix/streaming_truncated_turn_reports_length_and_cap.yaml` |
| `tool-call.recorded.sse` | one call (`add`, `{ "a": 19, "b": 23 }`); 1288 in, 18 out | `conformance/streaming_structured_after_tool.yaml`, first reply |
| `tool-call-after-a-tool-result.recorded.sse` | one call (`final_result`) after a result; 1324 in, 33 out | the same, second reply |
| `text-after-two-tool-results.recorded.sse` | the answer after two results; 1212 in, 20 out | `corpus_matrix/memory_serial_two_tools.yaml`, second reply |
| `reasoning-cut-at-the-limit-with-a-cache-read.recorded.sse` | fifteen reasoning deltas and nothing else, then `length`; 5789 in, 5280 of them read from the cache, 16 out | `prompt_caching/streaming_probe.yaml`, second reply |
| `text-with-the-cost-on-the-usage-chunk.recorded.sse` | `pong`, then the chunk with the usage and the cost; 1575 in, 2 out | `raw_stream_capture_matrix/stream_raw_exposes_terminal_cost.yaml` |
| `reasoning-then-text-after-a-tool-result.recorded.sse` | reasoning, then the answer; 1516 in, 45 out | `reasoning_matrix/tool_streamed.yaml`, second reply |
| `reasoning-then-tool-call.recorded.sse` | reasoning, then one call (`add`); 1308 in, 191 out | `reasoning_matrix/tool_streamed.yaml`, first reply |

Under `tests/errors/`, `404-model-not-found.json` is the recorded failure of `error_envelope/`.

The request each reply answered is the cassette's own; they were compared by hand with what the
protocol builds for the same conversation (the first table).

## Open questions

- **Which route serves the other recorded cassettes.** Images, speech, transcription and embeddings
  are not a profile's; nothing is here for them.
- **`reasoning_effort`.** The catalogue gives `reasoningEffortOptions` for some models and rig maps
  an effort by it; no recording carries one, so this profile says nothing of it and the protocol
  writes `Effort` as it does everywhere.
- **What the cost is of.** `cost.usd` is read as the request's cost in dollars; whether a cached
  read is billed at the catalogue's `cache_input` price is not said by a recording, and nothing is
  computed here.
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  the route.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("venice/mistral-small-3-2-24b-instruct")` needs nothing added.
