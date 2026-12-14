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
| `send_reasoning` | `never`, or `current_turn`: the reasoning of the current turn's assistant messages goes back in `reasoning_field` with the next request. A thinking model that calls tools needs it there (Qwen on DashScope). |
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

## The catalog

`../catalog.toml` lists what is known about a model: the names it answers to, its limits, whether it
reasons and takes images, and the date those facts were last checked (`ai/catalog.rs` reads it). It
describes models and decides nothing: a model that is not in it still runs through its profile. An
entry is never deleted; a model that is gone is marked `retired`.

| Entries | What they say | Source |
| --- | --- | --- |
| `ernie-5.5-flash-preview`, `ernie-light-dt-1.0`, `ernie-5.1`, `deepseek-v4.1-flash-1214`, `deepseek-v4.1-flash-1017`, `deepseek-v4.1-flash`, `deepseek-v4-pro-0813`, `deepseek-v4-pro`, `minimax-m4`, `qwen3.5-397b-a17b`, `qwen3.5-122b-a10b`, `qwen3.5-27b`, `qwen3.5-35b-a3b`, `glm-5.4`, `glm-5.3-flash`, `glm-5.3`, `kimi-k2.6` | the models of Qianfan ModelBuilder, ERNIE's and the ones of other makers it hosts: every one reasons, as its doc on deep thinking lists them or their maker says of them; only the three `deepseek-v4.1-flash` ids are said to take images; context windows of 131,072 to 1,048,576 and output limits of 65,536 to 1,048,576 | the model list of Qianfan ModelBuilder, `cloud.baidu.com/doc/qianfan/s/rmh4stp0j`, and its doc on deep thinking, `cloud.baidu.com/doc/qianfan-docs/s/Wm95lyynv` (read 2026-12-14), `k` and `M` read as 1,024 and 1,024 squared; MiniMax's matrix for `minimax-m4` |
| `deepseek-flash`, `deepseek-v4-flash`, `deepseek-v4-pro`, `deepseek-v4-flash-vision-exp` | the models reason; only the last one takes images | vercel-ai@2c6308e `packages/deepseek/src/deepseek-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`, `image`) |
| `qwen4-max`, `qwen3.7-max`, `qwen3-max`, `qwen3-max-preview`, `qwen-plus`, `qwen-plus-latest`, `qwen-flash`, `qwen-turbo` | the models reason | vercel-ai@2c6308e `packages/alibaba/src/alibaba-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`) |
| `kimi-k2.5`, `kimi-k2.6`, `kimi-k2.7-code`, `kimi-k2.7-code-highspeed`, `kimi-k3`, `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed`, `moonshot-v1-auto`, `moonshot-v1-8k`, `moonshot-v1-32k`, `moonshot-v1-128k`, `moonshot-v1-8k-vision-preview`, `moonshot-v1-32k-vision-preview`, `moonshot-v1-128k-vision-preview` | the `kimi` models reason and take images; the `moonshot-v1` models do not reason, and only the vision previews take images | vercel-ai@2c6308e `packages/moonshotai/src/moonshotai-model-catalog.ts` (`languageModelDefinitions`: `reasoning`, `image`) |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi — pi keeps its model data out of the repository, and the AI SDK's catalogs describe
capabilities, not limits — so those entries leave them out rather than guess. For the models of
Qianfan ModelBuilder they are the platform's own, read on 2026-12-14.
