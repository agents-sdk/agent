# Perplexity

The profile, catalog entries and test data of `perplexity`, which speaks Perplexity's Agent API
(`POST /v1/agent`, the protocol of `src/ai/protocols/perplexity/`). Everything about this provider
lives in this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

## The wire, and why not a chat profile

The references disagree on which of Perplexity's two APIs a language model is asked of, and the
recordings settle it:

- **Rig** speaks OpenAI's wire at `https://api.perplexity.ai/chat/completions`
  (`crates/rig-core/src/providers/openai/wire/dialects.rs`, `PERPLEXITY`), from eight recordings of
  December 2026 — and says why it keeps them: "its Sonar Chat API was retired on 2026-09-27, so its
  request fields are left to `additional_params` and its replies are read from recordings"
  (`crates/rig-core/src/providers/perplexity/extension.rs`).
- **The AI SDK** moved its provider the other way: "BREAKING: Migrate language generation from the
  Sonar Chat Completions API to the Agent API. Replace Sonar model IDs and provider options with
  Agent API presets, models, and tools" (`packages/perplexity/CHANGELOG.md`), and recorded the
  Agent API on 2026-09-25.
- **adk-rust** keeps an OpenAI-compatible preset for Perplexity (`OpenAICompatibleConfig::perplexity`,
  `sonar-pro`) with no recording; **aisdk** names Perplexity's models only through aggregators
  (OpenRouter, a gateway); **pi-mono** and **async-openai** have nothing of it.

So the compatible endpoint is a retired one, and the unit is a protocol: the Agent API looks like
OpenAI's Responses API and is not it — structured output goes in `response_format` and not in
`text.format`, a tool call arrives whole in its item, reasoning is told by `response.reasoning.*`
events, and the sources of an answer are search results.

## Catalog sources

What `models.toml` holds comes from the AI SDK alone
(`packages/perplexity/src/perplexity-model-catalog.ts`, `languageModelDefinitions`): five presets,
`fast`, `low`, `medium`, `high` and `xhigh`, sent as `preset`; any other model name is sent as
`model`. The AI SDK states of them that they take images, generate objects and call tools, and that
whether they reason, and at which efforts, depends on the model the API routed a preset to. No
reference states a context window or an output limit. The API reports the cost of a reply itself.

## Test data

The recorded reply and the bodies written from the events of the AI SDK's tests are described where
their originals are, `testdata/perplexity/README.md`; the files under `tests/streams/` are copies.

The failures of the Agent API were not recorded. The eight bodies in `tests/errors/` are written in
the shapes the AI SDK's schema allows (`packages/perplexity/src/perplexity-agent-api.ts`,
`perplexityErrorSchema`): `error` as a string or as an object, a `detail` that is a string or a list
of `{ msg }`. Which status stands for which failure is this protocol's reading (`error.rs`), for no
reference states it.

## Open questions

- **The Sonar model IDs.** The AI SDK sends a legacy Sonar ID as a `model` without a warning
  ("does not map legacy Sonar model IDs to Agent API presets") and records no reply to one; rig's
  catalog and adk-rust's preset know them as the chat API's models. None is entered.
- **Where the sources go.** The spec has no content for a source, and the AI SDK emits each as a
  part of its own. Here every search result and fetched page of a reply becomes a citation — URL,
  title, and the passage as its quote — on the first text block of the answer, once per URL. A
  source that arrives after that block closed is not attached.
- **The trace of a native tool.** The API announces the call it ran itself (`search_web`, a
  function-call item that is never completed and that the final output replaces by its results), as
  the recorded reply shows. No tool call goes out for it, as in the AI SDK.
- **`name` on the output of a call.** The AI SDK sends the tool's name with every
  `function_call_output`. A result carries no name here; the call it answers lends it one when the
  conversation still holds it, and the item goes out without it otherwise.
- **`strict` on a function tool.** The AI SDK sends each tool's own flag; a tool of this crate has
  none, so the API's default stands.
- **The request id.** No reference names the header the Agent API answers with, so `Meta::request_id`
  stays empty.
- **The feature.** The protocol is compiled in by `perplexity`, which is not a default feature, as
  `google` and `bedrock` are not: `agent::model("perplexity/low")` needs it.
