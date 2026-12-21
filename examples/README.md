# Examples

Runnable reference apps, in a workspace member of their own (`publish = false`), so their
dependencies never reach the `agent` crate.

```sh
cargo run -p examples --example hello -- <provider/model> "<question>"
```

| Example | Shows |
| --- | --- |
| [`hello`](hello.rs) | a model, an agent, one prompt |
| [`extract`](extract.rs) | reference app 1: structured extraction, `parse::<T>()`, many calls at once |
| [`coding`](coding.rs) | reference app 3: a coding agent, `#[tools]` workspace, approval, compaction; two policy libraries ([`policies`](apps/policies.rs)) layered over its hooks; [`spans`](apps/spans.rs) sketches an OpenTelemetry subscriber from its events |
| [`research`](research.rs) | reference app 5: a lead agent and researcher sub-agents (`as_tool`), nested events |
| [`durable`](durable.rs) | a reference durable executor ([`apps/durable.rs`](apps/durable.rs)): a write-ahead file journal, a recovery rule, idempotency keys from the run ID; kill it and run it again to resume |

Each app's logic is in [`apps/`](apps), shared by its binary and by [`tests/apps.rs`](tests/apps.rs),
which runs it on scripted models (`agent::testing::Faux`): `cargo test -p examples`. What writing them
cost is in [`FRICTION.md`](FRICTION.md).

Planned after G1: 2. a support service with tools (axum + AI SDK UI frontend), 4. document Q&A
(retrieval as a tool; the vector store is the app's).
