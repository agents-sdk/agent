# User API

The bar is **stability and ease of use**, not short code: few concepts to learn; errors appear as
early as possible and point at the user's code; only patterns Rust users already know (builders, `?`,
`.await`, traits), no macro magic or type-inference tricks. This is a design draft, not existing code.

## The same task in four frameworks

Task: define a weather tool → build an agent → stream the answer.

| Framework | Concepts the user must know | Code written only to satisfy the framework |
| --- | --- | --- |
| Rig | Client, `Tool` trait, three associated types, `ToolDefinition`, hand-written JSON Schema, `AgentBuilder`, `build`, `stream_prompt`, `multi_turn`, `MultiTurnStreamItem`, `StreamedAssistantContent` | error type, schema, two-level enum unwrapping, the turn-count trap (default 0) |
| ADK-Rust | `FunctionTool`, `Value` deserialization, a separate schema type, `LlmAgentBuilder`, `Arc`, `build`, `Runner`, `Session` | `Arc::new` everywhere, manual `Value` parsing, run scaffolding |
| aisdk | `#[tool]`, request builder, `build`, `stop_when`, `step_count_is` | calling the macro's constructor `()`, explicit stop condition |
| **agent** | `#[tool]`, `model`, `Agent`, `prompt`, `text_stream` | none (the `?` on model creation is a deliberate early check) |

```rust
use agent::prelude::*;

/// Look up the weather for a city
#[tool]
async fn weather(city: String) -> Result<String> { /* ... */ }

let model = agent::model("anthropic/claude-sonnet-4-5")?;   // missing key or bad name fails here
let agent = Agent::new(model).system("You are a weather assistant").tool(WeatherTool);

let mut text = agent.prompt("Weather in Shanghai?").text_stream();
while let Some(t) = text.next().await { print!("{}", t?) }
```

## Eight design decisions

| Decision | What it replaces |
| --- | --- |
| **A function is a tool.** `#[tool]` keeps the function unchanged and adds a zero-sized type `WeatherTool` (function name in UpperCamelCase + `Tool`), registered with `.tool(WeatherTool)`. Doc comments are the description; parameters are the schema. The original function stays callable and testable. | Rig's trait + three associated types + hand-written schema; aisdk's `get_weather()`; ADK's `Value` + separate schema |
| **An `impl` block is a toolbox.** `#[tools] impl Fs { … }`: every method is a tool sharing `&self` state; registered with `.tools(fs)`. | stateful tools fall back to hand-written traits everywhere else |
| **Models are created explicitly and validated immediately.** `agent::model("provider/model")?`; the prefix chooses the provider; the key comes from the environment; failures happen on this line. Without environment variables: `Profile::built_in("anthropic")?.key(key).model(..)?`, or `.key_from(f)` for a key fetched per request (RFC 0012). | Rig's client object + provider constants; ADK's `Arc::new(model)` |
| **Two call shapes, each explicit.** `.await` for the result; `.stream()` for events; `.text_stream()` for text only. One value has one use. | Rig's prompt / stream_prompt / chat / stream_chat |
| **The loop runs to completion by default.** It stops when the model makes no more tool calls; `.max_turns(n)` is only a safety net. | Rig defaults to 0 turns; aisdk requires `stop_when` |
| **No `build`, `Arc::new`, `Box`.** `Agent` is a cheap `Clone` handle; chained configuration is ready to use. | `.build()` / `.build()?` / `Arc::new` everywhere |
| **Conversation state lives in the `Agent`.** Consecutive prompts continue the context. | Rig passes `&mut Vec<Message>` with lifetimes; ADK needs a `SessionService` |
| **Typed output names its type.** `.parse::<Recipe>().await?`; docs and examples always use turbofish, never binding inference. | separate extractor / output-schema APIs |

## Models and input

