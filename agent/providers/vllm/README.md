# vLLM

The profile and test data of `vllm`. Everything about this provider lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it.

**The profile is vLLM's OpenAI-compatible Chat Completions API**, `/v1/chat/completions` on the
server that `vllm serve` starts. The same server speaks OpenAI's Completions, Responses, Embeddings,
Transcriptions and Translation APIs too, and a profile says one protocol, so none of them is part
of this directory. Of the references, adk-rust points its OpenAI-compatible client at vLLM and
names `reasoning` as the field its newer servers take; pi reaches a local vLLM through its
`openai-completions` API and has two compat flags for it (`priority`, `thinking_token_budget`);
the AI SDK's `openai-compatible` package names vLLM among what it connects; rig holds one
recording of a vLLM server, and it is of the Responses API. aisdk's and async-openai's clones carry
no vLLM code.

No reply of vLLM's Chat Completions API is recorded in the six references, so every body is
written, in the shape of the official source at vLLM v0.35.0.

## Catalog

There is no `models.toml`. A server serves the model it was started with, under its repository
path unless `--served-model-name` renames it, so there is nothing to list; nothing states what a
model's limits are on this provider. `tests/cases.toml` names `Qwen/Qwen3-0.6B`, the model of the
recording in rig's bank.

## Test data

### What a stream of vLLM v0.35.0 looks like

Read from `vllm/entrypoints/openai/chat_completion/serving.py` and the types it serializes; the
streams below are written to it, field for field.

- A chunk is of `object` `chat.completion.chunk`, with an `id` of `chatcmpl-` and 16 hex
  characters (`random_uuid`). The first one carries `{"role": "assistant", "content": ""}` and,
  because the generator passes them, `"prompt_token_ids": null` and `"prompt_text": null`.
- A chunk is serialized with the fields that were set on it, `null` kept: a choice has
  `"logprobs": null`, and `"token_ids": null` on every chunk after the first; a delta chunk has
  `"kv_transfer_params": null` at the top; the choice that finishes adds `"stop_reason": null` and
  `"weight_versions": null`.
- The finish reason rides on the last delta, which may be `{}`; there is no chunk of its own for
  it. It is `stop`, `length` or `tool_calls` — `tool_calls` when calls were made and the engine
  stopped on `stop` (`resolve_finish_reason`) — or the engine's own word, such as `repetition`.
- A delta carries `content`, `reasoning` or `tool_calls`, each only where the parser set it (the
  Hermes tool parser passes `content` as `null` beside its `tool_calls`). A tool call opens with
  `id` (`chatcmpl-tool-` and 16 hex characters, `make_tool_call_id`), `type`, `index` and its
  `function.name`, in that order, and continues with `index` and `function.arguments`.
- Asked with `stream_options.include_usage`, the stream ends with a chunk whose `choices` is `[]`
  and whose `usage` is `prompt_tokens`, `total_tokens`, `completion_tokens`, there in that order:
  the reasoning inside the completion tokens. On a server started with `--reasoning-parser` it adds
  `completion_tokens_details.reasoning_tokens`, on one started with `--enable-prompt-tokens-details`
  `prompt_tokens_details.cached_tokens`. This one chunk drops every field that is `null`. Then
  `data: [DONE]`.

### Bodies written for vLLM (`.sse`)

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer: the role chunk, two deltas, `stop` on the last, the usage, `[DONE]` | `chat_completion_stream_generator_raw`; `chat_completion_stream_generator` (how a chunk is serialized) |
| `cache_read.sse` | the usage with `prompt_tokens_details.cached_tokens` | `_make_prompt_tokens_details` |
| `reasoning_tool_call.sse` | the reasoning in `reasoning`, then one tool call: `tool_calls`, and `reasoning_tokens` in the usage | `vllm/reasoning/basic_parsers.py` (`DeltaMessage(reasoning=…)`); `vllm/parser/engine/parser_engine.py` (`_emit_name_delta`, `_handle_arg_chunk`); `_make_completion_tokens_details` |
| `tool_calls_parallel.sse` | two calls, `index` 0 then 1, one after the other as the model writes them; the finish reason on a delta that is `{}` | `parser_engine.py`; the `DeltaMessage()` the generator sends for a finished choice whose last delta is empty |
| `length.sse` | the output cap consumed: `length`, the text before it kept | `check_stop` (`vllm/v1/core/sched/utils.py`, `FINISHED_LENGTH_CAPPED`) |
| `empty.sse` | a reply that says nothing: the role chunk, then `{}` with `stop` | same as the last delta of `tool_calls_parallel.sse` |
| `repetition.sse` | `repetition`, with the engine's `stop_reason` `repetition_detected`: the request's sampling parameters had `repetition_detection` and a pattern was found | `check_stop` (`FINISHED_REPETITION`); `FinishReason` (`vllm/v1/engine/__init__.py`) |
| `error_in_stream.sse` | the engine failed after a delta: an error object where a chunk would be, then `[DONE]`, and no finish reason | `_raise_if_error` (`vllm/entrypoints/generate/base/serving.py`, `GenerationError("Internal server error")`); `chat_completion_stream_generator` |
| `cut.sse` | `text.sse` cut in its text: the whole text, no finish reason, no `[DONE]` | — |

