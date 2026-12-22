# mistral.rs

The profile and test data of `mistralrs`: the OpenAI-compatible Chat Completions of a mistral.rs
server, `POST /v1/chat/completions`, through the `openai-chat` protocol. Everything about this
provider lives in this directory; see [`../README.md`](../README.md) for the layout and how the
suite reads it.

A local server needs no key: the profile sends `MISTRALRS_API_KEY` as a bearer when it is set, as
rig's tests send their `local`. The same server speaks OpenAI's Responses API, and a profile says
one protocol: that route is not this profile's (see [Open questions](#open-questions)).

## The wire, and who speaks it

- **Rig** reaches the server through its plain OpenAI client (`OpenAIConfig::new(..).with_base_url(..)`,
  `crates/rig-cassette/tests/providers/mistralrs/support.rs`): `http://127.0.0.1:1234/v1`, or
  `MISTRALRS_BASE_URL`; the key `local`, or `MISTRALRS_API_KEY`; the model `Qwen/Qwen3-4B`, or
  `MISTRALRS_MODEL`; `Accept: text/event-stream` on a call that streams. It has no provider module
  for the server. Four cassettes under `crates/rig-cassette/fixtures/cassettes/mistralrs/` hold
  five recorded exchanges, all `200`: three on `/v1/chat/completions` — two as JSON (a reply asked
  for a tool call by name, a reply whose usage has no token details) and one stream — and two on
  `/v1/responses`.
- **adk-rust** runs the engine in process (`adk-mistralrs/`, mistral.rs 0.8 from crates.io) and
  sends nothing on a wire; its document (`docs/official_docs/models/mistralrs.md`) states the
  models it loads and nothing of the HTTP server.
- **The Vercel AI SDK**, **pi-mono**, **aisdk** and **async-openai** have nothing of it.

rig@f0bbfdac, adk-rust@6053578c, read on 2026-12-22.

## What the recordings hold, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /v1/chat/completions` on OpenAI's wire: a `system` message (as parts or as a string), a user message as text, tools as `{ type: "function", function: { name, description, parameters } }`, `tool_choice` naming a function | all three recorded chat requests; snapshots `request-full` |
| `max_tokens` as the output limit | all three recorded requests; `max_tokens_field` |
| The reasoning in `reasoning_content`, `"\n\n"` on a reply to `/no_think` | every recorded chat reply; `reasoning_field` |
| A tool call as `{ id: "call-<uuid>", index, type: "function", function: { name, arguments } }`; the message's `content` holds the raw `<tool_call>…</tool_call>` text beside it | `tools/raw_chat_completion_emits_requested_tool_call.yaml` |
| `stream: true` with `stream_options: { include_usage: true }` | the recorded stream |
| A chunk is `chat.completion.chunk` with an `id` that counts the replies (`"6"`), `created: 0`, `system_fingerprint: "local"` and `usage: null`; a delta is `{ content, reasoning_content?, role: "assistant", tool_calls: null }`, one field a string and the rest `null` | the recorded stream, all 186 events |
| The chunk with `finish_reason` is the last, and carries the usage; then `data: [DONE]` | the recorded stream; one `Stop` |
| `usage`: `prompt_tokens`, `completion_tokens`, `total_tokens` their sum, beside six timings (`avg_tok_per_sec`, `avg_prompt_tok_per_sec`, `avg_compl_tok_per_sec`, `total_time_sec`, `total_prompt_time_sec`, `total_completion_time_sec`) and no token details | every recorded chat reply; read as `Usage`, the timings not |

## Where rig and this profile differ

| | Rig | Here |
| --- | --- | --- |
| The base URL | where its tests ran the server | the same; the server's own default is stated by no reference |
| The key | `local`, always | none unless `MISTRALRS_API_KEY` is set |
| The routes | chat and Responses | chat only |

## Catalog

There is no `models.toml`. A server serves the model it was started with, as adk-rust's document
says of the engine's loaders, so there is nothing to list. `tests/cases.toml` names
`Qwen/Qwen3-4B`, the model of rig's recordings.

## Test data

Under `tests/streams/`:

| File | What it holds | Source |
| --- | --- | --- |
| `reasoning-then-text.recorded.sse` | 146 reasoning deltas, an empty one, 36 text deltas, `stop`; 41 in, 185 out; the usage with its timings on the last chunk | `streaming/chat_completions_stream_emits_reasoning_and_text_incrementally.yaml` (rig, MIT), as recorded |
| `tool-call.sse` | one call (`report_usage`, `{ "reason": "cost_tracking" }`) in three deltas, `tool_calls`; 159 in, 24 out | **written**: no streamed tool call is recorded. OpenAI's chunk format in the envelope of the recorded stream, with the call and the usage of the recorded JSON reply |

No failure of the route was recorded, so `tests/errors/` is empty: an error body of this server is
known from nowhere.

## Open questions

- **The server's address.** No reference states the port a mistral.rs server listens on by default;
  the profile names where rig's tests ran it. `MISTRALRS_BASE_URL` names another.
- **A streamed tool call.** Only a JSON reply with a call is recorded, and its `content` holds the
  raw `<tool_call>` text beside the parsed call. Whether a stream sends that text as content
  deltas before the call's deltas — which would surface it as text to the user — is not recorded;
  `tool-call.sse` is written without it.
- **The reasoning sent back.** No chat recording has a second turn, so nothing says whether the
  server reads `reasoning_content` on an assistant message it is sent; the profile leaves the
  protocol's default, `never`.
- **`response_format` and `reasoning_effort`.** Neither is recorded; the profile says nothing of
  either, and the protocol sends what a request asks for.
- **The Responses route.** rig recorded a two-turn exchange on `/v1/responses`: `input` items, an
  empty `messages` beside them, a reply whose `reasoning` is a string at the top level, and
  `usage` as `input_tokens` and `output_tokens`. It waits for the `openai-responses` protocol to
  be nameable by a profile (#82).
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  the server.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("mistralrs/Qwen/Qwen3-4B")` needs nothing added.
