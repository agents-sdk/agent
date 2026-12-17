# Provider coverage

Quantity comes from data, quality from tests, the long tail from the community. We never say "supports
N vendors"; we say "N vendors at L3". Only what passes the conformance suite counts as supported.

## Three tiers

| Tier | Scope | Implementation | Maintainer | Commitment |
| --- | --- | --- | --- | --- |
| Core protocols | OpenAI Responses, OpenAI Chat Completions, Anthropic Messages, Google Gemini; hosted variants Azure OpenAI, AWS Bedrock, Google Vertex | Rust code in `agent::ai::protocols` | core team | all L5; nightly real-API regression |
| Compatible endpoints | vendors and self-hosted servers that speak one of the above with quirks | data files (profiles), no code | one owner per profile, may be community | at least L3; weekly real-API regression |
| Community providers | APIs compatible with no core protocol, local inference engines, private enterprise interfaces | separate crates implementing `Provider` | their authors | self-assessed level, proven with `conformance!` |

AWS Bedrock's Converse API is its own wire protocol with SigV4 signing and may become a fifth core
protocol.

## Compatible endpoints: grow with data, not code

This is where most providers come from. Each vendor is one profile declaring how it differs from the
standard protocol:

```toml
# agent/providers/deepseek/provider.toml
schema     = 1
id         = "deepseek"
protocol   = "openai-chat"
base_url   = "https://api.deepseek.com/v1"
auth       = { env = "DEEPSEEK_API_KEY", scheme = "bearer" }
maintainer = "@someone"

[quirks]
max_tokens_field    = "max_tokens"        # instead of max_completion_tokens
developer_role      = false               # no developer role; downgrade to system
reasoning_field     = "reasoning_content"
tool_args_streaming = true
parallel_tool_calls = true
usage_in_stream     = "end"               # start | end | none
structured_output   = "json_object"       # json_schema | json_object | none
```

- **A provider is a directory, and nothing else.** `agent/providers/<id>/` holds its profile
  (`provider.toml`), its catalog entries (`models.toml`), its sources (`README.md`) and its test data
  (`tests/`). `build.rs` discovers the directories; no list, shared test file or shared document names
  a provider, so adding one modifies no existing file and pull requests for different providers never
  conflict (open for extension, closed for modification).
- **Providers are tested by data.** One provider suite runs over every directory: both files read
  clean, no two providers read the same variable, five standard requests go through the profile, every
  recorded body replays the same whole and split anywhere, every failure body maps to an error. The
  results are snapshots inside the directory, reviewed in the pull request. A provider adds no Rust.
- **Protocols are code, registered once.** A profile names a protocol from one table
  (`ai::protocols::PROTOCOLS`); the protocol reads the profile's `[quirks]` into an `Endpoint`
  (request body, decoder, error mapping), and one HTTP shell runs any `Endpoint`. A new behavior is a
  new quirk in a protocol pull request of its own, never a vendor's name in protocol code.
- **Applications add profiles at runtime** with `agent::Profile`, in the same format: the application
  loads the TOML from wherever it keeps configuration and calls `Profile::from_toml(..)`. The library
  reads no files or directories. In-house gateways go this way without waiting for a release (see
  "The profile model" below).
- Quirks are a finite set interpreted by the core protocol implementations. **When a new quirk appears,
  add a quirk; never write vendor-specific special cases.**
- Profiles are versioned (`schema = 1`). Every quirk has a neutral default. An older version meeting an
  unknown quirk warns and ignores the key; only unknown quirks marked `required` make it refuse the
  profile.

Suggested first profiles:

- China: DeepSeek, Qwen (DashScope), Kimi (Moonshot), Zhipu GLM, MiniMax, Doubao (Volcano Ark), Baidu
  Qianfan, Tencent Hunyuan.
- International: Mistral, xAI, Groq, Cerebras, OpenRouter, Together, Fireworks.
- Self-hosted: Ollama, vLLM, SGLang, LM Studio, llama.cpp server.

