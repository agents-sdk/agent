# GitHub Copilot

The profile, catalog entries and test data of `github-copilot`: OpenAI's Chat Completions as GitHub's
Copilot API serves it — `POST https://api.githubcopilot.com/chat/completions` — to a Copilot
subscription, through the `openai-chat` protocol. Everything about this profile lives in this
directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

A subscription pays for it, and the route knows who is calling: a session token in
`GITHUB_COPILOT_API_KEY`, sent as a bearer, and an envelope of headers that say which editor calls
and who initiated the request. Both are the profile's: nothing of it is code. The `codex` models are
served on `/responses` only and are not this profile's (see [Open questions](#open-questions)).

## The wire, and who speaks it

- **Rig** speaks it in its `copilot` provider, a dialect of its OpenAI one
  (`crates/rig-core/src/providers/copilot/{mod.rs,wire.rs,auth/mod.rs}`): the base URL
  `https://api.githubcopilot.com`, or the endpoint the session token names in its `proxy-ep` field;
  the session token of `GITHUB_COPILOT_API_KEY`; on every request `Authorization: Bearer`,
  `Copilot-Integration-Id: vscode-chat`, `Editor-Version: vscode/1.107.0`, `Editor-Plugin-Version:
  copilot-chat/0.35.0`, `User-Agent: GitHubCopilotChat/0.35.0`, `Openai-Intent: conversation-panel`,
  `X-GitHub-Api-Version: 2025-04-01`, a generated `X-Request-Id`,
  `X-Vscode-User-Agent-Library-Version: electron-fetch`, and `X-Initiator`: "`agent` once the turn
  contains anything the model itself produced, `user` otherwise"; `Copilot-Vision-Request: true`
  when a user message carries an image. Every pass-through option is refused on this route
  ("unverified for copilot"); the route is the catalogue's `supported_endpoints`, else `/responses`
  for a model whose name contains `codex`. A GitHub token, of a device login, is exchanged for the
  session token (`GET https://api.github.com/copilot_internal/v2/token`, `Authorization: token
  <GitHub token>`). Seventeen cassettes under `crates/rig-cassette/fixtures/cassettes/copilot/`
  hold thirty-four recorded exchanges, all `200`: twenty-three on `/chat/completions` (`gpt-4o`,
  `gpt-4o-mini`; six of them streaming), nine on `/responses` (`gpt-5.3-codex`; two streaming), one
  on `/embeddings` and one on `/models`.
