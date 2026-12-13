# agent

The standard framework for building AI agents in Rust.

> Status: pre-alpha. The design is being prototyped; nothing is published yet.

`agent` focuses on the foundation layer and aims to make it the most stable and easiest to use:

- **Provider spec** (`agent::provider`) — versioned types and one `Provider` trait that any vendor, gateway or framework can implement.
- **Unified model calls** (`agent::ai`) — OpenAI, Anthropic, Gemini and OpenAI-compatible endpoints, with streaming, cancellation with partial results, cost tracking and middleware.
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

See [docs/design](docs/design/README.md) for the design and [AGENTS.md](AGENTS.md) for contribution rules.

## License

MIT. See [LICENSE](LICENSE).
