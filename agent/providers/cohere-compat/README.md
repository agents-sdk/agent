# Cohere on its Compatibility API

The profile, catalog entries and test data of `cohere-compat`, which speaks Cohere's Compatibility
API — `POST /compatibility/v1/chat/completions`, OpenAI's Chat Completions wire, through the
`openai-chat` protocol. Everything about this profile lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it. Cohere's native Chat API,
with citations and the tool plan, is the [`cohere`](../cohere/README.md) profile.

## The wire, and who speaks it

Cohere documents the Compatibility API as the way "to use Cohere's models through OpenAI's SDK"
(`docs.cohere.com/v2/docs/compatibility-api`, read on 2026-12-19). The wire is OpenAI's, and the
profile differs from the protocol's neutral quirks in two: `max_tokens` for the output limit
(rig's recorded requests), and `reasoning_content` named as the field that carries reasoning
(rig's catalog). Its `[quirks]` table states the protocol's other defaults too, each with why.

- **Rig** speaks it in `completion()`, as its `COHERE` dialect — OpenAI's quirks and a policy of
  which options go through (`crates/rig-core/src/providers/openai/wire/dialects.rs`,
  `crates/rig-core/src/providers/cohere/mod.rs`). Seventeen of its cassettes touch the route, with
  twenty-six recorded exchanges: twelve streamed, thirteen not, and one a failure.
- **adk-rust** has a preset for it and no recording: `OpenAICompatibleConfig::cohere`
  (`adk-model/src/openai_compatible.rs`) — "For full Cohere features (citations, connectors, RAG),
  use the native Cohere API. This preset provides basic chat completions."
- **The AI SDK** speaks the native Chat API alone; **aisdk** names Cohere's models only through
  aggregators; **pi-mono** and **async-openai** have nothing of Cohere.

## What the recordings and the documentation agree on, and the tests hold it

| | Where it is seen |
| --- | --- |
| `https://api.cohere.ai/compatibility/v1/chat/completions` | rig's cassettes; the documentation |
| `max_tokens` for the output limit | rig's recorded requests; the documentation lists that field alone |
| The usage of a stream: asked for with `stream_options: { "include_usage": true }`, brought by a last chunk with `choices: []` | `usage-chunk.recorded.sse` and every other recorded stream |
| A tool call: the first delta carries `id`, `type` and `function.name`, the next the arguments whole | `tool-call.recorded.sse`; two calls in a row in `parallel-tool-calls.recorded.sse` |
| `finish_reason` `stop`, `tool_calls` and `length`, then the usage chunk, then `data: [DONE]` | every recorded stream; `length` where the reply reached the `max_tokens` asked for, in `text.recorded.sse` |
| `prompt_tokens`, `completion_tokens`, `prompt_tokens_details.cached_tokens`, `completion_tokens_details.reasoning_tokens`; `created` is always `0` | every recorded reply |
| `tool_choice` `none` and `required`; `strict: true` on a tool is accepted | `none` in `none-tool-choice.recorded.sse`; `required` and `strict` in `tools/*.yaml`, not streamed |
| `reasoning_effort`: "Only `none` and `high` are currently supported" | the documentation; nothing is recorded |

## Where they differ, and what this profile does

| | Rig | adk-rust | Cohere's documentation | Here |
| --- | --- | --- | --- | --- |
| The host | `api.cohere.ai`, recorded | `api.cohere.com`, in its preset | `api.cohere.ai`; its audio example says `.com` | `api.cohere.ai`: the recording |
| A system message | a list of text parts | — | the `developer` role, in its examples | a string, as `system`: both are OpenAI's |
| An assistant turn with calls | no `content` field | — | — | `content: null`: the route's own replies write a turn with calls so, in rig's recorded replies |
| A failure | `{ id, message }`, recorded | — | not described | the error object itself: #74 reads it |

## Catalog sources

`models.toml` holds the entries of `cohere`, with the same facts: the AI SDK's matrix and rig's
catalog say of a model what they say whichever of Cohere's APIs reaches it. Which of them this
route answers is recorded for `command-a-03-2025` alone; the documentation's example names
`command-a-plus-05-2026`, and so does adk-rust's `cargo-adk` template.

## Test data

Under `tests/streams/`, six recorded bodies and one written one:

| File | What it holds | Source |
| --- | --- | --- |
| `text.recorded.sse` | "A solar eclipse occurs when the Moon passes between the Earth and the Sun…", 63 text deltas that reach the 64 tokens asked for; 24 input tokens, 63 output; ends `length` | rig `streaming/streaming_smoke.yaml` |
| `none-tool-choice.recorded.sse` | `tool_choice: "none"`: "5", with a tool declared and not called | rig `streaming_grammar/none_tool_choice_streams_text.yaml` |
| `usage-chunk.recorded.sse` | "streamed": the last chunk with the usage and no choice | rig `raw_stream_capture_matrix/stream_terminal_reproduces_the_usage_chunk.yaml` |
| `tool-call.recorded.sse` | one call (`subtract`, `{ "x": 2, "y": 5 }`) with its arguments whole; ends `tool_calls` | rig `streaming_tools/streaming_tool_call_roundtrip.yaml`, first reply |
| `after-tool-call.recorded.sse` | the reply to the call's result: "-3"; ends `stop` | the same cassette, second reply |
| `parallel-tool-calls.recorded.sse` | two calls (`lookup_record` for `alpha` and `beta`) in a row; ends `tool_calls` | rig `history_survival_matrix/streaming.yaml`, first reply |
| `cut.sse` | `text.recorded.sse` without its ending chunks: what a connection that drops keeps | written |

`tests/errors/404-model-not-found.recorded.json` is rig's recording of a failure on this route,
verbatim. No other failure of it was recorded, and the documentation describes none, so the other
statuses are read by the protocol's own table.

The thirteen unstreamed replies are not replayed — the protocol streams — and are cited above for
`tool_choice: "required"` and `strict`, which no stream shows.

## Open questions

- **Structured output.** The documentation's request shows `response_format: { "type":
  "json_object", "schema": … }`, and its Python and TypeScript examples parse through OpenAI's SDK,
  which sends `{ "type": "json_schema", "json_schema": { name, schema, strict } }`. Nothing is
  recorded. The profile keeps the protocol's default and sends OpenAI's shape; if the route wants
  the other, that is a quirk this version does not have.
- **Reasoning.** rig's catalog says North Mini Code interleaves its reasoning in
  `reasoning_content` on this API, and nothing else is known of reasoning here: no recording has a
  reasoning model, and the documentation names `reasoning_effort` alone. `reasoning_field` is set
  to that field, and nothing is sent back.
- **Images.** The documentation lists `modalities` as unsupported and says nothing of image parts;
  no recording has one.
- **Which models the route answers.** See "Catalog sources".
- **Two variables for one key.** `COHERE_COMPAT_API_KEY` takes the same key as `COHERE_API_KEY`:
  the suite refuses two providers that read one variable.
- **A stream that ends with no finish reason.** `cut.sse` is cut before the ending chunks and is a
  network error; a stream that reaches `[DONE]` without a finish reason ends the turn, as the
  protocol reads every endpoint.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("cohere-compat/command-a-03-2025")` needs nothing added.
