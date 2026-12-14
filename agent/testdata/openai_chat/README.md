Hand-written response bodies in the shape of OpenAI Chat Completions streams. They exercise the decoder
until real recordings (cassettes, recorded against the live APIs with keys redacted) replace or
supplement them. Never edit a file once committed; add a new one instead.

## Recorded replies (`.recorded.sse`)

The body of a streamed reply, as the service sent it: one JSON chunk per `data:` frame. The AI SDK
keeps a recording one JSON chunk per line; each line is framed here as the `data:` event the API
sends, and the JSON of every event is byte-identical to its line.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `deepseek_reasoning.recorded.sse` | `deepseek-v4-pro` (DeepSeek, as Azure served it) | a reply with reasoning in `reasoning_content` over 445 chunks and text over 337; `tool_calls: null` in every delta; `finish_reason: "stop"`; a last chunk with no choices and the usage (19 in, 1720 out, `reasoning_tokens: 0`) | vercel-ai@2c6308e `packages/azure/src/__fixtures__/azure-deepseek-reasoning.1.chunks.txt` |

- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

The replay test that reads it is in `src/ai/profiles.rs`: the stream goes through the chat core with
the quirks of the profile compiled in from `agent/providers/deepseek.toml`.
