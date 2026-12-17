# llama.cpp

The profile and test data of `llama-cpp`. Everything about this provider lives in this directory;
see [`../README.md`](../README.md) for the layout and how the suite reads it.

**The profile is `llama-server`'s OpenAI-compatible Chat Completions API**, `/v1/chat/completions`
on port 8080 by default. The same server speaks OpenAI's Responses, Completions, Embeddings, Audio
and Realtime APIs, an Anthropic-compatible `/v1/messages` and a TypeSafe-compatible
`/v1/systemone`, beside its own `/completion`, `/tokenize` and `/props`; a profile says one
protocol, so none of them is part of this directory. Of the references, rig has a dialect of
llama.cpp's and 49 cassettes recorded against a real `llama-server`; pi reaches it through its
`openai-completions` API, from a provider extension of its own; adk-rust names it as a server its
OpenAI client would serve. The clones of vercel-ai, aisdk and async-openai carry nothing of
llama.cpp's.

**The wire is recorded.** rig's cassettes hold the replies of `llama-server` b10964 (llama.cpp
v0.4.1), launched with `unsloth/Qwen3-1.7B-GGUF` Q4_K_M and `--jinja --seed 42 --temp 0 -c 4096`.
Ten streams and five failure bodies are copied here as they are. What they do not show is written
in their shape and read from the server's source, at v0.4.1 and at v1.2.0, the latest release.

## Catalog

There is no `models.toml`. `/v1/models` returns the model the server was started with, "the path
to model file, specified via `-m`", renamed by `--alias`; a server started with a router lists
more. Nothing states a model's limits on this provider. `tests/cases.toml` names
`Qwen3-1.7B-Q4_K_M`, the `model` of every request rig recorded.

## Test data

### What a stream of llama.cpp looks like

Read from the recordings, and from `tools/server` of the source where they leave a question
open.

- **A chunk** is OpenAI's `chat.completion.chunk` with its keys in alphabetical order: `choices`,
  `created`, `id`, `model`, `object`, `system_fingerprint`. `created` is `0` and some paths read
  `/REDACTED_PATH/…` because rig's recorder scrubs timestamps and local paths
  (`crates/rig-cassette/src/scrub.rs`); the server writes the time (`server-task.cpp`) and the
  path, or its `--alias`. An id is `chatcmpl-` and 32 characters of digits and letters
  (`server-common.cpp`, `random_string`); `system_fingerprint` is the build, `b10964-b29c606e2`.
  No `logprobs` unless asked.
- **The first delta** is `{"content": null, "role": "assistant"}`.
- **The reasoning** of a thinking model is in `reasoning_content`, one delta a token: "The server
  supports parsing and returning reasoning via the `reasoning_content` field, similar to Deepseek
  API".
- **A tool call** opens with `index`, `id` (32 characters), `type` and its `function` of `name`
  and the first piece of `arguments`; it continues with `index` and `function.arguments` alone.
- **The finish reason** stands on a chunk whose delta is `{}`: `stop`, `length` or `tool_calls`.
- **Asked with `stream_options.include_usage`**, the stream ends with a chunk with no choice,
  `timings` and `usage`: `completion_tokens`, `prompt_tokens`,
  `prompt_tokens_details.cached_tokens`, `total_tokens`. On every recording `prompt_tokens` is
  `cache_n` + `prompt_n` of `timings` and `completion_tokens` is `predicted_n`: the prompt tokens
  include the cached ones, and nothing counts the reasoning apart. Then `data: [DONE]`.
- **With `n: 2`** each candidate has its own `index`, its own finish chunk and its own usage
  chunk, and the candidates share the stream.

### Bodies recorded of llama.cpp (`*.recorded.sse`)

