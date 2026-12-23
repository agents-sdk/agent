# Subquadratic

The profile, catalog entries and test data of `subquadratic`: SubQ Savant on OpenAI's Chat
Completions, `POST /v1/chat/completions` on `https://api.subq.ai`, through the `openai-chat`
protocol. Everything about this provider lives in this directory; see [`../README.md`](../README.md)
for the layout and how the suite reads it.

SubQ has two more routes, and neither is this profile's: a decisions route (`POST /v1/systemone`,
SubQ Snap, which answers yes/no, choice and score questions — a decision model, not a language
model) and OpenAI's Responses API, which a profile names by another protocol (see
[Open questions](#open-questions)).

## The wire, and who speaks it

- **The Vercel AI SDK** has a package of its own (`packages/subquadratic/`): its chat model wraps
  the OpenAI-compatible one, with `https://api.subq.ai/v1`, the key of `SUBQUADRATIC_API_KEY` as a
  bearer, `stream_options.include_usage` asked for and structured outputs on. It reads reasoning
  of `reasoning_content ?? reasoning`, sends an assistant message's reasoning back as
  `reasoning_content`, leaves a `temperature` other than 1 out with a warning, and turns
  `tool_choice` `required` — or a tool named — into `auto` with a warning: "forced tool choice
  returns tool calls as text instead of `tool_calls`". Four replies of the live API are recorded
  under `src/__fixtures__/`, two as JSON and two as streams.
- **Rig, pi-mono, aisdk, adk-rust and async-openai** have nothing of it.
- **SubQ's documentation** (`docs.subq.ai`) states what the route takes and answers. It is the
  source wherever a recording is missing, and it is named there.

vercel-ai@58718c84, read on 2026-12-22; the documentation was read the same day.

## What the recordings hold, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /v1/chat/completions` with `stream: true`, `stream_options: { include_usage: true }` and `reasoning_effort: "low"`, for `subq-savant-1.4` | the two recorded requests (`__fixtures__/README.md`) |
| A chunk is `chat.completion.chunk` with an `id` (`chatcmpl-<8 characters>_<6>`), `created`, `model`, and one choice `{ index, delta, finish_reason, logprobs: null }` | both recorded streams |
| The first delta is `{ role: "assistant", content: "" }`, then two are `{ reasoning: null }` while the model reasons | both |
| The text and the reasoning in one delta, with `finish_reason: "stop"` on the same chunk: `{ content: "391", reasoning: "17*23 = 391." }` on 2026-11-27, `{ content: "391", reasoning: "rt1.0.…" }` on 2026-11-30 | both; `reasoning_field` |
| The stream ends with a chunk of `choices: []` and the `usage`, then `data: [DONE]` | both; `usage_in_stream` |
| `usage`: `prompt_tokens` with the cached inside (`prompt_tokens_details.cached_tokens`), `completion_tokens` with the reasoning inside (`completion_tokens_details.reasoning_tokens`), `total_tokens` their sum | both; read as `Usage`: 113 in, 10 out of which 7 reasoning |
| A JSON reply: `message.reasoning` beside `message.content`, `logprobs: null`, and a top-level `metadata: {}` | the two recorded JSON replies; the library streams, so they are not replayed |

## The request, as the documentation states it and as this profile sends it

| | SubQ | Here |
| --- | --- | --- |
| The output limit | "Send `max_tokens`, not `max_completion_tokens`" | `max_tokens_field = "max_tokens"` |
| The system prompt | the roles `system`, `user`, `assistant` and `tool` | `developer_role = false` |
| `temperature` | "Fixed at 1. Omit it or send 1"; another value is 400 `unsupported_value` | sent when asked, and the endpoint refuses it with its message |
| `reasoning_effort` | `low`, `high` (the default) and `max`; `minimal`, `medium` and `xhigh` are accepted and mapped; `none` is refused | sent by name, which the endpoint takes |
| `tool_choice` | `auto` (the default) or `none`; `required`, or a tool by name, is "not supported" | sent when asked |
| An image | "an `image_url` part holding a base64 data URI"; "Image URLs are not supported: an http or https URL returns 400 `validation_error`" | the protocol's part, with the data URI or the URL a request carries; a URL is refused by the endpoint |
| Structured output | `response_format: { type: "json_schema", json_schema: { name, strict, schema } }`; strict asks `additionalProperties: false` on every object and every property in `required` | `structured_output = "json_schema"`: `strict: true` and the schema as given |
| `stop`, `top_p`, `seed`, `n`, the penalties | taken; `logprobs`, `logit_bias`, audio and the deprecated `functions` are 400 `unsupported_parameter` | `stop`, `top_p` and `seed` when asked; the others through `provider_options` |
| `stream_options` | on no page | asked for: both recorded streams end with the usage |
| `metadata`, `prompt_cache_key` | taken | through `provider_options` |

## Where the AI SDK and this profile differ

| | The AI SDK | Here |
| --- | --- | --- |
| The reasoning sent back | `reasoning_content`, the field its OpenAI-compatible model writes for every endpoint | `reasoning`, on every assistant message: the documentation's example of a second turn is `{"role": "assistant", "content": "…", "reasoning": "rt1…"}` |
| An encrypted trace | exposed as reasoning text that is empty, with the trace in provider metadata | reasoning text, as it arrives: the trace is opaque here, and it goes back unchanged |
| `temperature`, `tool_choice` | left out, or turned to `auto`, with a warning | sent as asked |
| `reasoning_effort` | mapped (`minimal` to `low`, `medium` to `high`, `xhigh` to `max`, and `none` to `low` as a model option) | by name |

## Catalog

`models.toml` holds what the documentation's models page says (`/using-the-api/models/`):
`subq-savant-1.4`, which also answers to `subq-savant-latest`, and `subq-savant-1.5` (early
access); both reason and take images. "It reads up to 4M tokens in one request": the number behind
"4M" is stated nowhere, and no output limit is, so neither is entered. The AI SDK names
`subq-savant-1.4` and `subq-savant-latest` too. The decision models (`subq-snap-1.3`,
`subq-snap-latest`) are not entered.

## Test data

### Bodies recorded of SubQ (`*.recorded.sse`)

The AI SDK's two recorded streams, copied as they are. The replay tests that read them are in the
provider suite (`src/ai/providers/suite_tests.rs`).

| File | What it holds | Source |
| --- | --- | --- |
| `text-with-reasoning.recorded.sse` | the role, two `reasoning: null`, then `391` with the reasoning `17*23 = 391.` in one delta and `stop`; the usage on a last chunk (113 in, 10 out, 7 of them reasoning) | vercel-ai@58718c84 `packages/subquadratic/src/__fixtures__/chat-completion-stream.txt` |
| `text-with-an-encrypted-trace.recorded.sse` | the same reply with the reasoning as the trace `rt1.0.…` (113 in, 10 out, 7 reasoning) | the same directory, `chat-completion-encrypted-reasoning-stream.txt` |

### Bodies written for Subquadratic (`.sse`)

Written for this repository in the envelope of the recordings — compact chunks, the keys in their
order — with the trace of the second recording where one is sent, and numbers of our own. What
each shows is stated by the documentation's pages (`/endpoints/chat-completions-api/`,
`/using-the-api/function-calling/`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `tool-call.sse` | the trace in one delta, then a call of `get_weather` whose `arguments` come in three pieces, the last with `finish_reason: "tool_calls"` | "Items arrive via `delta.tool_calls[]`, keyed by index"; "arguments arrive in fragments" |
| `tool-call-without-index.sse` | the same call where no item carries an `index` | the documentation's client reads `toolCall.index ?? 0` |
| `parallel-tool-calls.sse` | two calls, `get_weather` and `get_time`, their arguments arriving by turns under `index` 0 and 1 | "the model may call in parallel" |
| `text-cut-at-the-limit.sse` | `finish_reason: "length"` after the trace and a first text | `length` is a finish reason of the documentation |
| `empty.sse` | a reply whose text is empty, `finish_reason: "stop"` | — |
| `cut.sse` | the first three chunks of `text-with-reasoning.recorded.sse`: the role and two `reasoning: null`, no finish reason and no `[DONE]` | — |

Where the trace sits in a turn that calls a tool is recorded nowhere: the written streams send it
in one delta before the call. A turn of text carries it in the delta of the text.

### Failures (`tests/errors/`)

No failed reply of the endpoint is recorded. `400-unsupported-value.json` is the body the AI SDK's
test writes. The others are written from the documentation's table of errors — the status and the
`code` are its, the messages are ours, and the `type` is written only where a page states it. The
suite reads each through the profile: `context_length_exceeded` is a `ContextOverflow` whatever
the status says, `model_rejected_request` a `RateLimited` by its `type`, `insufficient_credits`
(402) is of no kind the spec names and stays `Provider` with its message.

Not written: the other codes of the table (`unsupported_parameter`, `document_source_unsupported`,
`model_not_allowed`, `org_suspended`, `rate_limit_exceeded`, `model_backend_unavailable`,
`model_backend_error`, `upstream_error`, `authorization_failed`), which the protocol reads by
status alone, as the snapshots above show of their neighbours.

## Open questions

- **The field a replayed trace is read from.** The documentation's example of a second turn sends
  `reasoning`; the AI SDK sends `reasoning_content`; no recording has a second turn. The profile
  follows the documentation. Whether SubQ reads `reasoning_content` too, as every client of the
  AI SDK's OpenAI-compatible model assumes, is said nowhere.
- **The trace as text.** The spec's `Reasoning` has an `encrypted` field for a provider's
  encrypted reasoning block, and the AI SDK keeps the trace there, out of the text. Chat
  Completions says only that a field carries reasoning text, and telling a trace from text would
  be a rule of SubQ's own; the profile leaves the trace in the text, where it round-trips
  unchanged.
- **A streamed tool call.** None is recorded; the written streams follow the documentation's
  client. Whether the trace shares the first chunk of the call, as it shares the text's, is not
  said.
- **`tool_choice: "required"`.** The documentation says "not supported"; the AI SDK warns that a
  forced call comes back as text. The profile sends what is asked, and a request that forces a
  choice gets a text to parse or to show.
- **`stream_options`.** The documentation does not mention it; the recordings show the usage
  arriving when it is asked for.
- **The Responses route.** SubQ documents OpenAI's Responses API too (`/endpoints/responses-api/`),
  which the `openai-responses` protocol speaks: another profile, when a unit names it.
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  SubQ.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("subquadratic/subq-savant-1.4")` needs nothing added.
