# LM Studio

The profile and test data of `lm-studio`. Everything about this provider lives in this directory;
see [`../README.md`](../README.md) for the layout and how the suite reads it.

**The profile is LM Studio's OpenAI-compatible Chat Completions API**, `/v1/chat/completions` on
the local server (port 1234 unless another is chosen in the app). The same server speaks OpenAI's
Responses, Completions, Embeddings and Decisions APIs, an Anthropic-compatible `/v1/messages`
(0.4.1) and its own REST API at `/api/v1/*` (0.4.0); a profile says one protocol, so none of them
is part of this directory. Of the references, aisdk has a provider of LM Studio's that wraps its
Chat Completions; vercel-ai reaches it through `@ai-sdk/openai-compatible` and, for the Responses
API, `@ai-sdk/open-responses`, whose fixtures hold LM Studio's Responses API in five files; pi
reaches it through its `openai-completions` API; adk-rust names it among the servers that need no
key; rig's local-models plugin connects to it through its llama.cpp dialect. The clone of
async-openai carries nothing of LM Studio's.

**No reply of LM Studio's Chat Completions API is recorded anywhere**, and the server is not
published as source. So every body is written to the official documentation, which shows a
complete response and the tool-call delta of a stream, and to OpenAI's chunk shape where it says
no more than that OpenAI's clients work as they are. Nothing here was seen on the wire.

## Catalog

There is no `models.toml`. `/v1/models` "returns the models visible to the server" — those the
user downloaded, "all downloaded models when Just-In-Time loading is enabled" — so there is
nothing to list, and nothing states a model's limits on this provider. `tests/cases.toml` names
`lmstudio-community/qwen2.5-7b-instruct`, the model of the Tool Use page, and
`deepseek-r1-distill-qwen-7b`, that of the changelog's entry of 0.3.9.

## Test data

### What a stream looks like

- A chunk is OpenAI's `chat.completion.chunk`: `id`, `object`, `created`, `model`,
  `system_fingerprint` (the model, as on the response of the Tool Use page) and `choices`, each
  choice with `index`, `delta`, `logprobs` (`null`) and `finish_reason`. An id is `chatcmpl-` and
  23 lower-case letters and digits (`chatcmpl-gb1t1uqzefudice8ntxd9i`,
  `chatcmpl-wwpstqqu94go4hvclqnpwn`).
- The reasoning of a model set to keep it apart (App Settings > Developer, 0.3.9) comes in
  `reasoning_content`, "following the pattern in DeepSeek's API".
- A tool call opens with `index`, `id` (digits), `type` and its `function` of `name` and
  `arguments`, the latter empty; the arguments then follow "in pieces" as they are generated
  (0.3.17), and two calls may share chunks of the stream (0.3.18, 0.3.19).
- `finish_reason` is `tool_calls` "when appropriate" (0.3.15), and OpenAI's `stop` and `length`.
- Asked with `stream_options.include_usage`, a stream ends with "prompt and completion token
  usage" (0.3.18): `prompt_tokens`, `completion_tokens`, `total_tokens`, the three fields of the
  Tool Use page's response.
- What the documentation does not show of a stream is OpenAI's shape: the first delta carries the
  role and an empty `content`; the finish reason stands on a chunk whose `delta` is `{}`; the
  usage stands on a chunk with no choice; then `data: [DONE]`.

### Bodies written for LM Studio (`.sse`)

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `text.sse` | a text answer: the role, two of text, the finish chunk with `stop`, the usage, `[DONE]` | the response of the Tool Use page (`id`, `logprobs`, `system_fingerprint`, `usage`); 0.3.18 for the usage |
| `reasoning.sse` | the reasoning in `reasoning_content`, then the text | the release post of 0.3.9 |
| `reasoning_tool_call.sse` | the reasoning, then one tool call: `tool_calls` | as the two before it |
| `tool_call.sse` | the call of the Tool Use page: the first packet, five pieces of arguments, `tool_calls` | the Tool Use page, "Streaming" |
| `tool_calls_parallel.sse` | two calls, `index` 0 and 1, whose pieces share the stream; the continuations print `id`, `type` and `function.name` as `null` | 0.3.18 and 0.3.19; the Tool Use page's print of a continuation |
| `length.sse` | the output cap consumed: `length` | OpenAI's word; `max_tokens` is in the documented parameters |
| `end.sse` | a stream that ends with `end` instead of `stop` | pi 0.58.1, #2142; the profile reads it as `end_turn` |
| `empty.sse` | a reply that says nothing: the role, the finish chunk, no delta of content | — |
| `error_in_stream.sse` | an error object after a delta of text: no finish chunk, no usage, no `[DONE]` | 0.3.18: errors of streaming endpoints "follow the correct format expected by OpenAI clients" |
| `cut.sse` | `text.sse` cut in its text | — |

