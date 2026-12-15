Hand-written response bodies in the shape of OpenAI Chat Completions streams. They exercise the decoder
until real recordings (cassettes, recorded against the live APIs with keys redacted) replace or
supplement them. Never edit a file once committed; add a new one instead.

## Bodies written for Doubao (`.sse`)

No reference project carries a recording of Doubao's, and none of them states the shape of Volcano
Ark's OpenAI-compatible chat stream: the AI SDK's ByteDance provider has image and video models
alone, adk-rust's client says nothing of a reply's shape, and rig, pi and async-openai have nothing
of ByteDance. These bodies were written for this repository after the example of Ark's own doc on
streaming (docs.volcengine.com/docs/ark/streaming-output, read on 2026-12-14) — a `usage` of
`null` on every chunk, `reasoning_content` before `content`, a chunk of `choices: []` that carries
the usage, and `[DONE]` — and after the types of the platform's official SDK
(`volcenginesdkarkruntime/types/chat`, in `volcengine/volcengine-python-sdk` and
`volcengine/volcengine-go-sdk`, Apache-2.0) for the other fields of a chunk, of the usage and of
an error. The replay tests that read them are in `src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `doubao_text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a chunk of `choices: []` | the doc on streaming (`stream_options.include_usage`); the SDK's `ChatCompletionChunk` and `CompletionUsage` |
| `doubao_reasoning.sse` | the doc's own example, chunk for chunk: reasoning in two deltas before the text, nothing but `choices` and `usage` on a chunk, no `id` and no `model`; the usage chunk added, with 17 read from the cache and 40 reasoning tokens | the doc on streaming (its example of a stream); the SDK's `CompletionUsage` (`prompt_tokens_details.cached_tokens`, `completion_tokens_details.reasoning_tokens`) |
| `doubao_tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the doc on streaming (`finish_reason` of a chunk); the SDK's `ChoiceDeltaToolCall` |
| `doubao_tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no Ark example shows it |
| `doubao_parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `doubao_finish_length.sse` | `finish_reason: "length"`; 512 reasoning tokens among the 1,024 of output | the doc on streaming (`length`); the doc on deep thinking (`reasoning_tokens`) |
| `doubao_finish_content_filter.sse` | `finish_reason: "content_filter"`, and the choice's `moderation_hit_type` | the doc on streaming (`content_filter`); the SDK's `Choice` |
| `doubao_usage_on_finish.sse` | a model that puts the usage on the chunk that carries the finish reason, whatever `stream_options` says | the doc on streaming (`deepseek-v4-1-flash-economy-260910`) |
| `doubao_error_chunk.sse` | an error object as a chunk of the stream, in the shape of a failure over HTTP | the SDK's `APIError` (`code`, `message`, `type`, `param`, `request_id`) and Ark's table of error codes (`ServerOverloaded`); that it comes as a chunk is Chat Completions' own shape |
| `doubao_cut.sse` | a body that ends before the finish reason | — |
| `doubao_empty.sse` | a reply that says nothing | — |

## Recorded replies (`.recorded.sse`)

The body of a streamed reply, as the service sent it: one JSON chunk per `data:` frame. The AI SDK
keeps a recording one JSON chunk per line; each line is framed here as the `data:` event the API
sends, and the JSON of every event is byte-identical to its line.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `qwen_text.recorded.sse` | `qwen3-max` (Qwen on DashScope) | a long text reply over 171 deltas; `finish_reason: "stop"`; a last chunk with no choices and the usage (18 in, 779 out, `cached_tokens: 0`) | vercel-ai@2c6308e `packages/alibaba/src/__fixtures__/alibaba-text.chunks.txt` |
| `qwen_tool_call.recorded.sse` | `qwen3-max` (Qwen on DashScope) | one call of `weather`, its arguments `{"location": "San Francisco"}` in two pieces, then a piece that says nothing; an empty `id` on the pieces that follow the first; `finish_reason: "tool_calls"`; the usage (295 in, 22 out) | vercel-ai@2c6308e `packages/alibaba/src/__fixtures__/alibaba-tool-call.chunks.txt` |
| `qwen_reasoning.recorded.sse` | `qwen3-max` (Qwen on DashScope) | reasoning over 220 deltas and text over 52; `reasoning_content: null` on the last delta; the usage (24 in, 1355 out, `reasoning_tokens: 1084`) | vercel-ai@2c6308e `packages/alibaba/src/__fixtures__/alibaba-reasoning.chunks.txt` |
| `deepseek_reasoning.recorded.sse` | `deepseek-v4-pro` (DeepSeek, as Azure served it) | a reply with reasoning in `reasoning_content` over 445 chunks and text over 337; `tool_calls: null` in every delta; `finish_reason: "stop"`; a last chunk with no choices and the usage (19 in, 1720 out, `reasoning_tokens: 0`) | vercel-ai@2c6308e `packages/azure/src/__fixtures__/azure-deepseek-reasoning.1.chunks.txt` |

- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

The replay test that reads it is in `src/ai/profiles.rs`: the stream goes through the chat core with
the quirks of the profile compiled in from `agent/providers/deepseek.toml`.

## Bodies written for MiniMax (`.sse`)

No reference project carries a recording of MiniMax — a test of rig's says so ("because no MiniMax
recording exists") — and none of them states the shape of its OpenAI-compatible chat stream: the AI
SDK and pi reach MiniMax through its Anthropic-compatible endpoint, and the clients of rig and
adk-rust say nothing of the reply's shape. These bodies were written for this repository after the
examples of MiniMax's own reference for that API, read on 2026-12-14: a `usage` of `null` on every
chunk, a `name` on the first delta, `reasoning_content` beside `content`, and the usage in a last
chunk of its own. The replay tests that read them are in `src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `minimax_text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 12 in and 5 out in a last chunk | `platform.minimax.io/docs/api-reference/text-chat` (the streaming example; `stream_options.include_usage`, "Whether to include token usage in the streaming response") |
| `minimax_reasoning.sse` | reasoning in `reasoning_content`, one chunk carrying it beside `content`; the usage of the reference's example of a reply, 172 in with 159 read from the cache and 312 out | the same (the streaming example; the deep-thinking reply, `cached_tokens: 159`) |
| `minimax_tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the same (its tool-use example is a reply, not a stream) |
| `minimax_tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no MiniMax example shows it |
| `minimax_parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `minimax_finish_length.sse` | `finish_reason: "length"`, a chunk's "reached `max_completion_tokens` limit" | the reference (`finish_reason` of a chunk) |
| `minimax_finish_content_filter.sse` | `finish_reason: "content_filter"` | the reference (`finish_reason` of a reply) |
| `minimax_error_chunk.sse` | an error object as a chunk of the stream | Chat Completions' own shape |
| `minimax_cut.sse` | a body that ends before the finish reason | — |
| `minimax_empty.sse` | a reply that says nothing | — |

