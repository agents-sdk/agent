# Ollama

The profile, catalog entries and test data of `ollama`. Everything about this provider lives in
this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

**The profile is Ollama's OpenAI-compatible Chat Completions API**, `/v1` under a local daemon.
Ollama has two more APIs — its native `/api/chat`, which adk-rust's `OllamaModel` and rig's
`native_completion` speak, and an Anthropic-compatible `/v1/messages`, which rig's
`anthropic_completion` speaks — and a profile says one protocol, so neither is part of this
directory. Of the references, rig's `completion` and async-openai's example use the API described
here; aisdk's `ollama-cloud` is the same API served by `https://ollama.com/v1`; the AI SDK's and
pi's clones carry no Ollama provider.

Five replies of the endpoint are recorded, in rig's cassettes; the other streams are written, in
the shape of the official source.

## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `qwen3:4b` | the model of rig's recordings: it reasons and calls tools; whether it takes images, and its limits, are said nowhere | rig@78933865c `crates/rig-cassette/fixtures/cassettes/ollama/` (the 42 recorded exchanges) |
| the twenty-seven others | Ollama Cloud's models as models.dev lists them: context lengths of 131,072 to 1,048,576 tokens; an output limit below the context length for 20 of them; every one reasons, 18 take images | models.dev (`models.dev/api.json`, provider `ollama-cloud`), read on 2026-12-15; each name is in the official list (`https://ollama.com/v1/models`, read the same day) |

aisdk's capabilities (aisdk@c981edb08 `src/providers/ollama-cloud/capabilities.rs`, 58 models) agree
with models.dev on the reasoning and the images of every model they share. For the 7 entries where
models.dev's output limit equals its context length — `gemma4:31b`, `gpt-oss:120b`, `gpt-oss:20b`,
`kimi-k2.6`, `kimi-k2.7-code`, `kimi-k3`, `kimi-k3.1-pro` — no limit is stated: a number that is
the context length is not known to be a limit of its own. No alias is stated anywhere.

A local daemon serves whatever was pulled into it, so its models are not listed: a model that is
not in the catalog runs through the profile all the same. The lists name more than is entered:
aisdk lists 32 models that the official list of today does not have (`gemma3:*`, `qwen3-coder:*`,
`kimi-k2*`, `minimax-m2*`, `gemini-3-*-preview`, …), four of which models.dev still lists too
(`deepseek-v4-pro`, `minimax-m2.7`, `mistral-large-3:675b`, `nemotron-3-nano:30b`); models.dev has
one more that aisdk does not (`deepseek-v4.1-flash:1214`); and the official list has one that
neither states anything about (`clef:27b`).

## Test data

### Bodies recorded of Ollama (`*.recorded.sse`)

rig keeps 25 cassettes of Ollama under
`crates/rig-cassette/fixtures/cassettes/ollama/` (rig@78933865c, MIT): 48 exchanges, every one
answered `200`, all with `qwen3:4b`. Forty-two are of `/v1/chat/completions` — 16 streams and 26
unary replies — and the rest of `/api/chat` and `/api/tags`. The five smallest streams that
together show the shapes are copied as they are, an exchange a file. The cassette does not say
which Ollama version answered; the native cassettes beside them are stamped 2026-10-05. The
scrubber of rig's cassette crate normalizes a cassette's timestamps, so `created` is `0` in them,
and their JSON is written with its keys in alphabetical order. The replay tests that read them are
in the provider suite (`src/ai/providers/suite_tests.rs`).

What they show, once and for all: a chunk is of `object` `chat.completion.chunk`, with
`system_fingerprint` `fp_ollama`; a delta carries `role`, `content`, `reasoning` or `tool_calls`,
and a reasoning delta carries `content: ""` beside its `reasoning`; a tool call comes whole in one
delta, with `index`, `id` (`call_` and eight characters), `type` `function` and its `function` of
`name` and `arguments`; `finish_reason` is `stop`, `tool_calls` or `length`; the usage is a last
chunk with no choice, asked for by `stream_options.include_usage` in every recording, of
`prompt_tokens`, `completion_tokens` and `total_tokens` alone; then `data: [DONE]`.

| File | Source | Request | What it holds |
| --- | --- | --- | --- |
| `text.recorded.sse` | `agentic/streaming_structured_output_with_tools.yaml#1` | the turn after a tool result, with `response_format: json_schema` and `reasoning_effort: "none"` | 41 text deltas of a JSON object; `stop`; 526 in, 42 out |
| `length.recorded.sse` | `raw_capture_agent_matrix/hooks_observe_raw_streamed.yaml#0` | `max_tokens: 64`, `reasoning_effort: "none"` | 64 text deltas, then `length`; 18 in, 64 out |
| `reasoning_text.recorded.sse` | `raw_stream_capture_matrix/stream_terminal_reproduces_the_usage_chunk.yaml#0` | no `reasoning_effort`, so the model thinks | 134 reasoning deltas, then the text `streamed` in 2; `stop`; 21 in, 139 out — the reasoning inside the completion tokens, and no count of its own |
| `text_tool_call.recorded.sse` | `agentic/streaming_structured_output_with_tools.yaml#0` | `get_weather` as a tool, `reasoning_effort: "none"` | 270 text deltas, then one call of `get_weather`; `tool_calls`; 195 in, 291 out |
| `tool_calls_parallel.recorded.sse` | `history_survival_matrix/streaming.yaml#1` | `lookup_record` and `verify_code` as tools | 735 reasoning deltas, then two calls of `lookup_record` in two chunks, `index` 0 and 1; `tool_calls`; 2278 in, 781 out |

