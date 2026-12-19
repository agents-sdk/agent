Recorded and written Perplexity Agent API bodies for the replay tests in
`src/ai/protocols/perplexity/`. Never edit a file once committed; add a new one instead.

Perplexity's OpenAI-compatible chat endpoint is not here. Rig keeps eight recordings of it
(`crates/rig-cassette/fixtures/cassettes/perplexity/`) beside the note that its Sonar Chat API was
retired on 2026-09-27 (`crates/rig-core/src/providers/perplexity/extension.rs`), and the AI SDK
moved its provider to the Agent API (its changelog: "BREAKING: Migrate language generation from the
Sonar Chat Completions API to the Agent API"). The Agent API is the wire this protocol speaks, and
the AI SDK is the one reference that speaks it.

## Recorded replies

| File | What it holds | Source |
| --- | --- | --- |
| `agent-web-search.recorded.sse` | the `fast` preset with a `web_search` tool and a 1024-token output limit, 43 events: `response.created` and `response.in_progress`; the trace of the native `search_web` call (a `function_call` item the final output does not list); two reasoning events with their thoughts ("Searching the web...", "Found 10 results"); a `search_results` item of ten results; a message whose text cites `[7]`, in 33 deltas; `response.completed` with the model the preset routed to (`openai/gpt-6-luna`), a usage of 3,007 input tokens of which 3,004 read from the cache, 37 output tokens, and a cost of 0.00105 USD | vercel-ai@79d95b10 `packages/perplexity/src/__fixtures__/agent-web-search.chunks.txt` |
| `agent-web-search.recorded.json` | the same prompt without `stream`, as a second call answered it: the response object with its `search_results` and `message` items, its usage and its cost | vercel-ai@79d95b10 `packages/perplexity/src/__fixtures__/agent-web-search.json` |

The AI SDK recorded the stream as one raw JSON event per line, without the SSE envelope and without
a final sentinel. The file frames each event as the AI SDK's test helper frames it — `data:` and the
JSON, a blank line, then `data: [DONE]` — and changes nothing else; the JSON is unchanged. The
fixture's own README (`…/__fixtures__/README.md`) says it was captured from the live API on
2026-09-25, on an account with zero data retention, and that authentication headers are not
recorded.

## Written replies (`.sse`)

No reference recorded anything but the one reply above. Each file holds the events of one test of
the AI SDK (`packages/perplexity/src/perplexity-language-model.test.ts`, the test named), framed as
the recorded reply is.

| File | What it shows | The test its events are |
| --- | --- | --- |
| `tool_call.sse` | a call arrives whole in its item (`response.output_item.done`), and the reply ends `requires_action` | "streams function calls from output items" |
| `tool_calls.sse` | two calls in one reply, each whole in its item and told again by the terminal response; the reply ends `requires_action` | the call of "streams function calls from output items", twice |
| `reasoning.sse` | the six `response.reasoning.*` events, each with its thought | "streams Agent API reasoning thoughts" |
| `max_tokens.sse` | `response.incomplete` with `incomplete_details.reason: max_output_tokens`; no delta came, the text is the response's own | "handles incomplete terminal events and preserves usage" |
| `content_filter.sse` | the same with `reason: content_filter` | — |
| `failed.sse` | `response.failed` with a `server_error` | "emits stream failures as errors" |
| `bare_terminal.sse` | `response.completed` with no response object | "preserves an explicit %s event without response details" |
| `empty.sse` | a completed response with no output item and no usage | `createResponse({ output: [], usage: undefined })` of the tests |
| `missing_text.sse` | a part's `done` event and item carry text no delta delivered; two text parts in one message | "appends only missing text and does not repeat completed content parts" |
| `unknown.sse` | a native tool trace of a kind this version does not know (`finance_results`), a `search_web` trace that leaves no tool call, and an event of a kind this version does not know | "accepts native tool results without treating them as web search results"; the trace is the recorded reply's |
| `cut.sse` | the recorded reply up to its first text delta: what a connection that drops keeps | "handles a truncated stream" |

- **vercel-ai@79d95b10**: [vercel/ai](https://github.com/vercel/ai) at
  `79d95b1053bb2bead60a96c13a6d04ad849f217d`, Apache-2.0 (`LICENSE`, Copyright 2023 Vercel, Inc.),
  for the two recorded files and for the events of the written ones.
