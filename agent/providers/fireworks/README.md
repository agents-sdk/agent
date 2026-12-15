# Fireworks AI

The profile, catalog entries and test data of `fireworks`. Everything about this provider lives in
this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

**No reply of Fireworks AI's chat endpoint is recorded in the six references.** What this directory
states comes from Fireworks AI's own API reference and guides (`docs.fireworks.ai`, read on
2026-12-15), checked against what the references send. The streams under `tests/` are written, in
the shape of the official schema; two failure bodies are recorded.

pi serves most of Fireworks AI's models through its Anthropic-compatible Messages API
(`/inference/v1/messages`) and only the GLM and Kimi K3 models through the one this profile
describes; a profile says one protocol, so the Messages API is not part of this directory.

The official guide's `response_format` is `{"type": "json_schema", "json_schema": {"name": …,
"schema": …}}` ("Structured outputs"); `strict`, which the core writes beside the two, is stated
nowhere for Fireworks AI, and whether the endpoint refuses it as an extra input is not said
(`tests/snapshots/request-structured-output.snap`). The same guide says `json_schema` turns the
reasoning output off.

## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| the sixty-five entries | Fireworks AI's chat models and routers as models.dev lists them: context lengths of 262,144 to 1,048,576 tokens; an output limit below the context length for 47 of them; every one reasons, 49 take images | models.dev (`models.dev/api.json`, provider `fireworks-ai`), read on 2026-12-15 — the data pi's generated catalog is built from (pi-mono@123d8d676 `packages/ai/catalog/providers/fireworks.ts`) |

Whether a model reasons and takes images is the same list, and aisdk's capabilities
(aisdk@c981edb08 `src/providers/fireworks-ai/capabilities.rs`, 81 models) agree on every one of
the 62 they share. For the 18 entries where models.dev's output limit equals its context length —
`kimi-k3`, `kimi-k3p1-pro`, `minimax-m3`, `nemotron-lightning-3p5-30b-a3b`, `qwen4-max` and their
routers — no limit is stated: a number that is the context length is not known to be a limit
of its own. No alias is stated anywhere.

The references name models the list of today does not have, and those are not entered: aisdk
lists 19 of older generations (GPT-OSS, GLM 4.5 to 5, Kimi K2, MiniMax M2, Qwen3, DeepSeek V3 and
R1); the AI SDK's catalog names 32 older ids again, 19 of them chat models
(`llama-v3p3-70b-instruct`, `mixtral-8x22b-instruct`, `deepseek-v3`, …), none in the list and
three in aisdk's. Whether Fireworks AI still serves them is said of one only: adk-rust marks
`kimi-k2p6` gone from serverless since 2026-09-25. models.dev has three entries aisdk does not
(`deepseek-v4p1-flash-1214` and two routers of it), released on 2026-12-14.

## Test data

### Bodies written for Fireworks AI (`.sse`)

Written for this repository in the shape of the official schema
(`docs.fireworks.ai/merged.openapi.yaml`, "Gateway REST API" 10.90.0): a chunk is of `object`
`chat.completion.chunk`, with `id`, `created`, `model`, `choices` of `index`, `delta`,
`finish_reason` and `logprobs`, and `usage` on every chunk, `null` until the last ones; a delta
carries `role`, `content`, `reasoning_content` or `tool_calls`. The `id`s have the shape of the
`x-request-id` the endpoint sent with the recorded failures. The values are this repository's own.
The replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer: `finish_reason: "stop"`, then a last chunk with the usage and no choice | the schema's `ChatCompletionStreamResponse`; `StreamOptions.include_usage`: "a trailing SSE chunk with usage totals (with an empty `choices` array) … a separate final chunk (before `data: [DONE]`), not the chunk carrying `finish_reason`" |
| `reasoning_tool_call.sse` | the reasoning in three deltas of `reasoning_content`, then a call of `weather` whose arguments come in three pieces; `finish_reason: "tool_calls"`; the prompt tokens with `prompt_tokens_details.cached_tokens`, the completion tokens with `completion_tokens_details.reasoning_tokens` inside | the schema's `DeltaMessage` (`reasoning_content`, `tool_calls`), `ChatCompletionResponseStreamChoice.finish_reason` and `UsageInfo` |
| `tool_calls_parallel.sse` | two calls, told apart by `index`, their arguments piecewise | the guide "Tool calling": with streaming, "arguments are sent incrementally", keyed by `index` |
| `length.sse` | a reply cut by the output limit: `finish_reason: "length"`, the usage in that chunk | `length` is a finish reason of the schema; the usage "in the final chunk for streaming responses (the chunk with `finish_reason` set)" is what the guides "OpenAI compatibility" and "Text models" state |
| `empty.sse` | a reply that says nothing: `finish_reason: "stop"` | — |
| `cut.sse` | `text.sse` cut in its text: no finish reason, no `[DONE]` | the guide "OpenAI compatibility": a stream ends with `data: [DONE]` |

The two guides and the schema do not say the same of where the usage is — in the chunk that
carries the finish reason, or in a last chunk of its own — so both are written. The core reads the
usage wherever a chunk carries it.

### Bodies recorded of Fireworks AI (`tests/errors/`)

What `api.fireworks.ai` answered requests sent without a key on 2026-12-15 17:05 UTC, kept as
they came:

| File | Request | What it holds |
| --- | --- | --- |
| `401-unauthorized.json` | `POST /inference/v1/chat/completions` | `error` of `message`, `param: null`, `code: "UNAUTHORIZED"` and `type: "error"`, with `request_id` beside it, which was also the `x-request-id` header |
| `404-path-not-found.json` | `GET /v1/models`, a path that does not exist | the same envelope with `code: "NOT_FOUND"` |

The official guide "Inference error codes" lists failures by status only — 400, 401, 402,
403, 404, 405, 408, 412, 413, 429, 500, 502, 503, 504, 520 — and no body: every one of them is
read by its status, and no `error_codes` is needed.

### Failure bodies written for Fireworks AI (`tests/errors/`)

Written from the error schema of the AI SDK's Fireworks provider
(vercel-ai@fb437a84b `packages/fireworks/src/fireworks-provider.ts`): the recorded envelope's
shape — `error` a string, or an object of `message`, `object`, `type`, `param` and `code` — and
the bodies of its tests (`fireworks-provider.test.ts`). They are not recordings.

| File | What it holds |
| --- | --- |
| `400-extra-input.json` | a refused request: `object`, `type` and `code` `invalid_request_error`, the message naming the field |
| `400-string-error.json` | `error` as a bare string. The chat core reads an `error` object; a string leaves only the status, and its message is lost — what `tests/snapshots/error-400-string-error.snap` shows |

## Sources

- **vercel-ai@fb437a84b**: [vercel/ai](https://github.com/vercel/ai) at
  `fb437a84bfea7f842207f4c381e069835216a567`, Apache-2.0 (`LICENSE`): `packages/fireworks/src/`
  (the base URL, the error schema, the request fields it maps),
  `packages/openai-compatible/src/chat/` (`max_tokens`, `reasoning_content` read and written back).
- **pi-mono@123d8d676**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `123d8d6765a5d2a964c6d0e6fe7a4e3e66c5dcda`, MIT (`LICENSE`):
  `packages/ai/src/providers/fireworks.ts`, `packages/ai/catalog/providers/fireworks.ts`,
  `packages/ai/test/fireworks-models.test.ts`.
- **aisdk@c981edb08**: [lazy-hq/aisdk](https://github.com/lazy-hq/aisdk) at
  `c981edb089ad353a278b47c19724897d378a5024`, MIT (`LICENSE`): `src/providers/fireworks-ai/`,
  `src/providers/openai_chat_completions/`.
- **adk-rust@77ec8a228**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`):
  `adk-model/src/openai_compatible.rs` (the preset, `max_completion_tokens`, `reasoning_content` on
  replay), `adk-model/src/catalog.rs`.
- **Fireworks AI**: `https://docs.fireworks.ai/merged.openapi.yaml` (read 2026-12-15),
  `https://docs.fireworks.ai/guides/reasoning`, `/guides/function-calling`,
  `/guides/inference-error-codes`, `/tools-sdks/openai-compatibility`,
  `/guides/querying-text-models`, `/structured-responses/structured-response-formatting`.
- **models.dev**: `https://models.dev/api.json` (read 2026-12-15).