Chinese vendors have many fast-changing protocol quirks. Treating them as first-class, with maintainers
who know those platforms, is a differentiator.

## The profile model

A profile is one TOML text in one format, wherever it comes from:

| Source | How | Model IDs | Catalog |
| --- | --- | --- | --- |
| built-in | `agent/providers/<id>/provider.toml`, compiled in | `agent::model("<id>/<model>")` | that directory's `models.toml` |
| application | `Profile::from_toml(text)` | `profile.model("<model>")` → `<id>/<model>` | none; a provider may report `model_info` |
| built-in, configured in code | `Profile::built_in("<id>")` | `profile.model("<model>")` → `<id>/<model>` | that directory's `models.toml` |

```rust
let gateway = agent::Profile::from_toml(&text)?     // schema checked here
    .key(secret_from_vault)                          // optional: code wins over the variable
    .base_url("https://llm.internal.example/v1");    // optional: code wins over the variable and file
for warning in gateway.warnings() { log::warn!("{warning}") }   // the application decides
let model = gateway.model("qwen3-coder")?;           // gateway/qwen3-coder
```

There is no global registry to register into: `agent::model` resolves the built-in providers only, and
an application's profiles are values it holds. A key and base URL come from code, else from the
variables the profile names, else from the profile. Warnings are data; the library prints nothing.

A key from code is fixed (`.key(k)`) or fetched (`.key_from(f)`, RFC 0012): `f` is called for every
request, retries included, before anything is sent, so expiring OAuth tokens, rotation and vaults need
no restart. The library keeps no copy between requests and sets no refresh policy: caching and
refreshing are `f`'s. An error from `f` fails that request with it. Keys travel as `ApiKey`, which
never prints (`Debug` is redacted, no `Display`); recordings strip the header it is sent in.

### Profile schema v1

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `schema` | integer | yes | `1`; any other version is refused whole |
| `id` | string `[a-z0-9-]+` | yes | provider segment of model IDs, `provider_options` namespace, name on errors and events; a built-in id equals its directory |
| `protocol` | string | yes | a row of `PROTOCOLS`: `openai-chat` (feature `openai`), `anthropic-messages` (feature `anthropic`); unknown is refused, and one not compiled in is refused naming its feature |
| `base_url` | string | no | where requests go |
| `base_url_env` | string | no | the variable that overrides `base_url` (and stands in for it when there is none) |
| `auth` | `{ scheme, env, header, required }` | no (none) | `scheme = "none"`; `"bearer"` (`Authorization: Bearer <key>`) or `"header"` with `header` naming it (`x-api-key: <key>`), each with `env` naming the key's variable; `required` defaults to `true` |
| `maintainer` | string | no | for people; read for its shape only |
| `[quirks]` | table | no | the protocol's vocabulary; a quirk is a value or `{ value, required }` |

Reading rules: a wrong shape is an error; an unknown key (top level, `auth`, `[quirks]`) is left out
with a warning; an unknown quirk marked `required = true` refuses the profile, because what it asks for
would not be done. Samples of every rule live in `agent/testdata/profile/v1/{valid,warns,invalid}` and
are never deleted.

## Capability levels

| Level | Requirements |
| --- | --- |
| L1 text | streamed text, stop reasons, usage, error classification |
| L2 tools | tool calls and results, parallel tool calls |
| L3 agent-ready | streamed tool arguments, abort with partial results, long conversations without errors, structured output |
| L4 reasoning | thinking stream, signature replay, correct degradation on cross-model switch |
| L5 complete | image and document input, prompt caching, native JSON Schema mode |

