Recorded Anthropic Messages streams. They exercise the decoder on bytes as the API, or a gateway in
front of it, sent them. Never edit a file once committed; add a new one instead.

Most files are real recordings taken from the test data of two open-source projects, data payloads
unchanged. Trailing blank lines were trimmed. The AI SDK stores only the `data:` lines of a stream,
so for those files the SSE framing was added back, with an `event:` line equal to the JSON `type` as
the API sends it. The files that were written by hand say so.

| File | Where it comes from | What it pins |
| --- | --- | --- |
| `text.sse` | Rig, recorded | text deltas, a `ping` between events, usage in both frames |
| `tool_call.sse` | Rig, recorded | a `tool_use` whose arguments arrive in fragments, the first of them empty |
| `parallel_tool_calls.sse` | Rig, recorded | text, then two tool calls without arguments |
| `thinking.sse` | Rig, recorded | a signed `thinking` block before the text; `output_tokens_details.thinking_tokens` |
| `tool_call_cut_by_max_tokens.sse` | Rig, recorded | `max_tokens` ends the reply inside a tool call: no `content_block_stop`, arguments left unfinished |
| `max_tokens.sse` | Rig, recorded | `max_tokens` after a complete text block |
| `stop_sequence.sse` | Rig, recorded | `stop_sequence` with no content block at all |
| `citations.sse` | Rig, recorded | cache reads and writes in the usage; a `citations_delta` on a text block |
| `gateway_null_usage.sse` | Rig, recorded through a Bedrock gateway | null and zero usage fields, billing fields the API does not send, a `[DONE]` line after `message_stop` |
| `server_tools.sse` | AI SDK, recorded | `mcp_tool_use` with a streamed input, then `mcp_tool_result` |
| `server_tool_whole_input.sse` | AI SDK, recorded | server tools, one of them with its whole input in `content_block_start` |
| `refusal.sse` | AI SDK, written by hand there | `refusal`, with `stop_details` |
| `fallback_block.sse` | AI SDK, written by hand there | a `fallback` block; `iterations` in the usage |
| `deferred_tool_input.sse` | AI SDK, recorded events, the first two blocks of the message left out | a `tool_use` whose whole input arrives in `content_block_start` |
| `redacted_thinking.sse` | Rig, a recorded non-streaming reply framed as a stream here | a `redacted_thinking` block |
| `cut_off.sse` | `text.sse` cut inside its second delta line | a connection that drops mid-reply |
| `error_midstream.sse` | written here, in the shape Rig's and the AI SDK's tests use | an `overloaded_error` event after partial text |
| `unknown_events.sse` | written here | an event, a block type and a delta type this version does not know; `pause_turn` |

## Sources

- Rig: `0xPlaygrounds/rig` at `a976d610eabe11d99a1004c1321550b0d8010e5b`,
  `crates/rig-cassette/fixtures/cassettes/anthropic/`. MIT License, Copyright (c) 2024, Playgrounds
  Analytics Inc.
  - `corpus_host/custom_at_start_streamed.yaml`, `streaming_tools/streaming_tools_smoke.yaml`,
    `corpus_memory/serial_two_tools.yaml`, `corpus_request_shape/thinking_streamed.yaml`,
    `malformed_tool_args_matrix/streaming_malformed_call_is_answered_with_an_error.yaml`,
    `streaming/input_tokens_agree_across_frames.yaml`,
    `raw_stream_capture_matrix/raw_exposes_stop_sequence.yaml`, `long_run_caching/document_60.yaml`
    (second exchange), `streaming/gateway_message_delta_metadata.yaml`,
    `messages_thinking/redacted_thinking_roundtrip_nonstreaming.yaml`.
- Vercel AI SDK: `vercel/ai` at `2c6308e770ace7cbce9d83e953e123571b5119ba`,
  `packages/anthropic/src/__fixtures__/`. Apache License 2.0, Copyright 2023 Vercel, Inc.
  - `anthropic-mcp.1.chunks.txt`, `anthropic-web-fetch-tool-20260209.1.chunks.txt`,
    `anthropic-refusal.chunks.txt`, `anthropic-fallback.chunks.txt`,
    `anthropic-programmatic-tool-calling.1.chunks.txt`.
