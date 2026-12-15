# Cerebras

The profile, catalog entries and test data of `cerebras`. Everything about this provider lives in
this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `gpt-oss-120b`, `gemma-4-31b` | Cerebras's models as the AI SDK lists them: both reason and call tools; `gemma-4-31b` alone takes images | vercel-ai@a3cec8f `packages/cerebras/src/cerebras-model-catalog.ts` (`languageModelDefinitions`: `reasoning`, `image`, `functionTools`) |
| `zai-glm-4.7` | the model of the AI SDK's recordings: it reasons and calls tools; whether it takes images is not said | vercel-ai@a3cec8f `packages/cerebras/src/fixtures/` (the three recorded replies) |

No reference carries a context window or an output limit for Cerebras's models — pi keeps its
model data out of the repository, and adk-rust names `gpt-oss-120b` as the default without a
number — so none is stated; nor any alias. adk-rust marks `llama-3.3-70b` retired, with
`gpt-oss-120b` as its replacement; it is not entered, as nothing else names it.

## Test data

### Bodies recorded of Cerebras (`*.recorded.sse`)

The AI SDK carries three recorded replies of the real endpoint in
`packages/cerebras/src/fixtures/`: two JSON responses and one file of chunks, one JSON value a
line, which holds two streamed replies of one conversation, told apart by their `id`. The chunks
are copied as they are, each reply a file, with a `data:` line per chunk and `[DONE]` added. What
they show, once and for all: the reasoning in `reasoning`, the text in `content`; a tool call
whole in one delta, with its `index`; `finish_reason: "tool_calls"` with the usage in that chunk —
the prompt tokens with `prompt_tokens_details.cached_tokens`, the completion tokens with
`completion_tokens_details.reasoning_tokens` inside — and `time_info` of Cerebras's own beside it;
no last chunk, for the AI SDK asks for no usage. The replay tests that read them are in the
provider suite (`src/ai/providers/suite_tests.rs`).

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `tool_call.recorded.sse` | `zai-glm-4.7` | the reasoning in 32 deltas, then a call of `nonUsefulTool` with no arguments; `finish_reason: "tool_calls"` and the usage (322 in, 256 of them cached; 104 out, 97 of them reasoning) | vercel-ai@a3cec8f `packages/cerebras/src/fixtures/cererebras-structured-output-tools.1.chunks.txt`, the first reply |
| `text_then_tool_call.recorded.sse` | `zai-glm-4.7` | a structured-output turn: the reasoning in 51 deltas, the text `{"result": "2026"}` in 7, then the call of `nonUsefulTool` once more; `finish_reason: "tool_calls"` and the usage (433 in, 256 cached; 122 out, 108 of them reasoning). The AI SDK treats a reply of this shape — JSON text and a repeated call — as the final answer, not as a call | the same file, the second reply; `packages/cerebras/src/cerebras-chat-language-model.ts` (`isStructuredOutputWithToolCallsFinishReason`) |


### Bodies written for Cerebras (`.sse`)

Written for this repository in the shape of the recordings above, every delta and every number
taken from one of them. The replay tests that read them are in the provider suite
(`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `length.sse` | a reply cut by the output limit after its reasoning and its first text: `finish_reason: "length"` | `length` is a finish reason of the official types; the deltas and the usage are the second reply's |
| `content_filter.sse` | `finish_reason: "content_filter"` after three deltas of reasoning | `content_filter` is a finish reason of the official types; the deltas and the usage are the first reply's |
| `empty.sse` | a reply that says nothing (`finish_reason: "stop"`) | `stop` is a finish reason of the official types |
| `cut.sse` | the first 20 chunks of `tool_call.recorded.sse`, cut in the reasoning: no finish reason, no `[DONE]` | — |

The one failure is a file: `tests/errors/429-error-code-1015.txt` is what the endpoint's edge
answered `GET /v1/models` sent without a key on 2026-12-15 13:08 UTC — `429`, `text/plain`,
`error code: 1015`, the rate limit of the edge and not an answer of the API — which the chat core
reads by its status. No answer of the API's own to a failure is recorded, and its shape is stated
nowhere: the AI SDK's error schema is OpenAI's (`error: {message, type, param, code}`), and the
official client's README maps statuses to exceptions and shows no body.

- **vercel-ai@a3cec8f**: [vercel/ai](https://github.com/vercel/ai) at
  `a3cec8f379e8f74ef80a609957276250027aad11`, Apache-2.0 (`LICENSE`), for the Cerebras files.
