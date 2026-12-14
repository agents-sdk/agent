Recorded Vertex AI bodies for the replay tests in `src/ai/protocols/google_vertex/`. Never edit a
file once committed; add a new one instead.

## Recorded replies (`.sse`)

The body of a streamed reply, as the service sent it: one JSON chunk per `data:` frame, with no
`event:` line and no final marker. The AI SDK keeps the `data:` payloads of a recording one per
line; they are framed here the way the API sends them, and nothing else is changed.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `vertex_partial_args_nested.sse` | `gemini-3.1-pro-preview` | one call of `cookRecipe` whose arguments stream as `partialArgs` over 74 chunks: nested objects, arrays of objects, strings in two pieces; a thought signature on the call's first part; empty `functionCall` parts that only say more is coming; `usageMetadata` on every chunk, the counts on the last one, with `thoughtsTokenCount` and `trafficType` | vercel-ai@2c6308e `packages/google/src/__fixtures__/google-vertex-stream-tool-call-arguments-nested.1.chunks.txt` |

- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

## What no reference project records

- **Claude on Vertex AI.** No reference project records a reply of `:streamRawPredict`; the AI SDK's
  and Rig's tests feed it events written by hand. The replay tests for Claude read the Messages
  core's recordings (`../anthropic/`), because the stream is the Messages API's, and check that the
  hosted variant decodes each of them as the core does.
- **Gemini on Vertex AI** beyond the one reply above. The tests read the Gemini core's recordings
  (`../google/`) the same way: both APIs send the same chunks, and what differs is where the request
  goes.
- **A failed request**, and a reply that stops on the safety filter or runs out of tokens, on
  either model.
