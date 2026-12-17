# RFC 0008: sub-agents: typed input and nested events

- Start date: 2026-12-17
- Status: draft
- Affects: public API (`Agent::as_tool`, `Event`)
- Answers: G1 questions 4 and 7; friction 5.1–5.3

## Summary

- Keep nested events as `Event::ToolProgress` data in agent event wire v1 (no new variant), and add
  `Event::nested(&self) -> Option<Event<Message>>` to decode them.
- Mark nested events so a tool's own progress cannot be mistaken for one: the data is
  `{"nested": <event>}`.
- Add `Agent::as_tool_with::<I>(name, description, render)`: a sub-agent whose input is a typed `I:
  Deserialize + Schema`, rendered into its first message by the caller's `render: Fn(I) -> M`.

## Motivation

The research app decoded each nested event itself and could not tell a sub-agent's event from a tool
that happens to report JSON with a `type` field. Its researcher could only take a string, so a lead
that wanted to hand over a list of sources had to put them in prose.

## Design

```rust
// nested events
while let Some(event) = run.next().await {
    match event? {
        e if let Some(inner) = e.nested() => show_indented(inner),
        Event::Text(t) => print!("{t}"),
        _ => {}
    }
}

// typed input
#[derive(Deserialize, Schema)]
struct Brief { question: String, sources: Vec<String> }

let lead = Agent::new(model).tool(researcher.as_tool_with::<Brief>(
    "research",
    "Research a question in the given sources",
    |brief| Message::user(format!("{}\n\nSources:\n{}", brief.question, brief.sources.join("\n"))),
));
```

- `as_tool(name, description)` stays, equal to `as_tool_with::<Task>` with `{"task": string}`.
- The rendering closure is the application's: the framework writes no text into the sub-agent's input.
- `nested()` returns `None` for any `ToolProgress` whose data is not `{"nested": ..}`, and for a nested
  event that does not read (the error is not interesting to a UI; the raw data is still there).

## Stability impact

- **Wire:** nested data becomes `{"nested": <event>}` instead of the event itself. `as_tool` has not
  been released, so no reader depends on the old shape; after this RFC it is part of agent event wire
  v1 and gets a sample in `testdata/wire/v1/event/`.
- **API:** two additions (`Event::nested`, `Agent::as_tool_with`).

## Alternatives

- **An `Event::Nested { id, event: Box<Event> }` variant.** Clear in Rust, but a recursive variant in
  the main event type, a new wire type, and a second path besides progress for the same data.
- **Leave decoding to applications.** Cheap for us, eight lines in every UI, and ambiguous.

## Unresolved questions

- `as_tool_with` or a builder (`agent.as_tool(..).input::<Brief>(render)`)?