Copied as they are from rig's cassettes, each one `then:` of an exchange. The replay tests that
read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | The reply's `model` | What it holds | Source |
| --- | --- | --- | --- |
| `text.recorded.sse` | `models/Qwen3-1.7B-Q4_K_M.gguf` | `cache probe ready` in 3 deltas; `finish_reason: "stop"`; the usage (2825 in, none cached, 8 out) | `prompt_caching/streaming_probe.yaml`, exchange 0 |
| `cache_read.recorded.sse` | `models/Qwen3-1.7B-Q4_K_M.gguf` | the same reply to the same request: 2,824 of the 2,825 prompt tokens read from the cache (`prompt_tokens_details.cached_tokens`) | `prompt_caching/streaming_probe.yaml`, exchange 1 |
| `reasoning_length.recorded.sse` | `models/Qwen3-1.7B-Q4_K_M.gguf` | the reasoning in 14 deltas, no text, cut by `max_tokens: 16`: `finish_reason: "length"`; the usage (29 in beside 2825 cached, 16 out) | `prompt_caching/streaming_probe.yaml`, exchange 2 |
| `reasoning.recorded.sse` | `/REDACTED_PATH/Qwen3-1.7B-Q4_K_M.gguf` | the reasoning in 712 deltas, then the text in 63; `stop`; the usage (30 in, 780 out) | `streaming/example_streaming_prompt.yaml` |
| `reasoning_tool_call.recorded.sse` | `models/Qwen3-1.7B-Q4_K_M.gguf` | the reasoning in 68 deltas, then a call of `subtract` whose arguments come in 11 pieces; `tool_calls`; the usage (306 in, 97 out) | `streaming_tools/example_streaming_with_tools.yaml` |
| `tool_call.recorded.sse` | `Qwen3-1.7B-Q4_K_M.gguf` | a call of `lookup_harbor_label` with no arguments, `{` and `}` in two pieces; `tool_calls`; the usage (208 in, 23 out) | `streaming_tools/raw_followup_uses_tool_result_without_new_tool_calls.yaml`, exchange 0 |
| `tool_call_no_arguments.recorded.sse` | `/REDACTED_PATH/Qwen3-1.7B-Q4_K_M.gguf` | a call of `ping` to `tool_choice: "required"`, `{` and `}` in two pieces; the usage (155 in, 19 out) | `streaming_tools/raw_stream_emits_required_zero_arg_tool_call.yaml` |
| `length.recorded.sse` | `/REDACTED_PATH/Qwen3-8B-Q4_K_M.gguf` | the text in 20 deltas, cut by `max_tokens: 24`: `length`; the usage (1 in beside 34 cached, 24 out) | `turn_termination_matrix/streaming_truncated_turn.yaml` |
| `tool_call_cut_mid_arguments.recorded.sse` | `/REDACTED_PATH/Qwen3-8B-Q4_K_M.gguf` | a call of `record` whose arguments stop at `{"note": "The`, cut by `max_tokens: 20`: `length`; the usage (1 in beside 164 cached, 20 out) | `truncation_matrix/streaming_tool_call_cut_mid_arguments.yaml` |
| `two_candidates.recorded.sse` | `/REDACTED_PATH/Qwen3-1.7B-Q4_K_M.gguf` | `n: 2`: two candidates (`Tidefall`, `Tideve`) in chunks that share the stream, `index` 1 before 0; each ends with its own `stop` and its own usage (1 in beside 27 cached, 8 out) | `response_shape_matrix/two_candidates_streaming.yaml` |

The suite reads `two_candidates.recorded.sse` as one text block that holds both candidates
(`TTideidevehaven`) and two usage events: the core takes the first choice of each chunk for the
reply and folds the rest into it. See "What is left open".

### Bodies written for llama.cpp (`.sse`)

Written for this repository in the shape of the recordings, every chunk of which a recording
holds taken from one.

| File | What it shows | Where what it shows comes from |
| --- | --- | --- |
| `empty.sse` | a reply that says nothing: the role, the finish chunk with `stop`, the usage with one output token, `[DONE]` | the chunks of `text.recorded.sse`; the usage and `timings` of the blocking reply rig recorded to a request that says nothing (`content_matrix/empty_answer_with_stop.yaml`) |
| `error_in_stream.sse` | the role and one delta of text, then an error object (`type: "server_error"`) and no finish chunk, no usage, no `[DONE]` | `send_error(slot, "failed to process mtmd chunk", ERROR_TYPE_SERVER)` and `format_error` of the stream (`server-context.cpp`); `format_error_response` (`server-common.cpp`) |
| `cut.sse` | `text.recorded.sse` cut in its text: no finish reason, no usage, no `[DONE]` | — |

No error in a stream is recorded. The object is the server's own for every failure
(`{"code", "message", "type"}`, wrapped in `error`), and the stream ends after it.

### Failures (`tests/errors/`)

Recorded, as they are.

