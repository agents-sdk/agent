# Hunyuan (Tencent TokenHub)

The profile, catalog entries and test data of `hunyuan`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `hy4-flash`, `hy4`, `hy4-preview`, `hy3`, `hy-mt3-pro`, `hy-mt3-plus`, `hy-mt3-lite` | Hunyuan's models on TokenHub: the four chat models reason and the two `hy4`s take images; the three translation models do neither, and answer to the names `hy-mt2-pro`, `hy-mt2-plus` and `hy-mt2-lite`; context windows of 8,192 to 1,048,576 and output limits of 4,096 to 131,072 | the model list of TokenHub, `tencentcloud.com/document/product/1300/78934` (read 2026-12-14), `k` and `M` read as 1,024 and 1,024 squared; vercel-ai@cb446fc `packages/tencent/src/tencent-model-catalog.ts` (`tencentLanguageModelIds`) |

## Test data

### Bodies written for Hunyuan (`.sse`)

The AI SDK's Tencent provider (`packages/tencent`, vercel-ai@cb446fc) speaks to TokenHub as to any
OpenAI-compatible endpoint and tests it with a stub of a reply alone; no reference carries a
recording of TokenHub's, and rig, pi-mono, aisdk, adk-rust and async-openai say nothing of it. These
bodies were written for this repository after the reference of the platform's own Chat Completions
API (`tencentcloud.com/document/product/1300/82345`), its guide for Hunyuan (`…/1300/80695`) and its
table of error codes (`…/1300/82348`), read on 2026-12-14: `role` on the first delta alone,
`reasoning_content` before `content`, `"usage": null` on every chunk but the last, a `data: {"error": …}`
frame for a failure inside a stream, and `[DONE]`. The replay tests that read them are in
the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a last chunk of `choices: []`, and the platform's own `search_info` on every chunk | the reference (`stream_options.include_usage`: usage in the final chunk; `search_info`) |
| `reasoning.sse` | reasoning in two deltas before the text; the usage of the guide's example, 221 of output with 175 reasoning tokens, and 32 of the 48 prompt tokens read from the cache, reported in `prompt_tokens_details.cached_tokens` and in the platform's `cache_read_tokens` | the guide for Hunyuan (`completion_tokens_details.reasoning_tokens`, `prompt_tokens_details.cached_tokens`); the reference (`usage`) |
| `tool_call.sse` | a call whole in one delta with the content null, and `finish_reason: "tool_calls"` in the same chunk | the reference (`content` may be null when `tool_calls` is present) |
| `tool_call_stream.sse` | the same call in pieces of its arguments, by their index | the reference (`tool_calls`: the first frame carries the id, the type and the name, the others append arguments) |
| `parallel_tool_calls.sse` | two calls, told apart by their index | the reference (`parallel_tool_calls`, on by default) |
| `finish_length.sse` | `finish_reason: "length"` | the reference (`finish_reason`) |
| `finish_content_filter.sse` | `finish_reason: "content_filter"` | the reference (`finish_reason`) |
| `error_frame.sse` | a failure inside the stream: the gateway's `data: {"error": …}` frame, in the shape of a failure over HTTP, then `[DONE]` | the reference (errors after a 200) and the table of error codes (`429006`, `upstream_error`) |
| `cut.sse` | a body that ends before the finish reason | — |
| `empty.sse` | a reply that says nothing | — |
