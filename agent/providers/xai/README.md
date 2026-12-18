# xAI

The profile, catalog entries and test data of `xai`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

## Catalog sources

Where the facts in `models.toml` come from: the AI SDK's matrix of xAI (vercel-ai@824f1f57
`packages/xai/src/xai-model-catalog.ts`, `languageModelDefinitions`, lines 171–232), aisdk's
capability list (aisdk@c981edb `src/providers/xai/capabilities.rs`) and rig's catalog
(`crates/rig-core/src/catalog/models.json`, generated from models.dev on 2026-12-11, the date its
`generated_at` file states), completed by rig's recordings.

| Entries | What they say | Source |
| --- | --- | --- |
| `grok-4.7`, `grok-4.6`, `grok-4.5`, `grok-3-mini` | all three name them: they reason, and the first three take images | the three |
| `grok-4` | aisdk and the AI SDK name it, and rig names it under its dated name | the three |
| `grok-4.3` | aisdk's list and rig's catalog name it: it reasons and takes images | aisdk, rig |
| `grok-4.20-reasoning`, `grok-4.20-non-reasoning`, `grok-4-1`, `grok-latest` | the AI SDK's matrix alone names them | vercel-ai |
| `grok-4-0709` | rig's dated name of `grok-4`: its catalog and its recordings speak of it | rig |
| `grok-4.20-0309-reasoning`, `grok-4.20-0309-non-reasoning`, `grok-4.20-multi-agent-0309`, `grok-build-0.1`, `grok-3-mini-fast`, `grok-3`, `grok-3-fast`, `grok-2-1212`, `grok-2-vision-1212` | aisdk's list and rig's catalog name them | aisdk, rig |
| the 18 others | aisdk's list alone names them | aisdk |

Whether a model reasons and takes images is what all who speak agree on. The references disagree on
one model, and a recording settles it: aisdk gives `grok-4` no images and the AI SDK and rig's
catalog give it images; rig sent an `input_image` to `grok-4-0709` and got a 200, in
`crates/rig-cassette/fixtures/cassettes/xai/image_input_matrix/generated_image_as_user_content.yaml`
(its second exchange) and `generated_image_as_tool_result.yaml` (its third), so `grok-4` and its
dated name take images. Where they disagree and nothing is recorded, nothing is said: the AI SDK
gives `grok-3-mini` images and aisdk and rig's catalog do not; the AI SDK gives `grok-4-1` no images
and rig's rule for images does (`crates/rig-core/src/providers/xai/mod.rs`, `reads_images`); aisdk
gives `grok-beta` no images and the rule does.

The `model` of a recorded reply says nothing of the model asked for: each of rig's 54 recorded
replies that names a model calls itself `grok-4.3`, whether the request named `grok-3-mini`,
`grok-4-0709` or `grok-4.3`. What the recordings are read for is what they show: the reasoning in
the replies, and the image that was read.

The context windows and the output limits are rig's catalog's alone: no other reference states one
for these models (aisdk's list and the AI SDK's matrix state none, and pi's catalog is generated
from models.dev at build time and is not in its repository). So are the efforts of the models only
it names. Where the AI SDK and rig's catalog both state efforts, they agree, except on `grok-3-mini`
(five for the AI SDK, two for rig), whose efforts are therefore not said. The AI SDK audited its
efforts on xAI's Responses API; no recording of the chat endpoint shows one. `[]` is a model that
takes no effort: the AI SDK says so of its two `grok-4.20` rows and of the
`grok-4.20-<date>-reasoning` family, and rig's catalog of `grok-4-0709`. The undocumented
`grok-latest` states none.

models.dev marks seven of them deprecated (`grok-2-1212`, `grok-2-vision-1212`, `grok-3`,
`grok-3-fast`, `grok-3-mini`, `grok-3-mini-fast`, `grok-4-0709`); none is retired here, for rig's
recordings of December 2026 still answer `grok-3-mini` and `grok-4-0709`. No reference states an
alias, so none is stated. Not entered: the image and video models the references name
(`grok-imagine-image`, `grok-imagine-image-pro`, `grok-imagine-video`, `grok-imagine-video-1.5`,
`grok-imagine-video-1.5-lite`, `grok-2-image-1212`), and the speech models rig's catalog names
(`grok-voice-3.0`, `grok-voice-latest`, `tts-1`).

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