```rust
let model = agent::model("openai/gpt-5")?;                    // reads env, validates now
let model = agent::Profile::built_in("anthropic")?.key(key).model("claude-opus-5-5")?;  // fully explicit
let model = agent::Profile::built_in("anthropic")?
    .key_from(|| async { Ok(ApiKey::new(vault.token().await?)) })  // fetched for every request
    .model("claude-opus-5-5")?;
let model = agent::Profile::from_toml(&text)?.key(key).model("qwen3")?;  // the application's own provider
model.level();                                                 // Some(Level::AgentReady) once rated

// a single call uses the same shape
let reply = model.prompt("Explain ownership in one sentence").await?;
println!("{}", reply.text());

// multimodal: build the message explicitly
let msg = Message::user("What's in this image?").image(Image::file("a.png")?);
let reply = model.prompt(msg).await?;

// typed output: the type's `Schema` is sent as the request's output schema
#[derive(Deserialize, Schema)]
struct Recipe { name: String, steps: Vec<String> }
let recipe = model.prompt("How do I make tomato and egg stir-fry?").parse::<Recipe>().await?;

// request controls (RFC 0010): unset means not sent
let reply = model
    .prompt("Classify this ticket")
    .reasoning(Effort::Low)                 // none · minimal · low · medium · high · xhigh · max
    .tool_choice(ToolChoice::None)          // auto · none · required · ToolChoice::tool(name)
    .seed(42)
    .header("x-trace-id", trace_id)
    .await?;
for warning in &reply.warnings { log::warn!("{warning:?}") } // e.g. a seed the protocol cannot send
```

`parse::<T>()` takes `T: Deserialize + Schema`, the same trait tool arguments use. Each protocol maps
the output schema to the vendor's structured-output mode (or its quirk says the vendor has none). An
answer that is not a `T` is an `ErrorKind::Decode` error with the answer in `Error::partial()`: the
library does not repair or retry, which is the application's policy (a retry middleware, a second
prompt).

`prompt` accepts `impl Into<Message>`: `&str`, `String` and `Message`, and no other implicit conversions.

## Tools

```rust
/// Look up the weather for a city
#[tool]
async fn weather(
    /// City name, e.g. "Shanghai"
    city: String,
    unit: Option<Unit>,
) -> Result<String> { /* ... */ }

/// A stateful toolbox: every method is a tool
struct Fs { root: PathBuf }

#[tools]
impl Fs {
    /// Read a file
    async fn read(&self, path: String) -> Result<String> { /* ... */ }

    /// Write a file
    async fn write(&self, path: String, content: String, cx: ToolCx) -> Result<()> {
        cx.progress("writing…");          // optional parameter: cancellation, progress, call ID
        /* ... */
    }
}

let agent = Agent::new(model)
    .tool(WeatherTool)
    .tools(Fs { root: ".".into() });

weather("Shanghai".into(), None).await?;   // the original function is untouched: call and test it directly
```

### Where descriptions come from

A tool description is a prompt for the model and must reach the tool declaration sent to it. Three
sources, lowest to highest priority:

| Source | Syntax | When |
| --- | --- | --- |
| doc comments (default) | `///` on the function is the tool description; `///` on a parameter is that parameter's description | description and code maintained together; rustdoc and the model see the same text |
| macro argument | `#[tool(name = "get_weather", description = "…")]` | the model needs different wording from the rustdoc |

`#[tool(..)]` also takes `needs_approval`, `exclusive` and `replay = "safe"` (on a function, or on a
method of a `#[tools]` set), the macro form of `tool.needs_approval()`, `tool.exclusive()` and
`tool.replayable()`.
| override at registration | `.tool(WeatherTool.describe("Look up weather, always in Celsius"))` | the same tool needs different wording in different agents; tune prompts without touching tool code |

No description at all is a compile error (`#[tool]` requires a doc comment or `description`), so a tool
without a description never reaches a model. `tool::from_fn(name, description, schema, closure)` and
`agent.as_tool(name, description)` take the description as a required argument.

`///` is a `#[doc = "…"]` attribute, so the proc macro reads it at compile time and writes the text into
generated code as a string constant — the same mechanism clap uses for `--help` and schemars for JSON
Schema descriptions.

### Macro expansion

The original function is unchanged (only the doc comments on its parameters are removed, which Rust
does not allow to stay there); the macro adds code next to it:

