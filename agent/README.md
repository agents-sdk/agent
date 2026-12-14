# agent

The standard framework for building AI agents in Rust.

> Status: pre-alpha. Nothing is published yet; the API may change before 0.1.

`agent` is the foundation layer for AI agents:

- **Provider spec** (`agent::provider`): versioned types and one `Provider` trait that any vendor,
  gateway or framework can implement.
- **Unified model calls** (`agent::ai`): one `Model` type over OpenAI, Anthropic, Gemini, Bedrock and
  OpenAI-compatible endpoints, with streaming, cancellation with partial results, usage reporting and
  middleware.
- **Agent runtime** (`agent::core`): `Agent` with tools, approval, steering and follow-ups, on a pure
  state machine.
- **Testing**: scripted models, cassette replay and a public conformance suite.

```rust,ignore
use agent::prelude::*;

/// Look up the weather for a city
#[tool]
async fn weather(city: String) -> Result<String> { /* ... */ }

let model = agent::model("anthropic/claude-sonnet-4-5")?;
let agent = Agent::new(model).system("You are a weather assistant").tool(WeatherTool);

let reply = agent.prompt("What's the weather in Shanghai?").await?;
```

## Features

| Feature | Default | Enables |
| --- | --- | --- |
| `core` | yes | the agent runtime (`Agent`, tools, events) |
| `macros` | yes | `#[tool]` and `#[tools]` |
| `openai`, `anthropic` | yes | those wire protocols |
| `google`, `bedrock` | no | those wire protocols |
| `reqwest` | yes | the built-in HTTP transport (rustls) |
| `testing`, `conformance` | no | test utilities and the provider conformance suite |
| `unstable-*` | no | incubating integrations with no stability promise |

Minimum supported Rust version: 1.85.

## Links

- [API documentation](https://docs.rs/agent)
- [Design](https://github.com/agents-sdk/agent/tree/main/docs/design)
- [Repository](https://github.com/agents-sdk/agent)

## License

MIT