## A reference's own fixtures (`.sse`)

No reference project carries a recording of Moonshot. What the AI SDK keeps for it are bodies it
wrote itself, in the shape of Moonshot's replies, each made to show one thing about them; they are
framed here as the API would send them, one JSON chunk per `data:` frame, and nothing else is
changed. The replay tests that read them are in `src/ai/profiles.rs`.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `moonshot_stream.sse` | `kimi-k3` | reasoning in two deltas, then text; usage of 9 in and 12 out with `reasoning_tokens: 7` on the last chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream.chunks.txt` |
| `moonshot_tool_call.sse` | `kimi-k3` | one call of `get_weather`, its arguments whole, and `finish_reason: "tool_calls"` in the same chunk as the usage | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-tool-call.chunks.txt` |
| `moonshot_indexless_tool_calls.sse` | `kimi-k2.5` | two calls in one delta with no `index`, told apart by their place; the arguments that follow carry neither an index nor an id; the usage on the choice and on the chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-indexless-tool-calls.chunks.txt` |
| `moonshot_choice_usage.sse` | `kimi-k2.5` | the usage on the choice only, with no usage on the chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-choice-usage.chunks.txt` |
| `moonshot_usage_precedence.sse` | `kimi-k2.5` | a usage on the choice (12 in, 5 out) and a larger one on the last chunk (99 in, 33 out) | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-usage-precedence.chunks.txt` |
| `moonshot_malformed_tool_call_index.sse` | `kimi-k2.5` | a tool call whose `index` is `"not-a-number"` | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-malformed-tool-call-index.chunks.txt` |
| `moonshot_error.sse` | — | a stream that is one error object: `{"error": {"message": "Internal server error", "type": "server_error", "code": "upstream_failure"}}` | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-error.chunks.txt` |

## Bodies written for Zhipu (`.sse`, `.json`)

No reference project carries a recording of Zhipu's replies — a test of rig's says so itself ("no
Z.AI recording") — so these bodies were written for this repository, from what the references state
of its wire, in the shape of Chat Completions chunks. The replay tests that read them are in
`src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `zhipu_text.sse` | text in two deltas; usage of 12 in and 5 out in a last chunk with no choices | pi-mono@4123da5 `packages/ai/test/openai-completions-tool-choice.test.ts` ("maps non-standard provider finish_reason values to stopReason error": a chunk's `usage` in the fields Zhipu writes) |
| `zhipu_reasoning.sse` | reasoning in `reasoning_content` before the text; 8 of 20 prompt tokens read from the cache, 12 of 15 completion tokens of reasoning | aisdk@e040467 `src/providers/openai_chat_completions/language_model.rs:93` (`delta.reasoning_content`) |
| `zhipu_tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk: what goes out without `tool_stream` | pi-mono@4123da5 `packages/ai/src/api/openai-completions.ts:780-784` (`tool_stream` turns the streaming of calls on) |
| `zhipu_tool_call_stream.sse` | the same call in pieces of its arguments: what goes out with `tool_stream` | the same |
| `zhipu_parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `zhipu_finish_sensitive.sse` | `finish_reason: "sensitive"` | rig@a57157e `crates/rig-core/src/providers/openai/wire/dialects.rs:405-420` (`ZAI`: `sensitive` is its content filter) |
| `zhipu_finish_context_window.sse` | `finish_reason: "model_context_window_exceeded"` | the same (a stop at a length) |
| `zhipu_finish_network_error.sse` | `finish_reason: "network_error"`, which neither the protocol nor the profile has a word for | pi-mono@4123da5 `packages/ai/test/openai-completions-tool-choice.test.ts` (the test named above) |
| `zhipu_error_chunk.sse` | an error object with Zhipu's code `1261` as a chunk of the stream | pi-mono@4123da5 `packages/ai/test/overflow.test.ts` ("detects z.ai prompt-too-long errors") |
| `zhipu_error_1261.json` | the body of a 400 whose prompt does not fit | the same |
| `zhipu_cut.sse` | a body that ends before the finish reason | — |
| `zhipu_empty.sse` | a reply that says nothing | — |

## Bodies written for Hunyuan (`.sse`)

The AI SDK's Tencent provider (`packages/tencent`, vercel-ai@cb446fc) speaks to TokenHub as to any
OpenAI-compatible endpoint and tests it with a stub of a reply alone; no reference carries a
recording of TokenHub's, and rig, pi-mono, aisdk, adk-rust and async-openai say nothing of it. These
bodies were written for this repository after the reference of the platform's own Chat Completions
API (`tencentcloud.com/document/product/1300/82345`), its guide for Hunyuan (`…/1300/80695`) and its
table of error codes (`…/1300/82348`), read on 2026-12-14: `role` on the first delta alone,
`reasoning_content` before `content`, `"usage": null` on every chunk but the last, a `data: {"error": …}`
frame for a failure inside a stream, and `[DONE]`. The replay tests that read them are in
`src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `hunyuan_text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a last chunk of `choices: []`, and the platform's own `search_info` on every chunk | the reference (`stream_options.include_usage`: usage in the final chunk; `search_info`) |
| `hunyuan_reasoning.sse` | reasoning in two deltas before the text; the usage of the guide's example, 221 of output with 175 reasoning tokens, and 32 of the 48 prompt tokens read from the cache, reported in `prompt_tokens_details.cached_tokens` and in the platform's `cache_read_tokens` | the guide for Hunyuan (`completion_tokens_details.reasoning_tokens`, `prompt_tokens_details.cached_tokens`); the reference (`usage`) |
| `hunyuan_tool_call.sse` | a call whole in one delta with the content null, and `finish_reason: "tool_calls"` in the same chunk | the reference (`content` may be null when `tool_calls` is present) |
| `hunyuan_tool_call_stream.sse` | the same call in pieces of its arguments, by their index | the reference (`tool_calls`: the first frame carries the id, the type and the name, the others append arguments) |
| `hunyuan_parallel_tool_calls.sse` | two calls, told apart by their index | the reference (`parallel_tool_calls`, on by default) |
| `hunyuan_finish_length.sse` | `finish_reason: "length"` | the reference (`finish_reason`) |
| `hunyuan_finish_content_filter.sse` | `finish_reason: "content_filter"` | the reference (`finish_reason`) |
| `hunyuan_error_frame.sse` | a failure inside the stream: the gateway's `data: {"error": …}` frame, in the shape of a failure over HTTP, then `[DONE]` | the reference (errors after a 200) and the table of error codes (`429006`, `upstream_error`) |
| `hunyuan_cut.sse` | a body that ends before the finish reason | — |
| `hunyuan_empty.sse` | a reply that says nothing | — |

## Bodies recorded of xAI (`xai_*.recorded.sse`)

The AI SDK carried a Chat Completions model of xAI until it moved the provider to the Responses
API; its two recordings of the chat endpoint stay in `packages/xai/src/__fixtures__/`, one JSON
value a line, and are copied here with a `data:` line per chunk and `[DONE]` added. They are the
only recordings of xAI's chat endpoint in the six references: rig's 27 cassettes of xAI are 61
exchanges with `/v1/responses`, and pi's and the AI SDK's models of today speak to that endpoint
too. What the two show, once and for all: the reasoning of a reasoning model in
`delta.reasoning_content`; a chunk that says the finish reason with an empty delta; a last chunk
of `choices: []` that carries the usage, with the cache reads in `prompt_tokens_details`, the
reasoning tokens in `completion_tokens_details`, and `cost_in_usd_ticks` and `num_sources_used` of
xAI's own. The replay tests that read them are in `src/ai/profiles.rs`.

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `xai_text.recorded.sse` | `grok-3-mini` | the reasoning in five deltas of `reasoning_content` (`First`, `,`, ` the`, ` user`, ` said`), the text in one (`Hello`), `finish_reason: "stop"`, and the usage in a last chunk with no choice: 12 prompt tokens of which 11 cached, a completion of one token, 290 reasoning tokens and a total of 303, and a cost of 1,466,250 ticks | vercel-ai@a3cec8f `packages/xai/src/__fixtures__/xai-text.chunks.txt` |
| `xai_tool_call.recorded.sse` | `grok-3-mini` | the reasoning in four deltas, then a call of `weather` whole in one delta with its `index` and its id; `finish_reason: "tool_calls"`; the usage of 291 prompt tokens of which 290 cached, 26 of completion, 196 of reasoning and a total of 513 | vercel-ai@a3cec8f `packages/xai/src/__fixtures__/xai-tool-call.chunks.txt` |

## Bodies written for xAI (`.sse`)

Written for this repository in the shape of the recordings above and of the chunk schema of xAI's
official OpenAPI description (`xai-org/xai-sdk-ts` at `7af3009`, `spec/openapi.json`:
`ChatResponseChunk`, `ChoiceChunk`, `Delta`, `ToolCall`, `Usage`). The replay tests that read them
are in `src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `xai_tool_call_pieces.sse` | a call in pieces: the first carries the id, the name and no arguments, the others the arguments by the call's index; the usage counts 44 reasoning tokens beside 9 of completion | the official description (`Delta.tool_calls`, `ToolCall.index`); the recordings (the usage) |
| `xai_length.sse` | `finish_reason: "length"` | the official description (`finish_reason`: `stop`, `length`) |
| `xai_empty.sse` | a reply that says nothing | — |
| `xai_cut.sse` | `xai_text.recorded.sse` without the chunk that says `stop`, the one with the usage and `[DONE]` | — |

The failures of the chat endpoint were not recorded. The two bodies in the failure test of
`src/ai/profiles.rs` are what xAI answered rig's requests to its Responses endpoint, copied from
rig@9c968e6 `crates/rig-cassette/fixtures/cassettes/xai/response_identity/auth_rejection_classifies_with_contract.yaml`
and `request_identity_matrix/responses.yaml` (its third exchange):
`{"code": "invalid-argument", "error": "Incorrect API key provided. …"}` on a 400, and a
temperature out of range on a 400 too.

- **vercel-ai@a3cec8f**: [vercel/ai](https://github.com/vercel/ai) at
  `a3cec8f379e8f74ef80a609957276250027aad11`, Apache-2.0 (`LICENSE`), for the xAI files.
- **rig@9c968e6**: [rig](https://github.com/0xPlaygrounds/rig) at
  `9c968e6c8c87ed8db378e98145619650e035cd41`, MIT (`LICENSE`, Copyright (c) 2024, Playgrounds
  Analytics Inc.), for the two bodies of a failure.

## Bodies written for Qianfan (`.sse`)

No reference project carries a recording of Qianfan's, and none of them states the shape of its
OpenAI-compatible chat stream: adk-rust's client speaks to the endpoint as to any compatible one and
says nothing of a reply's shape, ERNIE's models are in aisdk's lists of what other hosts serve, and
vercel-ai, rig, pi-mono and async-openai have nothing of Baidu. These bodies were written for this
repository after the reference of the platform's own API of version 2
(`cloud.baidu.com/doc/qianfan-api/s/3m7of64lb`, read on 2026-12-14) — `role` on the first delta
alone, `reasoning_content` before `content`, `flag` on a choice, the usage in the last chunk when
the others say null, and `[DONE]` — and after its doc on deep thinking for the usage of a thinking
model. The replay tests that read them are in `src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `qianfan_text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a last chunk of `choices: []`, `flag: 0` on the chunk that finishes | the reference (`stream_options.include_usage`: the last chunk carries the usage; `flag`) |
| `qianfan_reasoning.sse` | reasoning in two deltas before the text; the usage of the doc's example of a thinking model, 544 of output with 446 reasoning tokens | the doc on deep thinking (`delta.reasoning_content`, `completion_tokens_details.reasoning_tokens`) |
| `qianfan_cache.sse` | cache reads in `prompt_tokens_details.cached_tokens`, reported by the one model the reference names for them | the reference (`usage`) |
| `qianfan_tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the reference (`tool_calls`, `finish_reason`) |
| `qianfan_tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no example of the platform shows it |
| `qianfan_parallel_tool_calls.sse` | two calls, told apart by their index | the reference (`parallel_tool_calls`, on by default) |
| `qianfan_finish_length.sse` | `finish_reason: "length"` | the reference (`finish_reason`) |
| `qianfan_finish_content_filter.sse` | `finish_reason: "content_filter"`, the reply replaced with `**` | the reference (`finish_reason`) |
| `qianfan_error_chunk.sse` | an error object as a chunk of the stream: the reference's own example of a failure's body | the table of error codes; that it comes as a chunk is Chat Completions' own shape |
| `qianfan_cut.sse` | a body that ends before the finish reason | — |
| `qianfan_empty.sse` | a reply that says nothing | — |

## Bodies recorded of Mistral (`mistral_*.recorded.sse`)

rig carries recordings of the real endpoint in 32 cassettes
(`crates/rig-cassette/fixtures/cassettes/mistral/`, MIT), and the AI SDK carries recorded chunks in
`packages/mistral/src/__fixtures__/`, one JSON value a line. The bodies here are copied as they
are — from rig with its `data:` lines, the chunks as Mistral sent them, the value of `p` replaced
by letters and some ids by `REDACTED` in the recording; from the AI
SDK with a `data:` line per chunk and `[DONE]` added. What they show, once and for all: no
`stream_options` was sent in any recorded request, and the usage comes in the chunk that carries
the finish reason; a tool call arrives whole in one delta, with its `index`; `created` is `0` in
rig's recordings. The replay tests that read them are in `src/ai/profiles.rs`.

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `mistral_text.recorded.sse` | `mistral-large-latest` | text in two deltas (`cache`, ` probe ready`); `finish_reason: "stop"` and the usage (1783 in, 4 out, `cached_tokens: 0`) in the same chunk | rig@998babf `prompt_caching/streaming_probe.yaml`, the second exchange |
| `mistral_cache.recorded.sse` | `mistral-large-latest` | the same reply to the first of the probe's requests, with 1,664 of the 1,783 prompt tokens read from the cache (`prompt_tokens_details.cached_tokens`) | the same cassette, the first exchange |
| `mistral_tool_calls.recorded.sse` | `mistral-small-latest` | two calls of one function (`lookup_record`) whole in the same delta, told apart by `index` 0 and 1 and by their id; `finish_reason: "tool_calls"` and the usage (224 in, 21 out) in that chunk | rig@998babf `history_survival_matrix/streaming.yaml`, the first exchange |
| `mistral_tool_call_unicode.recorded.sse` | `mistral-small-latest` | a call of `record_payload` whose arguments carry `café 東京`; 144 of the 171 prompt tokens from the cache | rig@998babf `tool_lifecycle_matrix/streaming_mistral_small_nested_agent.yaml` |
| `mistral_incremental_tool_call.recorded.sse` | `zai-glm-5-2` | a call in pieces: the first carries the id, the name and no arguments, the second the arguments by the call's index; the last says `tool_calls` and carries the usage (171 in, 128 of them cached, 14 out) | vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-incremental-tool-call.chunks.txt` |
| `mistral_reasoning.recorded.sse` | `magistral-medium-2507` | the reasoning in two `thinking` parts of `content` (`thinking: [{type: "text", text}]`), then the text in a `text` part; `finish_reason: "stop"` and the usage (10 in, 46 out) in the same chunk | vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-reasoning.chunks.txt` |
| `mistral_length.recorded.sse` | `ministral-3b-latest` | one word (`Here`) and `finish_reason: "length"`, with the usage (18 in, 1 out) in the same chunk | rig@998babf `terminal_metadata_matrix/streaming_ministral_3b_tiny_plain_one.yaml` |
| `mistral_truncated_tool_call.recorded.sse` | `ministral-3b-latest` | a call of `file_report` cut by the output limit after its name: `"arguments": ""`, `finish_reason: "length"` (125 in, 4 out) | rig@998babf `tool_truncation_matrix/streaming_ministral_3b_low_model.yaml` |
| `mistral_json_then_tool_call.recorded.sse` | `mistral-small-latest` | JSON mode (`response_format: json_object` asked): the object in three pieces of text (`{`, `total": 4`, `2}`), then a call of `add` in the chunk that says `tool_calls` (88 in, 25 out) | rig@998babf `request_shape_matrix/streaming_mistral_small_json_any.yaml` |
| `mistral_audio_usage.recorded.sse` | `voxtral-small-latest` | a text reply of 15 deltas to a request with audio; the usage (11 in, 9 of them cached, 15 out) carries Mistral's own `prompt_audio_seconds` and `prompt_tokens_details.audio_tokens` | rig@998babf `multimodal_content/streaming_agent_sends_audio.yaml` |

## Bodies written for Mistral (`.sse`)

Written for this repository in the shape of rig's recordings above, with the id `REDACTED` as rig
writes it. The replay tests that read them are in `src/ai/profiles.rs`.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `mistral_usage_details.sse` | `OK`, then a reply that ends with a usage of every detail: `num_cached_tokens`, `prompt_token_details` beside `prompt_tokens_details`, `completion_tokens_details.reasoning_tokens`, `prompt_audio_seconds` and fields of Mistral's own; a first chunk with an intermediate usage | the AI SDK's test data, vercel-ai@a3cec8f `packages/mistral/src/__fixtures__/mistral-usage-details.chunks.txt` (its id says `usage-details-stream`), copied as the recorded chunks are |
| `mistral_finish_model_length.sse` | `finish_reason: "model_length"` | the official client's types, `mistralai/client-ts` at `21c1ef7`, `docs/models/components/chatcompletionchoicefinishreason.md` (`stop`, `length`, `model_length`, `error`, `tool_calls`); vercel-ai@a3cec8f `packages/mistral/src/map-mistral-finish-reason.ts` |
| `mistral_finish_error.sse` | `finish_reason: "error"`, with the usage in the same chunk | the same; pi-mono@e0ecae7 `packages/ai/test/mistral-raw-stop-reason.test.ts` |
| `mistral_empty.sse` | a reply that says nothing | — |
| `mistral_cut.sse` | `mistral_text.recorded.sse` without the chunk that says `stop` and without `[DONE]` | — |

The bodies of Mistral's failures are not files: they are the two shapes rig recorded, in the two
failure tests of `src/ai/profiles.rs` — the error object as the body itself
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