```rust
async fn weather(city: String, unit: Option<Unit>) -> Result<String> { /* unchanged */ }

/// Look up the weather for a city
#[derive(Clone, Copy, Debug, Default)]
pub struct WeatherTool;                                   // the only public item the macro generates

const _: () = {                                           // everything else is private; users cannot depend on it
    use ::agent::__private as p;                          // generated code only refers to this hidden path

    #[derive(p::serde::Deserialize)]
    #[serde(crate = "::agent::__private::serde")]
    struct __AgentToolArgs { city: String, unit: Option<Unit> }

    impl p::Tool for WeatherTool {
        fn spec(&self) -> p::ToolSpec {
            p::ToolSpec::new("weather", "Look up the weather for a city", p::object(vec![
                p::Field { name: "city", schema: <String as p::Schema>::schema(),
                           description: Some("City name, e.g. \"Shanghai\""), required: !<String as p::Schema>::optional() },
                p::Field { name: "unit", schema: <Option<Unit> as p::Schema>::schema(),
                           description: None, required: !<Option<Unit> as p::Schema>::optional() },
            ], None, false))
        }
        fn call(&self, args: p::Json, cx: p::ToolCx)
            -> impl Future<Output = Result<p::Output, p::Error>> + Send
        {
            let parsed = p::parse_args::<__AgentToolArgs>("weather", args);   // a bad argument → the model's tool result
            async move {
                let __AgentToolArgs { city, unit } = parsed?;
                let _ = cx;                                    // passed where the function takes `cx: ToolCx`
                match weather(city, unit).await {
                    Ok(value) => p::output(value),             // String → text, Output → as is, () → nothing, else JSON
                    Err(error) => Err(p::fail(error)),         // any `Display` error → the model's tool result
                }
            }
        }
    }
};
```

**Schemas are the library's own.** Argument types implement `agent::Schema` (`fn schema() ->
JsonSchema`, `fn optional() -> bool`): built in for strings, numbers, booleans, `Option`, `Vec`,
string-keyed maps, `Box`, `Arc`, `PathBuf` and `Json`, and derived with `#[derive(Schema)]` for structs
of named fields, newtype structs and enums of unit variants. The derive reads doc comments as
descriptions and follows serde's `rename`, `rename_all`, `default`, `skip` and `deny_unknown_fields`, so
the schema describes what deserializes; a serde attribute that changes the shape in a way it does not
describe (`flatten`, `tag`, `untagged`, `with`, …) is a compile error, not a schema that lies. No schema
crate appears in user code or in the public API (stability rule 3); a missing `Schema` is an error at
the parameter's type that says how to derive it.

Each parameter is one property: a tool taking `query: Query` takes `{"query": {..}}`.

Every misuse is a compile error at the user's code, with one message and no cascade (`tests/ui/`,
`trybuild`): no description, `#[tool]` on a method, `&str` parameters, generic tools, pattern
parameters, a parameter type without `Schema`, unknown macro arguments; in `#[tools]`, a method without
`&self`, `&mut self`, or without a description; in the derive, enums with data and unsupported serde
attributes.

`Tool::call` returns a `Send` future, fixed from 1.0 so the bound never has to be added later.
`ToolCx` is an owned, cloneable value; the future borrows nothing. `agent` pins `agent-macros` with `=`;
`__private` is `#[doc(hidden)]` with no stability promise, so the two only ever upgrade together.
The generated type is an ordinary named type: rust-analyzer completes and navigates it, and errors point
at the user's function.

At request time `agent::ai` converts `ToolSpec` into each vendor's tool declaration. For Anthropic
Messages:

```json
{
  "name": "weather",
  "description": "Look up the weather for a city",
  "input_schema": {
    "type": "object",
    "properties": {
      "city": { "type": "string", "description": "City name, e.g. \"Shanghai\"" },
      "unit": { "type": "string", "enum": ["celsius", "fahrenheit"] }
    },
    "required": ["city"]
  }
}
```

`Option<T>` parameters are left out of `required`. OpenAI and Google differ (an outer `function`
wrapper, different field names, different JSON Schema subsets); the protocol layer handles that, not
the tool author.

What is sent is inspectable: `WeatherTool.spec()` returns the neutral declaration;
`agent.request_preview()` returns the complete tool declarations of the next request in the target
provider's format.

- Return types only need `Serialize`. To separate "content for the model" from "details for the UI",
  return `Output::text(..).details(..)`.
- `cx: ToolCx` is optional: present only when written, anywhere among the parameters.
- Without macros: `tool::from_fn("weather", "Look up weather", WeatherArgs::schema(), |args: WeatherArgs, cx| async move { … })`,
  the way `middleware::from_fn` makes a middleware. A group of tools sharing state implements
  `ToolSet` (what `#[tools]` generates) and is added with `.tools(..)`.

## Running an agent