The other eleven streams hold the same shapes at greater length
(`reasoning_roundtrip/streaming.yaml` alone is 2.2 MB), and the unary replies the ones a stream has.

### Bodies written for Ollama (`.sse`)

Written for this repository in the shape of the official source
(github.com/ollama/ollama@`d39d880cf1b3`, 2026-12-15: `openai/openai.go`, `middleware/openai.go`
and `server/routes.go`, with the tests of the same packages), which differs from the recordings in
four ways: the `role` is on the first chunk alone; the finish chunk's delta is `{}`; a usage chunk
carries `timings` beside the usage; and an `id` is `chatcmpl-` and 26 characters. The values are
this repository's own.

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer: `stop`, then the usage with the timings and no choice | `ChatWriter.writeResponse`; the tests `StreamRoleOnlyOnFirstChunk` and `StreamSharesOneTimestamp` |
| `cache_read.sse` | the usage with `prompt_tokens_details.cached_tokens` | `Usage.PromptTokensDetails`, filled from `prompt_eval_cached_count` |
| `empty.sse` | a reply that says nothing: a role chunk, `stop`, the usage | the test `StreamEmptyCompletionStillEmitsRoleChunk` |
| `error_in_stream.sse` | an error in the middle of a stream: a chunk with `error` after one of text, then `[DONE]`, and no finish reason | `writeMidStreamError`; the test `TestOpenAIStreamMidStreamErrorEmitsErrorAndDone` |
| `cut.sse` | `text.sse` cut in its text: no finish reason, no `[DONE]` | — |

### Failures (`tests/errors/`)

| File | Status | What it holds | Source |
| --- | --- | --- | --- |
| `401-unauthorized.json` | 401 | `error` of `message` `Unauthorized`, `type` `api_error`, `param` and `code` `null` | recorded: what `https://ollama.com/v1/chat/completions` answered on 2026-12-15 19:08 UTC, sent without a key |
| `404-model-not-found.json` | 404 | `type` `not_found_error`, the message naming the model | written: `ChatHandler` and `NewError` |
| `400-invalid-reasoning.json` | 400 | `type` `invalid_request_error`, the message of a refused `reasoning_effort` | written: `ThinkingFromReasoningEffort` and `NewError` |

`NewError` types a 400 `invalid_request_error`, a 404 `not_found_error` and everything else
`api_error`, and writes `param` and `code` as `null` where it has none; the chat core reads the
first by its `type` and the other two by their status. No failure of a local daemon is recorded,
and no body of a 429 or of an overflowed context is stated anywhere: pi says a daemon may answer
"prompt too long; exceeded max context length", which would be a 400 read as an invalid request.

## Sources

- **rig@78933865c**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `78933865c93705d8826e5aeda53279ff6df2d6ee`, MIT (`LICENSE`):
  `crates/rig-core/src/providers/ollama/wire.rs` (the daemon's address, `OLLAMA_API_BASE_URL` and
  `OLLAMA_API_KEY`, `/v1`), `crates/rig-core/src/providers/openai/wire/dialects.rs:512-529` (the
  `OLLAMA` dialect: `http://localhost:11434/v1`, an optional Bearer token, `max_tokens`,
  `stream_options.include_usage`), `crates/rig-core/src/providers/openai/wire/chat.rs:585-598`
  (`num_ctx` and `options` refused on this API), `crates/rig-cassette/fixtures/cassettes/ollama/`
  (the recordings), `crates/rig-cassette/src/scrub.rs` (the scrubber).
- **aisdk@c981edb08**: [lazy-hq/aisdk](https://github.com/lazy-hq/aisdk) at
  `c981edb089ad353a278b47c19724897d378a5024`, MIT (`LICENSE`): `src/providers/ollama-cloud/`
  (`https://ollama.com/v1`, `OLLAMA_API_KEY`),
  `src/providers/openai_chat_completions/conversions.rs:101` (`max_completion_tokens`).
- **adk-rust@77ec8a228**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`): `adk-model/src/ollama/` (the
  native `/api/chat`), `adk-model/src/catalog.rs:53-54` (`qwen3.5` as the default model).
- **async-openai@ec242b2e3**: [64bit/async-openai](https://github.com/64bit/async-openai) at
  `ec242b2e3659ad39f37db67019345b0f3358e54`, MIT (`LICENSE`): `examples/ollama-chat/`
  (`http://localhost:11434/v1`, a key that is "required but ignored").
- **pi-mono@a4c760ddf**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `a4c760ddfd090642432e008f5c6f510a0bd466ab`: `packages/ai/src/utils/overflow.ts:38,63` (the
  overflow error of a daemon); its local test reaches the daemon through the OpenAI-compatible API.
- **Ollama**: github.com/ollama/ollama at `d39d880cf1b3` (2026-12-15), MIT: `openai/openai.go`,
  `middleware/openai.go`, `middleware/openai_test.go`, `server/routes.go`, `api/types.go`;
  `docs.ollama.com/api/openai-compatibility` (read 2026-12-15).
- **models.dev**: `https://models.dev/api.json` (read 2026-12-15).
