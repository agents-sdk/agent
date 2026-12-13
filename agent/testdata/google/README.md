Recorded and derived Gemini `generateContent` bodies for the replay tests in
`src/ai/protocols/google/`. Never edit a file once committed; add a new one instead.

## Recorded replies (`.sse`)

The body of a streamed reply as the API sent it: one JSON chunk per `data:` frame, with no `event:`
line and no final marker. Rig keeps the SSE text of the reply with CRLF frame separators; the payload
of every frame is kept byte for byte here and only the separators are LF. The AI SDK keeps the
`data:` payloads one per line; they are framed here the way the API sends them.

| File | Model | What it shows | Source |
| --- | --- | --- | --- |
| `text.sse` | gemini-2.5-flash | a plain answer in 9 chunks; thoughts are counted in the usage | rig@d6f4ed3 `crates/rig-cassette/fixtures/cassettes/gemini/corpus_breadth/text_delta_stop.yaml`, first exchange |
| `parallel_tool_calls.sse` | gemini-2.5-flash | two calls without arguments in one chunk, neither with an id | rig@d6f4ed3 `…/gemini/streaming_grammar/parallel_function_calls.yaml`, first exchange |
| `reasoning_then_tool_call.sse` | gemini-2.5-flash | two thought parts, then a signed call the model gave no id | rig@d6f4ed3 `…/gemini/history_survival_matrix/streaming.yaml`, first exchange |
| `tool_call_with_id.sse` | gemini-3-flash-preview | a signed call that carries the model's own id | rig@d6f4ed3 `…/gemini/stream_function_call_arguments/developer_api.yaml`, first exchange |
| `cached_usage.sse` | gemini-3.8-flash | a call, and usage with `cachedContentTokenCount` | rig@d6f4ed3 `…/gemini/auto_caching/support_chat_100_streamed.yaml`, fourth exchange |
| `code_execution.sse` | gemini-2.5-flash | thought parts, text, code the provider ran (`executableCode`, `codeExecutionResult`), `toolUsePromptTokenCount` | rig@d6f4ed3 `…/gemini/code_execution_matrix/streaming_code_execution_with_visible_thoughts.yaml`, first exchange |
| `image_usage.sse` | gemini-3-flash-preview | a signature on the last text part; the image's tokens arrive with the last usage | rig@d6f4ed3 `…/gemini/image_matrix/inline_text_streamed.yaml`, first exchange |
| `partial_args.sse` | gemini-3.1-pro-preview | two calls in a row whose arguments stream as `partialArgs` | vercel-ai@2c6308e `packages/google/src/__fixtures__/google-stream-tool-call-arguments.chunks.txt` |
| `partial_args_no_args.sse` | gemini-3-flash-preview | a thought, a call without arguments, three streamed calls | vercel-ai@2c6308e `…/__fixtures__/google-stream-no-args-tool-call.chunks.txt` |
| `partial_args_array.sse` | gemini-3-flash-preview | streamed arguments with an array of objects and numbers, and no empty part that ends the call | vercel-ai@2c6308e `…/__fixtures__/google-stream-tool-call-array-arguments-missing-terminal-function-call.chunks.txt` |
| `max_tokens.sse` | gemini-3.8-flash | `finishReason: MAX_TOKENS` | rig@d6f4ed3 `…/gemini/auto_caching/subagents_shared_prefix.yaml`, exchange 110 |

- **rig@d6f4ed3**: [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig) at
  `d6f4ed30f6dbf949d9135db33eb2d0dc586f1d94`, MIT (`LICENSE`).
- **vercel-ai@2c6308e**: [vercel/ai](https://github.com/vercel/ai) at
  `2c6308e770ace7cbce9d83e953e123571b5119ba`, Apache-2.0 (`LICENSE`).

`max_tokens.sse` is the body of a unary reply, which Rig recorded as one JSON object: the same
object as the last chunk of a stream, so it is framed as one `data:` frame.

## Derived replies (`.sse`)

No reference project carries a recording of these. Each keeps frames of a recorded reply above and
changes only what the case needs, so response ids, model versions and usage are the recorded ones.

| File | What it shows | Built from |
| --- | --- | --- |
| `error_midstream.sse` | a rate-limit error object arriving inside a stream, after two text chunks | the first two frames of `text.sse`; the error is the recorded body of vercel-ai@2c6308e `packages/google/src/__fixtures__/google-429-retry-info.json` |
| `blocked_prompt.sse` | `promptFeedback.blockReason`: the prompt was blocked before anything ran | `text.sse`, first frame with `candidates` replaced |
| `safety_finish.sse` | `finishReason: SAFETY` | `text.sse`, last frame without its text and with the reason replaced |
| `empty.sse` | `finishReason: STOP` with no part at all | `text.sse`, last frame without its part |
| `malformed_function_call.sse` | `finishReason: MALFORMED_FUNCTION_CALL` after a call | `tool_call_with_id.sse`, last frame with the reason replaced |

## Recorded requests (`.json`)

Request bodies Rig sent, for the tests that compare what this module builds. The recorded bodies are
kept as they are, with their keys sorted; the tests name the fields this module deliberately sends
differently (all rig@d6f4ed3, MIT).

| File | What it shows | Source |
| --- | --- | --- |
| `recorded_request_tool_round_trip.json` | a thought and a call without id sent back, then its result | `…/gemini/history_survival_matrix/streaming.yaml`, second exchange |
| `recorded_request_failed_result.json` | a call with its id, and a failed result (`response.error`) | `…/gemini/corpus_faults/tool_error_streamed.yaml`, second exchange |
| `recorded_request_image_result.json` | three parallel calls, and a result with an image in `parts` | `…/gemini/history_survival_matrix/unary_image_tool_result.yaml`, second exchange |
| `recorded_request_multimodal.json` | an inline image beside the text | `…/gemini/image_matrix/inline_text_streamed.yaml`, first exchange |
| `recorded_request_cross_provider.json` | a call id from another provider, and two `user` contents in a row | `…/gemini/adversarial/three_provider_round_trip.yaml`, first exchange |
| `recorded_request_structured_output.json` | `responseMimeType` with `responseJsonSchema` | `…/gemini/generate_behaviors/structured_output_nested_arrays_and_optional_fields.yaml`, first exchange |
| `recorded_request_cached_content.json` | `cachedContent` beside the conversation | `…/gemini/auto_caching/lifecycle.yaml`, exchange 33 |

## Recorded error bodies (`.json`)

| File | What it shows | Source (rig@d6f4ed3, MIT) |
| --- | --- | --- |
| `error_not_found.json` | 404 `NOT_FOUND`: a model that does not exist | `…/gemini/error_envelope/nonexistent_model_streaming_error_preserves_status_and_body.yaml`, first exchange |
| `error_api_key.json` | 400 `INVALID_ARGUMENT` with an `ErrorInfo` detail, `API_KEY_INVALID` | `…/gemini/models/list_models_rejected_key_reports_api_error_with_context.yaml`, first exchange |
