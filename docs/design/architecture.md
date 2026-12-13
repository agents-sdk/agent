# Architecture

## One crate, three layers

Everything ships in the single `agent` crate, layered by module and sized by features. Users see one
dependency, one version, one set of docs.

```
agent::provider   spec        always on; depends only on serde, futures-core, thiserror
      ↑
agent::ai         unified calls, wire protocols, catalog, middleware
      ↑
agent::core       agent runtime: pure state machine + async shell
      ↑
integrations      mcp, ui_stream, otel (unstable-* features), testing, conformance
```

Modules only depend downward. CI checks that every feature combination compiles on its own. The full
module map, the pure/shell classification of every file and the inventory of public items are in
[modules.md](modules.md).

| Module | Contents | Enabled by |
| --- | --- | --- |
| `agent::provider` | spec: `Message` / `Content` / `StreamEvent` / `StopReason` / `Usage` / `ModelInfo` / `ToolSpec`, the `Provider` trait, error types | always |
| `agent::ai` | `model(..)`, prompt / embed, model catalog and prices, cross-model conversion, partial JSON, built-in middleware (retry, fallback, cache, cost cap) and `Middleware`, replaceable HTTP client | `ai` (default) |
| `agent::ai::protocols::*` | OpenAI Chat Completions (with compatible-endpoint profiles), OpenAI Responses, Anthropic Messages, Google Gemini | `openai` / `anthropic` / `google` (first two default) |
| `agent::core` | `Agent<M>`, stateless `run`, the pure state machine, `Event`, `Tool`, approval, steering / follow-up, `as_tool`, context-compaction hook, snapshot / restore | `core` (default) |
| `#[agent::tool]` and friends | re-exported from the internal `agent-macros` | `macros` (default) |
| `agent::testing` | `Faux` model, cassette record/replay, event-sequence assertions | `testing` |
| `agent::conformance` | the conformance suite and the `conformance!` macro | `conformance` |
| `agent::mcp` / `ui_stream` / `otel` | MCP client, AI SDK UI stream, OTel GenAI | `unstable-mcp` / `unstable-ui-stream` / `unstable-otel` until mature |

Trade-offs:

- Provider authors use `default-features = false` and get only `agent::provider`, with almost no
  dependencies — close to a separate spec crate. Third-party providers can still be their own crates,
  depending on `agent`.
- `agent::core` offers both `run` (stateless, for platforms that manage their own state) and `Agent`
  (holds state and queues, for application developers). Both use the same state machine.
- Heavy capabilities are not in this crate. Their extension points (tools, context hooks, snapshot,
  the event stream) are provided by the core.

### Costs of a single crate

- **It cannot be used for experiments.** People judge `agent` as the de facto standard. Publish only
  0.0.x previews until the `agent::provider` types are validated in real projects, then 0.1.
- **One version number covers every module.** Stability comes from tiers instead of separate crates:
  core modules follow strict semver; experimental modules sit behind `unstable-*` features and may
  change in minor releases (the same approach as `tokio_unstable`).
- **Proc macros need their own crate** (a hard Rust limit). Like `serde_derive` and `tokio-macros`,
  `agent-macros` is internal, re-exported by `agent`, pinned with `=`, and never advertised.

### Stability tiers

| Tier | Modules | Promise |
| --- | --- | --- |
| Stable | `provider`, `ai`, `core`, macros, `testing`, `conformance` | strict semver; `provider` evolves most conservatively |
| Unstable | everything behind `unstable-*` | may change in minor releases; graduates by dropping the prefix (old name kept as an alias) |
| Hidden | `__private` | used only by macro output; no promise at all |

## The agent loop is a pure state machine

```rust
// —— pure core: no async, no IO ——
pub(crate) enum Input<M> {
    Prompt(M),
    Model(StreamEvent),                    // one event from the model stream
    ToolFinished(ToolCallId, Output),
    Approval(ToolCallId, Approval),        // human approval result
    Steer(M),
    FollowUp(M),
    Abort,
}

pub(crate) enum Effect {
    CallModel(Request),
    RunTools(Vec<ToolCall>),
    AskApproval(ToolCall),
    Emit(Event),
    Finish(Summary),
}

pub(crate) fn step<M: AppMessage>(state: RunState<M>, input: Input<M>) -> (RunState<M>, Vec<Effect>) {
    match (state.phase, input) {
        /* every transition lives in this one match; the compiler checks exhaustiveness */
    }
}

// —— shell: interprets effects, makes no decisions ——
async fn drive<M>(mut state: RunState<M>, env: &Env, mut inputs: Inputs<M>) -> Summary {
    while let Some(input) = inputs.next().await {
        let (next, effects) = step(state, input);
        state = next;
        for effect in effects {
            match effect {
                Effect::CallModel(req)  => inputs.attach(env.model.stream(req)),
                Effect::RunTools(calls) => inputs.attach(env.tools.run_all(calls)),
                Effect::AskApproval(c)  => inputs.attach(env.hooks.approve(c)),
                Effect::Emit(ev)        => env.events.send(ev),
                Effect::Finish(summary) => return summary,
            }
        }
    }
    unreachable!("Finish always precedes the end of the input stream")
}
```

What this buys, almost for free:

| Capability | Why |
| --- | --- |
| zero-token replay | feed a recorded `Input` sequence back into `step`; no network |
| tests without mocks | given an input sequence, assert the effect sequence; all synchronous pure calls |
| steering, abort, approval are one mechanism | they are just different `Input`s; no separate concurrency code |
| persistence on top | storing the `Input` sequence is event sourcing; replay after a crash restores state |
| completeness checked by the compiler | all transitions are in one `match`; a missing combination does not compile |

None of this is visible to users: they see `agent.prompt(..)`. This is where deep modules and the
functional core meet.

Guard against over-engineering: prototype the loop core first and measure per-token overhead. Split the
machine by layer (message accumulation, single turn, multi-turn) instead of growing one giant `match`,
and give text deltas a fast path. Warning signs: `step` over a thousand lines, or benchmarks showing
non-negligible per-token cost.
