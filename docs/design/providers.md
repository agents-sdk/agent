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
# providers/deepseek.toml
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

- Adding a vendor = one TOML + a set of recorded real responses. CI runs the conformance suite on the
  recordings. Low barrier, fast review.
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
  prices (input / output / cache read / cache write), and the date each entry was last checked.
  `agent::model("anthropic/claude-sonnet-4-5")` uses it to validate the name and obtain capabilities
  and prices; the provider is the explicit prefix, never guessed.
- Models not in the catalog still work: `openai-chat/my-model` runs on protocol defaults through a
  generic profile, with a warning and unknown cost.
- Weekly CI pulls each vendor's model list and opens a diff PR; price changes are checked by a human
  against the official pricing page.
- The catalog can be overridden or refreshed at runtime without a release.
- Entries are never deleted; retired models are marked `retired`; aliases stay valid.

## Keeping maintenance affordable

- Core protocols run against real APIs nightly, compatible endpoints weekly; cassette replay runs on
  every PR at no cost.
- A profile failing regression for 2 consecutive weeks is automatically downgraded; after 8 weeks with
  no fix it is marked unmaintained. We never silently keep claiming support.
- Real-API test costs are budgeted; ask vendors for test credits.
- Real-API tests cover only core protocols and leading vendors; the rest are labelled "verified by
  recording only". Every matrix cell carries a date; show "unverified" rather than a stale "pass".
