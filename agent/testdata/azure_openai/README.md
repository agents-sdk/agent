Recorded and derived Azure OpenAI bodies for the replay tests in `src/ai/protocols/azure_openai/`.
Never edit a file once committed; add a new one instead.

## Recorded replies (`.sse`)

The AI SDK keeps the `data:` payloads of a recorded stream one per line. They are framed here the
way the API sends them, with a blank line after each and, for a Chat Completions stream, a final
`data: [DONE]`. Nothing else is changed. All of them come from vercel-ai@2c6308e, Apache-2.0
(`LICENSE`): [vercel/ai](https://github.com/vercel/ai) at
`2c6308e770ace7cbce9d83e953e123571b5119ba`.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `text.sse` | gpt-5.1 | a plain answer on the Responses API; the completed response carries Azure's `content_filters` | `packages/azure/src/__fixtures__/azure-text.1.chunks.txt` |
| `tool_call.sse` | gpt-5.1 | one function call `weather`, its arguments in six deltas | `packages/azure/src/__fixtures__/azure-tool-call.1.chunks.txt` |
| `reasoning.sse` | gpt-5.1-codex-max | a reasoning item with encrypted content and a summary in 89 deltas, then a function call `calculator` | `packages/azure/src/__fixtures__/azure-reasoning-encrypted-content.1.chunks.txt`, up to and including the first `response.completed` |
| `model_router.sse` | gpt-5-nano-2025-08-07 | Chat Completions: a first frame with the prompt's filter results and no choice, a filter report on every choice, usage in the last frame with the reasoning tokens | `packages/openai/src/chat/__fixtures__/azure-model-router.1.chunks.txt` |

The reasoning recording holds four replies of one tool conversation in a row. Only the first is
kept: a stream is one reply.

## Derived replies (`.sse`)

Each keeps recorded frames and changes only what the case needs, so framing, response ids and
sequence numbers are the recorded ones.

| File | What it shows | Built from |
| --- | --- | --- |
| `deepseek_reasoning.sse` | a model of another maker hosted on Azure reports its reasoning as `delta.reasoning_content` | vercel-ai@2c6308e `packages/azure/src/__fixtures__/azure-deepseek-reasoning.1.chunks.txt`: its first 40 and last three frames, then `data: [DONE]` |
| `content_filter.sse` | Chat Completions stops with the finish reason `content_filter`, and the choice's filter report says which category | `model_router.sse`: the finish reason of the last choice, and its `content_filter_results` |
| `empty.sse` | a reply with nothing to say: the first frame, a frame with only the role, the finish frame | the first, second and seventh frames of `model_router.sse`, then `data: [DONE]` |
| `error_midstream.sse` | an error object after two text deltas, in the shape Azure states a rate limit: the status as the code | the first four frames of `model_router.sse`, then an error frame written for the case |

No reference project keeps a recording of an Azure error. The error frame is written for the case,
in the shape the reference projects read: the status as the code, as text or as a number
(vercel-ai@2c6308e `packages/openai/src/openai-error.ts`, `openai-stream-error.ts`; rig@d6f4ed3
`crates/rig-core/src/provider_response.rs`).

- **rig@d6f4ed3**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `d6f4ed30f6dbf949d9135db33eb2d0dc586f1d94`, MIT (`LICENSE`).
