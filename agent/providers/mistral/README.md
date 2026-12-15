# Mistral

The profile, catalog entries and test data of `mistral`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `mistral-large-latest`, `mistral-medium-latest`, `mistral-small-latest`, `magistral-medium-latest`, `ministral-14b-latest`, `ministral-8b-latest`, `ministral-3b-latest`, `codestral-latest`, `devstral-medium-latest`, `voxtral-small-latest`, `zai-glm-5-2` | Mistral's models under the names its model list gives them: `mistral-medium-latest`, `mistral-small-latest`, `magistral-medium-latest` and `codestral-latest` reason and the others do not; the models take images but `devstral-medium-latest` and `zai-glm-5-2`, and whether `codestral-latest` and `voxtral-small-latest` do is not said (the AI SDK and aisdk disagree on Voxtral); context windows of 32,768 to 1,048,576 and no output limit; `devstral-medium-latest` is retired | the model list of Mistral as rig recorded it (`crates/rig-cassette/fixtures/cassettes/mistral/models/list_models_smoke.yaml`, 2026-12-13); vercel-ai@a3cec8f `packages/mistral/src/mistral-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`, `image`); aisdk@8888edb `src/providers/mistral/capabilities.rs` |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi, nor for Zhipu's beyond one — pi keeps its model data out of the repository, and the AI
SDK's catalogs describe capabilities, not limits — so those entries leave them out rather than
guess. The one is `glm-5.3-flash`, whose limits one of pi's tests states. For the models of
TokenHub, of Volcano Ark and of Qianfan ModelBuilder they are the platform's own, read on
2026-12-14, and for MiniMax's they are MiniMax's own matrix, which rig's catalog carries too.
Mistral's model list, which rig recorded, states a context window and no output limit; for
`magistral-medium-latest`, which that list does not carry, neither is stated.

## Test data

### Bodies recorded of Mistral (`mistral_*.recorded.sse`)

