# Together AI

The profile, catalog entries and test data of `together`. Everything about this provider lives in
this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

**No reply of Together AI's chat endpoint is recorded in the six references.** What this directory
states comes from Together AI's own API reference and model list, read on 2026-12-15, checked
against what the references send. The streams under `tests/` are written, in the shape of the
reference; the one recorded body is a failure.

## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| the twenty entries | Together AI's chat models as its own list names them: context lengths of 131,072 to 1,000,000 tokens, and no output limit; nineteen reason; seven take images | Together AI, "Serverless models" (`docs.together.ai/docs/serverless-models`, read on 2026-12-15: the context length of each model, and the vision section); aisdk@8888edb `src/providers/togetherai/capabilities.rs` (`ReasoningSupport`, `ImageInputSupport`); pi-mono@55431d8fc `packages/ai/test/together-models.test.ts` |
| `moonshotai/Kimi-K3` | an output limit of 1,048,576 tokens, the context length | pi-mono@55431d8fc `packages/ai/test/together-models.test.ts` (`contextWindow`, `maxTokens`) |

A model takes images where the list's vision section and aisdk's capabilities both say so; for
eleven more aisdk says it and the list does not, so it is not said. `thinkingmachines/Inkling-2-Small`
is in the list's vision section and not in aisdk's capabilities, so whether it reasons is not
said. The references name models the list of today does not have — the AI SDK's catalog has 53
rows, aisdk's capabilities 39 — and those are not entered: whether they are gone is not said.

## Test data

### Bodies written for Together AI (`.sse`)

Written for this repository in the shape of the official reference (`docs.together.ai/reference/chat-completions-1`,
read on 2026-12-15): a chunk is of `object` `chat.completion.chunk`, with `id`, `created`, `model`,
`system_fingerprint` and `choices` of `index`, `delta` and `finish_reason`, and `usage` of
`prompt_tokens`, `completion_tokens` and `total_tokens` where a chunk carries it; a delta carries
`role`, `content`, `reasoning` or `tool_calls`. The values are this repository's own. The replay
tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer; `finish_reason: "stop"` with the usage in that chunk and once more in a last chunk with no choice, as `stream_options.include_usage` is asked | the reference's `ChatCompletionChunk` and `FinishReason`; where the usage comes when it is asked is not stated and not recorded |
| `reasoning_tool_call.sse` | the reasoning in three deltas of `reasoning`, then a call of `weather` whose arguments come in four pieces | the reference's `delta` (`reasoning`, `tool_calls`) |
| `tool_calls_parallel.sse` | two calls in two chunks, told apart by `index` | the reference's `delta.tool_calls` |
| `eos.sse` | `finish_reason: "eos"` | the reference's `FinishReason`: `stop`, `eos`, `length`, `tool_calls`, `function_call` |
| `length.sse` | `finish_reason: "length"` | the same |
| `empty.sse` | a reply that says nothing | — |
| `cut.sse` | a stream cut in the text: no finish reason, no `[DONE]` | the reference: a stream "terminates with `data: [DONE]`" |

The one failure is recorded: `tests/errors/401-missing-api-key.txt` is what the endpoint answered
`GET /v1/models` sent without a key on 2026-12-15 15:06 UTC — `401`, `text/plain`, `Missing API
key` — which the chat core reads by its status. The reference states the shape of the API's own
failures — 400, 401, 404, 429, 503 and 504 with `error: {message, type, param, code}`, OpenAI's —
and none is recorded.

- **Together AI's reference and list**: `docs.together.ai/reference/chat-completions-1` (the page
  says its description is MIT, `github.com/togethercomputer/openapi`) and
  `docs.together.ai/docs/serverless-models`, both read on 2026-12-15.