`abort`, the engine's word for a request aborted by client, has no body of its own: who aborted
the request no longer reads the stream.

### Failures (`tests/errors/`)

| File | Status | What it holds | Source |
| --- | --- | --- | --- |
| `404-model-not-found.json` | 404 | `type` `NotFoundError`, `param` `model`, the message naming the model and the names served | written: `_check_model` (`vllm/entrypoints/serve/engine/serving.py`); the documentation's "Model-not-found errors" |
| `400-context-length.json` | 400 | `type` `BadRequestError`, `param` `input_tokens`, the message of a prompt longer than the model's context | written: `_validate_tokens` (`vllm/renderers/params.py`) and `create_error_response` |
| `400-validation.json` | 400 | `type` `Bad Request`, the HTTP phrase and not OpenAI's `invalid_request_error`; `param` the field; pydantic's error as the message | written: `validation_exception_handler` and `_format_error` (`vllm/entrypoints/serve/exception_handling/handlers/validation.py`) |
| `401-unauthorized.json` | 401 | `error` is the string `Unauthorized`, not an error object | written: `AuthenticationMiddleware` (`vllm/entrypoints/serve/middleware/authenticate.py`) |
| `503-service-unavailable.json` | 503 | `type` `ServiceUnavailableError`, the message `Request failed; please retry` | written: `RetryableRequestError` (`vllm/exceptions.py`) and `create_error_response` |

No failure is recorded. `create_error_response` types a failure by the exception behind it —
`BadRequestError` for anything a client caused, `NotFoundError` 404, `InternalServerError` 500,
`ServiceUnavailableError` 503 — and writes `param` and the status as `code`; a body that fails the
request's validation gets the HTTP phrase as its type. None of these types is one the chat core
reads, so every failure here stands by its status, its message kept. One thing is lost that way:
an overflowed context is an invalid request, not a context overflow. In a stream the error object
is the same, with `InternalServerError` for a `GenerationError` whatever its status.

The message of `400-validation.json` is written as the handler renders it: the count, then
pydantic's error dict with its `loc` turned into a dotted path. The `url` in that dict names the
lowest pydantic vLLM accepts (`requirements/common.txt`, 2.12.0); a server with a newer one writes
its own version there.

## What is left open

- **Older servers say `reasoning_content`.** vLLM's documentation: "`reasoning` used to be called
  `reasoning_content` … your client code could silently read an empty `reasoning_content`".
  adk-rust's note: "Newer vLLM servers use `ReasoningReplayField::Reasoning`. Older deployments may
  still require `reasoning_content`". A profile names one field, and this one names `reasoning`,
  the word of v0.35.0's response types; on a server from before the rename the reasoning is not
  read. The request side takes either: `_normalize_messages_before` renames `reasoning_content` to
  `reasoning` on a message it is sent. pi reads the first non-empty of `reasoning_content`,
  `reasoning` and `reasoning_text` and replies under the one it saw; adk-rust reads
  `reasoning_content`, then `reasoning`.
- **`max_tokens` is deprecated** on the request type, which reads `max_completion_tokens` first
  and falls back to `max_tokens`; the profile sends the first. pi, adk-rust and aisdk send it too.
