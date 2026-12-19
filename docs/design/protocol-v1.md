# Provider spec v1 (`agent::provider`)

The protocol layer is the set of types the whole ecosystem shares. It evolves more conservatively than
the user API: **additions only**, and every addition goes through an RFC. Field lists are settled in the
prototype; the structural rules below are locked before 1.0.

## Structural rules

These apply to every public item in this module.

1. Every public enum is `#[non_exhaustive]` and has an `Unknown` variant that keeps unrecognized data
   as-is — never dropped, never an error.
2. Every public struct is `#[non_exhaustive]`, created through constructors or builders. Fields are
   added, never renamed.
3. Signatures contain only types from `std`, `serde` 1.x and `serde_json` 1.x (`Json` =
   `serde_json::Value`). Schemas, streams and errors are our own types.
4. Every type is `Clone + Debug + Send + Sync + 'static`. Serializable types use the wire v1 format
   below instead of a plain `derive`.
5. Semantics (field meanings, event order) are written in this document and defined executably by the
   versioned conformance suite. Changing semantics is a breaking change.

## Messages and content

```rust
#[non_exhaustive]
pub struct Message {
    pub role: Role,
    pub content: Vec<Content>,
    pub meta: Meta,                     // provider, model, response ID, timestamp; all optional
}

#[non_exhaustive]
pub enum Role { System, User, Assistant, Tool }

#[non_exhaustive]
pub enum Content {
    Text(Text),                         // Text { text, annotations: Vec<Annotation> }; citations go in annotations
    Image(Media),                       // shared by input and output; direction comes from Role
    Document(Media),
    Audio(Media),
    Reasoning(Reasoning),               // plaintext or encrypted block + signature; degraded by rule on cross-model switch
    ToolCall(ToolCall),
    ToolResult(ToolResult),
    Unknown(Unknown),                   // { provider, kind, raw: Json }; sent back unchanged to the same provider
}

#[non_exhaustive]
pub struct ToolCall {
    pub id: ToolCallId,
    pub name: String,
    pub args: Json,
    pub executor: Executor,             // Client: run by the agent; Provider: already run server-side (web search, code execution)
}

#[non_exhaustive]
pub struct ToolResult {
    pub call_id: ToolCallId,
    pub content: Vec<Content>,          // what the model reads
    pub is_error: bool,
    pub details: Option<Json>,          // for the application only: kept in history and wire v1, never sent to a model
}
```

No protocol sends `ToolResult::details`; `content_text()` joins a result's text parts (RFC 0007).

An assistant message's `meta.state: Option<ProviderState>` is an opaque continuation token (for
example OpenAI Responses' `previous_response_id`). Only the provider that produced it can read it;
others ignore it. Stateful sessions therefore need no change to the core types.

## Stream events and ordering

```rust
#[non_exhaustive]
pub enum StreamEvent {
    Start { meta: Meta },
    TextDelta { index: u32, text: String },
    ReasoningDelta { index: u32, text: String },
    ToolCallStart { index: u32, id: ToolCallId, name: String, executor: Executor },
    ToolCallDelta { index: u32, json: String },          // fragment of the argument JSON
    ToolCallEnd { index: u32 },
    BlockDone { index: u32, content: Content },          // the complete value of one content block
    Usage(Usage),
    Warning(Warning),                                    // a request setting that did not take effect (RFC 0010)
    Transport(TransportInfo),                            // HTTP status and headers, from the transport (RFC 0011)
    Stop { reason: StopReason, state: Option<ProviderState> },
    Unknown(Unknown),
}

#[non_exhaustive]
pub enum StopReason { EndTurn, ToolUse, MaxTokens, StopSequence, ContentFilter, Aborted, Unknown(String) }
```

Ordering rules, each asserted by the conformance suite:

- The first event is `Start`; the last is the single `Stop`.
- Deltas for one `index` are contiguous and end with `BlockDone`.
- Every `ToolCallStart` has a matching `ToolCallEnd`.
- At any moment the partial tool-argument JSON parses to a prefix structure; at the end it parses to a
  complete object.
- `Usage` may appear several times; values never decrease; the last one is final.
- `Warning` comes after `Start` and before `Stop` (the first two rules already say so); it belongs to
- `Transport` is sent only by a transport (the HTTP shell), right after `Start` and before the
  warnings; protocols never produce it. It is not history: `Response::transport` keeps it, a
  `Message` never does. `Meta::request_id` is read from the response header the protocol names
  (`Endpoint::request_id_header`) and is history, like `response_id`.
  no block and changes nothing that is accumulated.
