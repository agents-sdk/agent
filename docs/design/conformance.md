# Conformance

The spec ([protocol-v1.md](protocol-v1.md)) says what a provider must do; the conformance suite
(`agent::conformance`) checks it. "Supported" means a stated level reached by the suite, written
"spec v1 · L2". Nothing else counts: not a provider count, not a self-assessment.

## Parts

| Part | Where | Pure | Job |
| --- | --- | --- | --- |
| ordering rules | `provider::order` | yes | the stream rules of protocol-v1, each under its invariant ID; also used by the normalizer and protocol tests |
| invariant registry | `conformance::registry` | yes | every invariant: ID, level, spec section, rule; which levels are sealed |
| scenarios | `conformance::scenario` | yes | the fixed requests the suite sends, in a fixed order |
| checks | `conformance::check` | yes | observations → a verdict per invariant |
| report | `conformance::Report` | yes | verdicts → the level reached; display; `assert_level` |
| runner | `conformance::run(&Model)` | shell | sends the scenarios, collects the events, calls the checks |
| macro | `conformance!(model, level)` | — | one `#[test]` that runs the suite and asserts the level |

The ordering rules live in `provider`, not in `conformance`, because they are the spec's own rules and
the layers below (`ai`'s normalizer and protocol tests) check them too; the registry gives them their
invariant IDs.

## The invariant registry

Each invariant has an **ID** (`area.rule`, stable, never reused), the **level** that first requires it,
the **spec section** it enforces, and its **rule** in one sentence. `conformance::invariants()` lists
them; the report prints them. Spec v1, this suite:

| ID | Level | Rule |
| --- | --- | --- |
| `stream.start` | L1 | the first event is `Start`, and it appears once |
| `stream.stop` | L1 | exactly one `Stop`, and it is the last event |
| `stream.blocks` | L1 | deltas of one block are contiguous and end with `BlockDone`; nothing follows it |
| `stream.block-content` | L1 | a text or reasoning block's `BlockDone` holds exactly its deltas, joined |
| `usage.monotonic` | L1 | `Usage` never decreases |
| `usage.reported` | L1 | a response reports `Usage` with its output tokens |
| `text.answer` | L1 | a text request streams a non-empty answer |
| `stop.end-turn` | L1 | a finished answer stops with `EndTurn` |
| `error.classified` | L1 | a request for a model that does not exist fails before any content, classified (not `Provider`, `Decode` or `Network`) |
| `tools.pairs` | L2 | tool-call deltas sit between `ToolCallStart` and `ToolCallEnd`, before the block's `BlockDone` |
| `tools.call` | L2 | a request that needs a tool calls it, client-run, with the arguments its schema asks for |
| `tools.args` | L2 | a tool call's arguments are a JSON object, equal to its streamed deltas parsed |
| `stop.tool-use` | L2 | a response that ends with client tool calls stops with `ToolUse` |
| `tools.parallel` | L2 | a request that needs a tool twice gets both calls in one response |
| `tools.result` | L2 | a conversation holding a tool call and its result gets a text answer that ends the turn |

**Every invariant can fail.** For each one, the suite's own tests hold a provider broken in exactly
that way and assert the invariant fails and the level drops below it. An invariant without such a case
fails the build.

Planned for L3–L5 (not in the registry until their level is sealed): streamed tool arguments,
abort with a `Stop { Aborted }` and a prefix of the content, long conversations, structured output (L3);
thinking stream, signature replay, cross-model degradation (L4); image and document input, prompt
caching, native JSON Schema (L5).

## Scenarios

The suite sends a fixed sequence of requests, part of the suite's definition because recordings are
replayed in that order:

1. **Text**: "Reply with exactly this text: Hello!"
2. **Tool**: a weather question with a `get_weather(city)` tool.
3. **Parallel**: the same tool, two cities.
4. **ToolResult**: a conversation already holding the call and its result.
5. **UnknownModel**: the text request for `<provider>/agent-conformance-no-such-model`.

Requests set nothing the scenario does not need: no token limit, temperature or timeout (mechanism, not
policy). Each scenario's events are collected until the stream ends or fails; the checks decide.

## Levels

A level is reached when every invariant of that level and of every level below passes. Only
**sealed** levels can be reached: a level is sealed in a suite release once its invariant set is
complete, and the set of a sealed level never changes within a spec version. Today L1 and L2 are
sealed, so the highest level the suite can report is L2; L3 becomes reachable when its invariants
land and it is sealed.

## Versioning

The suite is released with `SPEC_VERSION` (1). Within spec v1:

- invariants are added only to unsealed levels; sealed sets are frozen, so "spec v1 · L2" means the
  same thing in every release;
- IDs are never removed or reused; a rule that turns out wrong is fixed in the next spec version;
- scenarios of sealed levels do not change (their wording is in recordings).

A change to a sealed level's meaning is a new spec version, with the old suite kept runnable.

## Runners: live and recorded

There is one runner, `run(&Model)`; the model decides what is exercised:

- **live**: `agent::model(..)` or `Model::new(provider, id)` calls the real API (needs keys; nightly
  for core protocols, weekly for profiles);
- **recorded**: `Cassette::replay(id)` replays a cassette (every PR, no keys); `Cassette::record(id)`
  makes one from a live run.

Recordings are the input (cassette format v1), so a recording made once stays a regression test of
the current code.

## Proving a level

A third-party provider, in its own tests:

```rust
agent::conformance!(Model::new(MyGateway::from_env(), ModelId::parse("gateway/qwen3")?), Level::Tools);
```

This defines a `#[test]` that runs the suite (on a Tokio current-thread runtime the `conformance`
feature brings), prints the report and fails unless the level is reached. `run(&model).await` and
`Report` serve those who want the report itself.

A built-in provider proves a level with a live recording in its directory: `tests/conformance.json`
(the cassette) and `tests/conformance.toml` (`model`, `level`). The repository's tests replay every
such recording and assert its level; a `level` in `models.toml` must be backed by one, or the build
fails. The framework's own contract cassettes, `openai_chat.json` and `anthropic_messages.json` in
`agent/testdata/conformance/v1/`, each reach L2.

## Feeding the public matrix

Every replayed or live run yields a `Report`: provider × model × level × verdicts. The docs site
(post-G1) publishes the matrix from the catalog levels, which are backed by recordings as above;
nightly live runs that fall below a stated level open an issue. The suite holds no presentation:
the report is data with a `Display`.