- **pi-mono** speaks it in `packages/ai/src/providers/github-copilot.ts`, with the envelope in
  `api/github-copilot-headers.ts` and `catalog/providers/github-copilot.ts` and the sign-in in
  `auth/oauth/github-copilot.ts`: the base URL `https://api.individual.githubcopilot.com`, or the
  host the token's `proxy-ep` names (`proxy.` becomes `api.`), or `https://copilot-api.<domain>` for
  an enterprise; the same four static headers; `X-Initiator` by the last message ("`agent` when it
  is not the user's"), `Openai-Intent: conversation-edits`, `Copilot-Vision-Request: true` when a
  user message or a tool result carries an image; `X-GitHub-Api-Version: 2026-06-01` on `GET /models`
  only. A model's wire is its name's: Claude 4 and 5 speak `/v1/messages`, `gpt-`, `grok-`, `oswe`
  and `mai-` models speak `/responses`, the rest Chat Completions; no `store`, strict tools
  accepted. The sign-in is the device flow (`POST https://github.com/login/device/code` with the
  scope `read:user`, `POST https://github.com/login/oauth/access_token`), then the exchange with
  `Authorization: Bearer <GitHub token>`, whose reply `{ token, expires_at }` is kept for
  `expires_at` less five minutes; `POST /models/{id}/policy` enables a model the account has off.
  It records nothing: its tests mock every reply.
- **aisdk** speaks it in `src/providers/github-copilot/mod.rs`: an OpenAI-compatible provider at
  `https://api.githubcopilot.com` with the key of `GITHUB_TOKEN`, Chat Completions only, no
  envelope; `capabilities.rs` states of fifty-seven models whether they reason and take images.
- **The Vercel AI SDK** drives the Copilot CLI, not the backend
  (`packages/harness-github-copilot/src/github-copilot-harness.ts` brokers the CLI's credentials:
  the GitHub token goes out as `Bearer` or as `token`). **adk-rust** and **async-openai** have
  nothing of it.

rig@ead37ab1, pi-mono@a48e3bd9, aisdk@12acbfca and vercel-ai@a6c12c72, read on 2026-12-21.

## What the recordings and the implementations agree on, and the tests hold it

| | Where it is seen |
| --- | --- |
| `POST /chat/completions` on OpenAI's wire: a `system` message, user messages as text or as parts, tools as `{ type: "function", function: { name, description, parameters } }` | every recorded chat request; snapshot `request-full` |
| `tool_choice: "required"`; `response_format: { json_schema: { name, schema } }` | `multi_extract`, the three `structured_output` cassettes, `raw_stream_emits_required_zero_arg_tool_call`; snapshots `request-structured-output` |
| A tool call replayed as an assistant message with `tool_calls: [{ id, type: "function", function: { name, arguments } }]`, its result as a `tool` message with `tool_call_id` | `streaming_tools`, `permission_control`; snapshot `request-parallel-tool-results` |
| `stream: true` and `stream_options: { include_usage: true }` | every recorded streaming request |
| The stream opens with a chunk whose `choices` are empty and which carries `prompt_filter_results` | all six recorded streams; it does not start the stream |
| Every later chunk carries `system_fingerprint`, and inside each choice `content_filter_results` | all six recorded streams; not read |
| The last chunk carries `finish_reason`, `usage` and `copilot_usage` — what the request was billed, in billionths of an AI unit — then `data: [DONE]` | all six recorded streams; `copilot_usage` is not read |
| `prompt_tokens`, `completion_tokens`, `total_tokens`, `prompt_tokens_details.cached_tokens`, `completion_tokens_details`, `reasoning_tokens` | every recorded reply; read as `Usage` |
| The reply names the model served: `gpt-4o-2024-11-20` for a request for `gpt-4o` | every recorded reply; `Start`'s meta |

## Where they differ, and what this profile does

| | Rig | pi-mono | Here |
| --- | --- | --- | --- |
| The base URL | `https://api.githubcopilot.com`, or the token's endpoint | `https://api.individual.githubcopilot.com`, or the token's endpoint | `https://api.githubcopilot.com`, overridable in `GITHUB_COPILOT_BASE_URL` |
| `Openai-Intent` | `conversation-panel` | `conversation-edits` | `conversation-panel` |
| Who initiated the request | `agent` once the history holds an assistant message or a tool result | `agent` when the last message is not the user's | pi's rule: a user who speaks again after an answer initiates the request |
| An image in a tool result | not looked for: only user messages | asks for the header | asks for the header, wherever the image is |
| `X-GitHub-Api-Version` | `2025-04-01`, on every request | `2026-06-01`, on `GET /models` only | `2025-04-01`, on every request |
| `X-Request-Id`, `X-Vscode-User-Agent-Library-Version` | sent | not sent | the latter, not the former: a request's id is the shell's to make |
| The output limit's field | `max_tokens` | `max_completion_tokens` | the protocol's, `max_completion_tokens` |
| Pass-through options | all refused | `reasoning_effort` where the model has effort levels | sent through `provider_options`, none recorded |
| `strict` on a tool | not written | written | not written |
| The route | the catalogue's `supported_endpoints`, else `codex` in the name | by the name: Claude 4 and 5, then `gpt-`/`grok-`/`oswe`/`mai-`, then Chat Completions | Chat Completions only |

## Catalog sources

The catalogue rig recorded (`models/list_models_smoke.yaml`, thirty-nine entries) names for every
model the endpoints it is served on, and its limits: the twenty-eight chat models that
`/chat/completions` serves are here with those limits — the embeddings, the `completion`-type model
and the models served on `/responses` only are not. Whether a model reasons and takes images is what
aisdk states of it; where aisdk does not list the model, nothing is said. rig's constants
(`copilot/mod.rs`) name the same ids and state no limits.

## Test data

Under `tests/streams/`, six recorded bodies: every streaming reply of
`crates/rig-cassette/fixtures/cassettes/copilot/` (rig, MIT).

| File | What it holds | Cassette |
| --- | --- | --- |
| `text.recorded.sse` | the next solar eclipse; 28 in, 49 out | `streaming/example_streaming_prompt.yaml` |
| `tool-call.recorded.sse` | one call (`subtract`, `{ "x": 2, "y": 5 }`); 136 in, 18 out | `streaming_tools/example_streaming_with_tools.yaml`, first reply |
| `text-after-tool-call.recorded.sse` | the answer after that call's result | the same, second reply |
| `tool-call-without-text.recorded.sse` | one call (`lookup_harbor_label`, `{}`), no text before it | `streaming_tools/raw_followup_uses_tool_result_without_new_tool_calls.yaml`, first reply |
| `text-after-a-written-tool-result.recorded.sse` | the answer to a history where the call and its result are written as text | the same, second reply |
| `required-zero-argument-tool-call-recorded.sse` | one call (`ping`, `{}`) under `tool_choice: "required"` | `streaming_tools/raw_stream_emits_required_zero_arg_tool_call.yaml` |

The request each reply answered is the cassette's own; they were compared by hand with what the
protocol builds for the same conversation (the first table).

No failure of the route was recorded. `tests/errors/429-too-many-requests.json` is written after
pi's mock of a throttled catalogue (`github-copilot-oauth.test.ts`).

## Open questions

- **`Openai-Intent`.** rig sends `conversation-panel`, pi `conversation-edits`; no recording kept a
  request's headers. The profile sends rig's; it is one line of `provider.toml`.
- **`X-Initiator` after an answer.** rig says `agent` for a history that holds anything the model
  produced; pi says `user` when the user spoke last. The profile follows pi. Nothing records what
  the route does with the value.
- **`X-GitHub-Api-Version` on chat requests, and `X-Request-Id`.** rig sends both on every request,
  pi neither; pi answers, so neither is required for a start.
- **The endpoint of an individual account.** A session token names its endpoint in `proxy-ep`
  (`api.individual.githubcopilot.com` for an individual account to pi), and rig reads the endpoint
  from the token too. The profile names the host rig and aisdk call, which the recordings do not
  name; an application whose token names another sets `GITHUB_COPILOT_BASE_URL`.
- **The Responses route.** `gpt-5.3-codex` and the other models the catalogue serves on `/responses`
  only are not this profile's; rig recorded nine of their replies. That route waits for the
  `openai-responses` protocol to be nameable by a profile.
- **The Messages route.** pi speaks `/v1/messages` to Claude 4 and 5 there; nothing is recorded of
  it. The `anthropic-messages` protocol reads the same envelope quirks, so a profile for it is
  three lines away.
- **The sign-in.** The device flow and the exchange are network round trips: an application's, not
  the pure core's. Which `Authorization` scheme the exchange takes is said both ways (`token` to
  rig, `Bearer` to pi, both to the Vercel harness).
- **The feature's level.** Verified by recordings only: the conformance suite has not run against
  the route.

## The feature

The profile speaks `openai-chat`, which the `openai` feature compiles in — a default feature:
`agent::model("github-copilot/gpt-4o")` needs nothing added.
