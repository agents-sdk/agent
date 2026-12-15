# DeepSeek

The profile, catalog entries and test data of `deepseek`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `deepseek-flash`, `deepseek-v4-flash`, `deepseek-v4-pro`, `deepseek-v4-flash-vision-exp` | the models reason; only the last one takes images | vercel-ai@2c6308e `packages/deepseek/src/deepseek-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`, `image`) |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi, nor for Zhipu's beyond one — pi keeps its model data out of the repository, and the AI
SDK's catalogs describe capabilities, not limits — so those entries leave them out rather than
guess. The one is `glm-5.3-flash`, whose limits one of pi's tests states. For the models of
TokenHub, of Volcano Ark and of Qianfan ModelBuilder they are the platform's own, read on
2026-12-14, and for MiniMax's they are MiniMax's own matrix, which rig's catalog carries too.
Mistral's model list, which rig recorded, states a context window and no output limit; for
`magistral-medium-latest`, which that list does not carry, neither is stated.

## Test data

### Recorded replies (`.recorded.sse`)

The body of a streamed reply, as the service sent it: one JSON chunk per `data:` frame. The AI SDK
keeps a recording one JSON chunk per line; each line is framed here as the `data:` event the API
sends, and the JSON of every event is byte-identical to its line.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `reasoning.recorded.sse` | `deepseek-v4-pro` (DeepSeek, as Azure served it) | a reply with reasoning in `reasoning_content` over 445 chunks and text over 337; `tool_calls: null` in every delta; `finish_reason: "stop"`; a last chunk with no choices and the usage (19 in, 1720 out, `reasoning_tokens: 0`) | vercel-ai@2c6308e `packages/azure/src/__fixtures__/azure-deepseek-reasoning.1.chunks.txt` |

- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

The replay test that reads it is in the provider suite (`src/ai/providers/suite_tests.rs`): the stream goes through the chat core with
the quirks of the profile compiled in from `provider.toml`.
