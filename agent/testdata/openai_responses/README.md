Recorded and derived OpenAI Responses API bodies for the replay tests in
`src/ai/protocols/openai_responses/`. Never edit a file once committed; add a new one instead.

## Recorded replies (`.sse`)

The raw body of a reply, as the project that recorded it keeps it. Rig stores the SSE text of the
reply as the API sent it, with the JSON keys sorted and `created_at` set to `0`; the trailing blank
lines of its YAML block are not kept. The AI SDK keeps the `data:` payloads one per line; they are
framed here as the AI SDK's test helper frames them, without `event:` lines and with a final
`data: [DONE]`.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `text.sse` | gpt-4o-2024-08-06 | a plain answer, 88 text deltas | rig@30b401f `crates/rig-cassette/fixtures/cassettes/openai/streaming/streaming_smoke.yaml`, first exchange |
| `tool_call.sse` | gpt-4o-2024-08-06 | one function call, arguments in 9 deltas | rig@30b401f `…/openai/streaming_tools/streaming_tools_smoke.yaml`, first exchange |
| `parallel_tool_calls.sse` | gpt-5.6-sol | two function calls in one reply | rig@30b401f `…/openai/streaming_grammar/parallel_tool_calls.yaml`, first exchange |
| `tool_call_cut_by_max_tokens.sse` | gpt-5.6-sol | the token limit hits inside a tool call's arguments | rig@30b401f `…/openai/streaming_grammar/incomplete_mid_tool_call.yaml`, first exchange |
| `max_tokens.sse` | gpt-5.6-sol | the token limit hits inside a reasoning item: nothing else is output | rig@30b401f `…/openai/streaming_grammar/incomplete_max_output_tokens.yaml`, first exchange |
| `reasoning_summary.sse` | gpt-5.6-sol | a reasoning summary, then the answer | rig@30b401f `…/openai/reasoning_delta_hook/streaming.yaml`, first exchange |
| `refusal.sse` | gpt-4o-2024-08-06 | a refusal, streamed as refusal deltas | rig@30b401f `…/openai/refusal_matrix/responses_agent_streaming_refusal_surfaces.yaml`, first exchange |
| `web_search_and_citations.sse` | gpt-5.4-mini-2025-03-17 | two reasoning items, a provider-run web search, a URL citation | rig@30b401f `…/openai/web_search_citations/streamed_and_unary.yaml`, first exchange |
| `cached_usage.sse` | gpt-6-sol | usage with cache reads and cache writes, `store: false` | rig@30b401f `…/openai/long_run_caching/document_60_responses.yaml`, second exchange |
| `reasoning_then_tool_call.sse` | gpt-5.3-codex | reasoning, a commentary message, a function call | rig@30b401f `…/openai/stateless_replay_matrix/commentary_before_a_tool_call_replays_with_its_phase.yaml`, first exchange |
| `error_event.sse` | gpt-5-nano-2025-08-07 | an `error` event, then `response.failed` (`insufficient_quota`) | vercel-ai@2c6308e `packages/openai/src/responses/__fixtures__/openai-error.1.chunks.txt` |
| `custom_tool_call.sse` | gpt-5.2-codex | a custom tool call and the events of its input | vercel-ai@2c6308e `…/__fixtures__/openai-custom-tool.1.chunks.txt` |
| `id_rotation.sse` | gpt-5.3-codex | GitHub Copilot's endpoint: every event names the same output item by a different id, so only `output_index` says which block a delta belongs to | vercel-ai@2c6308e `…/__fixtures__/github-copilot-id-rotation.1.chunks.txt` |

- **rig@30b401f**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `30b401fa0f5295d16c9d3dbc9942c975ea555beb`, MIT (`LICENSE`).
- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

## Derived replies (`.sse`)

No reference project carries a recording of these. Each keeps the frames of a recorded reply above
and changes only what the case needs, so framing, response object and sequence numbers are the
recorded ones.

| File | What it shows | Built from |
| --- | --- | --- |
| `content_filter.sse` | the API stops a refusal itself: `response.incomplete` with `incomplete_details.reason: content_filter` | `refusal.sse`, last event replaced |
| `empty.sse` | `response.completed` with no output item | `max_tokens.sse`, first two events kept |
| `error_midstream.sse` | an `error` event after two text deltas, in the documented shape (fields at the top level) | `cached_usage.sse`, first six events kept |
| `reasoning_text.sse` | reasoning as `response.reasoning_text.delta`, completed with `content` instead of `summary`, as a compatible endpoint returns it | `max_tokens.sse`, first three events kept |

## Recorded requests (`.json`)

Request bodies Rig sent, for the tests that compare what this module builds. The recorded bodies
are kept as they are; the tests name the fields this module deliberately sends differently.

| File | What it shows | Source (all rig@30b401f, MIT) |
| --- | --- | --- |
| `recorded_request_tool_call.json` | a prompt, one tool, `tool_choice: required` | `…/openai/streaming_grammar/incomplete_mid_tool_call.yaml`, first exchange |
| `recorded_request_cross_provider.json` | a conversation captured from another provider: an Anthropic tool call id and its result | `…/openai/adversarial/three_provider_round_trip.yaml`, first exchange |
| `recorded_request_reasoning_and_image.json` | a reasoning item replayed, and a tool result with an image | `…/openai/history_survival_matrix/responses_unary_image_tool_result.yaml`, second exchange |
| `recorded_request_mid_conversation_system.json` | a system message between the other input items | `…/openai/responses_behaviors/system_messages_as_input_items_mid_conversation.yaml`, first exchange |