rig carries recordings of the real endpoint in 32 cassettes
(`crates/rig-cassette/fixtures/cassettes/mistral/`, MIT), and the AI SDK carries recorded chunks in
`packages/mistral/src/__fixtures__/`, one JSON value a line. The bodies here are copied as they
are — from rig with its `data:` lines, the chunks as Mistral sent them, the value of `p` replaced
by letters and some ids by `REDACTED` in the recording; from the AI
SDK with a `data:` line per chunk and `[DONE]` added. What they show, once and for all: no
`stream_options` was sent in any recorded request, and the usage comes in the chunk that carries
the finish reason; a tool call arrives whole in one delta, with its `index`; `created` is `0` in
rig's recordings. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `text.recorded.sse` | `mistral-large-latest` | text in two deltas (`cache`, ` probe ready`); `finish_reason: "stop"` and the usage (1783 in, 4 out, `cached_tokens: 0`) in the same chunk | rig@998babf `prompt_caching/streaming_probe.yaml`, the second exchange |
| `cache.recorded.sse` | `mistral-large-latest` | the same reply to the first of the probe's requests, with 1,664 of the 1,783 prompt tokens read from the cache (`prompt_tokens_details.cached_tokens`) | the same cassette, the first exchange |
| `tool_calls.recorded.sse` | `mistral-small-latest` | two calls of one function (`lookup_record`) whole in the same delta, told apart by `index` 0 and 1 and by their id; `finish_reason: "tool_calls"` and the usage (224 in, 21 out) in that chunk | rig@998babf `history_survival_matrix/streaming.yaml`, the first exchange |
| `tool_call_unicode.recorded.sse` | `mistral-small-latest` | a call of `record_payload` whose arguments carry `café 東京`; 144 of the 171 prompt tokens from the cache | rig@998babf `tool_lifecycle_matrix/streaming_mistral_small_nested_agent.yaml` |
| `incremental_tool_call.recorded.sse` | `zai-glm-5-2` | a call in pieces: the first carries the id, the name and no arguments, the second the arguments by the call's index; the last says `tool_calls` and carries the usage (171 in, 128 of them cached, 14 out) | vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-incremental-tool-call.chunks.txt` |
| `reasoning.recorded.sse` | `magistral-medium-2507` | the reasoning in two `thinking` parts of `content` (`thinking: [{type: "text", text}]`), then the text in a `text` part; `finish_reason: "stop"` and the usage (10 in, 46 out) in the same chunk | vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-reasoning.chunks.txt` |
| `length.recorded.sse` | `ministral-3b-latest` | one word (`Here`) and `finish_reason: "length"`, with the usage (18 in, 1 out) in the same chunk | rig@998babf `terminal_metadata_matrix/streaming_ministral_3b_tiny_plain_one.yaml` |
| `truncated_tool_call.recorded.sse` | `ministral-3b-latest` | a call of `file_report` cut by the output limit after its name: `"arguments": ""`, `finish_reason: "length"` (125 in, 4 out) | rig@998babf `tool_truncation_matrix/streaming_ministral_3b_low_model.yaml` |
| `json_then_tool_call.recorded.sse` | `mistral-small-latest` | JSON mode (`response_format: json_object` asked): the object in three pieces of text (`{`, `total": 4`, `2}`), then a call of `add` in the chunk that says `tool_calls` (88 in, 25 out) | rig@998babf `request_shape_matrix/streaming_mistral_small_json_any.yaml` |
| `audio_usage.recorded.sse` | `voxtral-small-latest` | a text reply of 15 deltas to a request with audio; the usage (11 in, 9 of them cached, 15 out) carries Mistral's own `prompt_audio_seconds` and `prompt_tokens_details.audio_tokens` | rig@998babf `multimodal_content/streaming_agent_sends_audio.yaml` |


### Bodies written for Mistral (`.sse`)

Written for this repository in the shape of rig's recordings above, with the id `REDACTED` as rig
writes it. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `usage_details.sse` | `OK`, then a reply that ends with a usage of every detail: `num_cached_tokens`, `prompt_token_details` beside `prompt_tokens_details`, `completion_tokens_details.reasoning_tokens`, `prompt_audio_seconds` and fields of Mistral's own; a first chunk with an intermediate usage | the AI SDK's test data, vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-usage-details.chunks.txt` (its id says `usage-details-stream`), copied as the recorded chunks are |
| `finish_model_length.sse` | `finish_reason: "model_length"` | the official client's types, `mistralai/client-ts` at `21c1ef7`, `docs/models/components/chatcompletionchoicefinishreason.md` (`stop`, `length`, `model_length`, `error`, `tool_calls`); vercel-ai@a3cec8f `packages/mistral/src/map-mistral-finish-reason.ts` |
| `finish_error.sse` | `finish_reason: "error"`, with the usage in the same chunk | the same; pi-mono@e0ecae7 `packages/ai/test/mistral-raw-stop-reason.test.ts` |
| `empty.sse` | a reply that says nothing | — |
| `cut.sse` | `text.recorded.sse` without the chunk that says `stop` and without `[DONE]` | — |

The bodies of Mistral's failures are not files: they are the two shapes rig recorded, in the two
failure tests of the provider suite (`src/ai/providers/suite_tests.rs`) — the error object as the body itself
(`{"code": "1500", "message": …, "object": "error", "param": null, "raw_status_code": 400, "type": "invalid_model"}`,
from `response_identity_edge/streaming_error_carries_the_correlation_id.yaml`,
`embedding_matrix/error_preserves_provider_body.yaml` and
`logprobs_rejection_matrix/streaming_ministral_3b.yaml`) and a key that is not one
(`{"detail": "Invalid API Key"}`, from `response_identity_edge/blocking_unauthorized_carries_the_correlation_id.yaml`).

- **rig@998babf**: [rig](https://github.com/0xPlaygrounds/rig) at
  `998babf3385b6fb55e91a23367913ac033e7498e`, MIT (`LICENSE`, Copyright (c) 2024, Playgrounds
  Analytics Inc.).
- **vercel-ai@a3cec8f**: [vercel/ai](https://github.com/vercel/ai) at
  `a3cec8f379e8f74ef80a609957276250027aad11`, Apache-2.0 (`LICENSE`), for the Mistral files.
