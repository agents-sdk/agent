# Groq

The profile, catalog entries and test data of `groq`. Everything about this provider lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.


## Catalog sources

Where the facts in `models.toml` come from.

| Entries | What they say | Source |
| --- | --- | --- |
| `openai/gpt-oss-120b`, `openai/gpt-oss-20b`, `openai/gpt-oss-safeguard-20b`, `qwen/qwen3.8-27b`, `allam-2-7b` | Groq's chat models as its model list names them: context windows of 4,096 to 131,072 tokens and output limits of 4,096 to 65,536; the three GPT-OSS models and Qwen reason, and Qwen alone takes images | the model list of Groq as rig recorded it (`crates/rig-cassette/fixtures/cassettes/groq/models/list_models_smoke.yaml`, 2026-12-13: `context_window`, `max_completion_tokens`, `supported_features`, `input_modalities`); vercel-ai@a3cec8f `packages/groq/src/groq-model-catalog.ts` (`languageModelDefinitions`: `reasoning`, `image`); aisdk@8888edb `src/providers/groq/capabilities.rs` |

aisdk's capabilities say of `openai/gpt-oss-120b`, `openai/gpt-oss-20b`, `openai/gpt-oss-safeguard-20b`
and `qwen/qwen3.8-27b` what the model list says, except that it gives Qwen a structured output,
which the list does not (`json_mode`, and not `structured_outputs`): the list is the recording, so
that is what is followed. The AI SDK's catalog names `openai/gpt-oss-120b` and `openai/gpt-oss-20b`
and says the same of them. The list states no aliases, so none are entered.

The references name models the recorded list does not have: `llama-3.3-70b-versatile` — which
adk-rust@77ec8a2 dates (`adk-model/src/groq/config.rs`: removed from the free and developer tiers on
2026-08-16), `llama-3.1-8b-instant`, `gemma2-9b-it`, `meta-llama/llama-4-maverick-17b-128e-instruct`,
`meta-llama/llama-4-scout-17b-16e-instruct`, `moonshotai/kimi-k2-instruct-0905`, `qwen/qwen3-32b`,
`qwen/qwen3.6-27b`, `compound-beta` and `compound-beta-mini`. They are not entered: whether they are
gone or withheld from the tier of the key that made the recording is not said, and no context window
is stated for them anywhere. A model that is not entered still runs through the profile.

## Test data

### Bodies recorded of Groq (`*.recorded.sse`)

rig carries recordings of the real endpoint in 21 cassettes
(`crates/rig-cassette/fixtures/cassettes/groq/`, 55 exchanges, MIT), and the AI SDK carries recorded
chunks in `packages/groq/src/__fixtures__/`, one JSON value a line. The bodies here are copied as
they are — from rig with its `data:` lines, and from the AI SDK with a `data:` line per chunk and
`[DONE]` added. What they show, once and for all: every streamed request of rig asks for the usage
(`stream_options.include_usage`) and gets it twice — in the chunk that carries the finish reason,
beside `x_groq`, and in a last chunk with no choice and `service_tier` — while the AI SDK's
recording, which asks for nothing, gets it once; a tool call arrives whole in one delta, with its
`index`, and two calls in two chunks; the reasoning comes in `reasoning` with `channel: "analysis"`,
whether `reasoning_format: "parsed"` was sent, as in nine of rig's requests, or not, as in the one
streamed request of a GPT-OSS model that sends none; `created` is `0` in rig's recordings. The
replay tests that read them are in the provider suite (`src/ai/providers/suite_tests.rs`).

