# Examples

Runnable reference apps, in a workspace member of their own (`publish = false`), so their
dependencies never reach the `agent` crate.

```sh
cargo run -p examples --example hello -- <provider/model> "<question>"
```

| Example | Shows |
| --- | --- |
| [`hello`](hello.rs) | a model, an agent, one prompt |

Planned:

1. Structured extraction CLI (`parse::<T>()`, batching)
2. Support service with tools (axum + AI SDK UI frontend)
3. Minimal coding agent (toolbox, approval, context compaction)
4. Document Q&A (retrieval as a tool; vector store chosen by the app)
5. Multi-agent research (`as_tool`, nested events)