```rust
// the result
let done = agent.prompt("Refactor src/lib.rs").await?;
println!("{}  ({} output tokens)", done.text(), done.usage.output);  // cost: only if a pricing middleware or the provider sets it

// the process
let mut run = agent.prompt("Refactor src/lib.rs").stream();
while let Some(ev) = run.next().await {
    match ev? {
        Event::Text(t)        => print!("{t}"),
        Event::ToolCall(call) => ui.show(&call),
        Event::Done(summary)  => ui.done(summary),
        _ => {}
    }
}

// intervene from any task while running: Agent is a cloneable handle
agent.steer("Don't change the public API");   // injected before the next turn
agent.interrupt("Stop, use Postgres");        // also restarts a model call that has produced nothing yet
agent.follow_up("Add tests too");             // continues after the run finishes
// each returns a `Steering`: `.await` it for Delivered { turn } / Appended / NotDelivered { reason }
let partial = run.abort();                    // cancel and return what was generated; drop(run) only cancels
```

```rust
#[non_exhaustive]
pub enum Event<M = Message> {
    Text(String),
    Thinking(String),
    ToolCall(ToolCall),
    ToolProgress { id: ToolCallId, data: Json },   // tool-defined data; a sub-agent's events, in wire v1
    ToolResult(ToolResult),
    Committed(Vec<M>),                  // appended to the history: prompt, finished turn, steering
    Compacted(Vec<M>),                  // compact or prepare replaced the history
    TurnStart { turn, model },          // a model call is about to be made, to this model
    Warning(Warning),                   // a request setting that did not take effect; a refused history
    TurnDone(TurnSummary),              // one model call finished, with that turn's usage
    ModelCall(ModelCall),               // a model call ended: timing, who answered, IDs, transport (RFC 0011)
    ToolStart { id, at },               // a tool call started running
    ToolDone { id, duration },          // a tool call finished running; its ToolResult follows
    Done(Summary),                      // the run finished: stop = Completed | MaxTurns | Aborted | Failed
    Raw(RawEvent),                      // { provider, json }; no stability promise
}
```

`Raw` is for debugging and occasional vendor fields only and is documented as unstable. Raw fields that
see heavy use should be promoted to real variants.

## Composition: an agent is a tool

```rust
let researcher = Agent::new(agent::model("openai/gpt-5-mini")?)
    .system("You only do research")
    .tool(SearchTool);

let lead = Agent::new(agent::model("anthropic/claude-sonnet-4-5")?)
    .tool(researcher.as_tool("research", "Research a question and return the conclusion"));
```

Sub-agents need no separate multi-agent framework. The caller's model writes a `task` (the tool's one
argument); the sub-agent runs it on a fresh history with the stateless `run`, and its final text is the
result. Its events reach the caller's run on the channel every tool already has: `Event::ToolProgress`
for the call, each one's `data` the sub-agent's event in agent event wire v1
(`serde_json::from_value::<Event>(data)`). A sub-agent's sub-agents nest the same way, with no new
event variant and nothing the subscriber cannot serialize.

## Intervention points: closures for common cases, a trait for the rest

```rust
let agent = Agent::new(model)
    .tools(Fs::new("."))
    .tool(WriteTool.needs_approval())               // only marked tools reach `approve`
    .approve(|call, cx| async move { ask_user(&call, cx.get::<User>()).await }) // Allow, Deny(reason) or Rewrite(args)
    .repair(|call, problem, _| fix_call(call, problem))  // unknown tool or unparsable arguments
    .after_tool(|_, result, _| async move { trim(result) }) // replace a result before the model sees it
    .compact(|history| summarize_old_turns(history)) // context compaction: Some(new history) or None
    .prepare(|upcoming| async move {                 // per call: model, system, tools, reasoning, tool choice
        (upcoming.turn > 1).then(|| Prepared::new().with_model(strong.clone()).with_tools(["write"]))
    })
    .finish_turn(|turn| async move {                 // stop or go on after each turn
        turn.called("final_answer").then_some(Decision::Stop)
    });
```

What a run works for (the signed-in user, a transaction) is not the agent's: one agent serves many
requests. It goes in the run's context, keyed by type, and tools and hooks read it:

```rust
let agent = Agent::new(model).tool(OrdersTool).context(pool);  // every run
agent.prompt("my last order?").context(User { id }).await?;     // this run
// in a tool: let user = cx.context().require::<User>()?;
```

