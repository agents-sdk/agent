# Hugging Face

The profile, catalog entries and test data of `huggingface`: the Inference Providers router on
OpenAI's Chat Completions, `POST /v1/chat/completions` on `https://router.huggingface.co`, through
the `openai-chat` protocol. Everything about this provider lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it.

No reply of the route is recorded in any reference, so every test body here is written, in the
shape the documentation states. The router has more routes — OpenAI's Responses API, embeddings,
speech to text and text to speech — and none of them is this profile's (see
[Open questions](#open-questions)).

## The wire, and who speaks it

- **Rig** has no client of its own for the router: `huggingface` is a dialect of its OpenAI one
  (`crates/rig-core/src/providers/huggingface.rs`, and `HUGGINGFACE` in
  `crates/rig-core/src/providers/openai/wire/dialects.rs`): `https://router.huggingface.co`, the
  chat at `/v1/chat/completions`, the key of `HUGGINGFACE_API_KEY`; it sends no `response_format`
  (`supports_response_format: false`) and rewrites nothing of the body. Its catalogue
  (`crates/rig-core/src/catalog/models.json`, the `huggingface` rows) is models.dev's entry. No
  cassette of the router is recorded.
- **pi-mono** speaks the OpenAI Chat Completions API at `https://router.huggingface.co/v1` with
  the key of `HF_TOKEN` (`packages/ai/src/providers/huggingface.ts`); its catalogue is generated
  from models.dev (`packages/ai/catalog/providers/huggingface.ts`), with strict mode on. Its
  tests of the provider run against the live router (`packages/ai/test/stream.test.ts`,
  `context-overflow.test.ts`, …, each skipped without `HF_TOKEN`): text, tool calls, streaming,
  thinking with `reasoning_effort`, several turns with thinking and tools, a context overflow
  told from the error. Nothing of what they saw is recorded.
- **aisdk** wraps OpenAI's Chat Completions (`src/providers/huggingface/mod.rs`): the same
  address, the key of `HF_TOKEN`; `capabilities.rs` lists models with what they take — reasoning,
  images, structured output, tool calls — and no limits.
- **The Vercel AI SDK** speaks to the router on OpenAI's Responses API only
  (`packages/huggingface/src/responses/`): `POST /v1/responses`, with a model of its own for its
  dialect. That route is not this profile's.
- **A router of OpenRouter's.** Hugging Face's documentation says of it, "Routing is powered by
  OpenRouter … for language models, speech and embeddings, OpenRouter picks a provider serving the
  model", and every request fails over to another provider of the model unless one is pinned. What
  the wire carries beyond OpenAI's is therefore OpenRouter's.

rig@96958b72, pi-mono@24110871, aisdk@a698fdb4, vercel-ai@8a7fb480, read on 2026-12-23; the
documentation (`huggingface.co/docs/inference-providers`: the index, `routing`, `pricing`,
`tasks/chat-completion`) the same day.

## What is agreed, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /v1/chat/completions` on `https://router.huggingface.co/v1`, the token as a bearer | every reference; the documentation |
| OpenAI's wire: `messages` of `system`, `user`, `assistant` and `tool`; a user message as text or as parts (`text`, `image_url`); a tool as `{ type: "function", function: { name, description, parameters } }`; a call as `{ id, type: "function", function: { name, arguments } }`; a result as `{ role: "tool", tool_call_id, content }` | the documentation's request schema; `request-full`, `request-image`, `request-parallel-tool-results` |
| `max_tokens` as the output limit; `temperature`, `top_p`, `seed`, `stop`, `tool_choice` of `auto`, `none`, `required` or a named function; `reasoning_effort` | the documentation's request schema; `max_tokens_field` |
| `response_format` of `text`, `json_object` or `json_schema: { name, description, schema, strict }` | the documentation; pi's strict mode; `structured_output = "json_schema"`. rig sends none |
| A chunk is `chat.completion.chunk` with `id`, `created`, `model`, `system_fingerprint`, one choice `{ index, delta, finish_reason, logprobs }` | the documentation's response schema; every written stream |
| `stream_options.include_usage`: "an additional chunk will be streamed before the data: [DONE] message … the choices field will always be an empty array. All other chunks will also include a usage field, but with a null value" | the documentation; `usage_in_stream = "end"`; every written stream |
| `usage`: `prompt_tokens`, `completion_tokens`, `total_tokens` | the documentation; every written stream |
| A model is `namespace/name`, and a suffix routes it: `:fastest`, `:cheapest`, or a provider's name (`:novita`) | the documentation (`routing`); the suffix is part of the model name, and the profile sends it as such |

## Where they differ, and what this profile does

| | | Here |
| --- | --- | --- |
| The token's variable | `HUGGINGFACE_API_KEY` (rig, the AI SDK); `HF_TOKEN` (pi, aisdk, models.dev, the documentation's examples) | `HF_TOKEN`: the vendor's own name |
| `response_format` | sent by pi and aisdk, not by rig | sent: the documentation lists it, and models.dev marks 101 of the 113 models for structured output |
| The reasoning field | read by rig of `reasoning_content`, `reasoning` or `reasoning_text`, and by pi of the first of them that is not empty — by none of them for the router in particular; `reasoning_details` pi keeps as replay metadata | `reasoning_field = "reasoning"`: the field of OpenRouter's wire, which the documentation says the router is. Not recorded (Open questions) |
| `developer` | sent by none: pi's comment — "only OpenAI's own API gets developer by default" | `developer_role = false` |

