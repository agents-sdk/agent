# ERNIE (Baidu Qianfan)

The profile, catalog entries and test data of `qianfan`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `ernie-5.5-flash-preview`, `ernie-light-dt-1.0`, `ernie-5.1`, `deepseek-v4.1-flash-1214`, `deepseek-v4.1-flash-1017`, `deepseek-v4.1-flash`, `deepseek-v4-pro-0813`, `deepseek-v4-pro`, `minimax-m4`, `qwen3.5-397b-a17b`, `qwen3.5-122b-a10b`, `qwen3.5-27b`, `qwen3.5-35b-a3b`, `glm-5.4`, `glm-5.3-flash`, `glm-5.3`, `kimi-k2.6` | the models of Qianfan ModelBuilder, ERNIE's and the ones of other makers it hosts: every one reasons, as its doc on deep thinking lists them or their maker says of them; only the three `deepseek-v4.1-flash` ids are said to take images; context windows of 131,072 to 1,048,576 and output limits of 65,536 to 1,048,576 | the model list of Qianfan ModelBuilder, `cloud.baidu.com/doc/qianfan/s/rmh4stp0j`, and its doc on deep thinking, `cloud.baidu.com/doc/qianfan-docs/s/Wm95lyynv` (read 2026-12-14), `k` and `M` read as 1,024 and 1,024 squared; MiniMax's matrix for `minimax-m4` |

## Test data

### Bodies written for Qianfan (`.sse`)

No reference project carries a recording of Qianfan's, and none of them states the shape of its
OpenAI-compatible chat stream: adk-rust's client speaks to the endpoint as to any compatible one and
says nothing of a reply's shape, ERNIE's models are in aisdk's lists of what other hosts serve, and
vercel-ai, rig, pi-mono and async-openai have nothing of Baidu. These bodies were written for this
repository after the reference of the platform's own API of version 2
(`cloud.baidu.com/doc/qianfan-api/s/3m7of64lb`, read on 2026-12-14) — `role` on the first delta
alone, `reasoning_content` before `content`, `flag` on a choice, the usage in the last chunk when
the others say null, and `[DONE]` — and after its doc on deep thinking for the usage of a thinking
model. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 23 in and 9 out in a last chunk of `choices: []`, `flag: 0` on the chunk that finishes | the reference (`stream_options.include_usage`: the last chunk carries the usage; `flag`) |
| `reasoning.sse` | reasoning in two deltas before the text; the usage of the doc's example of a thinking model, 544 of output with 446 reasoning tokens | the doc on deep thinking (`delta.reasoning_content`, `completion_tokens_details.reasoning_tokens`) |
| `cache.sse` | cache reads in `prompt_tokens_details.cached_tokens`, reported by the one model the reference names for them | the reference (`usage`) |
| `tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the reference (`tool_calls`, `finish_reason`) |
| `tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no example of the platform shows it |
| `parallel_tool_calls.sse` | two calls, told apart by their index | the reference (`parallel_tool_calls`, on by default) |
| `finish_length.sse` | `finish_reason: "length"` | the reference (`finish_reason`) |
| `finish_content_filter.sse` | `finish_reason: "content_filter"`, the reply replaced with `**` | the reference (`finish_reason`) |
| `error_chunk.sse` | an error object as a chunk of the stream: the reference's own example of a failure's body | the table of error codes; that it comes as a chunk is Chat Completions' own shape |
| `cut.sse` | a body that ends before the finish reason | — |
| `empty.sse` | a reply that says nothing | — |
