# Cohere

The profile, catalog entries and test data of `cohere`, which speaks Cohere's Chat API
(`POST /v2/chat`, the protocol of `src/ai/protocols/cohere/`). Everything about this provider lives
in this directory; see [`../README.md`](../README.md) for the layout and how the suite reads it.

## The wire, and the route that is not here

Cohere answers two wires, and the two references that speak Cohere do not choose the same one:

- **The AI SDK** speaks Cohere's own Chat API alone (`packages/cohere/src/cohere-chat-language-model.ts`,
  `https://api.cohere.com/v2/chat`).
- **Rig** speaks both: `completion()` goes to OpenAI's wire at `https://api.cohere.ai/compatibility/v1`
  (`crates/rig-core/src/providers/cohere/extension.rs`), and `native_completion()` to `/v2/chat`
  (`chat.rs`, `streaming.rs`, `wire.rs`).
- **adk-rust** names Cohere as a provider of its CLI and its evaluator, with no recording of it;
  **pi-mono**, **aisdk** and **async-openai** have nothing of it.

This profile is the native API, which is not OpenAI's: a reply is server-sent events named by
their type; a tool call is told of by its own start, delta and end events, with its arguments as
fragments of JSON text; the plan the model makes before its calls streams as `tool-plan-delta`;
a citation arrives whole; the usage comes once, in `message-end`. Both references recorded it —
the AI SDK in seven streamed replies (`packages/cohere/src/__fixtures__/cohere-*.chunks.txt`), rig
in three cassettes (`crates/rig-cassette/fixtures/cassettes/cohere/native/`) — and where their code
differs, the recordings and Cohere's API reference decide.

Rig's other twenty recordings of Cohere are of the compatibility route, which speaks OpenAI's wire
and would be an `openai-chat` profile. None is used here; that profile is the next step of this
unit, in its own pull request.

## Where the references differ, and what this protocol does

| | The AI SDK | Rig | Here |
| --- | --- | --- | --- |
| The schema of structured output | `response_format.json_schema`, as the API reference states it | `response_format.schema` (`chat.rs`) | `json_schema` |
| The plan before the tool calls | validated and not emitted | streamed as reasoning | a reasoning block; `tool_plan` when the turn goes back |
| Tool arguments of `null`, or none | no arguments | as written | `{}` |
| The tokens of a usage | `tokens`; "`billed_units` count billed units rather than tokens, so they are never used as token counts" | `tokens`, else `billed_units`; `cached_tokens` is "the part of `tokens.input_tokens` read from the cache"; a count is read "from a number or a numeric string" | `tokens`; the cached tokens leave the input; a numeric string is a count |
| A user message | a string when it holds text alone, a list of parts with an image | always a list of parts | as the AI SDK's: both are documented |
| A tool result | a string | a list of text parts | a string |
| An assistant turn | no content beside its calls; its reasoning is not sent | text and thinking as parts, the plan as `tool_plan`, the text beside the calls kept | without calls, text and thinking as parts; with calls, the reasoning as `tool_plan` and the text as a string |
| The reasoning effort | `none` is off; any other is on, with a token budget computed from the effort | `high` is on; any other effort is not sent ("Cohere takes thinking on or a token budget, not `…`") | `none` is off, any other on; one other than `high` is reported as sent on |
| The request id | not read | the `x-debug-trace-id` header | `x-debug-trace-id` |

## Catalog sources

`models.toml` holds what the AI SDK's matrix states (`packages/cohere/src/cohere-model-catalog.ts`,
`languageModelDefinitions`) and rig's catalog (`crates/rig-core/src/catalog/models.json`,
`cohere.models`, generated from models.dev on 2026-12-11). On every model both agree on whether it
reasons and takes images. The limits are rig's catalog's alone; so are the efforts, which the two
reasoning Command models and North Mini Code take as `none` and `high`. `command-nightly` is the AI
SDK's alone, and it states no limit of it.

Two names are rig's catalog's alone. It lists each North model twice — under the name the AI SDK
uses and under a second one — and gives the compatibility route as their API; which name `/v2/chat`
answers is not recorded, so the second names are aliases.

The AI SDK says of the four Tiny Aya models that whether they call tools is not documented, and
rig's catalog says they do. The catalog holds no such fact, so nothing was decided.

There are no prices: rig's catalog states a price per model, Cohere's reply states none, and
`Usage.cost` is `None`.

## Test data

The seventeen bodies under `tests/streams/` are the ones described where their originals are,
`testdata/cohere/README.md`: nine recorded (`.recorded.sse`) and eight written from the events of
the references' tests.

The failures of the native route were not recorded. `404-not-found.recorded.json` is rig's
recording of a 404 on the compatibility route, verbatim, in the shape the API reference gives every
failure (`{ message, id }`). The twelve other bodies in `tests/errors/` are written in that shape,
each message being the API reference's own description of its status — except
`400-context-window.json`, whose wording is written for the classification. Which wording stands
for which failure is this protocol's reading (`error.rs`), for no reference states it.

## Open questions

- **The compatibility route.** `https://api.cohere.ai/compatibility/v1` speaks OpenAI's wire and is
  what rig's `completion()` uses, with twenty recordings. It is not a profile here yet.
- **A document in a user turn.** The AI SDK grounds the reply on a file part, as a `documents`
  entry with the file's name as its title; rig sends a text document as a text part and refuses a
  file. Here `Content::Document` is refused, and the message names the `documents` provider option.
- **A citation of a tool's output.** It names no document and becomes no annotation; the event is
  dropped, as the AI SDK drops it.
- **A reply that ends in `ERROR` or `TIMEOUT`.** The text that arrived is kept, the reason is kept
  as the API names it (`StopReason::Unknown`), and the error the end states is an `Unknown` event.
  Neither reference recorded one.
- **An end that states no reason.** It ends the turn — or waits for the call that was streamed —
  and a usage that was not stated is not an event. No recording shows it; the body is written.
- **The model of a reply.** The stream names none, so `Meta.model` stays empty.
- **The effort of a reasoning model.** The wire has thinking off, on, or on with a token budget.
  rig sends `high` as on and sends no other effort; the AI SDK computes a token budget from every
  effort but `none`. Here any effort other than `none` is sent as thinking on, and one other than
  `high` is reported as such; a budget goes in as the `thinking` provider option.

## The feature

The protocol is compiled in by `cohere`, which is not a default feature: `agent::model("cohere/command-a-03-2025")`
needs it.