| File | Status | What it holds | Source |
| --- | --- | --- | --- |
| `400-context-length.json` | 400 | `type` `exceed_context_size_error`, the message of a prompt longer than the context the model was loaded with, with `n_ctx` and `n_prompt_tokens` | `error_matrix/context_overflow_blocking.yaml` (a streamed request gets the same 400 before any chunk: `context_overflow_streaming.yaml`) |
| `400-invalid-field.json` | 400 | `type` `invalid_request_error`, a field of the wrong type | `error_matrix/malformed_request_field.yaml` |
| `400-unsupported-content-type.json` | 400 | `type` `invalid_request_error`, a content part the server does not take | `multimodal_matrix/video_part_is_refused.yaml` |
| `401-invalid-api-key.json` | 401 | `type` `authentication_error`, `Invalid API Key` | `error_matrix/model_listing_is_keyed.yaml`, recorded of `GET /v1/models`: one middleware guards every route but the public ones (`server-http.cpp`) |
| `500-json-schema-and-grammar.json` | 500 | `type` `server_error`, a `json_schema` beside a `grammar` | `structured_output_matrix/schema_and_grammar_conflict.yaml` |

"`llama-server` returns errors in the same format as OAI" (the README, "API errors"), and
`format_error_response` names the types: `invalid_request_error` (400), `authentication_error`
(401), `permission_error` (403), `not_found_error` (404), `server_error` (500),
`not_supported_error` (501), `unavailable_error` (503) and `exceed_context_size_error` (400). The
status is the `code`. The core reads them by `type` and by status, save one: an overflowed context
is an `InvalidRequest` here, not a `ContextOverflow`, for the profile's `error_codes` reads `code`,
which on this server is the status.

## What is left open

