Recorded Bedrock Converse bodies for the replay tests in `src/ai/protocols/bedrock/`. Never edit a
file once committed; add a new one instead.

## Recorded streams (`.bin`)

The body of a streamed reply, as the API sent it: an AWS event stream of binary frames. Rig keeps
these base64-encoded in its cassettes; the base64 is decoded here and nothing else is changed. Every
model is `amazon.nova-lite-v1:0` and every request went to `/model/{id}/converse-stream`. All of
them come from rig@bb47539, MIT (`LICENSE`): [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig)
at `bb47539f91fc032c06b7ef05dbb34021d68b129a`.

| File | What it shows | Source |
| --- | --- | --- |
| `text.bin` | a two-line answer in 4 text deltas, 2 of them empty | `crates/rig-cassette/fixtures/cassettes/bedrock/raw_streaming/raw_stream_text_response_smoke.yaml` |
| `thinking_then_tool_call.bin` | a text block that opens with `<thinking>`, then a call of `subtract` whose arguments arrive in one piece | `crates/rig-cassette/fixtures/cassettes/bedrock/streaming/streaming_tools_smoke.yaml`, first exchange |
| `text_after_tool_result.bin` | the answer once the tool's result went back | the same file, second exchange |
| `tool_call_no_args.bin` | a call of `ping` whose arguments are `{}` | `crates/rig-cassette/fixtures/cassettes/bedrock/raw_streaming/raw_stream_emits_required_zero_arg_tool_call.yaml` |
| `tool_call_chosen.bin` | the call the tool choice asked for: `add` | `crates/rig-cassette/fixtures/cassettes/bedrock/tool_choice/specific_add_raw_streaming.yaml` |

The recorder replaced the ids of the tool calls with `tooluse_REDACTED_1`.

## Recorded events (`.jsonl`)

The AI SDK keeps the events of a recorded stream decoded, one JSON line each, with the event's type
as the only key. The files are copied as they are; the tests put their events back into frames, the
way the wire carries them. Both come from vercel-ai@2c6308e, Apache-2.0 (`LICENSE`):
[vercel/ai](https://github.com/vercel/ai) at `2c6308e770ace7cbce9d83e953e123571b5119ba`.

| File | What it shows | Source |
| --- | --- | --- |
| `reasoning_with_signature.jsonl` | reasoning in 11 text deltas, its signature in one piece after them, then the answer | `packages/amazon-bedrock/src/__fixtures__/amazon-bedrock-reasoning.chunks.txt` |
| `text_sdk.jsonl` | a plain answer in 13 text deltas | `packages/amazon-bedrock/src/__fixtures__/amazon-bedrock-text.chunks.txt` |

## Recorded requests and replies (`.json`)

Bodies as they were, for the tests that rebuild them.

| File | What it shows | Source (all rig@bb47539, MIT) |
| --- | --- | --- |
| `recorded_request_<stream>.json` | the request that was answered with `<stream>.bin` | the cassette of the stream |
| `cached_usage.json` | the reply to a request that does not stream: a prompt read from the cache in full, stated under both spellings of the cache counts | `crates/rig-cassette/fixtures/cassettes/bedrock/agent/prompt_caching_completion_smoke.yaml` |
| `error_validation.json` | a 400 whose `x-amzn-errortype` is `ValidationException:http://internal.amazon.com/coral/com.amazon.bedrock/` | `crates/rig-cassette/fixtures/cassettes/bedrock/model_ids/bare_profile_only_model_id_is_rejected.yaml` |
| `error_not_found.json` | a 404 whose `x-amzn-errortype` is `ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock/` | `crates/rig-cassette/fixtures/cassettes/bedrock/model_ids/retired_model_id_preserves_provider_error.yaml` |

## What no reference project records

A failure inside a stream, encrypted reasoning, a citation, an empty reply and every stop reason
but `end_turn` and `tool_use` appear in no recording of the six repositories. The cases for them are
written in the tests, in the shapes the reference projects read.