- After abort there is still a `Stop { reason: Aborted }`, and the content is a complete prefix of what
  was streamed.
- Dropping an in-flight stream leaks no task or connection.

## Usage accounting

| Field | Meaning |
| --- | --- |
| `input` | input tokens for this request, **excluding** cache reads and writes |
| `cache_read` / `cache_write` | input tokens read from / written to the prompt cache |
| `output` | output tokens, **including** reasoning tokens |
| `reasoning` | the part of `output` that is reasoning; informational, never billed twice |
| `cost` | US dollars, set only when the provider reports it or a pricing middleware sets it; the framework holds no prices and never guesses |

Total input = `input + cache_read + cache_write`. Each protocol implementation converts the vendor's
accounting into these fields; the conformance suite checks it against the vendor's billing.

## `Provider` trait

```rust
pub trait Provider: Send + Sync + 'static {
    /// The only required method. Cancelling = dropping the returned stream.
    fn stream(&self, req: Request) -> EventStream;

    /// Optional. Every method added later has a default implementation.
    fn model_info(&self, model: &ModelId) -> Option<ModelInfo> { None }
}

/// Separate capabilities get separate traits, so adding one never breaks existing implementations.
pub trait Embedder: Send + Sync + 'static {
    fn embed(&self, req: EmbedRequest) -> impl Future<Output = Result<Embeddings>> + Send;
}
```

`EventStream` is our own type. Provider authors write `EventStream::new(|tx| async move { .. })`: the
future is driven by the consumer's polling, so the library never spawns a task and works on any
executor, and dropping the stream drops the future (cancellation). `EventStream::channel()` and
`EventStream::from_events(..)` cover the remaining cases. Consumers call `.next().await`, and
`EventStream` implements `futures_core::Stream`. A future major version of `futures` only affects the
adapter behind that feature, never a signature.

`Request` is a `#[non_exhaustive]` struct. Common parameters are strongly typed fields; parameters that
are not set are not sent (the vendor default applies). Vendor-specific parameters go in
`provider_options`, namespaced JSON passed through as-is (`{"anthropic": {..}}`). Strongly typed
options such as `anthropic::Options` live in the protocol modules and serialize into it.

### Request controls (RFC 0010)

| Field | Type | Meaning |
| --- | --- | --- |
| `temperature`, `top_p` | `Option<f32>` | sampling |
| `seed` | `Option<u64>` | repeatable sampling, where the vendor offers it |
| `stop` | `Vec<String>` | stop sequences |
| `reasoning` | `Option<Effort>` | none · minimal · low · medium · high · xhigh · max |
| `tool_choice` | `Option<ToolChoice>` | auto · none · required · `Tool(name)` |
| `headers` | `Vec<(String, String)>` | extra HTTP headers; after the protocol's and the key's, replacing a same-named one |

A protocol sends each set field under its vendor's name with the value unchanged, and never checks
whether the model accepts the value. When its wire format has no name for a setting or value, or a
rule of the wire format leaves it out, the protocol reports it as a `Warning` (`setting`, `message`)
right after `Start` instead of dropping it silently or failing the request. `provider_options` are
merged last and win over the portable field. `ModelInfo::efforts` lists the efforts the catalog says a
model accepts (`None`: not known); protocols do not read it.

## Errors

```rust
pub struct Error { /* private */ }

impl Error {
    pub fn kind(&self) -> ErrorKind;
    pub fn retry_after(&self) -> Option<Duration>;
    pub fn partial(&self) -> Option<&Message>;          // content generated before the failure
    pub fn provider(&self) -> Option<&str>;
    pub fn request_id(&self) -> Option<&str>;
}

#[non_exhaustive]
pub enum ErrorKind { RateLimited, Overloaded, Auth, InvalidRequest, ContextOverflow, ContentFilter, Network, Timeout, Decode, Provider, BudgetExceeded, Tool }
```

## Model IDs

There is exactly one syntax: `<provider or profile>/<model>`. Before the first `/` is the provider
(`[a-z0-9-]+`); everything after it is the model name and may contain more slashes
(`openrouter/meta-llama/llama-4`). Models outside the catalog use a generic profile:
`openai-chat/my-model`. Catalog entries are never deleted: retired models are marked `retired` and
aliases stay valid forever. The catalog describes and decides nothing: a model it does not know, or
knows as retired, is still sent, and the vendor's answer is the error.

## Capability levels

