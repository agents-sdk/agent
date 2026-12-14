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