The pieces of `tool_call.sse` are the five the page prints, save that its third is `:`, which
leaves two quotes open where the sentence above the pieces has them
(`get_current_weather(location="San Francisco")`): the body closes them. The page prints the
deltas as Python objects, where a field left out and a field written `null` read the same;
`tool_call.sse` leaves them out, as the page's response leaves out a `content` it has none of,
and `tool_calls_parallel.sse` writes them, so that the suite replays both.

The message of `error_in_stream.sse` is the one message of LM Studio's on record (pi's, under
Failures), which a server sends before a stream starts; the frame is written to replay the
envelope the changelog promises, and no error in a stream of LM Studio's was seen.

### Failures (`tests/errors/`)

| File | Status | What it holds | Source |
| --- | --- | --- | --- |
| `400-context-length.json` | 400 | OpenAI's error object around the message of a prompt longer than the context a model is loaded with | written: the message is the one pi's `utils/overflow.ts` files under LM Studio; the object is "the format expected by OpenAI clients" (0.3.18); the status is OpenAI's for a request it refuses |

No failure is recorded. pi's test (`test/context-overflow.test.ts`) sends a long prompt to a
running server and tells an overflow by the message alone; it states no status and no envelope.
So an overflowed context is read as `InvalidRequest`, not `ContextOverflow`: the body carries no
code a profile's `error_codes` could map. The body of a request refused for want of a token is
not documented, and none is written.

## What is left open

- **The reasoning of a gpt-oss model** comes in `reasoning` (0.3.23: "aligning with o3-mini"),
  where DeepSeek R1's comes in `reasoning_content`. A profile names one field; this one names the
  first, so a gpt-oss model's reasoning is left raw and its reply reads as text alone. vercel-ai
  reads both ("some providers serving `gpt-oss` set `reasoning`"), pi reads three.
- **`reasoning_content` depends on a setting** of the app (0.3.9). Without it the reasoning stays
  in `content`, inside `<think>` tags, and reads as a text block that carries the tags.
