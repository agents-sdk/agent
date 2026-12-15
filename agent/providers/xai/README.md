# xAI

The profile, catalog entries and test data of `xai`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

## Test data

### Bodies recorded of xAI (`xai_*.recorded.sse`)

The AI SDK carried a Chat Completions model of xAI until it moved the provider to the Responses
API; its two recordings of the chat endpoint stay in `packages/xai/src/__fixtures__/`, one JSON
value a line, and are copied here with a `data:` line per chunk and `[DONE]` added. They are the
only recordings of xAI's chat endpoint in the six references: rig's 27 cassettes of xAI are 61
exchanges with `/v1/responses`, and pi's and the AI SDK's models of today speak to that endpoint
too. What the two show, once and for all: the reasoning of a reasoning model in
`delta.reasoning_content`; a chunk that says the finish reason with an empty delta; a last chunk
of `choices: []` that carries the usage, with the cache reads in `prompt_tokens_details`, the
reasoning tokens in `completion_tokens_details`, and `cost_in_usd_ticks` and `num_sources_used` of
xAI's own. The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `text.recorded.sse` | `grok-3-mini` | the reasoning in five deltas of `reasoning_content` (`First`, `,`, ` the`, ` user`, ` said`), the text in one (`Hello`), `finish_reason: "stop"`, and the usage in a last chunk with no choice: 12 prompt tokens of which 11 cached, a completion of one token, 290 reasoning tokens and a total of 303, and a cost of 1,466,250 ticks | vercel-ai@a3cec8f `packages/xai/src/__fixtures__/xai-text.chunks.txt` |
| `tool_call.recorded.sse` | `grok-3-mini` | the reasoning in four deltas, then a call of `weather` whole in one delta with its `index` and its id; `finish_reason: "tool_calls"`; the usage of 291 prompt tokens of which 290 cached, 26 of completion, 196 of reasoning and a total of 513 | vercel-ai@a3cec8f `packages/xai/src/__fixtures__/xai-tool-call.chunks.txt` |


### Bodies written for xAI (`.sse`)

Written for this repository in the shape of the recordings above and of the chunk schema of xAI's
official OpenAPI description (`xai-org/xai-sdk-ts` at `7af3009`, `spec/openapi.json`:
`ChatResponseChunk`, `ChoiceChunk`, `Delta`, `ToolCall`, `Usage`). The replay tests that read them
are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `tool_call_pieces.sse` | a call in pieces: the first carries the id, the name and no arguments, the others the arguments by the call's index; the usage counts 44 reasoning tokens beside 9 of completion | the official description (`Delta.tool_calls`, `ToolCall.index`); the recordings (the usage) |
| `length.sse` | `finish_reason: "length"` | the official description (`finish_reason`: `stop`, `length`) |
| `empty.sse` | a reply that says nothing | — |
| `cut.sse` | `text.recorded.sse` without the chunk that says `stop`, the one with the usage and `[DONE]` | — |

The failures of the chat endpoint were not recorded. The two bodies in the failure test of
the provider suite (`src/ai/providers/suite_tests.rs`) are what xAI answered rig's requests to its Responses endpoint, copied from
rig@9c968e6 `crates/rig-cassette/fixtures/cassettes/xai/response_identity/auth_rejection_classifies_with_contract.yaml`
and `request_identity_matrix/responses.yaml` (its third exchange):
`{"code": "invalid-argument", "error": "Incorrect API key provided. …"}` on a 400, and a
temperature out of range on a 400 too.

- **vercel-ai@a3cec8f**: [vercel/ai](https://github.com/vercel/ai) at
  `a3cec8f379e8f74ef80a609957276250027aad11`, Apache-2.0 (`LICENSE`), for the xAI files.
- **rig@9c968e6**: [rig](https://github.com/0xPlaygrounds/rig) at
  `9c968e6c8c87ed8db378e98145619650e035cd41`, MIT (`LICENSE`, Copyright (c) 2024, Playgrounds
  Analytics Inc.), for the two bodies of a failure.
