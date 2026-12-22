# SGLang

The profile and test data of `sglang`. Everything about this provider lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it.

**The profile is SGLang's OpenAI-compatible Chat Completions API**, `/v1/chat/completions` on the
server that `python -m sglang.launch_server` starts. The same server speaks OpenAI's Responses,
Completions, Embeddings, Rerank, Score, Classify, Transcription and Translation APIs, an
Anthropic-compatible `/v1/messages`, and Ollama's API; a profile says one protocol, so none of
them is part of this directory. Of the references, pi reaches a local SGLang through its
`openai-completions` API and names it in three notes; the AI SDK's example counts it among the
OpenAI-compatible servers behind a Baseten deployment. The clones of rig, aisdk, adk-rust and
async-openai carry no SGLang code.

No reply of SGLang's Chat Completions API is recorded in the six references, so every body is
written, in the shape of the official source at SGLang v1.0.0.

## Catalog

There is no `models.toml`. A server serves the model it was started with, under its path unless
`--served-model-name` renames it, and the request type takes any name, so there is nothing to
list; nothing states what a model's limits are on this provider. `tests/cases.toml` names
`deepseek-ai/DeepSeek-R1-Distill-Qwen-7B`, the model of the documentation's reasoning example.

## Test data

### What a stream of SGLang v1.0.0 looks like

Read from `python/sglang/srt/entrypoints/openai/serving_chat.py` and the two writers it uses;
the streams below are written to them, field for field.

- **Two writers.** The frames of a role, of text, of reasoning and of the finish come from
  `build_sse_content` (`sse_utils.py`, msgspec). The frames of a tool call, the chunk of usage and
  the frame of an error are written from pydantic models, with every field of the type, `null`
  kept.
- A chunk is of `object` `chat.completion.chunk`, with an `id` that is the engine's request id:
  the `rid` the request sent, else a random hex string. The first frame carries
  `{"reasoning_content": null, "role": "assistant", "content": ""}`: `reasoning_content` comes
  first in every delta of these frames and is written
  as `null` where there is none, because "OpenAI Python SDK's ChoiceDelta does not declare
  reasoning_content … a missing key makes `data.reasoning_content` raise AttributeError on the
  client" (`StreamDelta`). Every choice of these frames carries `logprobs`, `finish_reason` and
  `matched_stop`.
- The reasoning is in `reasoning_content`: the documentation, "the contract follows the DeepSeek
  API design". It is there when the server was started with `--reasoning-parser` and the request
  did not turn `separate_reasoning` off.
- The finish reason is on a frame of its own, whose delta is `{"reasoning_content": null}`:
  `stop`, `length`, `tool_calls` (when calls were made and the engine stopped on `stop`) or
  `abort`. `matched_stop` is the token, or the stop string, that ended a `stop`, and `null` for
  the rest.
- A tool call opens with `id` (`call_` and 24 hex characters; `functions.<name>:<index>` for Kimi
  K2), `index`, `type` and its `function` of `name` and `arguments`, and continues with frames
  whose `id` and `function.name` are `null`; `role`, `content` and `reasoning_content` are `null`
  beside them.
- Asked with `stream_options.include_usage`, the stream ends with a chunk whose `choices` is `[]`
  and whose `usage` is `prompt_tokens`, `total_tokens`, `completion_tokens`,
  `prompt_tokens_details` (`null` unless the server was started with `--enable-cache-report`),
  `reasoning_tokens` and `completion_tokens_details.reasoning_tokens`, there in that order: the
  reasoning inside the completion tokens. Then `data: [DONE]`.

### Bodies written for SGLang (`.sse`)

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer: the role frame, two of text, the finish frame with `matched_stop`, the usage, `[DONE]` | `_generate_chat_stream` (the first frame, `end_frames`, the usage chunk); `sse_utils.py` |
| `cache_read.sse` | the usage with `prompt_tokens_details.cached_tokens` | `calculate_streaming_usage`, filled on a server started with `--enable-cache-report` |
| `reasoning.sse` | the reasoning in `reasoning_content`, then the text; `reasoning_tokens` in the usage | `_generate_stream_content`; `docs/advanced_features/separate_reasoning.mdx` |
| `reasoning_tool_call.sse` | the reasoning, then one tool call: `tool_calls` | `_process_tool_call_stream`, `_process_tool_call_id`, `end_frames` |
| `tool_calls_parallel.sse` | two calls, `index` 0 then 1 | `_process_tool_call_stream` |
| `length.sse` | the output cap consumed: `length`, with `matched_stop` `null` | `FINISH_LENGTH` (`managers/req_types.py`) |
| `empty.sse` | a reply that says nothing: the role frame, the finish frame, one output token | `_generate_chat_stream` |
| `abort.sse` | a request aborted with no error status: the choice is finished with `abort` | the comment on `finish_reason_type == "abort"` in `_generate_chat_stream`; `FINISH_ABORT` |
| `error_in_stream.sse` | the engine aborted the request with a status after a frame of text: an error frame, no finish frame, the usage, `[DONE]` | `retract_decode` (`managers/schedule_batch.py`); `create_streaming_error_response` (`serving_base.py`) |
| `cut.sse` | `text.sse` cut in its text: no finish frame, no `[DONE]` | — |

