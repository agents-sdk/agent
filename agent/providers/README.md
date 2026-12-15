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
| `send_reasoning` | `never`, `current_turn` or `always`: the reasoning of the current turn's assistant messages — or of every one — goes back in `reasoning_field` with the next request. A thinking model that calls tools needs it there (Qwen on DashScope); an endpoint that reads back what it sent takes every turn's (Zhipu). |
| `usage_in_stream` | `end` (a last chunk, when asked) or `none` |
| `structured_output` | `json_schema`, `json_object` or `none` |
| `finish_reasons` | A table of the finish reasons the endpoint sends beyond the protocol's own (`stop`, `tool_calls`, `length`, `content_filter`) to what each means here: `end_turn`, `tool_use`, `max_tokens`, `stop_sequence` or `content_filter`. A reason not named is kept as written. |
| `error_codes` | A table of the error codes the endpoint sends beyond the protocol's own to what each means here: `rate_limited`, `overloaded`, `auth`, `invalid_request`, `context_overflow`, `content_filter` or `timeout`. A code not named is read from the HTTP status. |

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
| `deepseek-flash`, `deepseek-v4-flash`, `deepseek-v4-pro`, `deepseek-v4-flash-vision-exp` | the models reason; only the last one takes images | vercel-ai@2c6308e `packages/deepseek/src/deepseek-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`, `image`) |
| `qwen4-max`, `qwen3.7-max`, `qwen3-max`, `qwen3-max-preview`, `qwen-plus`, `qwen-plus-latest`, `qwen-flash`, `qwen-turbo` | the models reason | vercel-ai@2c6308e `packages/alibaba/src/alibaba-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`) |
| `kimi-k2.5`, `kimi-k2.6`, `kimi-k2.7-code`, `kimi-k2.7-code-highspeed`, `kimi-k3`, `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed`, `moonshot-v1-auto`, `moonshot-v1-8k`, `moonshot-v1-32k`, `moonshot-v1-128k`, `moonshot-v1-8k-vision-preview`, `moonshot-v1-32k-vision-preview`, `moonshot-v1-128k-vision-preview` | the `kimi` models reason and take images; the `moonshot-v1` models do not reason, and only the vision previews take images | vercel-ai@2c6308e `packages/moonshotai/src/moonshotai-model-catalog.ts` (`languageModelDefinitions`: `reasoning`, `image`) |
| `glm-4.5`, `glm-4.5-air`, `glm-4.5-flash`, `glm-4.5v`, `glm-4.5-airx`, `glm-4.6`, `glm-4.6-air`, `glm-4.6-x`, `glm-4.6v`, `glm-4.6v-flash`, `glm-4.7`, `glm-4.7-flash`, `glm-4.7-flashx`, `glm-5`, `glm-5.1`, `glm-5.2`, `glm-5.3`, `glm-5.3-flash`, `glm-5.3-flashx`, `glm-5.3-flashx-legal`, `glm-5.3-highspeed`, `glm-5.4`, `glm-5v-turbo` | the models reason, and the vision ones take images (`glm-4.5v`, `glm-4.6v`, `glm-4.6v-flash`, `glm-5.3-flash`, `glm-5.3-flashx`, `glm-5.3-flashx-legal`, `glm-5.4`, `glm-5v-turbo`); `glm-4.5-airx`, `glm-4.6-air` and `glm-4.6-x` say only that they take no images; `glm-5.3-flash` has a context window of 1,000,000 and an output limit of 131,072 | aisdk@e040467 `src/providers/zhipuai/capabilities.rs` and `src/providers/zhipuai-coding-plan/capabilities.rs` (`model_capabilities!`: `ReasoningSupport`, `ImageInputSupport`); rig@a57157e `crates/rig-core/src/providers/zai.rs` (`reads_images`); pi-mono@4123da5 `packages/ai/test/zai-coding-plan-models.test.ts` (`glm-5.3-flash`: `contextWindow`, `maxTokens`) |
| `hy4-flash`, `hy4`, `hy4-preview`, `hy3`, `hy-mt3-pro`, `hy-mt3-plus`, `hy-mt3-lite` | Hunyuan's models on TokenHub: the four chat models reason and the two `hy4`s take images; the three translation models do neither, and answer to the names `hy-mt2-pro`, `hy-mt2-plus` and `hy-mt2-lite`; context windows of 8,192 to 1,048,576 and output limits of 4,096 to 131,072 | the model list of TokenHub, `tencentcloud.com/document/product/1300/78934` (read 2026-12-14), `k` and `M` read as 1,024 and 1,024 squared; vercel-ai@cb446fc `packages/tencent/src/tencent-model-catalog.ts` (`tencentLanguageModelIds`) |
| `MiniMax-M4`, `MiniMax-M4-Highspeed`, `MiniMax-M3.1-Flash`, `MiniMax-M3`, `DeepSeek-Flash`, `MiniMax-M2.7`, `MiniMax-M2.7-highspeed`, `MiniMax-M2.5`, `MiniMax-M2.5-highspeed`, `MiniMax-M2.1`, `MiniMax-M2` | every model reasons; the models of MiniMax's matrix take images (`DeepSeek-Flash` among them) with a context window of 1,000,000 and an output limit of 262,144 (`MiniMax-M4`, `MiniMax-M4-Highspeed`), 524,288 (`MiniMax-M3.1-Flash`, `MiniMax-M3`) or 393,216 (`DeepSeek-Flash`); the M2 generation takes no images, has 204,800 and 131,072, and is retired | MiniMax's matrix for its chat API, `platform.minimax.io/docs/guides/text-models-matrix` (read 2026-12-14); rig@a57157e `crates/rig-core/src/catalog/models.json` (`minimax`: `limit`, `modalities`, `status`); vercel-ai@4fd8bd6 `packages/minimax/src/minimax-model-catalog.ts` (`languageModelDefinitions`: `image`) |
| `doubao-seed-evolving`, `doubao-seed-2-1-pro-260915`, `doubao-seed-2-1-pro-260628`, `doubao-seed-2-1-lite-260915`, `doubao-seed-2-1-turbo-260628`, `doubao-seed-2-0-lite-260428`, `doubao-seed-2-0-mini-260428`, `doubao-seed-2-0-pro-260215`, `doubao-seed-character-260628`, `doubao-seed-character-251128`, `doubao-seed-translation-250915`, `deepseek-v4-1-flash-261017`, `deepseek-v4-1-flash-260910`, `deepseek-v4-1-flash-economy-261017`, `deepseek-v4-pro-ga-260813`, `deepseek-v4-flash-ga-260731`, `glm-5-4-261123`, `glm-5-3-flash-260828`, `glm-5-2-260617`, `kimi-k3-1-pro-261024` | the models of Doubao and of the makers Volcano Ark hosts: every one reasons but `doubao-seed-character-251128` and `doubao-seed-translation-250915`, which take no images either; `deepseek-v4-pro-ga-260813`, `deepseek-v4-flash-ga-260731` and `glm-5-2-260617` take none; context windows of 4,096 to 1,048,576, output limits of 3,072 to 1,048,576 | the model list of Volcano Ark, `docs.volcengine.com/docs/ark/model-list` (read 2026-12-14), its `K` read as 1,024 |
| `ernie-5.5-flash-preview`, `ernie-light-dt-1.0`, `ernie-5.1`, `deepseek-v4.1-flash-1214`, `deepseek-v4.1-flash-1017`, `deepseek-v4.1-flash`, `deepseek-v4-pro-0813`, `deepseek-v4-pro`, `minimax-m4`, `qwen3.5-397b-a17b`, `qwen3.5-122b-a10b`, `qwen3.5-27b`, `qwen3.5-35b-a3b`, `glm-5.4`, `glm-5.3-flash`, `glm-5.3`, `kimi-k2.6` | the models of Qianfan ModelBuilder, ERNIE's and the ones of other makers it hosts: every one reasons, as its doc on deep thinking lists them or their maker says of them; only the three `deepseek-v4.1-flash` ids are said to take images; context windows of 131,072 to 1,048,576 and output limits of 65,536 to 1,048,576 | the model list of Qianfan ModelBuilder, `cloud.baidu.com/doc/qianfan/s/rmh4stp0j`, and its doc on deep thinking, `cloud.baidu.com/doc/qianfan-docs/s/Wm95lyynv` (read 2026-12-14), `k` and `M` read as 1,024 and 1,024 squared; MiniMax's matrix for `minimax-m4` |
| `mistral-large-latest`, `mistral-medium-latest`, `mistral-small-latest`, `magistral-medium-latest`, `ministral-14b-latest`, `ministral-8b-latest`, `ministral-3b-latest`, `codestral-latest`, `devstral-medium-latest`, `voxtral-small-latest`, `zai-glm-5-2` | Mistral's models under the names its model list gives them: `mistral-medium-latest`, `mistral-small-latest`, `magistral-medium-latest` and `codestral-latest` reason and the others do not; the models take images but `devstral-medium-latest` and `zai-glm-5-2`, and whether `codestral-latest` and `voxtral-small-latest` do is not said (the AI SDK and aisdk disagree on Voxtral); context windows of 32,768 to 1,048,576 and no output limit; `devstral-medium-latest` is retired | the model list of Mistral as rig recorded it (`crates/rig-cassette/fixtures/cassettes/mistral/models/list_models_smoke.yaml`, 2026-12-13); vercel-ai@a3cec8f `packages/mistral/src/mistral-model-catalog.ts` (`languageModelDefinitions`: `reasoningEfforts`, `image`); aisdk@8888edb `src/providers/mistral/capabilities.rs` |

No reference project carries context windows or output limits for the models of DeepSeek, Qwen
and Kimi, nor for Zhipu's beyond one — pi keeps its model data out of the repository, and the AI
SDK's catalogs describe capabilities, not limits — so those entries leave them out rather than
guess. The one is `glm-5.3-flash`, whose limits one of pi's tests states. For the models of
TokenHub, of Volcano Ark and of Qianfan ModelBuilder they are the platform's own, read on
2026-12-14, and for MiniMax's they are MiniMax's own matrix, which rig's catalog carries too.
Mistral's model list, which rig recorded, states a context window and no output limit; for
`magistral-medium-latest`, which that list does not carry, neither is stated.