- **An overflowed context** is a 400 that only its `type` (`exceed_context_size_error`) and its
  message tell apart. pi tells it by the message ("the request exceeds the available context
  size, try increasing it"); here it is an `InvalidRequest`.
- **`n` above 1.** The candidates' deltas land in one block and the usage is emitted once per
  candidate. A request asks for it through `provider_options` alone.
- **A named `tool_choice`.** v0.4.1 reads the field as a string, and a value of another type
  becomes the default (`json_value` of `server-common.h`), so `{type: "function", function:
  {name}}` turns into `auto` without a word — "llama-server accepts only `auto`, `none` or
  `required` for tool_choice and silently treats anything else as `auto` (rig, which refuses to
  send one). v1.2.0 takes the object and forces that tool. The profile can say neither, so the
  request sends OpenAI's form.
- **The reasoning sent back.** The server reads `reasoning_content` on any assistant message and
  hands it to the chat template, which puts it back for the models whose template supports it
  and ignores it for the rest (PR #18994; `/props` says which:
  `chat_template_caps.supports_preserve_reasoning`, `false` on the recorded Qwen3 template).
  aisdk sends none; pi and vercel-ai's compatible provider send every assistant message's; rig
  sends a reasoning block back in the field it arrived in when the block is kept
  (`crates/rig-core/src/providers/openai/wire/chat.rs:370-403`), and none of its recorded
  requests to llama.cpp carries one. The profile sends the current turn's.
- **`developer`** is accepted, and mapped to `system` "for all models except for GPT-OSS"
  (`common/chat.cpp`). The profile sends `system`.
- **`max_completion_tokens`** is an alias of the server's `n_predict`, as `max_tokens` is; the
  profile sends `max_tokens`, the field of every recording.
- **Structured output beside tools** is refused since v1.2.0 ("Cannot use response_format or
  json_schema with tools."), and tools themselves need `--jinja`. `name` and `strict` of the
  OpenAI wrapper are not read.
- **`Authorization` on a server started without `--api-key`.** The source skips the validation
  ("If API key is not set, skip validation"), and rig's cassette helper says the server "accepts
  any bearer token"; the comment on rig's dialect says it "rejects a request that carries an
  `Authorization` header". The profile sends none unless a key is set, which is right on both
  readings.
- **`reasoning_effort`**: "`none`" disables reasoning; another level goes to the template and is
  refused with a 400 when the template does not list it. pi turns the field off and passes
  thinking through `chat_template_kwargs` instead.
- **Left raw**: `timings`, `system_fingerprint`, `logprobs`, `prompt_tokens_details` beside
  `cached_tokens`.
- **The other APIs** of the server are not covered by a Chat Completions profile. rig recorded
  `/v1/responses` once (`unmapped_surface/responses_api.yaml`).

## Sources

- **llama.cpp v0.4.1** (the build of the recordings), github.com/ggml-org/llama.cpp at
  `b29c606e28a01b1bc8c1351026a0fa6e616bf6c4`, and **v1.2.0** (the latest release) at
  `7b923e60af99239b876f33c192b736623ab573cf`, MIT (`LICENSE`). Read at v1.2.0, and at v0.4.1
  where the two differ (read 2026-12-17): `tools/server/README.md` ("POST `/v1/chat/completions`",
  "Timings and context usage", "Reasoning support", "API errors", "GET `/v1/models`");
  `tools/server/server-common.cpp:100-142` (`format_error_response`), `:1518-1763`
  (`oaicompat_chat_params_parse`: `--jinja`, the error objects, `response_format`, the messages,
  `parallel_tool_calls`, `reasoning_format`, `chat_template_kwargs`, `reasoning_effort`),
  `:175-187` (`random_string`), `:1956` (`format_oai_sse`); at v0.4.1 `:36-78`, `:1151-1425`,
  `:1618`;
  `tools/server/server-schema.cpp:28-33` (`stream_options.include_usage`, `cache_prompt`) and
  `:46-49` (`n_predict` with the aliases `max_completion_tokens` and `max_tokens`);
  `tools/server/server-task.cpp:1640-1648` (the error result: `n_ctx` and `n_prompt_tokens` of an
  overflow); `tools/server/server-context.cpp:4094-4103` (the two messages of an overflow),
  `:4441` and `:4648` (`failed to process mtmd chunk`), `:5420` and `:5599` (what an exception
  becomes), `:5501-5510` (`format_error` of a stream); at v0.4.1 `:3200-3211`, `:3501`,
  `:4415-4424`; `tools/server/server-http.cpp:347-392` (the key middleware); at v0.4.1 `:206-251`;
  `common/chat.cpp:340-396` (`common_chat_tool_choice_parse_oaicompat` of v1.2.0; at v0.4.1
  `:345-357`, a string alone), `:405-491` (the messages, `reasoning_content` read), `:1364-1372`
  and `:1736-1738` (`map_developer_role_to_system`; at v0.4.1 `:1004-1009`, `:1264-1265`);
  PR #18994.
- **rig@0a877e48e8fc**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `0a877e48e8fc04447d6278cdda9a819563256bcc`, MIT (`LICENSE`):
  `crates/rig-cassette/fixtures/cassettes/llamacpp/` (49 cassettes; the ten streams and the five
  failures above),
  `crates/rig-cassette/tests/providers/llamacpp/cassette_support.rs:11-21` (the server they were
  recorded against), `:87-96` and `:305-310` (no header without a key; any bearer token
  accepted), `crates/rig-cassette/src/scrub.rs:43-44` and `:2116-2119` (timestamps and paths
  scrubbed); `crates/rig-core/src/providers/llamacpp/mod.rs:3-6` (`http://localhost:8080/v1`,
  `LLAMACPP_API_BASE_URL`, `LLAMACPP_API_KEY`);
  `crates/rig-core/src/providers/openai/wire/dialects.rs:246-291` (the dialect:
  `Auth::OptionalBearer`, `verify_path: "/props"`, the routes at the server's root, the embedding
  width not read), `crates/rig-core/src/providers/openai/wire/chat.rs:464-474` (a named
  `tool_choice` refused), `crates/rig-core/src/providers/openai/options.rs:903` (`seed`),
  `:920-953` (`stop`), `:995-1002` (`cache_prompt`), `corpus/base/src/local_models.rs:59-61`.
- **pi-mono@2dfa65e2fb0c**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `2dfa65e2fb0c4d2cd251ff0acbc04b9d2d416e75`, MIT (`LICENSE`):
  `packages/coding-agent/src/extensions/llama/provider.ts:33-34` (the provider `llama.cpp`,
  `http://127.0.0.1:9931`), `:36-53` (`LLAMA_BASE_URL`), `:224-250` (`openai-completions`,
  `maxTokensField: "max_tokens"`, `supportsStore: false`, `supportsUsageInStreaming: true`,
  `supportsStrictMode: false`), `:165-207` (thinking through `chat_template_kwargs`);
  `packages/coding-agent/src/extensions/llama/client.ts:158-170` (the server's URL, `/v1` added),
  `:204` (a Bearer token when a key is set); `packages/coding-agent/docs/llama-cpp.md`;
  `packages/ai/src/utils/overflow.ts:23` and `:56` (the message of an overflow);
  `packages/ai/test/llama-cpp-classify.test.ts` (the classify API, not Chat Completions).
- **adk-rust@77ec8a2282**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`):
  `docs/feature-surface.md:116-118` (a `llama-cpp` feature that would be `adk-model/openai`).
- **vercel-ai@478ce7f153a**, **aisdk@c981edb089**, **async-openai@3b4542d885**: nothing of
  llama.cpp's.
