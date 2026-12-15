# MiniMax

The profile, catalog entries and test data of `minimax`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `MiniMax-M4`, `MiniMax-M4-Highspeed`, `MiniMax-M3.1-Flash`, `MiniMax-M3`, `DeepSeek-Flash`, `MiniMax-M2.7`, `MiniMax-M2.7-highspeed`, `MiniMax-M2.5`, `MiniMax-M2.5-highspeed`, `MiniMax-M2.1`, `MiniMax-M2` | every model reasons; the models of MiniMax's matrix take images (`DeepSeek-Flash` among them) with a context window of 1,000,000 and an output limit of 262,144 (`MiniMax-M4`, `MiniMax-M4-Highspeed`), 524,288 (`MiniMax-M3.1-Flash`, `MiniMax-M3`) or 393,216 (`DeepSeek-Flash`); the M2 generation takes no images, has 204,800 and 131,072, and is retired | MiniMax's matrix for its chat API, `platform.minimax.io/docs/guides/text-models-matrix` (read 2026-12-14); rig@a57157e `crates/rig-core/src/catalog/models.json` (`minimax`: `limit`, `modalities`, `status`); vercel-ai@4fd8bd6 `packages/minimax/src/minimax-model-catalog.ts` (`languageModelDefinitions`: `image`) |

## Test data

### Bodies written for MiniMax (`.sse`)

No reference project carries a recording of MiniMax — a test of rig's says so ("because no MiniMax
recording exists") — and none of them states the shape of its OpenAI-compatible chat stream: the AI
SDK and pi reach MiniMax through its Anthropic-compatible endpoint, and the clients of rig and
adk-rust say nothing of the reply's shape. These bodies were written for this repository after the
examples of MiniMax's own reference for that API, read on 2026-12-14: a `usage` of `null` on every
chunk, a `name` on the first delta, `reasoning_content` beside `content`, and the usage in a last
chunk of its own. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | text in two deltas, `"usage": null` on every chunk, usage of 12 in and 5 out in a last chunk | `platform.minimax.io/docs/api-reference/text-chat` (the streaming example; `stream_options.include_usage`, "Whether to include token usage in the streaming response") |
| `reasoning.sse` | reasoning in `reasoning_content`, one chunk carrying it beside `content`; the usage of the reference's example of a reply, 172 in with 159 read from the cache and 312 out | the same (the streaming example; the deep-thinking reply, `cached_tokens: 159`) |
| `tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk | the same (its tool-use example is a reply, not a stream) |
| `tool_call_stream.sse` | the same call in pieces of its arguments, by their index | Chat Completions' own shape; no MiniMax example shows it |
| `parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `finish_length.sse` | `finish_reason: "length"`, a chunk's "reached `max_completion_tokens` limit" | the reference (`finish_reason` of a chunk) |
| `finish_content_filter.sse` | `finish_reason: "content_filter"` | the reference (`finish_reason` of a reply) |
| `error_chunk.sse` | an error object as a chunk of the stream | Chat Completions' own shape |
| `cut.sse` | a body that ends before the finish reason | — |
| `empty.sse` | a reply that says nothing | — |
