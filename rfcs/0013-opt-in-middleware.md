# RFC 0013: opt-in middleware: think tags and defaults

- Start date: 2026-12-18
- Status: accepted (plan step 3.11)
- Affects: public API (`ai::middleware`); openai-chat quirks (`think_tags`, `think_starts_inside`)
- Prior art: the AI SDK's `extractReasoningMiddleware` (`tagName`, `startWithReasoning`) and
  `defaultSettingsMiddleware`

## Summary

```rust
pub fn think_tags(tag: impl Into<String>) -> ThinkTags;    // ThinkTags::starts_inside(self) -> Self
pub fn defaults(defaults: Request) -> Defaults;            // both: impl Middleware, used with Model::with
```

## Design

**`think_tags`.** Open models behind OpenAI-compatible servers (vLLM, SGLang, Ollama) often stream
reasoning as text between `<think>` and `</think>`. The middleware splits it into `ReasoningDelta` /
`Reasoning` blocks and renumbers blocks so the stream follows the spec's ordering rules. A tag split
across deltas is held back until the next delta decides; whitespace right after a tag is dropped; an
unclosed section is reasoning to the end of the block; a split text block loses its annotations.
`starts_inside()` is for templates that write the opening tag into the prompt (DeepSeek R1, Qwen3
thinking): the response starts in reasoning. An empty tag changes nothing.

The splitter is pure (`ai::think_split`) and works on normalized events. The openai-chat protocol
uses the same splitter behind two quirks, so a profile whose endpoint always needs it can say so:

```toml
[quirks]
think_tags          = "think"
think_starts_inside = true        # needs think_tags
```

No built-in profile turns them on here: which endpoints need it is data, added in provider pull
requests.

**`defaults`.** A request of defaults; a call's unset settings are filled from it: `system`,
`max_output_tokens`, `temperature`, `top_p`, `seed`, `reasoning`, `tool_choice`; `stop` when the call
has none; headers the call does not set (by name, any case); `provider_options` keys the call does not
set, at any depth. The defaults' `model`, `messages`, `tools` and `output_schema` are ignored: they
are the call, not its settings. The middleware holds no default of its own (principle 7).

## Alternatives

- **Methods on `Model`** (`.think_tags(..)`): they would sit on every model for two niche needs. The
  `Model` methods stay the ones about how a call is made (retry, fallback, timeout, cache, budget).
- **A `Settings` type for `defaults`**: duplicates every `Request` builder and must grow with it; a
  `Request` already is the list of settings. Its unused fields are documented as ignored.
- **Parsing think tags in every openai-chat stream**: changes text for models that use the tags
  literally; it stays opt-in.

## Acceptance

`ai::think_split` table tests and a property that chunking never changes the result;
`middleware::defaults` table tests; an openai-chat decoding test with the quirks; doctests for both
middleware through `Faux`.
