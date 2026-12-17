# RFC 0009: history turns

- Start date: 2026-12-17
- Status: accepted, amended (plan 3.3)
- Affects: public API (`core`), runtime semantics (checking a compacted history)
- Answers: friction 3.2

## Summary

- Add `agent::core::turns(&[M]) -> Vec<Range<usize>>`: a history split at turn boundaries, so a
  compaction keeps or drops whole turns.
- Check what the `compact` hook returns: a history that leaves a tool result without its call, or a
  client tool call without its result, is refused and the run continues with the uncompacted history,
  emitting no `Compacted`.

## Motivation

The coding app's compaction had to know a protocol rule: a kept tail must start at a user message, or
a tool result is separated from its call and the next request is rejected by every vendor. The rule is
the library's knowledge; today nothing enforces it and nothing helps.

## Design

```rust
.compact(|history: Vec<Message>| async move {
    let turns = agent::core::turns(&history);              // [0..1), [1..4), [4..9), …
    (turns.len() > 20).then(|| keep(&history, &turns[..1], &turns[turns.len() - 10..]))
})
```

- A turn starts at a user message (or steering) and runs to the next one; `turns` is pure and works on
  `AppMessage` through `to_llm`.
- The check is a documented rule of the `compact` timing in runtime.md: a refused compaction is
  reported as `Event::Raw` with kind `compaction_refused` and the reason, so it is visible without a new
  variant (an RFC can promote it).

## Stability impact

Additive function. Semantics: compactions that today produce an invalid history and fail on the next
request are refused instead; no valid compaction changes.

## Alternatives

- **Only the helper, no check.** Leaves the failure at the vendor, one request later, with the vendor's
  wording.
- **Repair the history** (drop orphaned results). Silent data loss; the hook's author should decide.

## Unresolved questions

- Whether the refusal deserves a real event variant rather than `Raw`.

## Amendment (plan 3.3)

Implemented with two changes: the check covers every replaced history, from `compact` and from the
new `prepare` hook; and a refusal is reported as `Event::Warning` (added by RFC 0010), not as
`Event::Raw` with kind `compaction_refused`. `turns` lives at `agent::core::turns`.
