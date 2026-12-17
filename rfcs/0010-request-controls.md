# RFC 0010: request controls

- Start date: 2026-12-17
- Status: accepted (plan step 3.2)
- Affects: provider spec (`Request`, `StreamEvent`, `ModelInfo`, new `Effort`, `ToolChoice`,
  `Warning`), public API (`Prompt`, `Response`, `Event`), wire format (stream and agent events),
  catalog schema
- Prior art: [`docs/review/prior-art.md`](../docs/review/prior-art.md) § 4

## Summary

Add the request settings that pi and the AI SDK both made portable, and a way for a protocol to say
what it could not send:

- `Request::reasoning: Option<Effort>`: none · minimal · low · medium · high · xhigh · max;
- `Request::tool_choice: Option<ToolChoice>`: auto · none · required · one named tool;
- `Request::top_p: Option<f32>`, `Request::seed: Option<u64>`;
- `Request::headers: Vec<(String, String)>`: extra HTTP headers for this request;
- `StreamEvent::Warning(Warning)`: a setting the protocol could not send, reported in the stream;
- `ModelInfo::efforts: Option<Vec<Effort>>`: the efforts the catalog says a model accepts.

## Motivation

- Reasoning effort is the setting applications change most per call (cheap sub-agents, a hard final
  step). Today it is a vendor option under a vendor's name: `provider_options.openai.reasoning_effort`,
  `provider_options.anthropic.output_config.effort`. pi (`thinkingLevel`) and the AI SDK v4
  (`reasoning`) converged on the same scale; the scale below is their union.
- Forcing or forbidding tool calls (`tool_choice`) is needed for "answer now, no more tools" on a last
  turn and for forced extraction; plan step 3.3 (`prepare`) needs it as a field it can set.
- `top_p` and `seed` are the two sampling settings both frameworks name besides `temperature`.
- Per-request headers carry tracing IDs, tenant routing and gateway options.
- Protocols drop what they cannot express today (`seed` on Anthropic would vanish). Rule 1 says
  failure still has a result; here a setting that did not take effect must be visible.

## Design

```rust
#[non_exhaustive]
pub enum Effort { None, Minimal, Low, Medium, High, XHigh, Max }   // wire: "none" … "xhigh", "max"

#[non_exhaustive]
pub enum ToolChoice { Auto, None, Required, Tool(String) }

#[non_exhaustive]
pub struct Warning { pub setting: Option<String>, pub message: String }

pub struct Request {
    /* existing fields */
    pub reasoning: Option<Effort>,
    pub tool_choice: Option<ToolChoice>,
    pub top_p: Option<f32>,
    pub seed: Option<u64>,
    pub headers: Vec<(String, String)>,
}

pub enum StreamEvent { /* existing variants */ Warning(Warning) }
```

Builders follow the existing ones: `with_reasoning`, `with_tool_choice`, `with_top_p`, `with_seed`,
`with_header`; `Prompt` gets `reasoning`, `tool_choice`, `top_p`, `seed`, `header`.

**Unset means not sent.** Every new field is optional; an unset field leaves the vendor's default, as
`temperature` does. The framework picks no effort, no tool choice and no seed.

**Mapping.** A protocol sends a setting under its vendor's name when its wire format has one, with the
value unchanged; it does not check whether the model accepts the value (protocol rule: protocols map,
they do not re-implement vendor value rules). A rejected value comes back as the vendor's error.

| Setting | openai-chat | anthropic-messages |
| --- | --- | --- |
| `reasoning` | `reasoning_effort`, all seven names | `output_config.effort` for low · medium · high · xhigh · max; none, minimal: warning, not sent |
| `tool_choice` | `"auto"`, `"none"`, `"required"`, `{ "type": "function", "function": { "name" } }` | `{ "type": "auto" \| "none" \| "any" }`, `{ "type": "tool", "name" }` |
| `top_p` | `top_p` | `top_p` |
| `seed` | `seed` | warning, not sent |
| `headers` | HTTP headers (shell) | HTTP headers (shell) |

A value in `provider_options` under the same wire name wins over the portable field, as it already
does for every field: `provider_options` is merged last.

**Warnings.** A protocol returns its warnings with the request body; the shell sends them right after
`Start`. A warning names the setting (`"seed"`) and says what happened, without the request failing.
Order rule (conformance): `Warning` events come after `Start` and before `Stop`; they carry no block
index and do not affect accumulation. `Response::warnings` collects them; the agent forwards each as
`Event::Warning`.

**Headers.** Sent after the protocol's own headers and the key; a request header replaces any earlier
header of the same name (case-insensitive). A provider that is not HTTP ignores them.

**Catalog.** `efforts = ["low", "medium", "high", "xhigh", "max"]` in `models.toml`.
`ModelInfo::efforts` is `None` when the catalog does not say (unknown), `Some(vec![])` when the model
takes no effort setting (unsupported). It is information for applications; protocols do not read it
to drop or clamp a value. An unknown effort name in the catalog is warned about and skipped, as an
unknown key is.

**Prompt caching** was evaluated and stays out of this RFC: OpenAI caches automatically, Anthropic
needs breakpoints placed on content blocks, and a portable form would have to choose where they go,
which is policy. It stays in `provider_options` until a protocol-neutral mechanism is proposed.

**Dormant protocols.** The pure cores without a profile entry yet (google, bedrock, openai-responses,
azure-openai, google-vertex) map these fields when they join the protocol table; the conformance
invariants below then hold for them too.

## Stability impact

- Provider spec: additions only (fields on a `#[non_exhaustive]` struct, a variant on a
  `#[non_exhaustive]` enum, three new types).
- Wire format v1: additive. New stream event `{"type": "warning", "setting": .., "message": ..}` and
  agent event of the same shape; samples added under `testdata/wire/v1/`. Readers that do not know
  `warning` read it as `Unknown` / `Raw`, as for any unknown type.
- What is sent to the model: unchanged for requests that do not set the new fields (existing request
  snapshots unchanged); new snapshots for requests that do.
- Catalog schema v1: one optional key.
- Conformance: no new ordering rule; `stream.start` and `stream.stop` already place `Warning`
  between `Start` and `Stop`. Live scenarios for tool choice and reasoning join the suite with the
  next recording against real APIs.

## Alternatives

- **Effort as a number (token budget).** Anthropic's older `budget_tokens`; neither framework chose
  it, and current vendors expose named levels.
- **Map unsupported names to the nearest supported one** (none → low on Anthropic). A silent change of
  meaning; the warning keeps the application in charge.
- **Fail the request on an unsupported setting.** Would turn a harmless difference (a seed) into an
  error at request time; a warning reports it without breaking the call.
- **Warnings in `Meta`.** `Meta` is persisted with the message; warnings describe one request, not the
  message, so they would end up in history.

## Unresolved questions

- None.
