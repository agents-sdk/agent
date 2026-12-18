# agent

The standard framework for building AI agents in Rust.

> Status: pre-alpha. The design is being prototyped; nothing is published yet.

`agent` focuses on the foundation layer and aims to make it the most stable and easiest to use:

- **Provider spec** (`agent::provider`) — versioned types and one `Provider` trait that any vendor, gateway or framework can implement.
- **Unified model calls** (`agent::ai`) — OpenAI, Anthropic, Gemini and OpenAI-compatible endpoints, with streaming, cancellation with partial results, usage reporting and middleware.
- **Agent runtime** (`agent::core`) — a pure state machine behind `Agent`: tools, approval, steering, sub-agents, snapshots.
- **Testing** — scripted fake models, cassette replay, and a public conformance suite.

```rust
use agent::prelude::*;

/// Look up the weather for a city
#[tool]
async fn weather(city: String) -> Result<String> { /* ... */ }

let model = agent::model("anthropic/claude-sonnet-4-5")?;
let agent = Agent::new(model).system("You are a weather assistant").tool(WeatherTool);

let reply = agent.prompt("What's the weather in Shanghai?").await?;
```

## Repository layout

| Path | What |
| --- | --- |
| [`agent/`](agent) | the framework crate users depend on |
| [`agent-macros/`](agent-macros) | `#[tool]` / `#[tools]`; an implementation detail of `agent` |
| [`examples/`](examples) | runnable reference apps (a workspace member, never published) |
| [`docs/design/`](docs/design/README.md) | the design: the source of truth for what the code does |
| [`website/`](website) | the user guide, from installation to advanced use |
| [`rfcs/`](rfcs) | proposed changes to the public API and the provider spec |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md). Security issues: [SECURITY.md](SECURITY.md).

## License

MIT. See [LICENSE](LICENSE).