`approve`, `repair`, `after_tool`, `compact`, `prepare`, `finish_turn` and `journal` are shortcuts for methods of the `Hooks` trait; `agent.resume(checkpoint)?` continues a run from the fold of its journal (RFC 0014), or from the checkpoint a run suspended with when `approve` answered `Approval::Suspend` (RFC 0015); platform users who need
every intervention point implement `Hooks` and pass it with `.hooks(..)`. Every call adds a layer and
none replaces another, so libraries compose: a policy library is `fn(Agent) -> Agent`, and
`redact::install(protect::install(agent))` keeps both and the app's own hooks
([runtime.md](runtime.md#layers) has the rule per hook). The timing, order and concurrency of every hook are part of
the contract (documented and covered by state-machine tests); changing when a hook fires is a breaking
change, so a new timing means a new hook.

## Platform users: custom messages and the stateless loop

```rust
enum Msg { Llm(Message), Notice(String) }

impl AppMessage for Msg {
    fn to_llm(&self) -> Option<&Message> {
        match self { Msg::Llm(m) => Some(m), _ => None }
    }
}

let agent: Agent<Msg> = Agent::app(model);                         // stateful; Agent::new keeps Message
let run = agent.run(history);                                       // stateless: you own history and persistence
                                                                    // (fold Event::Committed / Event::Compacted)
let snapshot = agent.snapshot();                                   // snapshot wire v1; Agent::restore brings it back
```

## Provider authors

```rust
impl Provider for MyGateway {
    fn stream(&self, req: Request) -> EventStream {
        let http = self.http.clone();
        // The future is driven by the consumer's polling: nothing is spawned, any executor works,
        // and dropping the stream drops the future, which cancels the request.
        EventStream::new(|tx| async move {
            // only map wire events to StreamEvent and send them to tx
        })
    }
}

// a #[test] that runs every spec v1 invariant and fails below L2 (see conformance.md)
agent::conformance!(Model::new(MyGateway::from_env(), ModelId::parse("gateway/qwen3")?), Level::Tools);
```

Text accumulation, streamed tool-argument JSON, usage, and cancellation are handled by the
library; a provider only maps events. Most vendors need no Rust at all: anything speaking the OpenAI,
Anthropic or Gemini protocol needs only a profile TOML (see [providers.md](providers.md)).

## Model middleware

`Model` is a type-erased handle, so adding middleware never changes its type — no nested generics and
no hundred-line errors. Common capabilities are plain methods:

```rust
let model = agent::model("openai/gpt-5")?
    .retry(Retry::attempts(3).honor_retry_after())   // no `Retry::default()`: the policy is the app's
    .fallback(agent::model("anthropic/claude-sonnet-4-5")?)   // switch when the primary fails
    .cache(MemoryCache::new())                                 // or any `Cache` store
    .budget(Budget::tokens(2_000_000))                         // or Budget::usd(..) over costs a pricing middleware sets
    .timeout(Timeout::new().idle(Duration::from_secs(60)));    // every limit is the application's
```

Custom middleware follows axum's `middleware::from_fn`, which Rust server developers already know. A
middleware gets the request and `next`, and returns an `EventStream` (channel C6 in
[communication.md](communication.md)); `next.run(..)` is already normalized:

```rust
let model = model.with(middleware::from_fn(|req: Request, next: Next| {
    next.run(req.with_system("Answer in English."))
}));
```

A middleware that needs to wait, retry or call something else returns `EventStream::new(|tx| async
move { .. })`. For reuse or configuration, implement the `Middleware` trait; it has one method. The
middleware added last sees the request first.

Retrieval, workflows and session storage are not in this project: retrieval can be an ordinary tool or a
`compact` / context hook, a workflow is plain Rust plus `as_tool`, persistence builds on `snapshot()`
and the event stream.

## Errors and testing

```rust
match agent.prompt(task).await {
    Ok(done) => { /* ... */ }
    Err(e) => match e.kind() {
        ErrorKind::RateLimited => sleep(e.retry_after().unwrap_or(BACKOFF)).await,
        _ => if let Some(partial) = e.partial() { save(partial) },
    },
}

// tests: a scripted model, no tokens spent (agent::testing)
let faux = Faux::new().call("weather", json!({ "city": "Shanghai" })).say("Sunny, 22°C");
let agent = Agent::new(faux.model()).tool(WeatherTool);
let run = Transcript::of(agent.prompt("Weather?")).await;  // every event, and how the run ended
run.assert_valid();                                          // the run event rules (runtime § Run events)
assert_eq!(run.tool_calls(), ["weather"]);
assert_eq!(faux.requests()[1].messages.len(), 3);            // what the model was sent

let output = testing::call(&WeatherTool, json!({ "city": "Rome" })).await?;  // one tool, no run
```

`agent::testing` has four pieces, each a mechanism the application's own tests compose:

| Piece | For | What it hides |
| --- | --- | --- |
| `Faux` | a scripted model: `say`, `call`, `calls`, `fail`, raw `events`; keeps the requests | the conforming stream each reply becomes; tool call IDs `call_1`, `call_2`, … |
| `Cassette` | recorded HTTP exchanges replayed through a real provider (cassette format v1) | redaction, chunking, request checks |
| `Transcript` | everything a run emitted, its history fold, and the run event rules | driving the stream, the rule checks |
| `testing::call` | one tool call outside a run | the `ToolCx` a run would give |
| `testing::call_with` | the same, in a run with the given `RunContext` | a tool that reads the context |

`Faux` replies report zero usage and set no timing: nothing is invented that a test would then depend
on. Running past the end of a script is an error that says how many replies there were.

## Stability contract: auto traits and defaults

These never appear in a function signature but are API all the same. Both are documented and locked by
tests.

| Type | Guarantee (compile-time assertion) |
| --- | --- |
| `Agent`, `Model` | `Clone + Send + Sync + 'static` (`Arc` handles) |
| `Prompt`, `EventStream`, run handles | `Send + Unpin + 'static`, no lifetime parameters |
| data types (`Message`, `Event`, `Usage`, …) | `Clone + Debug + Send + Sync + 'static` |
| `Error` | `std::error::Error + Send + Sync + 'static` |
| futures returned by tools, middleware, hooks | `Send` |

Public types take at most one type parameter, which has a default (`Agent<M = Message>`). Configuration
is passed as values, never as types.

Limits on what an agent does (turns, tool concurrency, cost) are application policy, not framework
behavior: they are off by default and set explicitly (`.max_turns(n)`, `.budget(..)`). The framework
never invents a number for them.

| Behavior | Default (each one is "off" or a fact, never a tuned number) |
| --- | --- |
| loop end | stops when the model makes no more tool calls; no turn limit unless the application sets `.max_turns(n)` (then `Outcome::MaxTurns`); `.finish_turn(..)` and `Output::terminate()` let the application stop earlier or go on |
| tool calls in a response cut off by the output limit | none runs; each gets an error result (a mechanism message) |
| several tool calls in one turn | all run concurrently, no limit, unless the application sets `.tool_concurrency(n)`; a tool marked `exclusive` runs alone |
| invalid tool arguments / tool returns an error | the error goes back to the model as the tool result; the run continues |
| approval | allow everything |
| retry, fallback, cache, cost cap | off; only when called explicitly |
| sampling parameters (temperature, top_p, seed) | not sent; vendor defaults apply |
| reasoning effort, tool choice | not sent; the model's defaults apply |
| a setting a protocol cannot send | reported as a `Warning` event; the request goes on without it |
| max output tokens | not sent; when the protocol requires it (Anthropic), the catalog's model limit |
| timeouts | none; `Model::timeout(Timeout::new()..)` when the application sets them |
| context compaction | off; exceeding the window returns `ErrorKind::ContextOverflow` |
| `#[tool]` naming | tool name = function name; type name = UpperCamelCase + `Tool` |
| schema generation | fields in declaration order; `Option` not in `required`; data-less enums become string enums |

A default changes only in a major release. `ToolSpec` and every protocol's request bodies are locked by
`insta` snapshots; any snapshot change must be explained in the PR.

## Costs and open questions

- Creating a model takes one extra line, `agent::model(..)?`. Deliberate: a missing key or a misspelled
  model fails at startup, not on the first request.
- The name `WeatherTool` comes from a naming convention users must learn once from the docs. In return
  the original function is not rewritten and the IDE works. In the prototype, use `trybuild` to make sure
  a wrong name produces an error that suggests the right type name.
- `.await` for the result relies on `IntoFuture` (stable since Rust 1.64). If external reviewers find it
  unintuitive, the fallback is an explicit `.send().await`, a change in one place.
- Type-erasing `Model` costs one dynamic dispatch per call — negligible next to a network request; to be
  confirmed by benchmarks.
