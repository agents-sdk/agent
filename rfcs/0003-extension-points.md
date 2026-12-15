# RFC 0003: extension points

- Start date: 2026-12-15
- Status: accepted (baseline)
- Affects: public API (traits users and ecosystem crates implement)

## Summary

Records the traits users and ecosystem crates implement, their shapes and their call contracts, as
the baseline later RFCs change. The normative text is
[extension-points.md](../docs/design/extension-points.md) and [api.md](../docs/design/api.md).

## Motivation

A trait, once published, is the least changeable surface: a required method can never be added and a
guarantee about when it is called can never be withdrawn. Plan step 1.4 fixed the shapes; this RFC
records them and the reasoning before anyone outside the project implements them.

## Design

Five rules for every trait: few required methods (new ones always have defaults; new capabilities are
new traits); `Send` futures; owned arguments, no lifetimes; object safety where the library stores the
trait; timing (when, how often, in which order, with what concurrency) is contract.

| Trait | Required | Shape and contract |
| --- | --- | --- |
| `Provider` | `stream(Request) -> EventStream` | maps wire events only; cancelling is dropping; `model_info` defaulted |
| `Embedder` | `embed` | signature only in this version |
| `Middleware` | `call(Request, Next) -> EventStream` | wraps a model without changing its type; built-ins are `Model` methods (`retry`, `fallback`, `cache`, `budget`, `timeout`); `middleware::from_fn` |
| `Tool` | `spec`, `call` | `#[tool]` generates a companion type (`WeatherTool`); a tool without a description is a compile error; `tool::from_fn` without macros |
| `ToolSet` | `add_to` | groups of tools; `#[tools] impl`, `Tools` |
| `Hooks<M>` | none (all defaulted) | `approve(ToolCall)`, `compact(Vec<M>)`; closures `.approve`, `.compact` for the common case; each hook's timing fixed in runtime.md |
| `AppMessage` | `to_llm` | platform message types in `Agent<M>`, `Event<M>`, `Snapshot<M>` |

`Transport` (the HTTP client) stays internal; making it public is [RFC 0004](0004-public-transport.md).

## Stability impact

Each trait's required methods and each documented timing are frozen at 1.0. Additions are defaulted
methods, new hooks for new timings, and new traits for new capabilities.

## Alternatives

- **Generic middleware stacks (`Model<S>`, tower layers).** Rejected: middleware would change the
  model's type and leak into every signature; `Model` stays type-erased.
- **Rewriting the tool function in place (`#[tool]` returning a struct named like the function).**
  Rejected: breaks IDE navigation and error spans; the companion type keeps the function untouched.
- **One `Hooks` trait only.** Rejected for ergonomics: closures cover the two common hooks; the trait
  covers the rest.
- **Async functions in traits returning `impl Future` everywhere.** Used for `Tool` and `Hooks`
  (easier to write) but not for `Provider` and `Middleware`, which the library stores as objects.

## Unresolved questions

- Sealing: traits not meant for outside implementation (none today) would be sealed before 1.0.
- A runtime-neutral timer for `Retry::backoff` and `Model::timeout` (today the `tokio` feature),
  settled together with RFC 0004.
- Whether `Hooks` needs per-turn hooks (before and after each model call) for observability, or the
  event stream suffices; decided with the reference apps in M2.
