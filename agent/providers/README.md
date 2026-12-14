# Built-in profiles

One TOML file per provider that speaks a core protocol with differences of its own. Each file is
compiled into the crate (`ai/profiles.rs` includes it) and read when a model ID names the provider:
`agent::model("deepseek/deepseek-chat")` reads `deepseek.toml`. Nothing here is read from disk at
runtime, and the library reads no profile directory: an application that keeps its own profiles
parses them the same way, from text it loaded itself.

The format is the one `docs/design/providers.md` describes. What this version reads:

| Key | What it is |
| --- | --- |
| `schema` | `1`. A file written for another version is refused whole. |
| `id` | The provider segment of the model IDs the profile serves: `a-z`, `0-9` and `-`. It is also the `provider_options` namespace and the name on events and errors. |
| `protocol` | `openai-chat`, the only protocol with profiles in this version. |
| `base_url` | Where the requests go. Optional when `base_url_env` can stand in for it. |
| `base_url_env` | A variable that overrides `base_url` when set, and that is the only source of the URL when there is none. |
| `auth` | `{ scheme = "bearer", env = "VARIABLE", required = true }` sends `Authorization: Bearer <the variable>`; `required = false` makes the key optional; `{ scheme = "none" }` sends no credential. No `auth` table means `none`. |
| `maintainer` | For the people reading the file. The library reads it and does nothing with it. |
| `[quirks]` | How the provider differs from the protocol. A profile without the table speaks the protocol as its reference implementation does. |

## Quirks

The quirks are a finite set, each one read by the protocol implementation (the `Quirks` of
`ai/protocols/openai_chat`). A quirk that is not in the table has the reference implementation's
value.

| Quirk | Values |
| --- | --- |
| `max_tokens_field` | `max_completion_tokens` or `max_tokens` |
| `developer_role` | `true` or `false` |
| `reasoning_field` | The delta field that carries reasoning text, such as `reasoning_content` |
| `usage_in_stream` | `end` (a last chunk, when asked) or `none` |
| `structured_output` | `json_schema`, `json_object` or `none` |

A quirk this version does not know is left out and reported as a warning. To say that a version
which does not know it must refuse the profile instead, mark it:

```toml
[quirks]
tool_args_streaming = { value = true, required = true }
```

## Adding a provider

One file here, registered in the list of built-in profiles in `ai/profiles.rs`, a test that it
reads clean, and recorded replies from the vendor next to the protocol's replay tests. A difference
no quirk can say is a new quirk in the protocol implementation, with a neutral default — never a
special case for the vendor in code.
