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
```

An assistant message's `meta.state: Option<ProviderState>` is an opaque continuation token (for
example OpenAI Responses' `previous_response_id`). Only the provider that produced it can read it;
others ignore it. Stateful sessions therefore need no change to the core types.

## Stream events and ordering

This contract follows [RFC 0001](../../rfcs/0001-provider-stream-contract.md).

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
    Stop { reason: StopReason, state: Option<ProviderState> },
    Unknown(Unknown),
}

#[non_exhaustive]
pub enum StopReason { EndTurn, ToolUse, MaxTokens, StopSequence, ContentFilter, Aborted, Unknown(String) }
```

**Provider stream (C1).** Emit at most one initial `Start`. Emit one terminal item, either `Ok(Stop)`
for a response or `Err(Error)` for a failure. EOF alone is a protocol violation. A provider can omit
`ToolCallEnd` and `BlockDone` when the SDK can derive them. Supply `BlockDone` for complete values
that deltas cannot express, such as annotations or signed reasoning.

**Normalized stream (C2).** The SDK provides these guarantees to applications and middleware:

- A completed response starts with `Start` and terminates at its only `Stop`. A failure terminates
  with an error and has no `Stop`. It can occur before `Start` or before blocks are closed. Contract
  violations are `ErrorKind::Provider`.
- A block index identifies one block for the entire call. Events for different indices may
  interleave. Deltas within a block retain their arrival order. The final message orders blocks by
  ascending index, independent of the order in which blocks close.
- A completed block has exactly one `BlockDone`. The SDK supplies missing closures before `Stop`.
  For a streamed tool block, the sequence at its index is `ToolCallStart`, zero or more
  `ToolCallDelta`, `ToolCallEnd`, and `BlockDone`. A provider can supply a complete tool block
  directly. A provider-executed tool may finish with opaque provider content. A block cannot change
  its executor or reuse a closed index. Client tool IDs must be unique within a response.
- Tool argument deltas are raw JSON fragments and can end inside a token. A completed client call
  requires a JSON object to execute. Malformed fragments are retained as raw text in a JSON string.
  At the same index, a provider's authoritative `BlockDone` overrides assembled fragments.
- `Usage` contains cumulative snapshots. Total input (including cache reads and writes) and output
  cannot decrease. The input/cache split can be revised without changing the total. The last
  snapshot before a terminal item is the latest reported usage.
- On failure, `Error::partial()` and `Error::partial_usage()` convey delivered content and reported
  usage, when available. `ResponseStream::abort()` returns the fold of what it has delivered with
  reason `Aborted`, unless it already delivered `Stop`. Consuming `abort()` or dropping the stream
  releases the upstream producer. A provider-originated cancellation can itself report
  `Stop { reason: Aborted }`.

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

## Errors

```rust
pub struct Error { /* private */ }

impl Error {
    pub fn kind(&self) -> ErrorKind;
    pub fn retry_after(&self) -> Option<Duration>;
    pub fn partial(&self) -> Option<&Message>;          // content generated before the failure
    pub fn partial_usage(&self) -> Option<&Usage>;     // reported usage before the failure
    pub fn provider(&self) -> Option<&str>;
    pub fn request_id(&self) -> Option<&str>;
}

#[non_exhaustive]
pub enum ErrorKind { RateLimited, Overloaded, Auth, InvalidRequest, ContextOverflow, ContentFilter, Network, Timeout, Decode, Provider }
```

## Model IDs

There is exactly one syntax: `<provider or profile>/<model>`. Before the first `/` is the provider
(`[a-z0-9-]+`); everything after it is the model name and may contain more slashes
(`openrouter/meta-llama/llama-4`). Models outside the catalog use a generic profile:
`openai-chat/my-model`. Catalog entries are never deleted: retired models are marked `retired` and give
a clear error; aliases stay valid forever.

## wire v1: serialization format

The JSON form of messages, events and snapshots is defined separately from the Rust types:

```json
{ "v": 1, "role": "assistant",
  "content": [ { "type": "text", "text": "Sunny, 22°C" },
               { "type": "tool_call", "id": "call_1", "name": "weather", "args": { "city": "Shanghai" }, "executor": "client" } ],
  "meta": { "provider": "anthropic", "model": "claude-sonnet-4-5" } }
```

- Read leniently: unknown fields are ignored; an unknown `type` becomes `Content::Unknown`, not an
  error. (`#[serde(other)]` only supports unit variants, so this needs a custom implementation.)
- Write strictly: only fields defined by v1.
- Samples under `agent/testdata/wire/v1/` are never deleted; CI verifies on every run that they still read
  back. If a v2 ever appears, `wire::migrate` is provided and the v1 read path is kept forever.

Profile TOML (`schema = 1`) and cassettes (raw HTTP and SSE bytes + a format version) follow the same
rules: versioned, read leniently, samples never deleted.

## Spec version

`agent::provider::SPEC_VERSION = 1`. The conformance suite is released under the same number. A
provider's capability level is written "spec v1 · L3"; old levels stay valid when the spec is upgraded.
