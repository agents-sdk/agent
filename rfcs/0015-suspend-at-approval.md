# RFC 0015: suspend at approval

- Start date: 2026-12-19
- Status: accepted (plan 4.3)
- Affects: public API (`Approval::Suspend`, `Outcome::Suspended`, `Undelivered::Suspended`,
  `Event::Suspended`, `Entry::Suspended`, `Checkpoint::{awaiting, decide}`), wire format (the
  `suspended` event, entry and outcome; checkpoint `awaiting`; wire v1)
- Builds on: RFC 0014 (journal, checkpoints, resume)
- Prior art: pi durable (parked calls run no tool code until decided); AI SDK `needsApproval` (the
  step ends with approval requests; the next call carries the responses); LangGraph `interrupt()`
  (the graph stops at the node; `Command(resume=..)` continues from the checkpoint); OpenAI Agents
  SDK (`result.interruptions`, `state.approve(item)` / `reject`, `Runner.run(agent, state)`)

## Summary

The `approve` hook can answer **`Approval::Suspend`**: "a person decides, later". The turn's other
calls run; then the run ends with `Outcome::Suspended`, its turn open, and emits
**`Event::Suspended(checkpoint)`**. Nothing waits in the process. The application stores the
checkpoint, asks the person, applies the answer with **`checkpoint.decide(id, approval)`**, and
continues with `agent.resume(checkpoint)?` (RFC 0014).

## Motivation

Today an approval that needs a person holds the run open: the hook's future waits, with the model
call's state, the tool tasks and the process, for as long as the person takes. That is fine for a
terminal agent and wrong for a server: a person answers tomorrow, the process is redeployed tonight.
Every framework with human-in-the-loop at scale ends the run at that point and continues from saved
state (prior art). RFC 0014 already gives the saved state and the continuation; what is missing is a
way for the hook to say "not now" and for the run to end cleanly with the turn open.

## Design

```rust
pub enum Approval { Allow, Deny { reason }, Rewrite { args }, Suspend }
pub enum Outcome { /* … */ Suspended }
pub enum Undelivered { Aborted, Failed, Suspended }
pub enum Event<M> { /* … */ Suspended(Checkpoint<M>) }
pub enum Entry<M> { /* … */ Suspended { calls: Vec<ToolCallId> } }

impl<M> Checkpoint<M> {
    pub fn awaiting(&self) -> Vec<&ToolCall>;
    pub fn decide(self, id: impl Into<ToolCallId>, approval: Approval) -> Self;
}
```

### The run

When the turn's last decision arrives and at least one call is suspended:

1. with a journal: `Response` (every call), `Suspended { calls }`, then the denied calls' `Finished`;
2. the allowed calls run as usual (`Started`, `Finished`);
3. when every call is answered or suspended: `TurnDone` (the turn's model call is done; its usage
   counts), `Event::Suspended(checkpoint)`, then `Finish(Suspended)`.

The turn is not committed: a history never holds a call without its result. For the same reason,
steering and follow-ups still queued when the run suspends are not committed after it; their
senders get `Delivery::NotDelivered { reason: Undelivered::Suspended }` and send again after
resuming. `finish_turn` is not called: the turn has not finished.

In the `approve` layers, `Suspend` ends the chain like `Deny`: a layer that wants a person has
decided for this run.

### The checkpoint

The event's checkpoint is the run's own state: history, counters, and the open turn with its
results and the waiting calls. With a journal, folding the entries gives the same value. It
serializes (wire v1), so the application may store either.

`decide(id, approval)` applies a decision to a waiting call: `Allow` lets it run on resume,
`Rewrite` lets it run with the new arguments (in the turn's calls and its message, so the history
records what ran), `Deny` settles it with an error result carrying the reason verbatim, `Suspend`
leaves it waiting. A call no one decided makes `resume` return `InvalidRequest` naming it, before
anything runs, as an unsettled in-doubt call does (RFC 0014).

### Resume

Unchanged from RFC 0014, plus one rule that fixes a gap there too: **a resumed run with a journal
records its open turn again before anything runs** (`Response`, then a `Finished` per kept result).
Decisions and settlements happen outside the run, in the application's copy of the checkpoint; this
puts them in the journal, so a crash right after resuming does not ask the person again or lose a
settled result.

## Stability impact

- Additive variants on non-exhaustive enums; two new `Checkpoint` methods.
- Wire v1: the `suspended` event (`checkpoint`), entry (`calls`) and outcome; checkpoint `awaiting`
  (absent when empty). A `suspended` event whose checkpoint does not read is an error, not `Raw`:
  it is state to resume from.
- Semantics: no change for a hook that never answers `Suspend`. A finished call is no longer kept in
  a checkpoint's `started` set (it was never in doubt); older checkpoints that list one still read
  and mean the same.
- No defaults, no text: the person, the store and the waiting time are the application's.

## Alternatives

- **Keep the run waiting in the hook.** Works without this RFC, and stays available; it ties the
  decision to the process's lifetime.
- **Suspend the whole turn, running nothing.** Simpler, but a read the person does not need to see
  would wait for them too. AI SDK and OpenAI Agents run the calls that need no approval; so does
  this.
- **Commit the turn with placeholder results.** Breaks "results are what ran" and makes the model
  see text the framework wrote.
- **Return the checkpoint in `Summary`.** `Summary` is not generic over the message type, and events
  are the only outward interface; `Event::Suspended` reaches every subscriber, the persistence layer
  included.
- **Require a journal.** A simple human-in-the-loop server stores one value per suspension; the event
  gives it without a journal. With a journal, both agree.

## Unresolved questions

- **Suspending at other points** (a tool that needs input mid-call, `finish_turn`). Not needed by
  the prior art's common case; each would be its own timing, so its own RFC.
- **`prompt` and suspension.** A stateful `Agent`'s conversation keeps the history up to the
  suspended turn; continuing is `resume`, which is stateless. Whether `Agent` should take the
  resumed run's commits back into its conversation is left to G1.