### Failures (`tests/errors/`)

| File | Status | What it holds | Source |
| --- | --- | --- | --- |
| `400-context-length.json` | 400 | `type` `BadRequestError`, the message of an input longer than the model's context | written: `_validate_token_num` (`managers/tokenizer_manager.py`) and `create_error_response`; `_handle_streaming_request`, which waits for the first frame to return a 400 instead of a stream |
| `400-validation.json` | 400 | `type` `Bad Request`, the HTTP phrase; pydantic's error as the message | written: the `RequestValidationError` handler of `entrypoints/http_server.py` |
| `401-unauthorized.json` | 401 | `error` is the string `Unauthorized` | written: `add_api_key_middleware` (`utils/auth.py`) |

No failure is recorded. A failure of SGLang's is `ErrorResponse`, whose fields stand at the top
of the body — `object`, `message`, `type`, `param`, `code` — and not under an `error`; the chat
core reads such a body by its `object`. Its `type` is `BadRequestError` for what the chat handler
refuses (an empty `messages`, a tool schema that does not validate), `BadRequest` for a
`ValueError` it raised, the HTTP phrase for what fails the request's validation, and the status as
a string for an `HTTPException`; none of them is a type the core knows, so every failure here
stands by its status, its message kept. One thing is
lost that way: an overflowed context is an invalid request, not a context overflow. In a stream
the error is nested — `{"error": {"object": "error",
…}}` — and its `type` is the name of the status (`INTERNAL_SERVER_ERROR`).

The message of `400-validation.json` is written as the handler renders it: pydantic's text, then
its list of errors. The `url` in both names pydantic 2.12; SGLang pins no version
(`python/pyproject.toml`), so a server writes whichever it runs.

## What is left open

