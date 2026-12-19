Recorded and written Cohere Chat v2 bodies for the replay tests in `src/ai/protocols/cohere/`. Never
edit a file once committed; add a new one instead.

The native chat API (`POST /v2/chat`) answers a streaming request with server-sent events, each named
by the `type` its data carries (`event: content-delta`, `data: {"type": "content-delta", …}`), and
closes the body with `data: [DONE]`. Two references speak it, and both recorded it: the AI SDK
(`packages/cohere`), rig (`crates/rig-core/src/providers/cohere`, the `native_completion` wire).
Neither recorded a failed HTTP response of it, nor a reply that ends in an error.

## Recorded replies

| File | What it holds | Source |
| --- | --- | --- |
| `text.recorded.sse` | "The capital of France is Paris.", 7 text deltas; a usage of 507 input tokens of which 448 read from the cache, 10 output tokens | vercel-ai@94bffe07 `packages/cohere/src/__fixtures__/cohere-text.chunks.txt` |
| `tool-call.recorded.sse` | a plan of 27 deltas, then two calls (`weather`, `cityAttractions`) whose arguments stream in fragments; ends `TOOL_CALL` | … `cohere-tool-call.chunks.txt` |
| `empty-tool-call.recorded.sse` | a plan, then a call (`currentTime`) whose start is followed at once by its end: no arguments at all; ends `TOOL_CALL` | … `cohere-empty-tool-call.chunks.txt` |
| `reasoning.recorded.sse` | a thinking part of 36 deltas, then a text part; ends `COMPLETE` | … `cohere-reasoning.chunks.txt` |
| `citations.recorded.sse` | a text part with one citation of a document (`zephyria.txt`) stated in the middle of it | … `cohere-citations.chunks.txt` |
| `logprobs.recorded.sse` | a text with the log probabilities of each delta; ends `MAX_TOKENS` | … `cohere-logprobs.chunks.txt` |
| `logprobs-reasoning.recorded.sse` | thinking and text, both with log probabilities | … `cohere-logprobs-reasoning.chunks.txt` |
| `plan-and-call.recorded.sse` | a plan of 12 deltas, a call (`subtract`) whose arguments stream in 12 fragments; a usage of 1,518 input tokens of which 112 cached, 56 output; ends `TOOL_CALL`. The body as the wire carried it, `event:` lines and the final sentinel included | rig@6099c374c9 `crates/rig-cassette/fixtures/cassettes/cohere/native/a_streamed_tool_plan_and_call_replay_natively.yaml`, first reply |
| `documents-citations.recorded.sse` | a text part grounded in two documents, with two citations stated inside it (index 0 and 1); ends `COMPLETE`. As the wire carried it | rig@6099c374c9 `…/native/documents_ground_a_streamed_answer_with_citations.yaml` |

The AI SDK keeps its recordings as one JSON event per line, without the server-sent-event envelope.
Each file frames every event as the wire frames it — the `event:` line with the event's `type`, the
`data:` line with the JSON as recorded, a blank line — and closes with `data: [DONE]`, as rig's two
recordings show the API does. The JSON is unchanged. The AI SDK's tests do not say when the replies
were captured.

## Written replies (`.sse`)

No reference recorded the cases below. Each file holds the events of a test of a reference — or of
what one reference's reader tolerates — framed as the recorded replies are.

| File | What it shows | The test its events are |
| --- | --- | --- |
| `null-args.sse` | a call whose streamed arguments are the string `null`, for a tool that takes no arguments | vercel-ai "should handle string \"null\" tool call arguments" |
| `citations-list.sse` | one `citation-start` that carries a list: the same citation twice, a citation without its optional fields, and one that cites a tool's output alone; then a `citation-start` with no citation | vercel-ai "should stream a source for each citation in a citation-start event", "should tolerate citations without optional fields", "should skip tool-only citations", "should tolerate a citation-start event without citations" |
| `error.sse` | the reply ends `ERROR` and says why (`overloaded`) | rig `streaming/tests.rs`, "finish_reasons_map_to_rig_endings" |
| `unknown.sse` | a `debug` event; a delta carrying the other field than its part holds; a `tool-plan-delta` with nothing; an event and a content part of kinds this version does not know; ends `TIMEOUT` | rig "unknown_and_empty_events_are_skipped"; the finish reason is the API's |
| `bare-terminal.sse` | `message-end` with neither a finish reason nor a usage, after a part that was never closed | — |
| `late-plan.sse` | a plan, a call, then a fragment of plan after the call began | rig `streaming.rs`: "A late fragment must reach the writer, not reopen the plan" |
| `counts-as-strings.sse` | a usage whose counts are digits in strings | rig's reader, `crates/rig-core/src/json_utils.rs`: `Lenient::u64` reads a count "from a number or a numeric string". The AI SDK's schema takes numbers only; no test of either shows it |
| `cut.sse` | `text.recorded.sse` without its last event: what a connection that drops keeps | — |

- **vercel-ai@94bffe07b2**: [vercel/ai](https://github.com/vercel/ai) at
  `94bffe07b2a3de442ad262d1e245940f1172fe86`, Apache-2.0 (`LICENSE`, Copyright 2023 Vercel, Inc.), for
  the seven recorded files and for the events of the written ones.
- **rig@6099c374c9**: [rig](https://github.com/0xPlaygrounds/rig) at
  `6099c374c942af3f72ad711f61d23c5941f2dc5d`, MIT (`LICENSE`, Copyright (c) 2024, Playgrounds
  Analytics Inc.), for the two recorded files and for the events of the written ones.
