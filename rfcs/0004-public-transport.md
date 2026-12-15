# RFC 0004: a public `Transport`

- Start date: 2026-12-15
- Status: draft (open)
- Affects: public API (`agent::ai`), the timer used by the waiting middleware

## Summary

Make the HTTP client behind every built-in protocol replaceable, without leaking an HTTP crate's
types into the public API and without tying the core to one async runtime.

## Motivation

- **Platforms.** Applications on `wasm32`, on a runtime other than Tokio, or behind a corporate
  proxy stack need their own client. Today they can only reimplement a whole `Provider`.
- **Tests.** A transport that replays cassettes is the natural seam for testing a protocol end to
  end.
- **Timers.** `Retry::backoff` and `Model::timeout` need a timer. Today it comes from the `tokio`
  feature. A runtime-neutral timer belongs with the other runtime-specific piece, the transport.

## Design (draft)

```rust
pub trait Transport: Send + Sync + 'static {
    /// One HTTP exchange. The body streams through `HttpBody`.
    fn send(&self, request: HttpRequest) -> HttpFuture;

    /// Completes after `wait`. Defaults to the `tokio` feature's timer when that feature is on.
    fn sleep(&self, wait: Duration) -> SleepFuture { .. }
}

#[non_exhaustive] pub struct HttpRequest { pub method: Method, pub url: String,
                                           pub headers: Vec<(String, Header)>, pub body: Vec<u8> }
#[non_exhaustive] pub struct HttpResponse { pub status: u16, pub headers: Vec<(String, String)>,
                                            pub body: HttpBody }
pub struct HttpBody;   // next_chunk().await -> Option<Result<Vec<u8>, Error>>
pub enum Header { Plain(String), Secret(ApiKey) }   // secrets stay redacted in Debug
```

- The request, response and body types are the library's own (stability rule 3): no `http`, `bytes`
  or `hyper` types appear in a signature.
- `HttpFuture`, `HttpBody` and `SleepFuture` follow `EventStream` and `EmbedFuture`: they are the
  library's types, so the trait stays object-safe without `Pin<Box<..>>` in a signature.
- `Model` gains a way to be built over a transport: `agent::model_with(id, transport)` or a builder
  on the vendor constructors (`OpenAi::new(key).transport(t)`).
- The waiting middleware take their timer from the transport of the model they wrap. A model built
  without one keeps the `tokio` feature's timer.

## Stability impact

All of this is additive. `Transport`, its types and `sleep` become public API under semver, and
`sleep` can be added later because it has a default. The `reqwest` transport stays the default
behind its feature.

## Alternatives

- **Expose `http::Request`.** Every user would then depend on that crate's major version, which
  breaks rule 3.
- **A separate `Timer` trait.** Rejected for now: a transport and a timer come from the same runtime,
  so one value is easier to pass around. This can be revisited if an application needs one without
  the other.
- **`futures-timer` for the timer.** One more dependency with its own background thread, and on
  `wasm32` it still needs a platform feature.

## Unresolved questions

- Whether requests other than POST are needed (model listing for the catalog sync uses GET).
- How a transport reports the time to first byte for tracing (`unstable-otel`).
- Whether `Header::Secret` belongs here or in `agent::provider`, next to the secret type of the
  conformance suite.