Levels are rated per provider × model; models from one vendor can differ. They are written
"spec v1 · L3" and are `agent::provider::Level` in code (ordered, so `level >= Level::Tools` reads as
expected). `Model::level()` reports the rating at runtime: from the provider's `model_info`, otherwise
from the catalog entry's `level`, which must be backed by a recording in the provider's directory
that reaches it (`tests/conformance.{json,toml}`, see [conformance.md](conformance.md)).
Unrated is `None`. The level is information: nothing is refused because of it. The docs site publishes
the full matrix.

## Model catalog

- A built-in data file: model ID, aliases, provider, context length, max output, capability flags,
  and the date each entry was last checked. `agent::model("anthropic/claude-sonnet-4-5")` uses it to
  validate the name and obtain capabilities; the provider is the explicit prefix, never guessed.
- **No prices.** Prices change without notice, differ per contract and gateway, and are billing
  policy. The framework provides the mechanism: `Usage.cost` is filled when the provider's response
  reports a cost (gateways such as OpenRouter do), or by a pricing middleware that the application or
  a separate crate supplies (C6 sees every `Usage` event and may set its cost). Everything else leaves
  `cost` as `None`.
- Models not in the catalog still work: `agent::model("deepseek/new-model")` runs on the profile, and
  `Model::info()` is `None`. `openai-chat/my-model` serves any endpoint through the generic profile.
- `Model::info()` returns what the provider reports (`Provider::model_info`) before the catalog's
  entry, so an application overrides or refreshes facts at runtime with a provider or wrapper of its
  own, without a release.
- Weekly CI pulls each vendor's model list and opens a diff PR (deferred; see the plan).
- Entries are never deleted; retired models are marked `retired`; aliases stay valid.

### Catalog schema v1

`models.toml` in a provider's directory: `schema = 1` and an array `[[model]]`. The provider is the
directory, so an entry names only the model.

| Key | Type | Required | Meaning |
| --- | --- | --- | --- |
| `id` | string | yes | the model name it is listed under (`ModelInfo.id` is `<provider>/<id>`) |
| `aliases` | array of strings | no | other names for the same model; a name is claimed once per provider |
| `context_window`, `max_output_tokens` | integer ≤ `u32::MAX` | no | in tokens |
| `reasoning`, `image` | boolean | no | capability flags; absent is "not known", never "no" |
| `level` | integer 1–5 | no | the conformance rating; a number this version does not know is left out with a warning |
| `efforts` | array of strings | no | the reasoning efforts the model accepts (`none` … `max`, RFC 0010); absent is "not known", `[]` is "takes none"; a name this version does not know is left out with a warning |
| `retired` | boolean | no | the model is gone; its entry and names stay |
| `checked` | `YYYY-MM-DD` | yes | the date the facts were last checked |

Same reading rules as profiles; samples in `agent/testdata/catalog/v1/`, never deleted. No price key
exists: prices are not the framework's (see "No prices" above).

## Vendor rules stay with the vendor

A protocol implementation maps requests and responses; it does not re-implement the vendor's value
rules (token limits, thinking budgets, accepted media types, required fields). Those change with the
vendor, and a local copy goes stale and rejects requests the vendor would accept. The vendor's
rejection comes back as `ErrorKind::InvalidRequest` with the vendor's message and request ID. A request
is refused locally only when it cannot be expressed on the wire at all (content with no block in the
protocol, such as audio in the Anthropic Messages API). Applications that want earlier checks add a
middleware that inspects the `Request`.

Protocol implementations also write no text of their own into requests (no placeholder captions,
no explanatory notes): what the model sees comes from the application.

## Keeping maintenance affordable

- Core protocols run against real APIs nightly, compatible endpoints weekly; cassette replay runs on
  every PR at no cost.
- A profile failing regression for 2 consecutive weeks is automatically downgraded; after 8 weeks with
  no fix it is marked unmaintained. We never silently keep claiming support.
- Real-API test costs are budgeted; ask vendors for test credits.
- Real-API tests cover only core protocols and leading vendors; the rest are labelled "verified by
  recording only". Every matrix cell carries a date; show "unverified" rather than a stale "pass".
