# Zhipu GLM

The profile, catalog entries and test data of `zhipu`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `glm-4.5`, `glm-4.5-air`, `glm-4.5-flash`, `glm-4.5v`, `glm-4.5-airx`, `glm-4.6`, `glm-4.6-air`, `glm-4.6-x`, `glm-4.6v`, `glm-4.6v-flash`, `glm-4.7`, `glm-4.7-flash`, `glm-4.7-flashx`, `glm-5`, `glm-5.1`, `glm-5.2`, `glm-5.3`, `glm-5.3-flash`, `glm-5.3-flashx`, `glm-5.3-flashx-legal`, `glm-5.3-highspeed`, `glm-5.4`, `glm-5v-turbo` | the models reason, and the vision ones take images (`glm-4.5v`, `glm-4.6v`, `glm-4.6v-flash`, `glm-5.3-flash`, `glm-5.3-flashx`, `glm-5.3-flashx-legal`, `glm-5.4`, `glm-5v-turbo`); `glm-4.5-airx`, `glm-4.6-air` and `glm-4.6-x` say only that they take no images; `glm-5.3-flash` has a context window of 1,000,000 and an output limit of 131,072 | aisdk@e040467 `src/providers/zhipuai/capabilities.rs` and `src/providers/zhipuai-coding-plan/capabilities.rs` (`model_capabilities!`: `ReasoningSupport`, `ImageInputSupport`); rig@a57157e `crates/rig-core/src/providers/zai.rs` (`reads_images`); pi-mono@4123da5 `packages/ai/test/zai-coding-plan-models.test.ts` (`glm-5.3-flash`: `contextWindow`, `maxTokens`) |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi, nor for Zhipu's beyond one — pi keeps its model data out of the repository, and the AI
SDK's catalogs describe capabilities, not limits — so those entries leave them out rather than
guess. The one is `glm-5.3-flash`, whose limits one of pi's tests states. For the models of
TokenHub, of Volcano Ark and of Qianfan ModelBuilder they are the platform's own, read on
2026-12-14, and for MiniMax's they are MiniMax's own matrix, which rig's catalog carries too.
Mistral's model list, which rig recorded, states a context window and no output limit; for
`magistral-medium-latest`, which that list does not carry, neither is stated.

## Test data

### Bodies written for Zhipu (`.sse`, `.json`)

No reference project carries a recording of Zhipu's replies — a test of rig's says so itself ("no
Z.AI recording") — so these bodies were written for this repository, from what the references state
of its wire, in the shape of Chat Completions chunks. The replay tests that read them are in
the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | text in two deltas; usage of 12 in and 5 out in a last chunk with no choices | pi-mono@4123da5 `packages/ai/test/openai-completions-tool-choice.test.ts` ("maps non-standard provider finish_reason values to stopReason error": a chunk's `usage` in the fields Zhipu writes) |
| `reasoning.sse` | reasoning in `reasoning_content` before the text; 8 of 20 prompt tokens read from the cache, 12 of 15 completion tokens of reasoning | aisdk@e040467 `src/providers/openai_chat_completions/language_model.rs:93` (`delta.reasoning_content`) |
| `tool_call.sse` | a call whole in one delta, with `finish_reason: "tool_calls"` in the same chunk: what goes out without `tool_stream` | pi-mono@4123da5 `packages/ai/src/api/openai-completions.ts:780-784` (`tool_stream` turns the streaming of calls on) |
| `tool_call_stream.sse` | the same call in pieces of its arguments: what goes out with `tool_stream` | the same |
| `parallel_tool_calls.sse` | two calls, told apart by their index | the same |
| `finish_sensitive.sse` | `finish_reason: "sensitive"` | rig@a57157e `crates/rig-core/src/providers/openai/wire/dialects.rs:405-420` (`ZAI`: `sensitive` is its content filter) |
| `finish_context_window.sse` | `finish_reason: "model_context_window_exceeded"` | the same (a stop at a length) |
| `finish_network_error.sse` | `finish_reason: "network_error"`, which neither the protocol nor the profile has a word for | pi-mono@4123da5 `packages/ai/test/openai-completions-tool-choice.test.ts` (the test named above) |
| `error_chunk.sse` | an error object with Zhipu's code `1261` as a chunk of the stream | pi-mono@4123da5 `packages/ai/test/overflow.test.ts` ("detects z.ai prompt-too-long errors") |
| `error_1261.json` | the body of a 400 whose prompt does not fit | the same |
| `cut.sse` | a body that ends before the finish reason | — |
| `empty.sse` | a reply that says nothing | — |