## Catalog

`models.toml` holds the 111 language models of models.dev's `huggingface` entry as read on
2026-12-23: the entry pi's catalogue is generated from and of which rig ships a copy with 110 of
the ids. Two embedding models are left out. The output limit is left out of 28 entries whose
output limit models.dev states as their context length. No alias: the documentation states none.

## Test data

### Bodies written for the router (`.sse`)

Written for this repository in the shape the documentation states: OpenAI's chunks with
`system_fingerprint`, `usage: null` on every chunk but the last, which has `choices: []` and the
usage. The reasoning is in `reasoning`, the field of the router's wire; the token details are
OpenAI's (`prompt_tokens_details.cached_tokens`, `completion_tokens_details.reasoning_tokens`),
which the documentation does not list and the protocol reads where present. The models named are
two of the catalog's. The replay tests that read them are in the provider suite
(`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a reply in three deltas of text, `stop` | the documentation's stream schema |
| `reasoning-then-text.sse` | the reasoning in three deltas, then the text; a cache read in the usage | the reasoning field is OpenRouter's; the usage details are OpenAI's |
| `tool-call.sse` | the reasoning, then a call of `get_weather` whose `arguments` come in three pieces, `tool_calls` | the documentation's tool shapes |
| `parallel-tool-calls.sse` | two calls, `get_weather` and `get_time`, their arguments arriving by turns under `index` 0 and 1 | OpenAI's chunk format |
| `text-cut-at-the-limit.sse` | `finish_reason: "length"` after two deltas | — |
| `empty.sse` | a reply whose text is empty, `stop` | — |
| `cut.sse` | the first three chunks of `text.sse`: no finish reason, no `[DONE]` | — |

### Failures

`tests/errors/` is empty: no failed reply of the router is recorded, and its documentation states
no body for one. The references assume the OpenAI envelope (`error: { message, type?, code? }`,
the AI SDK's schema; OpenAI's for the OpenAI-compatible model), which the protocol reads without a
quirk.

## Open questions

- **The reasoning field.** That the router's chat route carries OpenRouter's wire follows from the
  documentation's "Routing is powered by OpenRouter"; no reply of the route is recorded, and the
  documentation's own schema lists neither `reasoning` nor `reasoning_content`. If the route sends
  `reasoning_content`, one line of the profile changes.
- **The reasoning sent back.** Whether the router reads a reasoning model's reasoning on an
  assistant message — OpenRouter reads `reasoning_details`, a provider option — is stated nowhere;
  the profile leaves the protocol's default, `never`.
- **What a request cost.** OpenRouter says it inside the usage of its last chunk (`usage.cost`),
  which the protocol does not read (it reads a cost beside the usage); whether this route says it
  at all is not recorded. `Usage.cost` stays `None`.
- **A failure of the route.** Its status and body are known from nowhere: a token without the
  Inference Providers permission, a model no provider serves, a provider pinned by suffix and
  down, the rate limits of the plan.
- **The Responses API.** The AI SDK speaks it on the router, with a dialect of its own (a
  `reasoning` output item carrying content, `text.format` for structured output, `instructions`,
  `metadata`): another profile on `openai-responses`, and its own unit.
- **The feature's level.** Verified against the documentation only: the conformance suite has not
  run against the router.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("huggingface/deepseek-ai/DeepSeek-V4.1-Flash")` needs nothing added, and
`agent::model("huggingface/moonshotai/Kimi-K2.5:novita")` pins a provider.
