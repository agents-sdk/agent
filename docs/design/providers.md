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
- Users can add profiles at runtime, in code with `Profile::openai_chat(url).quirk(..)` or by parsing
  TOML the application loaded from wherever it keeps configuration (`Profile::from_toml(..)`). The
  library itself reads no files or directories. In-house model gateways go this way without waiting
  for a release.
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

## Capability levels

| Level | Requirements |
| --- | --- |
| L1 text | streamed text, stop reasons, usage, error classification |
| L2 tools | tool calls and results, parallel tool calls |
| L3 agent-ready | streamed tool arguments, abort with partial results, long conversations without errors, structured output |
| L4 reasoning | thinking stream, signature replay, correct degradation on cross-model switch |
| L5 complete | image and document input, prompt caching, native JSON Schema mode |

Levels are rated per provider × model; models from one vendor can differ. The docs site publishes the
full matrix; `agent::model("…")?.level()` reports it at runtime. Levels are written "spec v1 · L3".

## Model catalog

- A built-in data file: model ID, aliases, provider, context length, max output, capability flags,
  and the date each entry was last checked. `agent::model("anthropic/claude-sonnet-4-5")` uses it to
  validate the name and obtain capabilities; the provider is the explicit prefix, never guessed.
- **No prices.** Prices change without notice, differ per contract and gateway, and are billing
  policy. The framework provides the mechanism: `Usage.cost` is filled when the provider's response
  reports a cost (gateways such as OpenRouter do), or by a pricing middleware that the application or
  a separate crate supplies (C6 sees every `Usage` event and may set its cost). Everything else leaves
  `cost` as `None`.
- Models not in the catalog still work: `openai-chat/my-model` runs on protocol defaults through a
  generic profile, with a warning.
- Weekly CI pulls each vendor's model list and opens a diff PR.
- The catalog can be overridden or refreshed at runtime without a release.
- Entries are never deleted; retired models are marked `retired`; aliases stay valid.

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
