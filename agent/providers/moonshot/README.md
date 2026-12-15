# Kimi (Moonshot)

The profile, catalog entries and test data of `moonshot`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `kimi-k2.5`, `kimi-k2.6`, `kimi-k2.7-code`, `kimi-k2.7-code-highspeed`, `kimi-k3`, `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed`, `moonshot-v1-auto`, `moonshot-v1-8k`, `moonshot-v1-32k`, `moonshot-v1-128k`, `moonshot-v1-8k-vision-preview`, `moonshot-v1-32k-vision-preview`, `moonshot-v1-128k-vision-preview` | the `kimi` models reason and take images; the `moonshot-v1` models do not reason, and only the vision previews take images | vercel-ai@2c6308e `packages/moonshotai/src/moonshotai-model-catalog.ts` (`languageModelDefinitions`: `reasoning`, `image`) |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi, nor for Zhipu's beyond one — pi keeps its model data out of the repository, and the AI
SDK's catalogs describe capabilities, not limits — so those entries leave them out rather than
guess. The one is `glm-5.3-flash`, whose limits one of pi's tests states. For the models of
TokenHub, of Volcano Ark and of Qianfan ModelBuilder they are the platform's own, read on
2026-12-14, and for MiniMax's they are MiniMax's own matrix, which rig's catalog carries too.
Mistral's model list, which rig recorded, states a context window and no output limit; for
`magistral-medium-latest`, which that list does not carry, neither is stated.

## Test data

### A reference's own fixtures (`.sse`)

No reference project carries a recording of Moonshot. What the AI SDK keeps for it are bodies it
wrote itself, in the shape of Moonshot's replies, each made to show one thing about them; they are
framed here as the API would send them, one JSON chunk per `data:` frame, and nothing else is
changed. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `stream.sse` | `kimi-k3` | reasoning in two deltas, then text; usage of 9 in and 12 out with `reasoning_tokens: 7` on the last chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream.chunks.txt` |
| `tool_call.sse` | `kimi-k3` | one call of `get_weather`, its arguments whole, and `finish_reason: "tool_calls"` in the same chunk as the usage | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-tool-call.chunks.txt` |
| `indexless_tool_calls.sse` | `kimi-k2.5` | two calls in one delta with no `index`, told apart by their place; the arguments that follow carry neither an index nor an id; the usage on the choice and on the chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-indexless-tool-calls.chunks.txt` |
| `choice_usage.sse` | `kimi-k2.5` | the usage on the choice only, with no usage on the chunk | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-choice-usage.chunks.txt` |
| `usage_precedence.sse` | `kimi-k2.5` | a usage on the choice (12 in, 5 out) and a larger one on the last chunk (99 in, 33 out) | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-usage-precedence.chunks.txt` |
| `malformed_tool_call_index.sse` | `kimi-k2.5` | a tool call whose `index` is `"not-a-number"` | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-stream-malformed-tool-call-index.chunks.txt` |
| `error.sse` | — | a stream that is one error object: `{"error": {"message": "Internal server error", "type": "server_error", "code": "upstream_failure"}}` | vercel-ai@2c6308e `packages/moonshotai/src/__fixtures__/moonshotai-error.chunks.txt` |