```rust
#[non_exhaustive]
pub enum Level { Text, Tools, AgentReady, Reasoning, Complete }   // L1..L5, ordered

pub struct ModelInfo { pub id: ModelId, pub context_window: Option<u32>,
                       pub max_output_tokens: Option<u32>, pub level: Option<Level> }
```

A level is a property of a provider × model pair, rated by the conformance suite. It reaches users
through `ModelInfo.level`: a provider reports it from `model_info`, otherwise the built-in catalog's
entry gives it. `Model::info()` and `Model::level()` read it; `None` means not rated, and nothing is
refused because of it. What each level requires is in [providers.md](providers.md#capability-levels).

## Implementing a protocol (inside `agent`)

The spec above is what a provider produces. Inside `agent`, a wire protocol is implemented once and
every provider that speaks it is configured, not coded. A protocol is a module of
`ai::protocols` with four pure parts and one table row:

| Part | Shape | Job |
| --- | --- | --- |
| encode | `request_body(&Request, Option<&ModelInfo>) -> Result<Json>`, `headers()` | spec request → wire body, following the conversion rules below; the protocol's own headers (an API version) |
| map | `impl Mapper` (`map(self, &Frame) -> (Self, Result<Vec<StreamEvent>>)`, `finish`) | wire frames → spec events; nothing else |
| classify | `status_error(status, body, retry_after) -> Error`, plus in-stream error frames | wire errors → `ErrorKind`, keeping the vendor's message and request ID |
| quirks | `read(id, [quirks], warnings) -> Quirks` | the protocol's vocabulary of differences, each with a neutral default |
| register | one row of `PROTOCOLS`: `Protocol { id, configure }` | the name a profile's `protocol` key gives |

Everything else is shared and written once:

- **Framing** (`Framing`): body bytes → frames. SSE and the AWS event stream exist; a protocol picks one.
- **The decoder pipeline** (`Pipeline<Framing, Mapper>`): framing, mapping and the normalizer composed.
  It owns what every protocol would otherwise repeat: an error ends the stream, a body cut short is a
  `Network` error (not `Decode`), events a mapper holds are released before an error or the end, and
  the output is put in spec order. A pipeline test runs a toy protocol through it, so its behavior is
  protocol-independent by construction.
- **The HTTP shell** (`shell::connect`): sends what an `Endpoint` builds and feeds the body to its
  decoder. It knows no protocol.
- **Accumulation, partial JSON, usage folding, cancellation**: in `ai`, for every provider.

A value the wire format requires and the request may leave out is taken from the model's catalog
entry, never invented: the Messages API's `max_tokens` is the model's `max_output_tokens` when the
request sets none, and absent when the catalog does not know the model (the vendor's error then says
what is missing). The key travels in the header the profile names (`auth.scheme`); the shell sets it.
A protocol's own headers are configuration too: the Messages API's `anthropic-version` is the
`api_version` quirk, Anthropic's version by default, so a compatible endpoint that expects another
needs a profile, not code.

Two protocols implement this today: `openai-chat` and `anthropic-messages`. Every protocol a profile
can name is listed with its feature (`protocols::FEATURES`); the profile registry, `agent::model`,
`Profile` and the HTTP shell compile when any of them does (`cfg(profiles)`, set by `build.rs`), and a
provider's suite runs only in builds that have its protocol.

`Endpoint` (provider name, path, request body, headers, decoder, status error) is what `configure` returns:
the protocol with one profile's quirks applied. Adding a protocol is these parts, a `PROTOCOLS` row,
and its fixtures (cassettes, snapshots); `ai`'s public surface and `core` do not change.

### Cross-model conversion rules

A conversation may move between providers (fallback, a user switching models). Every encoder follows
the same rules, so a history written by one protocol is accepted by another:

1. **What the user saw carries over.** Text, tool calls and tool results are always sent; A → B → A
   loses no user-visible text.
2. **Opaque data goes back only to its producer.** `ProviderState`, `Unknown` blocks, reasoning
   signatures and encrypted reasoning are sent only to the provider (by `provider_options` namespace)
   that produced them, and are left out elsewhere.
3. **Reasoning degrades, never impersonates.** Plain reasoning goes where the target protocol has a
   field for it (quirks decide when), otherwise it is left out; it is never turned into assistant text.
4. **What cannot be expressed is refused, not dropped.** Content the target wire format has no block for
   (audio to the Messages API) is an `InvalidRequest` before anything is sent. Value rules (limits,
   accepted media types) are the vendor's, not ours.
5. **IDs survive.** Tool call IDs are kept; a protocol that constrains their shape maps them reversibly
   within its own module.

`ai::protocols::conversion_tests` proves the rules across `openai-chat` and `anthropic-messages`: what
the user saw and tool call IDs carry over both ways (1, 5); signatures, provider state and unknown
blocks reach only their producer — a signature from another Messages endpoint is not sent to
Anthropic (2); reasoning goes into a reasoning field where the target has one and is never turned into
text (3); encoding never rewrites the history it is given, so A → B → A is lossless.

## wire v1: serialization format

Everything that crosses a process boundary — persisted, recorded, sent to a UI — has a versioned JSON
form defined here, separately from the Rust types. Five formats, one set of rules:

| Format | Rust | Implements | Samples (never deleted) |
| --- | --- | --- | --- |
| message wire v1 | `Message`, `Content` | `Serialize`, `Deserialize` | `agent/testdata/wire/v1/message/` |
| stream event wire v1 | `StreamEvent`, `Usage` | `Serialize`, `Deserialize` | `agent/testdata/wire/v1/stream_event/` |
| agent event wire v1 | `Event<M>`, `Summary` | when `M` does | `agent/testdata/wire/v1/event/` |
| snapshot wire v1 | `Snapshot<M>` | when `M` does | `agent/testdata/wire/v1/snapshot/` |
| journal wire v1 | `Entry<M>`, `Checkpoint<M>` | when `M` does | `agent/testdata/wire/v1/journal/`, `…/checkpoint/` |
| cassette format v1 | `testing::Cassette` | `from_json`, `to_json` | `agent/testdata/cassette/v1/` |

Profile and catalog TOML (`schema = 1`) follow the same rules; their schemas are in
[providers.md](providers.md#profile-schema-v1).

**Rules, for every format:**

- Every top-level object carries `"v": 1`. A reader refuses a version it does not know, never guesses;
  an object written without `v` reads as v1.
- Read leniently: unknown fields are ignored. An unknown `type` is kept, not refused: a content block
  becomes `Content::Unknown`, a stream event `StreamEvent::Unknown`, an agent event `Event::Raw`. A
  known type whose fields do not read is kept the same way. The exception is data that would change
  meaning if dropped: a message in a history event or a snapshot that does not read is an error.
- Write strictly: only fields defined by v1; something read as unknown is written back as it came
  (`{"type": "<kind>", ..}`), anything else unknown as `{"type": "unknown", "kind", "provider", "raw"}`.
- Samples are canonical v1: reading one and writing it again reproduces it. CI reads every sample on
  every run. If a v2 appears, `wire::migrate` is added and the v1 read path is kept forever.
- Application messages (`M` in `Event<M>`, `Snapshot<M>`) are written by their own `Serialize`; the
  framework wraps them and adds nothing. (`#[serde(other)]` only supports unit variants, so all of this
  is a custom implementation, not derives.)

### Messages

```json
{ "v": 1, "role": "assistant",
  "content": [ { "type": "text", "text": "Sunny, 22°C" },
               { "type": "tool_call", "id": "call_1", "name": "weather", "args": { "city": "Shanghai" }, "executor": "client" } ],
  "meta": { "provider": "anthropic", "model": "claude-sonnet-4-5" } }
```

### Stream events

One object per `StreamEvent`, `type` in snake case; a stream is an array (or JSON lines) of them.

```json
{ "v": 1, "type": "start", "meta": { "provider": "openai", "model": "gpt-5" } }
{ "v": 1, "type": "text_delta", "index": 1, "text": "Let me check." }
{ "v": 1, "type": "tool_call_start", "index": 2, "id": "call_1", "name": "weather", "executor": "client" }
{ "v": 1, "type": "tool_call_delta", "index": 2, "json": "{\"city\":" }
{ "v": 1, "type": "tool_call_end", "index": 2 }
{ "v": 1, "type": "block_done", "index": 1, "content": { "type": "text", "text": "Let me check." } }
{ "v": 1, "type": "usage", "usage": { "input": 120, "cache_read": 64, "cache_write": 0, "output": 30, "reasoning": 12, "cost": 0.001 } }
{ "v": 1, "type": "stop", "reason": "tool_use", "state": { "provider": "openai", "data": "resp_1" } }
```

`{ "v": 1, "type": "warning", "setting": "seed", "message": ".." }`: `setting` only when the warning
names one. `reasoning_delta` has the shape of `text_delta`. `usage` writes every counter (zero included); `cost`
only when set. A stop reason this version does not know is kept as its string (`StopReason::Unknown`).

### Agent events

One object per `Event`; what a UI, a log or a persistence layer receives over a process boundary.

| `type` | fields |
| --- | --- |
| `text`, `thinking` | `text` |
| `tool_call` | `call`: the tool-call content block |
| `tool_input` | `id`, `delta` (a piece of the call's argument JSON as it streams) |
| `tool_progress` | `id`, `data` (the tool's own JSON) |
| `tool_result` | `result`: the tool-result content block |
| `committed`, `compacted` | `messages`: `M` as written by its `Serialize` |
| `turn_start` | `turn`, `model` (a model ID) |
| `turn_done` | `usage` |
| `resumed` | `turns`, `usage`: what the run counted before the crash (`Agent::resume`) |
| `suspended` | `checkpoint` (journal wire v1): the state to resume from; one that does not read is an error, not `raw` |
| `warning` | `setting` (optional), `message` |
| `done` | `summary`: `{ message, usage, turns, outcome }`, `outcome` one of `completed`, `stopped`, `terminated`, `max_turns`, `aborted`, `failed`, `suspended` |

Errors are not events: a failed run ends with `done` and outcome `failed`, and the error is returned
where the run is awaited.

### Snapshots

```json
{ "v": 1, "history": [ <M>, … ], "queued": [ <M>, … ] }
```

`queued` may be absent (empty). Restoring appends `queued` to `history` (runtime § Snapshots).

### Journal entries and checkpoints

```json
{ "v": 1, "type": "committed", "messages": [ <M>, … ], "turn": 2, "usage": { … } }
{ "v": 1, "type": "compacted", "messages": [ <M>, … ] }
{ "v": 1, "type": "response", "turn": 2, "message": <Message>, "calls": [ <tool_call>, … ], "usage": { … } }
{ "v": 1, "type": "suspended", "calls": [ "call_2" ] }
{ "v": 1, "type": "started", "id": "call_1", "attempt": 1 }
{ "v": 1, "type": "finished", "result": <tool_result>, "terminate": true }

{ "v": 1, "history": [ <M>, … ], "turn": 2, "usage": { … },
  "open": { "message": <Message>, "calls": [ … ], "started": [ { "id": "call_1", "attempt": 1 } ],
            "results": [ <tool_result>, … ], "terminating": [ "call_2" ], "awaiting": [ "call_3" ] } }
```

Unlike events, an entry or checkpoint this version cannot read (an unknown `type`, a missing field) is
an error, never skipped: dropping it would change the state a resumed run starts from. `open` is
absent when no turn is open; `turn` and `usage` may be absent (0, empty); `terminate` and
`terminating` and `awaiting` are absent when false or empty.

### Cassette format v1

Recorded HTTP exchanges, the input of a call rather than anything derived from it, so recordings stay
valid when the event model changes and replay through current code.

```json
{ "v": 1,
  "interactions": [
    { "request":  { "method": "POST", "url": "https://api.deepseek.com/v1/chat/completions",
                    "headers": { "authorization": "<redacted>", "content-type": "application/json" },
                    "body": { "model": "deepseek-chat", "stream": true, … } },
      "response": { "status": 200, "headers": { "retry-after": "2" },
                    "chunks": [ "data: {…}\n\n", { "base64": "…" } ] } } ] }
```

- **Secrets never reach the file.** Header values the shell marks secret, and every credential header
  by name (`authorization`, `x-api-key`, …), are written `<redacted>` while recording.
- **Chunks are kept as delivered**, so replay exercises the same chunk boundaries; text when UTF-8,
  `{ "base64": .. }` otherwise (binary event streams). A non-JSON request body is `body_base64`.
- **Replay checks the request.** Interactions are played in order; a request body that differs from the
  recorded one (compared as JSON) or one request too many is an `InvalidRequest` error naming the
  differing keys. URLs and headers are not compared: base URLs differ between machines and gateways.
- **Response headers** hold only what the shell reads (`retry-after`). Others are added as the shell
  starts reading them.

`Cassette::replay(id)` runs a built-in provider on a cassette with no key or network;
`Cassette::record(id)` calls the real API (`reqwest`) and records. Both use the same HTTP shell as
`agent::model`, so the cassette tests the whole path from `Request` to events. The per-protocol `.sse`
files under `agent/testdata/<protocol>/` are bodies only, for decoder tests; cassettes are whole
exchanges.

## Spec version

`agent::provider::SPEC_VERSION = 1`. The conformance suite is released under the same number. A
provider's capability level is written "spec v1 · L3"; old levels stay valid when the spec is upgraded.
