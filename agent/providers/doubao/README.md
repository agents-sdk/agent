# Doubao (Volcano Ark)

The profile, catalog entries and test data of `doubao`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `doubao-seed-evolving`, `doubao-seed-2-1-pro-260915`, `doubao-seed-2-1-pro-260628`, `doubao-seed-2-1-lite-260915`, `doubao-seed-2-1-turbo-260628`, `doubao-seed-2-0-lite-260428`, `doubao-seed-2-0-mini-260428`, `doubao-seed-2-0-pro-260215`, `doubao-seed-character-260628`, `doubao-seed-character-251128`, `doubao-seed-translation-250915`, `deepseek-v4-1-flash-261017`, `deepseek-v4-1-flash-260910`, `deepseek-v4-1-flash-economy-261017`, `deepseek-v4-pro-ga-260813`, `deepseek-v4-flash-ga-260731`, `glm-5-4-261123`, `glm-5-3-flash-260828`, `glm-5-2-260617`, `kimi-k3-1-pro-261024` | the models of Doubao and of the makers Volcano Ark hosts: every one reasons but `doubao-seed-character-251128` and `doubao-seed-translation-250915`, which take no images either; `deepseek-v4-pro-ga-260813`, `deepseek-v4-flash-ga-260731` and `glm-5-2-260617` take none; context windows of 4,096 to 1,048,576, output limits of 3,072 to 1,048,576 | the model list of Volcano Ark, `docs.volcengine.com/docs/ark/model-list` (read 2026-12-14), its `K` read as 1,024 |

## Test data

### Bodies written for Doubao (`.sse`)

No reference project carries a recording of Doubao's, and none of them states the shape of Volcano
Ark's OpenAI-compatible chat stream: the AI SDK's ByteDance provider has image and video models
alone, adk-rust's client says nothing of a reply's shape, and rig, pi and async-openai have nothing
of ByteDance. These bodies were written for this repository after the example of Ark's own doc on
streaming (docs.volcengine.com/docs/ark/streaming-output, read on 2026-12-14) — a `usage` of
`null` on every chunk, `reasoning_content` before `content`, a chunk of `choices: []` that carries
the usage, and `[DONE]` — and after the types of the platform's official SDK
(`volcenginesdkarkruntime/types/chat`, in `volcengine/volcengine-python-sdk` and
`volcengine/volcengine-go-sdk`, Apache-2.0) for the other fields of a chunk, of the usage and of
an error. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a chunk of `choices: []` | the doc on streaming (`stream_options.include_usage`); the SDK's `ChatCompletionChunk` and `CompletionUsage` |
| `reasoning.sse` | the doc's own example, chunk for chunk: reasoning in two deltas before the text, nothing but `choices` and `usage` on a chunk, no `id` and no `model`; the usage chunk added, with 17 read from the cache and 40 reasoning tokens | the doc on streaming (its example of a stream); the SDK's `CompletionUsage` (`prompt_tokens_details.cached_tokens`, `completion_tokens_details.reasoning_tokens`) |
| `tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the doc on streaming (`finish_reason` of a chunk); the SDK's `ChoiceDeltaToolCall` |
| `tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no Ark example shows it |
| `parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `finish_length.sse` | `finish_reason: "length"`; 512 reasoning tokens among the 1,024 of output | the doc on streaming (`length`); the doc on deep thinking (`reasoning_tokens`) |
| `finish_content_filter.sse` | `finish_reason: "content_filter"`, and the choice's `moderation_hit_type` | the doc on streaming (`content_filter`); the SDK's `Choice` |
| `usage_on_finish.sse` | a model that puts the usage on the chunk that carries the finish reason, whatever `stream_options` says | the doc on streaming (`deepseek-v4-1-flash-economy-260910`) |
| `error_chunk.sse` | an error object as a chunk of the stream, in the shape of a failure over HTTP | the SDK's `APIError` (`code`, `message`, `type`, `param`, `request_id`) and Ark's table of error codes (`ServerOverloaded`); that it comes as a chunk is Chat Completions' own shape |
| `cut.sse` | a body that ends before the finish reason | — |
| `empty.sse` | a reply that says nothing | — |