- **`thinking_budget`.** pi's compat schema says of the field that caps a request's reasoning:
  "`thinking_budget` by Qwen, DashScope, or SGLang", at the top of the request. v1.0.0's request
  type has no such field, and a field it does not have is ignored; the documentation passes the
  budget in `chat_template_kwargs` ("`thinking_budget` only does something if the model's own chat
  template defines that variable"). Took the documentation's: the budget is an option the user
  passes, not a field the profile sends.
- **`reasoning_effort`.** pi turns it off by default for "Ollama, vLLM, SGLang, and similar
  OpenAI-compatible servers". v1.0.0's request type declares it, with `ultra` and `max` beside
  OpenAI's levels, and forwards it to the chat template. It goes as written, through
  `provider_options`.
- **`abort` has no word in the spec**: it is read as `StopReason::Unknown("abort")`.
- **A 400 for an overflowed context** is read by status only, as an invalid request; to read it
  by its words would take a change to the chat core. The string `error` of the 401 keeps its
  message (#87).
- **`matched_stop`, `logprobs`, `sglext`, `internal_content`** and the usage of every frame under
  `stream_options.continuous_usage_stats` are left raw.

## Sources

- **SGLang v1.0.0**: github.com/sgl-project/sglang at
  `168f85b3a1d85935da845cef2dd7fdd777329db1` (the tag `v1.0.0`), Apache-2.0 (`LICENSE`):
  `python/sglang/srt/entrypoints/openai/protocol.py:141-147` (`ErrorResponse`), `:210-273`
  (`PromptTokensDetails`, `CompletionTokensDetails`, `UsageInfo`, `StreamOptions`), `:275-289`
  (`JsonSchemaResponseFormat`, with `strict`), `:748-833` (`FunctionResponse`, `ToolCall`, the
  message param: the roles, `reasoning_content` read back), `:845-904` (`Function`, `Tool`),
  `:976-1284` (`ChatCompletionRequest`: `max_tokens` "deprecated in favor of the
  max_completion_tokens field", `reasoning_effort`, `top_k`, `separate_reasoning`,
  `stream_reasoning`, `chat_template_kwargs`; `effective_max_tokens`);
  `python/sglang/srt/entrypoints/openai/serving_chat.py:803-992`
  (`_generate_stream_content`), `:1017-1132` (`_validate_request`), `:2369-2403`
  (`_handle_streaming_request`), `:2405-2825` (`_generate_chat_stream`), `:3185-3222`
  (`create_error_response`, `_process_tool_call_id`), `:3689-3878` (`_process_tool_call_stream`);
  `python/sglang/srt/entrypoints/openai/serving_base.py:200-232` (`create_error_response`,
  `create_streaming_error_response`); `python/sglang/srt/entrypoints/openai/sse_utils.py`
  (`StreamDelta`, `StreamChoice`, `StreamChunk`, `build_sse_content`);
  `python/sglang/srt/entrypoints/openai/chat_encoding_adapters.py:116-162` (the OpenAI chat wire:
  `omit_null_delta = False`, no frame that ends the reasoning);
  `python/sglang/srt/entrypoints/openai/usage_processor.py`;
  `python/sglang/srt/entrypoints/http_server.py:610-736`
  (the two error handlers); `python/sglang/srt/utils/auth.py` (`decide_request_auth`,
  `add_api_key_middleware`); `python/sglang/srt/managers/tokenizer_manager.py:1466-1511` (the
  context-length messages); `python/sglang/srt/managers/req_types.py:521-582`
  (`FINISH_MATCHED_TOKEN`, `FINISH_MATCHED_STR`, `FINISH_LENGTH`, `FINISH_ABORT`);
  `python/sglang/srt/managers/schedule_batch.py:3010-3025` (the abort of the last request);
  `docs/docs/advanced_features/separate_reasoning.mdx`,
  `docs/docs/advanced_features/thinking_budget.mdx`,
  `docs/docs/advanced_features/server_arguments.mdx` (`--port`, `--api-key`,
  `--served-model-name`, `--enable-cache-report`, `--reasoning-parser`, `--tool-call-parser`),
  `docs/docs/basic_usage/sampling_params.mdx:581` (`base_url="http://127.0.0.1:30000/v1"`)
  (read 2026-12-16).
- **pi-mono@be126a70cd**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `be126a70cd4188170ebe3d8c3bd7904ebaf8f108`:
  `packages/ai/src/providers/compat-schema.ts:39` and `:308` ("`thinking_budget` by Qwen,
  DashScope, or SGLang"), `packages/ai/src/types.ts:242-249` (`samplingParams`, "merged into the
  request body as-is … (llama.cpp, vLLM, SGLang, …)"), `packages/ai/README.md:1459` (`developer`
  sent to api.openai.com alone; `reasoning_effort` turned off for "Ollama, vLLM, SGLang, and
  similar"), `packages/coding-agent/docs/models.md:43` ("For Ollama, LM Studio, vLLM, SGLang, and
  other compatible servers, configure a compatible endpoint").
- **vercel-ai@389868cfcbb**: [vercel/ai](https://github.com/vercel/ai) at
  `389868cfcbb7fce32b7c4e79963e54c293a5805f`, Apache-2.0 (`LICENSE`):
  `examples/ai-functions/src/stream-text/baseten/custom-url.ts:6-9` and
  `examples/ai-functions/src/generate-text/baseten/custom-url.ts:6-9` ("a `/sync/v1` endpoint,
  which OpenAI-compatible servers (vLLM, SGLang, TensorRT-LLM) expose").
- **rig@ce962770a99**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `ce962770a997c40baa1751136171b6477710105b`, MIT (`LICENSE`): nothing of SGLang's.
- **aisdk@c981edb089**: [lazy-hq/aisdk](https://github.com/lazy-hq/aisdk) at
  `c981edb089ad353a278b47c19724897d378a5024`, MIT (`LICENSE`): nothing of SGLang's.
- **adk-rust@77ec8a2282**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`): nothing of SGLang's.
- **async-openai@ec242b2e36**: [64bit/async-openai](https://github.com/64bit/async-openai) at
  `ec242b2e3659ad39f37db67019345b0f3358e54`, MIT (`LICENSE`): nothing of SGLang's.
