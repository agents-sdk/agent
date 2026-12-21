# Built-in providers

One directory per provider. Everything about a provider lives in its directory, and nothing outside
it names the provider: `build.rs` finds every directory that holds a `provider.toml`, compiles its
profile and catalog into the crate, and writes one test of the provider suite for it.

```
providers/<id>/                the directory's name is the provider in model IDs: `<id>/<model>`
  provider.toml                the profile: protocol, endpoint, key, quirks      (published)
  models.toml                  what is known about its models                    (published, optional)
  README.md                    where every quirk, entry and test body comes from
  tests/cases.toml             the model and `provider_options` of the standard requests (optional)
  tests/streams/<name>.sse     response bodies, recorded (`.recorded.sse`) or written from the docs
  tests/errors/<status>-<name>.json   bodies of failed responses; the name starts with the status
  tests/snapshots/             what the suite saw, reviewed in the pull request
  tests/conformance.json       a live recording of the conformance scenarios (optional; `Cassette::record`)
  tests/conformance.toml       `model` and `level` that recording reaches; required for a `level` in models.toml
```

## Adding a provider

1. Create `providers/<id>/` with `provider.toml`, and `models.toml` if facts about its models are
   known. Nothing else in the repository changes: no list to register in, no shared test file, no
   shared README.
2. Add test data under `tests/`: replies the vendor sent (or wrote in its docs), failures by status,
   and `cases.toml` for the model and options the standard requests should carry.
3. Run the suite for it and review what it wrote:

   ```sh
   cargo test -p agent --lib providers::suite_tests::<id>    # `-` in the id becomes `_`
   cargo insta review                                        # or INSTA_UPDATE=always on the first run
   ```

   The suite reads both files (no warnings allowed), checks that no other provider reads the same
   environment variables, sends five standard requests through the profile, replays every body whole
   and split at many points (same events, in the order the spec asks for), and reads every failure.
   Each result is a snapshot in `tests/snapshots/`; the pull request shows them for review.
4. Document sources in `README.md`.

A difference no quirk can say is not part of a provider's pull request. It is a change to the
protocol: a new quirk with a neutral default, in its own pull request, with tests in the protocol's
module. Protocol code never names a vendor.

## `provider.toml`

Each file is compiled into the crate and read when a model ID names the provider:
`agent::model("deepseek/deepseek-chat")` reads `deepseek/provider.toml`. Nothing here is read from
disk at runtime, and the library reads no profile directory: an application that keeps its own
profiles parses them the same way, from text it loaded itself.

The format is the one `docs/design/providers.md` describes. What this version reads:

| Key | What it is |
| --- | --- |
| `schema` | `1`. A file written for another version is refused whole. |
| `id` | The provider segment of the model IDs the profile serves: `a-z`, `0-9` and `-`. It is also the `provider_options` namespace and the name on events and errors. |
| `protocol` | The protocol the provider speaks, from the table in `src/ai/protocols/endpoint.rs`: `openai-chat`, `openai-responses`, `anthropic-messages`, `perplexity-agent` or `cohere-chat` in this version. |
| `base_url` | Where the requests go. Optional when `base_url_env` can stand in for it. |
| `base_url_env` | A variable that overrides `base_url` when set, and that is the only source of the URL when there is none. |
| `auth` | `{ scheme = "bearer", env = "VARIABLE", required = true }` sends `Authorization: Bearer <the variable>`; `required = false` makes the key optional; `{ scheme = "header", header = "x-api-key", env = "VARIABLE" }` sends `x-api-key: <the variable>`; `{ scheme = "none" }` sends no credential. No `auth` table means `none`. |
| `maintainer` | For the people reading the file. The library reads it and does nothing with it. |
| `[quirks]` | How the provider differs from the protocol. A profile without the table speaks the protocol as its reference implementation does. |

### Quirks (`openai-chat`)

The quirks are a finite set owned by the protocol: `src/ai/protocols/openai_chat/quirks.rs` reads them. A quirk that is not in the table has the reference implementation's
value.