| File | Model | What it holds | Source |
| --- | --- | --- | --- |
| `text.recorded.sse` | `qwen/qwen3.8-27b` | text in 15 deltas (`alpha,beta,…`); `finish_reason: "stop"` and the usage (51 in, 16 out) in that chunk and in the last one | rig@0cc4c1af `agent_tool_sessions/low_latency_streaming_text_surfaces_final_usage.yaml` |
| `reasoning.recorded.sse` | `openai/gpt-oss-120b` | the reasoning in 33 deltas with `channel: "analysis"`, then the text in 3 (`stream identity probe`), to a request that sent no `reasoning_format`; `finish_reason: "stop"` and the usage (78 in, 46 out, 34 of them reasoning) | rig@0cc4c1af `response_identity_edge/streaming_terminal_carries_identity.yaml` |
| `reasoning_then_tool_call.recorded.sse` | `openai/gpt-oss-20b` | the reasoning in 12 deltas, then a call of `verify_code` whole in one delta; `finish_reason: "tool_calls"` and the usage (531 in, 36 out, 13 of them reasoning) | rig@0cc4c1af `history_survival_matrix/streaming.yaml`, the fifth exchange |
| `tool_call.recorded.sse` | `qwen/qwen3.8-27b` | a call of `inspect_manifest` whose arguments are a nested JSON value, whole in one delta; `finish_reason: "tool_calls"` and the usage (448 in, 104 out) | rig@0cc4c1af `agent_tool_sessions/raw_stream_complex_tool_call_deltas_have_object_arguments.yaml` |
| `tool_call_escapes.recorded.sse` | `qwen/qwen3.8-27b` | a call of `join_labels` whose arguments carry quotes and a backslash; the usage (1087 in, 55 out) | rig@0cc4c1af `agent_tool_sessions/sequential_complex_tool_calls_streaming.yaml`, the third exchange |
| `tool_calls_parallel.recorded.sse` | `qwen/qwen3.8-27b` | two calls (`lookup_harbor_label`, `lookup_orchard_label`) with no arguments, in two chunks told apart by `index` 0 and 1; the usage (410 in, 36 out) | rig@0cc4c1af `agent_tool_sessions/parallel_tool_calls_single_turn_streaming.yaml`, the first exchange |
| `tool_call_empty_arguments.recorded.sse` | `llama-3.3-70b-versatile` | a call of `weather` with `arguments: "{}"`, no reasoning and no `stream_options` asked; `finish_reason: "tool_calls"` with the usage (210 in, 15 out) once, and no last chunk | vercel-ai@a3cec8f `packages/groq/src/__fixtures__/groq-tool-call.chunks.txt` |


### Bodies written for Groq (`.sse`)

Written for this repository in the shape of the recordings above, every value taken from a
recording. The replay tests that read them are in the provider suite
(`src/ai/providers/suite_tests.rs`).

| File | What it shows | Where what it shows is stated |
| --- | --- | --- |
| `length.sse` | a reply cut by the output limit (`max_tokens: 16`) while it reasons: the reasoning in 3 deltas, no text, `finish_reason: "length"` and the usage (78 in, 16 out, 14 of them reasoning) | the reply that rig recorded to that request, which was not streamed (`raw_completion_parity_matrix/plain_raw_completion_lacks_request_id.yaml`): its reasoning, its finish reason and its usage |
| `cache_usage.sse` | 1,792 of the 1,866 prompt tokens read from the cache (`prompt_tokens_details.cached_tokens`); 13 of the 25 output tokens spent reasoning | the third reply of rig's `prompt_caching/blocking_probe.yaml`, which was not streamed: its reasoning, its text and its usage |
| `empty.sse` | a reply that says nothing | the first chunk, the chunk that says `stop` and the last chunk of `text.recorded.sse` |
| `cut.sse` | a stream cut in the reasoning: no finish reason, no `[DONE]`; a reasoning without `channel`, as the AI SDK's older recording has it | the first 40 chunks of vercel-ai@a3cec8f `packages/groq/src/__fixtures__/groq-reasoning.chunks.txt` (`qwen/qwen3-32b`), framed as the file above |
| `error_in_stream.sse` | an error chunk once the stream began (`type: "rate_limit_error"`), then `[DONE]` | vercel-ai@a3cec8f `packages/groq/src/groq-chat-language-model.test.ts`, `should handle error stream parts` |

The failure is a file: `tests/errors/401-invalid-api-key.json` is the body rig recorded for a key
that is not one (`response_identity_edge/auth_rejection_classifies_with_contract.yaml`), which the
chat core reads by its code (`invalid_api_key`) and by its status. No other failure is recorded.

- **rig@0cc4c1af**: [rig](https://github.com/0xPlaygrounds/rig) at
  `0cc4c1af47ab87582dab2f4364a54aa615db1fb9`, MIT (`LICENSE`, Copyright (c) 2024, Playgrounds
  Analytics Inc.).
- **vercel-ai@a3cec8f**: [vercel/ai](https://github.com/vercel/ai) at
  `a3cec8f379e8f74ef80a609957276250027aad11`, Apache-2.0 (`LICENSE`), for the Groq files.
