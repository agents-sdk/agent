# RFC 0012: credentials per request

- Start date: 2026-12-17
- Status: accepted (plan step 3.10)
- Affects: public API (`Profile`, new `ApiKey`); design (`api.md`: `Anthropic::new(key)` is dropped)
- Prior art: pi's `getApiKey` (called per request); [`docs/review/prior-art.md`](../docs/review/prior-art.md)

## Summary

```rust
pub struct ApiKey;                                   // ApiKey::new(s); Debug: ApiKey(<redacted>); no Display
impl Profile {
    pub fn built_in(id: &str) -> Result<Profile>;    // a built-in provider, with its catalog
    pub fn key_from<F, Fut>(self, f: F) -> Self      // F: Fn() -> Fut, Fut: Future<Output = Result<ApiKey>>
    where F: Send + Sync + 'static, Fut: Send + 'static;
}
```

## Motivation

OAuth tokens expire, keys rotate, vaults hand out short-lived secrets. A key fixed when a `Model` is
built forces the application to rebuild models (and agents holding them) to change it. Built-in
providers had no way to take a key from code at all: `api.md` promised `Anthropic::new(key)`, which
was never built.

## Design

- **Where the key comes from**, in order: code (`.key(k)` fixed, or `.key_from(f)` fetched), the
  variable the profile names, nothing (an error at `model(..)` if the profile requires a key). A
  fetched key satisfies `required`.
- **When `f` runs**: in the HTTP shell, for every request, before anything is sent; a retried request
  (`.retry`) is a new request, so it fetches again and a refreshed token is picked up. An error from
  `f` fails that request with it (provider and model attached), and nothing is sent.
- **Mechanism, not policy**: the library caches nothing between requests, sets no refresh interval,
  and does not retry `f`. The application's function owns all of that.
- **Secrets**: keys travel as `ApiKey`; the shell marks the header secret, so recordings strip it and
  `Debug` of a request shows `<redacted>`. `Profile`'s `Debug` shows `ApiKey(<redacted>)` or
  `Fetched(<fn>)`.
- **`Profile::built_in(id)`**: the built-in profile by directory name, with its catalog (so
  `model.info()` and `level()` work as with `agent::model`). It replaces `Anthropic::new(key)`: one
  entry point for every provider instead of one type per vendor (rule 7 of the public surface: a
  budget).

## Alternatives

- **A `Credentials` trait**: one method, so a closure; the `Hooks`/closure split (closures for common
  cases) gives no reason for a trait here. Can be added later as an additional method without
  breaking.
- **Per-vendor constructors** (`Anthropic::new`): 20+ public types for what a string names already.
- **Refreshing on `401`**: a policy (which errors, how often); the application can do it inside `f`,
  or with `retry`, since each attempt fetches.

## Acceptance

`openai_chat/http_tests.rs`: a fetched key is fetched for every request; a failing fetch fails the
request before it reaches the server. `profile.rs` tests: no variable needed with `key_from`, nothing
printed, built-in catalog kept.