| Quirk | Values |
| --- | --- |
| `max_tokens_field` | `max_completion_tokens` or `max_tokens` |
| `developer_role` | `true` or `false` |
| `reasoning_field` | The delta field that carries reasoning text, such as `reasoning_content` |
| `send_reasoning` | `never`, `current_turn` or `always`: the reasoning of the current turn's assistant messages — or of every one — goes back in `reasoning_field` with the next request. A thinking model that calls tools needs it there (Qwen on DashScope); an endpoint that reads back what it sent takes every turn's (Zhipu). |
| `usage_in_stream` | `end` (a last chunk, when asked) or `none` |
| `think_tags` | a tag name (`"think"`): the endpoint's models write reasoning inside their text as `<think>…</think>`; it is split out into reasoning blocks, as `middleware::think_tags` does. Only for an endpoint where every model does it. |
| `think_starts_inside` | `true`: the chat template writes the opening tag into the prompt, so responses start in reasoning. Needs `think_tags`. |
| `structured_output` | `json_schema`, `json_object` or `none` |
| `finish_reasons` | A table of the finish reasons the endpoint sends beyond the protocol's own (`stop`, `tool_calls`, `length`, `content_filter`) to what each means here: `end_turn`, `tool_use`, `max_tokens`, `stop_sequence` or `content_filter`. A reason not named is kept as written. |
| `error_codes` | A table of the error codes the endpoint sends beyond the protocol's own to what each means here: `rate_limited`, `overloaded`, `auth`, `invalid_request`, `context_overflow`, `content_filter` or `timeout`. A code not named is read from the HTTP status. |
| `request_headers` | A table of headers sent with every request, `{ "X-Title" = "agent" }`: what a provider expects to know of its caller. A name that is not a header name, or `content-type`, is refused. |
| `initiator_header` | The header that says who initiated the request: `user` while the last message is the user's, `agent` once the model's turn goes on (an assistant message, or the result of a tool the model called). |
| `headers_with_image` | A table of headers sent with a request that carries an image, in a message or in a tool result. |

The last three are the request's envelope. Every protocol that knows them reads them the same way
(`src/ai/protocols/endpoint.rs`); a profile that sends none of them sends no header of its own. The
key's header and a request's own headers replace one of the same name.

### Quirks (`openai-responses`)

`src/ai/protocols/openai_responses/quirks.rs` reads them. A quirk that is not in the table has OpenAI's value. The requests go to `POST {base_url}/responses`, stateless (`store: false`) and with the encrypted reasoning asked for.

| Quirk | Values |
| --- | --- |
| `originator` | A string: the value of the `originator` header every request carries, for an endpoint that expects its callers to name themselves. OpenAI's own endpoint sends none. |

### Quirks (`anthropic-messages`)

`src/ai/protocols/anthropic/mod.rs` reads them. A quirk that is not in the table has Anthropic's value.

| Quirk | Values |
| --- | --- |
| `api_version` | The `anthropic-version` header every request carries; Anthropic's is `2023-06-01`. A compatible endpoint that expects another names it here. |
| `request_headers`, `initiator_header`, `headers_with_image` | The request's envelope, as [`openai-chat`](#quirks-openai-chat) reads it; sent after `anthropic-version`. |

### Quirks (`perplexity-agent`)

`src/ai/protocols/perplexity/` reads none today: no endpoint that speaks Perplexity's Agent API is
known to differ from Perplexity's own. A quirk in the table is left out and reported, or refuses
the profile when it is marked `required`.

The protocol fills the required `max_tokens` from the model's `max_output_tokens` in `models.toml`
when a request sets no limit.

### Quirks (`cohere-chat`)

`src/ai/protocols/cohere/` reads none today: the Chat API is Cohere's own, and no endpoint is known
to speak it and differ from Cohere's. A quirk in the table is left out and reported, or refuses the
profile when it is marked `required`.

A quirk this version does not know is left out and reported as a warning. To say that a version
which does not know it must refuse the profile instead, mark it:

```toml
[quirks]
tool_args_streaming = { value = true, required = true }
```

The two table quirks are written as an inline table, or as the `value` of one marked
required:

```toml
[quirks]
error_codes = { value = { "1261" = "context_overflow" }, required = true }
```

## `models.toml`

What is known about the provider's models: the names each answers to, its limits, whether it
reasons and takes images, and the date those facts were last checked. It describes models and
decides nothing: a model that is not in it still runs through the profile. There are no prices:
`Usage.cost` is `None` unless the provider reports a cost.

```toml
schema = 1

[[model]]
id                = "example-large"         # required: the model in `<provider>/<model>`
aliases           = ["example-latest"]      # other names it answers to
context_window    = 131072                  # tokens
max_output_tokens = 8192                    # tokens
reasoning         = true
image             = false
retired           = false                   # a model that is gone stays listed, marked retired
checked           = "2026-12-14"            # required: when the facts were last checked
```

An entry is never deleted, and a name is claimed once. A key this version does not know is warned
about and ignored. What is not known is left out, never guessed.