- **The reasoning is not sent back** ("per DeepSeek's docs, you should not pass back reasoning
  content to the model in the next request"). pi and vercel-ai send it back, in the field they
  read it in; aisdk does not.
- **`max_tokens`.** The documented list of parameters names it and not `max_completion_tokens`;
  aisdk, pi and adk-rust send the latter to an OpenAI-compatible endpoint, and vercel-ai the
  former. Whether the server honours `max_completion_tokens` is not said.
- **The usage of Chat Completions** is documented as three fields. Whether it also carries
  `prompt_tokens_details` or `completion_tokens_details` is not said, so no body here has them
  and `reasoning` counts as 0; the Responses API's does (`input_tokens_details.cached_tokens`,
  `output_tokens_details.reasoning_tokens`, in vercel-ai's recordings).
- **`end`** is not in the documentation; pi handles it since 0.58.1 (#2142, "from Ollama/LM
  Studio"). Read as `end_turn`, as pi reads it as `stop`.
- **Tool names** "are normalized (e.g., snake_case) before being provided to the model" (0.3.23):
  the name in a call may differ from the name a tool was registered under.
- **`strict`** is the string `"true"` in the Structured Output page's curl example and absent
  from its Python one; the request sends OpenAI's boolean.
- **Named by the changelog, with no shape stated**: `draft_model` and the `stats` object of a
  response (0.3.10), presets (0.3.14), `ttl` (0.3.9). They go as written, through
  `provider_options`, and `stats` is left raw, as `system_fingerprint` and `logprobs` are.
- **The other APIs** — Responses, an Anthropic-compatible `/v1/messages`, the native
  `/api/v1/*` — are not covered by a Chat Completions profile. The native one reports usage as
  `stats` (`input_tokens`, `total_output_tokens`, `reasoning_output_tokens`).

## Sources

- **LM Studio's documentation**, lmstudio.ai/docs (read 2026-12-17): `developer/openai-compat`
  (the endpoints; "the following examples assume the server port is 1234";
  `base_url="http://localhost:1234/v1"`), `developer/openai-compat/chat-completions` (the
  parameters `/v1/chat/completions` takes: `model`, `top_p`, `top_k`, `messages`, `temperature`,
  `max_tokens`, `stream`, `stop`, `presence_penalty`, `frequency_penalty`, `logit_bias`,
  `repeat_penalty`, `seed`), `developer/openai-compat/tools` (the response of a call, with its
  `id`, `logprobs`, `finish_reason`, `usage` and `system_fingerprint`; the streamed
  `ChoiceDeltaToolCall` of `get_current_weather`), `developer/openai-compat/structured-output`
  (`response_format` of `type` `json_schema`), `developer/openai-compat/models` ("returns the
  models visible to the server"), `developer/openai-compat/responses`,
  `developer/core/authentication` ("By default, LM Studio does not require authentication for API
  requests"), `developer/api-changelog` (0.3.6 to 0.4.1), `blog/lmstudio-v0.3.9` and
  `blog/lmstudio-v0.3.23` (the release posts), `developer/rest/chat` and
  `developer/rest/streaming-events` (the native API).
- **aisdk@c981edb089**: [lazy-hq/aisdk](https://github.com/lazy-hq/aisdk) at
  `c981edb089ad353a278b47c19724897d378a5024`, MIT (`LICENSE`):
  `src/providers/lmstudio/mod.rs:6-11` (`http://127.0.0.1:1234/v1`, `LMSTUDIO_API_KEY`),
  `src/providers/lmstudio/capabilities.rs:10-32` (`openai/gpt-oss-20b`, with reasoning and
  tools; `qwen/qwen3-30b-a3b-2507`; `qwen/qwen3-coder-30b`),
  `src/providers/openai_chat_completions/macros.rs:15-60` (the key defaults to an empty string),
  `src/providers/openai_chat_completions/conversions.rs:101` (`max_completion_tokens`),
  `src/providers/openai_chat_completions/language_model.rs:93` (`reasoning_content` alone). No
  test, no recording.
- **vercel-ai@478ce7f153a**: [vercel/ai](https://github.com/vercel/ai) at
  `478ce7f153a529dd656a92d732ae43407502bcef`, Apache-2.0 (`LICENSE`):
  `examples/ai-functions/src/stream-text/lmstudio/basic.ts:5-12` (`createOpenAICompatible`,
  `http://localhost:1234/v1`),
  `packages/openai-compatible/src/chat/openai-compatible-chat-language-model.ts:312`
  (`max_tokens`), `:450` and `:824` (`reasoning_content ?? reasoning`), `:1101-1103` ("some
  providers serving `gpt-oss` set `reasoning`. See #7866"),
  `packages/openai-compatible/src/chat/convert-to-openai-compatible-chat-messages.ts:310`
  (`reasoning_content` sent back);
  `packages/open-responses/src/responses/open-responses-language-model.ts:881`
  ("response.reasoning_text.delta is an LM Studio extension, not in official spec") and
  `open-responses-language-model.test.ts:34` (`https://localhost:1234/v1/responses`), whose
  fixtures `packages/open-responses/src/responses/__fixtures__/lmstudio-basic.1.{json,chunks.txt}`
  and `lmstudio-tool-call.{1.json,1.chunks.txt,2.chunks.txt}` record the Responses API. No Chat
  Completions recording.
- **pi-mono@d17e22a23e**: [badlogic/pi-mono](https://github.com/badlogic/pi-mono) at
  `d17e22a23e3ca098b6de1867731e3acdf9b5773b`, MIT (`LICENSE`): `packages/ai/README.md:98`,
  `packages/coding-agent/docs/models.md:43` and `:47` ("For Ollama, LM Studio, vLLM, SGLang, and
  other compatible servers, configure a compatible endpoint"),
  `packages/ai/src/api/openai-completions.ts:505-530` (the first non-empty of `reasoning_content`,
  `reasoning`, `reasoning_text`), `:759` (`stream_options`), `:767-771` (`max_completion_tokens`
  unless the endpoint is on a list LM Studio is not on), `:1234-1260` and `:1398-1418` (the
  reasoning sent back in the field it was read in), `:1506-1530` (`mapStopReason`: `end` is
  `stop`);
  `packages/ai/src/utils/overflow.ts:24` and `:57` (the message of an overflowed context);
  `packages/ai/test/context-overflow.test.ts:706-737` (a running server, told by the message);
  `packages/ai/CHANGELOG.md` (0.58.1, #2142).
- **adk-rust@77ec8a2282**: [zavora-ai/adk-rust](https://github.com/zavora-ai/adk-rust) at
  `77ec8a22821de38e989e16f2337ce9a817421200`, Apache-2.0 (`LICENSE`):
  `adk-model/src/openai_compatible.rs:730-731` (`max_completion_tokens`) and `:948` ("a server at
  a loopback address, such as vLLM or LM Studio on this machine"),
  `adk-model/src/openai/responses_client.rs:100-116` ("third-party providers (LM Studio, Ollama,
  vLLM) may not require OpenAI-specific authentication"), `adk-model/src/openai/config.rs:347-351`
  (`open_responses_mode`), `docs/official_docs/models/providers.md:397`.
- **rig@ce962770a99**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `ce962770a997c40baa1751136171b6477710105b`, MIT (`LICENSE`):
  `corpus/base/src/local_models.rs:59-61` ("A llama.cpp `llama-server` (or LM Studio):
  `/v1/models`, `/props` and `/v1`"), which connects to it through `rig-core`'s `llamacpp`
  dialect; `crates/rig-core/CHANGELOG.md`. No test, no recording.
- **async-openai@3b4542d885**: [64bit/async-openai](https://github.com/64bit/async-openai) at
  `3b4542d885269a0176ccad3283de35abf2a81949`, MIT (`LICENSE`): nothing of LM Studio's.
