# RFC 0005: per-tool approval

- Start date: 2026-12-17
- Status: accepted, amended (plan 3.4)
- Affects: public API (`Tool`, `Agent`), runtime semantics (when the approve hook is called)
- Answers: G1 question 1; friction 3.1 (`examples/FRICTION.md`)

## Summary

Let a tool say, where it is registered, that its calls need approval, and call the `approve` hook only
for those calls. Tools not marked run without asking. An agent where no tool is marked keeps today's
behavior: the hook sees every call.

## Motivation

Applications approve a few tools, not all. The coding app (reference app 3) wrote nine lines, an `Arc`
around its own closure and a name filter, only to reach the one tool that writes. The AI SDK puts
approval on the tool (`needsApproval: true` or a predicate). Today the decision "which tools need a
person" lives in a closure that has to repeat the tool names the registration already knows.

## Design

```rust
let agent = Agent::new(model)
    .tool(ReadFileTool)
    .tool(WriteFileTool.needs_approval())            // marked
    .tool(RunTool.needs_approval_if(|call| !call.args["command"].as_str().is_some_and(is_safe)))
    .approve(|call, _| async move { ask_the_user(call).await });
```

- `Tool::needs_approval(self) -> impl Tool` and `Tool::needs_approval_if(self, f) -> impl Tool`, where
  `f: Fn(&ToolCall) -> bool + Send + Sync + 'static`: defaulted trait methods returning a wrapper, as
  `describe` does. No new public type.
- The runtime asks the hook for a call when its tool is marked and its predicate (if any) holds.
- **Compatibility rule:** if *no* registered tool is marked, the hook is called for every call, as
  today. The first marked tool switches the agent to per-tool approval. A hook set while no tool is
  marked behaves exactly as now, so no existing program changes.
- A marked tool with no `approve` hook set: its calls are denied with the documented mechanism message
  `"approval required"`. Running them silently would defeat the mark; failing the run would make a
  missing hook a runtime error. (Alternative below.)
- The mark is the application's declaration, not the model's: it is not sent to the model.

The `ToolSpec` is unchanged. The mark lives on the registration (the `Tools` registry keeps it next to
the tool), so `Tool` implementors outside the crate need no change.

## Stability impact

Additive: two defaulted methods on `Tool`. Runtime semantics: the hook's timing is unchanged for
agents without marked tools; a new rule decides which calls reach it when tools are marked. The rule
goes into runtime.md's transition table and the run event tests.

## Alternatives

- **Keep one hook; add `.approve_only(&["write_file"], f)`.** Smaller, but names are repeated strings,
  and the predicate case (`amount > 1000`) still needs the general hook.
- **A flag on `ToolSpec`.** Puts application policy into the type sent to providers; rejected.
- **Marked tool without a hook fails at registration.** Impossible to check at compile time (hooks and
  tools are set in any order) and a startup check would need a `build()` step, which the API avoids.
- **Approval returned by the tool itself** (`Tool::call` asks). Mixes the tool's work with the
  application's policy; a shared tool could not be approved differently in two agents.

## Unresolved questions

- Should the switch be explicit (`.approve_marked(f)` vs `.approve(f)`) instead of inferred from
  whether any tool is marked? Explicit is clearer; inferred keeps one method.
- Wording of the mechanism message for a marked call with no hook.

## Amendment (plan 3.4)

Implemented as proposed, with the switch inferred (the first marked tool switches the agent to
per-tool approval). The predicate receives the call's arguments (`Fn(&Json) -> bool`) rather than the
whole `ToolCall`, since the tool is already known. The rule is read through a `#[doc(hidden)]`
defaulted method, `Tool::approval_rule`, which is not part of the stable API.