- **`repetition` has no word in the spec**: it is read as `StopReason::Unknown("repetition")`.
- **A 400 for an overflowed context** is read by status only, as an invalid request; to read it
  by its words would take a change to the chat core. The string `error` of the 401 keeps its
  message (#87).

## Sources

- **vLLM v0.35.0**: github.com/vllm-project/vllm at
  `4cc0dd4cb95e7cbe783e2532778520cfda95b914` (the tag `v0.35.0`), Apache-2.0 (`LICENSE`):
  `vllm/entrypoints/openai/chat_completion/{protocol,serving,stream_processor,api_router}.py`
  (`ChatCompletionRequest`, the response types, the stream generator, the SSE framing),
  `vllm/entrypoints/generate/base/{protocol,serving}.py` (`DeltaMessage`, `DeltaToolCall`,
  `ToolCall`, `ResponseFormat`, `_raise_if_error`),
  `vllm/entrypoints/serve/engine/{protocol,serving}.py` (`UsageInfo`, `ErrorInfo`,
  `ErrorResponse`, `_check_model`), `vllm/entrypoints/serve/exception_handling/`
  (`create_error_response` and its handlers), `vllm/entrypoints/serve/middleware/authenticate.py`,
  `vllm/parser/engine/parser_engine.py`, `vllm/parser/qwen3.py`,
  `vllm/reasoning/basic_parsers.py`, `vllm/renderers/chat_utils/tool_call.py`
  (`make_tool_call_id`), `vllm/renderers/params.py`, `vllm/v1/core/sched/utils.py`,
  `vllm/v1/engine/__init__.py` (`FinishReason`), `vllm/exceptions.py`,
  `vllm/utils/__init__.py` (`random_uuid`), `requirements/common.txt`;
  `docs/serving/online_serving/openai_compatible_server.md`,
  `docs/features/reasoning_outputs.md`, `docs/features/tool_calling.md`,
  `docs/features/structured_outputs.md` (read 2026-12-15).
- **adk-rust@77ec8a2282**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`):
  `adk-model/src/openai_compatible.rs:20-39, 587-591, 606-628` (`ReasoningReplayField`, the note
  on vLLM, the field each variant writes), `:730-731` (`max_completion_tokens`), `:1190-1193`
  (`reasoning_content`, then `reasoning`, on a delta);
  `docs/official_docs/models/providers.md:392-440`
  (`with_base_url("http://localhost:8000/v1")`, "For vLLM endpoints that accept `reasoning`").
- **pi-mono@06c3676322**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `06c367632286c60f5edf27d632df49301c8dc54c`:
  `packages/ai/src/api/openai-completions.ts:503-530` (the reasoning fields of a
  delta, the first non-empty one), `:767-771` (`max_completion_tokens` unless a compat flag says
  `max_tokens`), `:796-797` (`priority`), `:934` (`thinking_token_budget`),
  `packages/ai/src/api/openai-completions-reasoning.ts:6` (the three field names),
  `packages/ai/src/providers/compat-schema.ts:24-39, 305-314, 362` ("`thinking_token_budget` is
  used by vLLM", `vllmPriority`); `packages/ai/test/openai-completions-vllm-priority.test.ts`,
  `openai-completions-thinking-token-budget.test.ts:52-72` (`baseUrl:
  "http://localhost:8000/v1"`), `openai-completions-tool-choice.test.ts:68-78, 826-840` (a tool
  call id `functions.read:0`, the form vLLM's `make_tool_call_id` gives Kimi K2).
- **vercel-ai@3dfe5a9476**: [vercel/ai](https://github.com/vercel/ai) at
  `3dfe5a9476aa464d48b0f327b09caf9ebb0027c1`, Apache-2.0 (`LICENSE`):
  `packages/openai-compatible/package.json` ("connect Ollama, vLLM, LM
  Studio, and any OpenAI-compatible API"). No vLLM code.
- **rig@459bd47398**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `459bd473986ce40b81932a8149db78eaebfc040d`, MIT (`LICENSE`):
  `crates/rig-cassette/fixtures/bank/openai.yaml`, the entry whose
  `source` is `openai/vllm/responses_api_accepts_null_metadata.yaml#0` — `POST /v1/responses`,
  `200`, model `Qwen/Qwen3-0.6B`, `object` `response`; the cassette itself is not in the clone, and
  `crates/rig-cassette/tests/common/cassette_safety.rs:28` lists a `with_openai_vllm_cassette`
  that is not in it either; `crates/rig-core/src/providers/openai/wire/dialects.rs:51-52` (rig
  sends `max_completion_tokens` to OpenAI's reasoning families and `max_tokens` to every
  compatible gateway; it has no dialect for vLLM).
- **aisdk@c981edb089**: [lazy-hq/aisdk](https://github.com/lazy-hq/aisdk) at
  `c981edb089ad353a278b47c19724897d378a5024`, MIT (`LICENSE`):
  `src/providers/openai_chat_completions/conversions.rs:101` (`max_completion_tokens`). No vLLM
  code.
- **async-openai@ec242b2e36**: [64bit/async-openai](https://github.com/64bit/async-openai) at
  `ec242b2e3659ad39f37db67019345b0f3358e54`, MIT (`LICENSE`): nothing of vLLM.
