//! The run state machine (`runtime.md`). Pure: values in, values out.
//!
//! Every behavior of a run is a row of the transition table in `docs/design/runtime.md`; this file is
//! that table. The shell (`drive`) only feeds inputs and carries out effects.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use super::approval::{APPROVAL_REQUIRED, Approval};
use super::context::RunContext;
use super::delivery::{Delivery, Ticket, Undelivered};
use super::event::{Event, Outcome, Summary};
use super::history;
use super::journal::{Checkpoint, Entry, OpenTurn};
use super::message::AppMessage;
use super::prepare::{Prepared, Upcoming};
use super::resume::Resumed;
use super::tools::ApprovalRule;
use super::turn::{Decision, Turn};
use crate::ai::Model;
use crate::ai::accumulate::Accumulator;
use crate::provider::{
    Content, Error, Executor, Json, Message, ModelId, Request, Role, StopReason, StreamEvent,
    ToolCall, ToolCallId, ToolResult, ToolSpec, Usage, Warning,
};

/// Fixed for the whole run.
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, one per hook the agent has; not states of one thing"
)]
pub(crate) struct Config {
    pub(crate) model: ModelId,
    pub(crate) system: Option<String>,
    pub(crate) tools: Vec<ToolSpec>,
    /// `None`: no limit.
    pub(crate) max_turns: Option<u32>,
    /// Which tool calls go through the `approve` hook.
    pub(crate) approval: Approvals,
    /// Whether the `compact` / `prepare` hooks run before every model call.
    pub(crate) preparing: bool,
    /// Whether the `finish_turn` hook decides after every turn.
    pub(crate) deciding: bool,
    /// Whether the `repair` hook sees tool calls that cannot run as written.
    pub(crate) repairing: bool,
    /// The tools whose calls run alone.
    pub(crate) exclusive: BTreeSet<String>,
    /// The most tool calls running at once; `None`: no limit.
    pub(crate) tool_concurrency: Option<usize>,
    /// Whether the `journal` hook records the run's durable boundaries.
    pub(crate) journaling: bool,
}

/// The error text of a tool call in a response cut off by the output limit: its arguments may be
/// incomplete, so it is not run. A mechanism message (`architecture.md`, rule 2).
/// Which tool calls go through the `approve` hook.
#[derive(Clone, Default)]
pub(crate) enum Approvals {
    /// None: no hook, and no tool is marked.
    #[default]
    Off,
    /// Every call (an `approve` hook, no tool marked).
    All,
    /// The calls of marked tools whose rule holds for their arguments (RFC 0005). `hook`: whether
    /// there is an `approve` hook; without one, such calls are denied with `APPROVAL_REQUIRED`.
    Marked {
        rules: BTreeMap<String, ApprovalRule>,
        hook: bool,
    },
}

impl std::fmt::Debug for Approvals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Approvals::Off => f.write_str("Off"),
            Approvals::All => f.write_str("All"),
            Approvals::Marked { rules, hook } => f
                .debug_struct("Marked")
                .field("tools", &rules.keys().collect::<Vec<_>>())
                .field("hook", hook)
                .finish(),
        }
    }
}

/// The start of the warning for a history from `compact` or `prepare` that breaks the rule every
/// history keeps (a mechanism message).
pub(crate) const REFUSED_HISTORY: &str =
    "the replaced history was refused, the run goes on with the one it had";

pub(crate) const TRUNCATED_CALL: &str =
    "not run: the response hit the output token limit, so the arguments may be incomplete";

/// What a finished tool call hands back to the machine.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolDone {
    pub(crate) result: ToolResult,
    /// The tool asked to end the run (`Output::terminate`).
    pub(crate) terminate: bool,
}

impl From<ToolResult> for ToolDone {
    fn from(result: ToolResult) -> Self {
        Self {
            result,
            terminate: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Input<M> {
    /// Begin: commit these messages (none for a stateless run), then call the model.
    Start(Vec<M>),
    /// The answer of the `compact` and `prepare` hooks: changes to the next model call, if any.
    Prepared(Option<Prepared<M>>),
    Model(StreamEvent),
    ModelFailed(Error),
    ToolFinished(ToolCallId, ToolDone),
    /// The `finish_turn` hook's answer.
    Decided(Option<Decision<M>>),
    /// The `repair` hook's answer for one call: a replacement, or `None` to leave it.
    Repaired(ToolCallId, Option<ToolCall>),
    Approval(ToolCallId, Approval),
    /// A running tool reported progress.
    Progress(ToolCallId, Json),
    /// A hook the run cannot go on without failed (the `journal` hook, for a finished call).
    Failed(Error),
    /// Go on from a checkpoint: take up its open turn (run its unfinished calls, then end it), or
    /// with none open, call the model.
    Resume(Option<Resumed>),
    /// A message for before the next model call.
    Steer(Ticket, M),
    /// A steer that also makes the model call in flight again, if it has produced nothing yet.
    Interrupt(Ticket, M),
    /// A message for when the run would complete.
    FollowUp(Ticket, M),
    /// The shell aborts by dropping the drive future; this input is for callers that drive `step`
    /// themselves, and for tests.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the shell cancels by dropping; only tests drive `step` by hand"
        )
    )]
    Abort,
}

#[derive(Clone, Debug)]
pub(crate) enum Effect<M> {
    /// Send this request, to this model instead of the agent's when one is given.
    CallModel(Request, Option<Model>),
    /// Run the `compact` and `prepare` hooks on the upcoming call, then answer with
    /// `Input::Prepared`.
    Prepare(Upcoming<M>),
    /// Run the `repair` hook on each call, with what is wrong with it; each answers with
    /// `Input::Repaired`.
    Repair(Vec<(ToolCall, String)>),
    AskApproval(Vec<ToolCall>),
    RunTools(Vec<(ToolCall, u32)>),
    /// Run the `finish_turn` hook on this turn, then answer with `Input::Decided`.
    FinishTurn(Turn),
    Emit(Event<M>),
    /// Tell the senders of these queued messages what became of them.
    Report(Vec<Ticket>, Delivery),
    /// Run the `journal` hook on this entry and wait for it; an error fails the run.
    Journal(Entry<M>),
    Finish(Summary),
    Fail(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    /// Waiting for the `compact` and `prepare` hooks.
    Preparing,
    Calling,
    Approving,
    RunningTools,
    /// Waiting for the `repair` hook.
    Repairing,
    /// Waiting for the `finish_turn` hook.
    Deciding,
    Done,
}

#[derive(Clone, Debug)]
pub(crate) struct RunState<M> {
    config: Arc<Config>,
    /// The application's values for this run; handed to the hooks that receive a turn or a call.
    context: RunContext,
    history: Vec<M>,
    phase: Phase,
    response: Accumulator,
    /// The current turn's client tool calls, in the order the model asked for them.
    calls: Vec<ToolCall>,
    results: BTreeMap<ToolCallId, ToolResult>,
    /// Allowed calls of the current turn not started yet, in the model's order.
    queue: VecDeque<ToolCall>,
    /// Calls of the current turn running now.
    running: BTreeSet<ToolCallId>,
    /// Whether the call running now runs alone.
    running_exclusive: bool,
    /// The IDs of the tool calls streaming in the current response, by block index.
    streaming: BTreeMap<u32, ToolCallId>,
    /// The calls of the current turn waiting for the `repair` hook.
    repairing: BTreeSet<ToolCallId>,
    /// The calls of the current turn whose tool asked to end the run.
    terminating: BTreeSet<ToolCallId>,
    decided: BTreeMap<ToolCallId, Approval>,
    steer: Vec<(Ticket, M)>,
    follow_up: Vec<(Ticket, M)>,
    /// An interrupt arrived while the hooks prepared the next call: prepare it again.
    interrupting: bool,
    turns: u32,
    usage: Usage,
    /// The last complete assistant message.
    last: Message,
    /// The attempt of each call a resumed run runs again; a call not here runs as attempt 1.
    attempts: BTreeMap<ToolCallId, u32>,
    /// The calls of the turn the `approve` hook suspended: they wait for a decision outside the run.
    suspended: BTreeSet<ToolCallId>,
}

impl<M: AppMessage> RunState<M> {
    /// The state with the run's context, known when the run is first polled.
    pub(crate) fn with_context(mut self, context: RunContext) -> Self {
        self.context = context;
        self
    }

    pub(crate) fn new(config: Arc<Config>, history: Vec<M>) -> Self {
        Self {
            config,
            context: RunContext::new(),
            history,
            phase: Phase::Idle,
            response: Accumulator::new(),
            calls: Vec::new(),
            results: BTreeMap::new(),
            queue: VecDeque::new(),
            running: BTreeSet::new(),
            running_exclusive: false,
            streaming: BTreeMap::new(),
            repairing: BTreeSet::new(),
            terminating: BTreeSet::new(),
            decided: BTreeMap::new(),
            steer: Vec::new(),
            follow_up: Vec::new(),
            interrupting: false,
            turns: 0,
            usage: Usage::default(),
            last: Message::new(Role::Assistant, Vec::new()),
            attempts: BTreeMap::new(),
            suspended: BTreeSet::new(),
        }
    }

    /// The state of a resumed run before its first input: the checkpoint's counters.
    pub(crate) fn resumed(mut self, turns: u32, usage: Usage) -> Self {
        self.turns = turns;
        self.usage = usage;
        self
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }
}

/// Reports what became of queued messages, if there are any.
fn report<M>(tickets: Vec<Ticket>, delivery: Delivery, fx: &mut Vec<Effect<M>>) {
    if !tickets.is_empty() {
        fx.push(Effect::Report(tickets, delivery));
    }
}

/// One transition. Never panics; an input that does not fit the phase changes nothing.
pub(crate) fn step<M: AppMessage>(
    mut state: RunState<M>,
    input: Input<M>,
) -> (RunState<M>, Vec<Effect<M>>) {
    let mut fx = Vec::new();
    match (state.phase, input) {
        (Phase::Done, _) => {}
        (phase, Input::Abort) => {
            // Only a response being received is unfinished; everything else was already counted.
            let summary = state.summary(Outcome::Aborted, phase == Phase::Calling);
            state.phase = Phase::Done;
            let lost = state.take_queued().into_iter().map(|(t, _)| t).collect();
            report(lost, Delivery::not_delivered(Undelivered::Aborted), &mut fx);
            fx.push(Effect::Finish(summary));
        }
        (Phase::Idle, Input::Start(messages)) => {
            if !messages.is_empty() {
                state.commit(messages, &mut fx);
            }
            state.call_model(&mut fx);
        }
        (Phase::Idle, Input::Resume(resumed)) => state.resume(resumed, &mut fx),
        (Phase::Preparing, Input::Prepared(_)) if state.interrupting => state.restart(&mut fx),
        (Phase::Preparing, Input::Prepared(changes)) => state.request_model(changes, &mut fx),
        (Phase::Calling, Input::Interrupt(ticket, m)) if !state.response.has_output() => {
            state.steer.push((ticket, m));
            state.restart(&mut fx);
        }
        (Phase::Preparing, Input::Interrupt(ticket, m)) => {
            state.steer.push((ticket, m));
            state.interrupting = true;
        }
        (Phase::Calling, Input::Model(event)) => state.on_model(event, &mut fx),
        (Phase::Calling, Input::ModelFailed(err)) | (_, Input::Failed(err)) => {
            state.phase = Phase::Done;
            fx.push(Effect::Fail(err));
        }
        (Phase::Approving, Input::Approval(id, decision)) => {
            state.on_approval(id, decision, &mut fx);
        }
        (Phase::RunningTools, Input::ToolFinished(id, done)) => {
            state.on_tool_finished(id, done, &mut fx);
        }
        (Phase::Deciding, Input::Decided(decision)) => state.decide(decision, &mut fx),
        (Phase::Repairing, Input::Repaired(id, call)) => state.on_repaired(id, call, &mut fx),
        (Phase::RunningTools, Input::Progress(id, data)) => {
            if state.calls.iter().any(|c| c.id == id) && !state.results.contains_key(&id) {
                fx.push(Effect::Emit(Event::ToolProgress { id, data }));
            }
        }
        (
            Phase::Preparing
            | Phase::Calling
            | Phase::Approving
            | Phase::Repairing
            | Phase::RunningTools
            | Phase::Deciding,
            Input::Steer(ticket, m) | Input::Interrupt(ticket, m),
        ) => {
            // Tools and hooks are never interrupted: the message waits for the turn's end.
            state.steer.push((ticket, m));
        }
        (
            Phase::Preparing
            | Phase::Calling
            | Phase::Approving
            | Phase::Repairing
            | Phase::RunningTools
            | Phase::Deciding,
            Input::FollowUp(ticket, m),
        ) => {
            state.follow_up.push((ticket, m));
        }
        _ => {}
    }
    (state, fx)
}

impl<M: AppMessage> RunState<M> {
    fn on_model(&mut self, event: StreamEvent, fx: &mut Vec<Effect<M>>) {
        self.response = std::mem::take(&mut self.response).apply(&event);
        match event {
            StreamEvent::TextDelta { text, .. } => fx.push(Effect::Emit(Event::Text(text))),
            StreamEvent::ReasoningDelta { text, .. } => {
                fx.push(Effect::Emit(Event::Thinking(text)));
            }
            StreamEvent::BlockDone {
                content: Content::ToolCall(call),
                ..
            } => fx.push(Effect::Emit(Event::ToolCall(call))),
            StreamEvent::ToolCallStart { index, id, .. } => {
                self.streaming.insert(index, id);
            }
            StreamEvent::ToolCallDelta { index, json } => {
                if let Some(id) = self.streaming.get(&index) {
                    fx.push(Effect::Emit(Event::ToolInput {
                        id: id.clone(),
                        delta: json,
                    }));
                }
            }
            StreamEvent::Unknown(unknown) => fx.push(Effect::Emit(Event::Raw(unknown))),
            StreamEvent::Warning(warning) => fx.push(Effect::Emit(Event::Warning(warning))),
            StreamEvent::Stop { .. } => self.on_model_stop(fx),
            _ => {}
        }
    }

    fn on_model_stop(&mut self, fx: &mut Vec<Effect<M>>) {
        self.turns += 1;
        self.last = self.response.message();
        self.calls = self
            .last
            .tool_calls()
            .filter(|c| c.executor == Executor::Client)
            .cloned()
            .collect();
        self.results.clear();
        self.terminating.clear();
        self.decided.clear();
        self.repairing.clear();
        self.queue.clear();
        self.running.clear();
        self.running_exclusive = false;
        if self.calls.is_empty() {
            self.end_of_turn(fx);
        } else if self.response.stop_reason() == Some(&StopReason::MaxTokens) {
            // Cut off by the output limit: any call may carry truncated arguments. None runs; each
            // gets an error result, and the model sees why.
            for call in &self.calls {
                let result = ToolResult::error(call.id.clone(), TRUNCATED_CALL);
                fx.push(Effect::Emit(Event::ToolResult(result.clone())));
                self.results.insert(call.id.clone(), result);
            }
            self.end_of_turn(fx);
        } else {
            let broken: Vec<(ToolCall, String)> = if self.config.repairing {
                self.calls
                    .iter()
                    .filter_map(|c| self.problem(c).map(|p| (c.clone(), p)))
                    .collect()
            } else {
                Vec::new()
            };
            if broken.is_empty() {
                self.dispatch(fx);
            } else {
                self.phase = Phase::Repairing;
                self.repairing = broken.iter().map(|(c, _)| c.id.clone()).collect();
                fx.push(Effect::Repair(broken));
            }
        }
    }

    /// What keeps a call from running as written: a name no tool of the agent has, or arguments
    /// that are not a JSON object (text that did not parse is kept as a string).
    fn problem(&self, call: &ToolCall) -> Option<String> {
        if !self.config.tools.iter().any(|t| t.name == call.name) {
            Some(format!("unknown tool `{}`", call.name))
        } else if !call.args.is_object() {
            Some(format!(
                "the arguments of `{}` are not a JSON object",
                call.name
            ))
        } else {
            None
        }
    }

    fn on_repaired(&mut self, id: ToolCallId, call: Option<ToolCall>, fx: &mut Vec<Effect<M>>) {
        if !self.repairing.remove(&id) {
            return;
        }
        if let Some(mut call) = call {
            call.id = id;
            call.executor = Executor::Client;
            self.replace_call(&call);
        }
        if self.repairing.is_empty() {
            self.dispatch(fx);
        }
    }

    /// Puts `call` in place of the call with its ID, in the turn's calls and in its message, so
    /// the history records what runs.
    fn replace_call(&mut self, call: &ToolCall) {
        if let Some(slot) = self.calls.iter_mut().find(|c| c.id == call.id) {
            slot.clone_from(call);
        }
        for content in &mut self.last.content {
            if let Content::ToolCall(slot) = content {
                if slot.id == call.id {
                    slot.clone_from(call);
                }
            }
        }
    }

    /// The calls go to approval, or straight to the tools.
    fn dispatch(&mut self, fx: &mut Vec<Effect<M>>) {
        let config = Arc::clone(&self.config);
        let ask: Vec<ToolCall> = match &config.approval {
            Approvals::Off => Vec::new(),
            Approvals::All => self.calls.clone(),
            Approvals::Marked { rules, hook } => {
                let mut ask = Vec::new();
                for call in self.calls.clone() {
                    let needs = rules.get(&call.name).is_some_and(|rule| rule(&call.args));
                    if !needs {
                        self.decided.insert(call.id.clone(), Approval::Allow);
                    } else if *hook {
                        ask.push(call);
                    } else {
                        let denial = Approval::deny(APPROVAL_REQUIRED);
                        self.decide_call(call.id, denial, fx);
                    }
                }
                ask
            }
        };
        if ask.is_empty() {
            for call in &self.calls {
                self.decided
                    .entry(call.id.clone())
                    .or_insert(Approval::Allow);
            }
            self.after_decisions(fx);
        } else {
            self.phase = Phase::Approving;
            fx.push(Effect::AskApproval(ask));
        }
    }

    fn on_approval(&mut self, id: ToolCallId, decision: Approval, fx: &mut Vec<Effect<M>>) {
        if !self.calls.iter().any(|c| c.id == id) || self.decided.contains_key(&id) {
            return;
        }
        self.decide_call(id, decision, fx);
        self.after_decisions(fx);
    }

    /// Records one call's decision: a denial is its result; a rewrite replaces its arguments.
    fn decide_call(&mut self, id: ToolCallId, decision: Approval, fx: &mut Vec<Effect<M>>) {
        let decision = match decision {
            Approval::Deny { reason } => {
                let result = ToolResult::error(id.clone(), reason.clone());
                fx.push(Effect::Emit(Event::ToolResult(result.clone())));
                self.results.insert(id.clone(), result);
                Approval::deny(reason)
            }
            Approval::Rewrite { args } => {
                if let Some(call) = self.calls.iter().find(|c| c.id == id) {
                    let mut call = call.clone();
                    call.args = args;
                    self.replace_call(&call);
                }
                Approval::Allow
            }
            other => other,
        };
        self.decided.insert(id, decision);
    }

    /// Once every call is decided, the allowed ones run.
    fn after_decisions(&mut self, fx: &mut Vec<Effect<M>>) {
        if self.decided.len() < self.calls.len() {
            return;
        }
        let allowed: Vec<ToolCall> = self
            .calls
            .iter()
            .filter(|c| matches!(self.decided.get(&c.id), Some(Approval::Allow)))
            .cloned()
            .collect();
        self.suspended = self
            .calls
            .iter()
            .filter(|c| matches!(self.decided.get(&c.id), Some(Approval::Suspend)))
            .map(|c| c.id.clone())
            .collect();
        if allowed.is_empty() && self.suspended.is_empty() {
            self.end_of_turn(fx);
            return;
        }
        if self.config.journaling {
            self.journal_response(fx);
        }
        if allowed.is_empty() {
            self.suspend(fx);
        } else {
            self.phase = Phase::RunningTools;
            self.queue = allowed.into();
            self.schedule(fx);
        }
    }

    /// Ends the run with its turn open: the calls the `approve` hook suspended wait for decisions
    /// made outside it. The turn's model call is done, so its usage counts and `TurnDone` comes now;
    /// the checkpoint is what `Agent::resume` continues from.
    fn suspend(&mut self, fx: &mut Vec<Effect<M>>) {
        let turn_usage = self.response.usage().clone();
        self.usage = std::mem::take(&mut self.usage) + turn_usage.clone();
        fx.push(Effect::Emit(Event::TurnDone { usage: turn_usage }));
        let open = OpenTurn {
            message: self.last.clone(),
            calls: self.calls.clone(),
            started: BTreeMap::new(),
            results: self.results.clone(),
            terminating: self.terminating.clone(),
            awaiting: self.suspended.clone(),
        };
        let checkpoint = Checkpoint::from_parts(
            self.history.clone(),
            self.turns,
            self.usage.clone(),
            Some(open),
        );
        fx.push(Effect::Emit(Event::Suspended(checkpoint)));
        self.finish(Outcome::Suspended, fx);
    }

    /// The turn's `Response` entry, then the results of its denied calls: everything a resumed run
    /// needs before any of the turn's calls starts.
    fn journal_response(&self, fx: &mut Vec<Effect<M>>) {
        fx.push(Effect::Journal(Entry::Response {
            turn: self.turns,
            message: self.last.clone(),
            calls: self.calls.clone(),
            usage: self.usage.clone() + self.response.usage().clone(),
        }));
        if !self.suspended.is_empty() {
            let calls = self
                .calls
                .iter()
                .filter(|c| self.suspended.contains(&c.id))
                .map(|c| c.id.clone())
                .collect();
            fx.push(Effect::Journal(Entry::Suspended { calls }));
        }
        for call in &self.calls {
            if let Some(result) = self.results.get(&call.id) {
                fx.push(Effect::Journal(Entry::Finished {
                    result: result.clone(),
                    terminate: false,
                }));
            }
        }
    }

    /// Starts the queued calls that may run now, in order: none while an exclusive call runs; an
    /// exclusive call only when nothing runs; never more than the concurrency limit, when there is
    /// one. A call that cannot start yet holds back the ones after it.
    /// Takes up a checkpoint's open turn: its decisions were made and its `Response` journaled
    /// before the crash, so the unfinished calls run at once, and the turn ends as any turn does.
    fn resume(&mut self, resumed: Option<Resumed>, fx: &mut Vec<Effect<M>>) {
        // An open turn has not finished: its `TurnDone` comes from this run.
        let open = u32::from(resumed.is_some());
        fx.push(Effect::Emit(Event::Resumed {
            turns: self.turns.saturating_sub(open),
            usage: self.usage.clone(),
        }));
        let Some(Resumed {
            message,
            calls,
            results,
            terminating,
            attempts,
        }) = resumed
        else {
            self.call_model(fx);
            return;
        };
        // Decisions and settlements made outside the run are recorded before anything runs: the
        // open turn again, with every result it keeps.
        if self.config.journaling {
            fx.push(Effect::Journal(Entry::Response {
                turn: self.turns,
                message: message.clone(),
                calls: calls.clone(),
                usage: self.usage.clone(),
            }));
            for call in &calls {
                if let Some(result) = results.get(&call.id) {
                    fx.push(Effect::Journal(Entry::Finished {
                        result: result.clone(),
                        terminate: terminating.contains(&call.id),
                    }));
                }
            }
        }
        // The turn as a new subscriber needs it: every call, and the results kept from before.
        for call in &calls {
            fx.push(Effect::Emit(Event::ToolCall(call.clone())));
            if let Some(result) = results.get(&call.id) {
                fx.push(Effect::Emit(Event::ToolResult(result.clone())));
            }
        }
        self.queue = calls
            .iter()
            .filter(|c| attempts.contains_key(&c.id))
            .cloned()
            .collect();
        self.last = message;
        self.calls = calls;
        self.results = results;
        self.terminating = terminating;
        self.attempts = attempts;
        if self.queue.is_empty() {
            self.end_of_turn(fx);
        } else {
            self.phase = Phase::RunningTools;
            self.schedule(fx);
        }
    }

    fn schedule(&mut self, fx: &mut Vec<Effect<M>>) {
        let mut start = Vec::new();
        while let Some(next) = self.queue.front() {
            let exclusive = self.config.exclusive.contains(&next.name);
            let busy = !self.running.is_empty();
            let full = self
                .config
                .tool_concurrency
                .is_some_and(|limit| self.running.len() >= limit);
            if self.running_exclusive || (exclusive && busy) || full {
                break;
            }
            let Some(call) = self.queue.pop_front() else {
                break;
            };
            self.running.insert(call.id.clone());
            self.running_exclusive = exclusive;
            let attempt = self.attempts.remove(&call.id).unwrap_or(1);
            start.push((call, attempt));
            if exclusive {
                break;
            }
        }
        if !start.is_empty() {
            fx.push(Effect::RunTools(start));
        }
    }

    fn on_tool_finished(&mut self, id: ToolCallId, done: ToolDone, fx: &mut Vec<Effect<M>>) {
        if !self.calls.iter().any(|c| c.id == id) || self.results.contains_key(&id) {
            return;
        }
        fx.push(Effect::Emit(Event::ToolResult(done.result.clone())));
        if done.terminate {
            self.terminating.insert(id.clone());
        }
        if self.running.remove(&id) && self.running.is_empty() {
            self.running_exclusive = false;
        }
        self.results.insert(id, done.result);
        if self.results.len() + self.suspended.len() == self.calls.len() {
            if self.suspended.is_empty() {
                self.end_of_turn(fx);
            } else {
                self.suspend(fx);
            }
        } else {
            self.schedule(fx);
        }
    }

    /// The end-of-turn rule from `runtime.md`.
    fn end_of_turn(&mut self, fx: &mut Vec<Effect<M>>) {
        let results: Vec<ToolResult> = self
            .calls
            .iter()
            .filter_map(|c| self.results.get(&c.id).cloned())
            .collect();
        let mut committed = vec![M::from(self.last.clone())];
        if !self.calls.is_empty() {
            let content = results.iter().cloned().map(Content::ToolResult).collect();
            committed.push(M::from(Message::new(Role::Tool, content)));
        }
        // Counted before the commit, so its journal entry carries the turn's usage.
        let turn_usage = self.response.usage().clone();
        self.usage = std::mem::take(&mut self.usage) + turn_usage.clone();
        self.commit(committed, fx);
        fx.push(Effect::Emit(Event::TurnDone {
            usage: turn_usage.clone(),
        }));

        if self.config.deciding {
            self.phase = Phase::Deciding;
            fx.push(Effect::FinishTurn(Turn {
                number: self.turns,
                message: self.last.clone(),
                results,
                usage: turn_usage,
                terminate: self.batch_terminates(),
                context: self.context.clone(),
            }));
        } else {
            self.decide(None, fx);
        }
    }

    /// Whether every tool call of the turn asked to end the run; a turn without calls never does.
    fn batch_terminates(&self) -> bool {
        !self.calls.is_empty() && self.calls.iter().all(|c| self.terminating.contains(&c.id))
    }

    /// The rest of the end-of-turn rule, with the `finish_turn` hook's decision (`None` without a
    /// hook, or when it keeps the loop's rule).
    fn decide(&mut self, decision: Option<Decision<M>>, fx: &mut Vec<Effect<M>>) {
        let tools_ran = !self.calls.is_empty();
        let mut prepared = Vec::new();
        match decision {
            Some(Decision::Stop) => {
                self.finish(Outcome::Stopped, fx);
                return;
            }
            Some(Decision::Continue(messages)) => prepared = messages,
            None => {
                if self.batch_terminates() {
                    self.finish(Outcome::Terminated, fx);
                    return;
                }
                let proceed = tools_ran || !self.steer.is_empty() || !self.follow_up.is_empty();
                if !proceed {
                    self.finish(Outcome::Completed, fx);
                    return;
                }
            }
        }
        if self.config.max_turns.is_some_and(|max| self.turns >= max) {
            self.finish(Outcome::MaxTurns, fx);
            return;
        }
        let mut queued = std::mem::take(&mut self.steer);
        if !tools_ran && prepared.is_empty() && queued.is_empty() {
            queued = std::mem::take(&mut self.follow_up);
        }
        self.deliver(prepared, queued, fx);
        self.call_model(fx);
    }

    /// Commits `messages`, then the queued ones, in one commit, and reports the queued ones as
    /// delivered to the next model call.
    fn deliver(&mut self, mut messages: Vec<M>, queued: Vec<(Ticket, M)>, fx: &mut Vec<Effect<M>>) {
        let tickets: Vec<Ticket> = queued.iter().map(|(t, _)| *t).collect();
        messages.extend(queued.into_iter().map(|(_, m)| m));
        if !messages.is_empty() {
            self.commit(messages, fx);
        }
        let turn = self.turns + 1;
        report(tickets, Delivery::Delivered { turn }, fx);
    }

    /// An interrupt: the call in flight (or being prepared) is dropped and the next one is
    /// prepared with the queued steering. Usage the dropped call already reported still counts.
    fn restart(&mut self, fx: &mut Vec<Effect<M>>) {
        if self.phase == Phase::Calling {
            self.usage = std::mem::take(&mut self.usage) + self.response.usage().clone();
            self.response = Accumulator::new();
        }
        self.interrupting = false;
        let queued = std::mem::take(&mut self.steer);
        self.deliver(Vec::new(), queued, fx);
        self.call_model(fx);
    }

    /// Every queued message, steering first, in arrival order within each queue.
    fn take_queued(&mut self) -> Vec<(Ticket, M)> {
        let mut queued = std::mem::take(&mut self.steer);
        queued.append(&mut self.follow_up);
        queued
    }

    /// Before every model call the `compact` and `prepare` hooks, when there are any, see it.
    fn call_model(&mut self, fx: &mut Vec<Effect<M>>) {
        if self.config.preparing {
            self.phase = Phase::Preparing;
            fx.push(Effect::Prepare(Upcoming {
                turn: self.turns + 1,
                history: self.history.clone(),
                model: self.config.model.clone(),
                tools: self.config.tools.iter().map(|t| t.name.clone()).collect(),
                context: self.context.clone(),
            }));
        } else {
            self.request_model(None, fx);
        }
    }

    /// Builds the request from the history and the agent's configuration, with the hooks' changes
    /// for this call.
    fn request_model(&mut self, changes: Option<Prepared<M>>, fx: &mut Vec<Effect<M>>) {
        let changes = changes.unwrap_or_default();
        if let Some(history) = changes.history {
            match history::check(&history) {
                Ok(()) => {
                    self.history.clone_from(&history);
                    if self.config.journaling {
                        fx.push(Effect::Journal(Entry::Compacted(history.clone())));
                    }
                    fx.push(Effect::Emit(Event::Compacted(history)));
                }
                Err(reason) => fx.push(Effect::Emit(Event::Warning(Warning::new(format!(
                    "{REFUSED_HISTORY}: {reason}"
                ))))),
            }
        }
        self.phase = Phase::Calling;
        self.response = Accumulator::new();
        self.streaming.clear();
        self.calls.clear();
        let model_id = changes
            .model
            .as_ref()
            .map_or_else(|| self.config.model.clone(), |m| m.id().clone());
        let mut request = Request::new(model_id.clone()).with_messages(
            self.history
                .iter()
                .filter_map(AppMessage::to_llm)
                .cloned()
                .collect(),
        );
        if let Some(system) = changes.system.as_ref().or(self.config.system.as_ref()) {
            request = request.with_system(system.clone());
        }
        match &changes.tools {
            None => request.tools.clone_from(&self.config.tools),
            Some(names) => {
                for name in names {
                    if !self.config.tools.iter().any(|t| &t.name == name) {
                        fx.push(Effect::Emit(Event::Warning(Warning::unsupported(
                            "tools",
                            format!("`{name}` is not a tool of this agent; not offered"),
                        ))));
                    }
                }
                request.tools = self
                    .config
                    .tools
                    .iter()
                    .filter(|t| names.contains(&t.name))
                    .cloned()
                    .collect();
            }
        }
        request.reasoning = changes.reasoning;
        request.tool_choice = changes.tool_choice;
        if let Some(options) = changes.provider_options {
            request.provider_options = options;
        }
        fx.push(Effect::Emit(Event::TurnStart {
            turn: self.turns + 1,
            model: model_id,
        }));
        fx.push(Effect::CallModel(request, changes.model));
    }

    fn commit(&mut self, messages: Vec<M>, fx: &mut Vec<Effect<M>>) {
        self.history.extend(messages.iter().cloned());
        if self.config.journaling {
            fx.push(Effect::Journal(Entry::Committed {
                messages: messages.clone(),
                turn: self.turns,
                usage: self.usage.clone(),
            }));
        }
        fx.push(Effect::Emit(Event::Committed(messages)));
    }

    /// Ends the run. Messages still queued join the history after the last turn, as messages sent
    /// to an idle agent do: the next prompt sees them.
    fn finish(&mut self, outcome: Outcome, fx: &mut Vec<Effect<M>>) {
        let summary = self.summary(outcome, false);
        self.phase = Phase::Done;
        let left = self.take_queued();
        if !left.is_empty() {
            let (tickets, messages): (Vec<Ticket>, Vec<M>) = left.into_iter().unzip();
            if outcome == Outcome::Suspended {
                // The turn is open: nothing may come between its calls and their results.
                report(tickets, Delivery::not_delivered(Undelivered::Suspended), fx);
            } else {
                self.commit(messages, fx);
                report(tickets, Delivery::Appended, fx);
            }
        }
        fx.push(Effect::Finish(summary));
    }

    /// The summary at this point. With `in_progress`, the response being received contributes its
    /// partial message and usage (it has not been counted at a turn end).
    fn summary(&self, outcome: Outcome, in_progress: bool) -> Summary {
        Summary {
            message: if in_progress {
                self.response.message()
            } else {
                self.last.clone()
            },
            usage: if in_progress {
                self.usage.clone() + self.response.usage().clone()
            } else {
                self.usage.clone()
            },
            turns: self.turns,
            outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ErrorKind, JsonSchema, Meta, StopReason};
    use proptest::prelude::*;
    use serde_json::json;

    fn config(approval: bool, max_turns: Option<u32>) -> Arc<Config> {
        Arc::new(Config {
            model: ModelId::parse("test/m").unwrap(),
            system: Some("sys".into()),
            tools: vec![ToolSpec::new("t", "a tool", JsonSchema::new(json!({})))],
            max_turns,
            approval: if approval {
                Approvals::All
            } else {
                Approvals::Off
            },
            preparing: false,
            deciding: false,
            repairing: false,
            exclusive: BTreeSet::new(),
            tool_concurrency: None,
            journaling: false,
        })
    }

    fn run(
        cfg: Arc<Config>,
        inputs: Vec<Input<Message>>,
    ) -> (RunState<Message>, Vec<Effect<Message>>) {
        inputs.into_iter().fold(
            (RunState::new(cfg, Vec::new()), Vec::new()),
            |(s, mut all), input| {
                let (s, fx) = step(s, input);
                all.extend(fx);
                (s, all)
            },
        )
    }

    fn model(events: Vec<StreamEvent>) -> Vec<Input<Message>> {
        events.into_iter().map(Input::Model).collect()
    }

    fn text_reply(text: &str) -> Vec<Input<Message>> {
        model(vec![
            StreamEvent::Start {
                meta: Meta::default(),
            },
            StreamEvent::TextDelta {
                index: 0,
                text: text.into(),
            },
            StreamEvent::Usage(Usage::new(10, 2)),
            StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: None,
            },
        ])
    }

    fn tool_reply(ids: &[&str]) -> Vec<Input<Message>> {
        let mut events = vec![StreamEvent::Start {
            meta: Meta::default(),
        }];
        for (i, id) in ids.iter().enumerate() {
            let index = u32::try_from(i).unwrap();
            events.push(StreamEvent::ToolCallStart {
                index,
                id: (*id).into(),
                name: "t".into(),
                executor: Executor::Client,
            });
            events.push(StreamEvent::ToolCallDelta {
                index,
                json: "{}".into(),
            });
            events.push(StreamEvent::ToolCallEnd { index });
            // `step` consumes normalized (C2) events, where `BlockDone` follows every block.
            events.push(StreamEvent::BlockDone {
                index,
                content: Content::ToolCall(ToolCall::new(*id, "t", json!({}))),
            });
        }
        events.push(StreamEvent::Stop {
            reason: StopReason::ToolUse,
            state: None,
        });
        model(events)
    }

    /// The effects in short, without `TurnStart` and `ToolInput` (tests of them look for them).
    fn kinds(fx: &[Effect<Message>]) -> Vec<&'static str> {
        fx.iter()
            .filter(|e| {
                !matches!(
                    e,
                    Effect::Emit(Event::TurnStart { .. } | Event::ToolInput { .. })
                        | Effect::Report(..)
                )
            })
            .map(|e| match e {
                Effect::CallModel(_, _) => "call",
                Effect::AskApproval(_) => "ask",
                Effect::Repair(_) => "repair",
                Effect::RunTools(_) => "tools",
                Effect::Prepare(_) => "prepare",
                Effect::FinishTurn(_) => "decide",
                Effect::Emit(Event::Committed(_)) => "commit",
                Effect::Emit(Event::Compacted(_)) => "compacted",
                Effect::Emit(Event::Text(_)) => "text",
                Effect::Emit(Event::ToolCall(_)) => "toolcall",
                Effect::Emit(Event::ToolResult(_)) => "result",
                Effect::Emit(Event::TurnDone { .. }) => "turn",
                Effect::Emit(_) => "emit",
                Effect::Finish(_) => "finish",
                Effect::Fail(_) => "fail",
                Effect::Report(..) => "report",
                Effect::Journal(_) => "journal",
            })
            .collect()
    }

    fn finish(fx: &[Effect<Message>]) -> &Summary {
        match fx.last() {
            Some(Effect::Finish(s)) => s,
            other => panic!("expected Finish, got {other:?}"),
        }
    }

    #[test]
    fn a_turn_without_tools_completes() {
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        inputs.extend(text_reply("hello"));
        let (s, fx) = run(config(false, Some(5)), inputs);
        assert_eq!(
            kinds(&fx),
            ["commit", "call", "text", "commit", "turn", "finish"]
        );
        let summary = finish(&fx);
        assert_eq!(
            (summary.text().as_str(), summary.turns, summary.outcome),
            ("hello", 1, Outcome::Completed)
        );
        assert_eq!(s.history.len(), 2);
        assert!(matches!(
            &fx[1],
            Effect::Emit(Event::TurnStart { turn: 1, .. })
        ));
        match &fx[2] {
            Effect::CallModel(req, _) => {
                assert_eq!(req.system.as_deref(), Some("sys"));
                assert_eq!(req.tools.len(), 1);
                assert_eq!(req.messages.len(), 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parallel_tools_then_another_turn() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        // Completion order b, a; the committed tool message keeps request order a, b.
        inputs.push(Input::ToolFinished(
            "b".into(),
            ToolResult::text("b", "B").into(),
        ));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        inputs.extend(text_reply("done"));
        let (s, fx) = run(config(false, Some(5)), inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit", "call", "toolcall", "toolcall", "tools", "result", "result", "commit",
                "turn", "call", "text", "commit", "turn", "finish"
            ]
        );
        let tool_msg = &s.history[2];
        assert_eq!(tool_msg.role, Role::Tool);
        let order: Vec<_> = tool_msg
            .content
            .iter()
            .filter_map(|c| match c {
                Content::ToolResult(r) => Some(r.call_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["a", "b"]);
        assert_eq!(finish(&fx).turns, 2);
        assert_eq!(finish(&fx).usage.input, 10);
    }

    #[test]
    fn approval_can_deny_some_calls() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        inputs.push(Input::Approval("a".into(), Approval::deny("no")));
        inputs.push(Input::Approval("b".into(), Approval::Allow));
        let (s, fx) = run(config(true, Some(5)), inputs);
        assert!(
            matches!(fx.last(), Some(Effect::RunTools(calls)) if calls.len() == 1 && calls[0].0.id.as_str() == "b")
        );
        assert_eq!(s.phase(), Phase::RunningTools);
        assert!(fx.iter().any(|e| matches!(e, Effect::Emit(Event::ToolResult(r)) if r.is_error && r.call_id.as_str() == "a")));
    }

    #[test]
    fn denying_every_call_ends_the_turn_and_continues() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Approval("a".into(), Approval::deny("no")));
        let (_, fx) = run(config(true, Some(5)), inputs);
        assert_eq!(kinds(&fx).last(), Some(&"call"));
    }

    fn reports(fx: &[Effect<Message>]) -> Vec<(Vec<u64>, Delivery)> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::Report(tickets, delivery) => {
                    Some((tickets.iter().map(|t| t.0).collect(), *delivery))
                }
                _ => None,
            })
            .collect()
    }

    fn started() -> Vec<Input<Message>> {
        model(vec![StreamEvent::Start {
            meta: Meta::default(),
        }])
    }

    fn user_texts(s: &RunState<Message>) -> Vec<String> {
        s.history
            .iter()
            .filter(|m| m.role == Role::User)
            .map(Message::text)
            .collect()
    }

    #[test]
    fn each_queued_message_is_reported_where_it_is_committed() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Steer(Ticket(0), Message::user("steer")));
        inputs.push(Input::FollowUp(Ticket(1), Message::user("later")));
        inputs.extend(text_reply("first"));
        inputs.extend(text_reply("second"));
        inputs.extend(text_reply("third"));
        let (_, fx) = run(config(false, Some(10)), inputs);
        assert_eq!(
            reports(&fx),
            [
                (vec![0], Delivery::Delivered { turn: 2 }),
                (vec![1], Delivery::Delivered { turn: 3 }),
            ]
        );
    }

    #[test]
    fn messages_left_when_a_run_ends_are_appended() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Steer(Ticket(0), Message::user("too late")));
        inputs.push(Input::FollowUp(Ticket(1), Message::user("also late")));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "ok").into(),
        ));
        // max_turns 1: the run ends after the tool turn, with both messages still queued.
        let (s, fx) = run(config(false, Some(1)), inputs);
        assert_eq!(finish(&fx).outcome, Outcome::MaxTurns);
        assert_eq!(reports(&fx), [(vec![0, 1], Delivery::Appended)]);
        assert_eq!(user_texts(&s), ["go", "too late", "also late"]);
    }

    #[test]
    fn abort_reports_queued_messages_as_not_delivered() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Steer(Ticket(0), Message::user("steer")));
        inputs.push(Input::Abort);
        let (s, fx) = run(config(false, None), inputs);
        assert_eq!(
            reports(&fx),
            [(vec![0], Delivery::not_delivered(Undelivered::Aborted))]
        );
        assert_eq!(user_texts(&s), ["go"]);
    }

    #[test]
    fn an_interrupt_before_any_output_makes_the_call_again_with_the_message() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(started());
        inputs.push(Input::Model(StreamEvent::Usage(Usage::new(7, 0))));
        inputs.push(Input::Interrupt(Ticket(0), Message::user("actually, this")));
        inputs.extend(text_reply("answer"));
        let (s, fx) = run(config(false, None), inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit", "call", "commit", "call", "text", "commit", "turn", "finish"
            ]
        );
        assert_eq!(reports(&fx), [(vec![0], Delivery::Delivered { turn: 1 })]);
        let second = &requests(&fx)[1];
        assert_eq!(second.messages.last().unwrap().text(), "actually, this");
        assert_eq!(user_texts(&s), ["go", "actually, this"]);
        let summary = finish(&fx);
        assert_eq!(summary.turns, 1, "the dropped call is not a turn");
        // What the dropped call already reported counts; it produced no output.
        assert_eq!(summary.usage.input, 17);
    }

    #[test]
    fn an_interrupt_after_output_started_is_a_steer() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(started());
        inputs.push(Input::Model(StreamEvent::TextDelta {
            index: 0,
            text: "Hel".into(),
        }));
        inputs.push(Input::Interrupt(Ticket(0), Message::user("stop")));
        inputs.extend(model(vec![
            StreamEvent::BlockDone {
                index: 0,
                content: Content::text("Hello"),
            },
            StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: None,
            },
        ]));
        inputs.extend(text_reply("ok"));
        let (s, fx) = run(config(false, None), inputs);
        assert_eq!(reports(&fx), [(vec![0], Delivery::Delivered { turn: 2 })]);
        assert_eq!(requests(&fx).len(), 2);
        assert_eq!(user_texts(&s), ["go", "stop"]);
    }

    #[test]
    fn an_interrupt_never_stops_running_tools() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Interrupt(Ticket(0), Message::user("hurry")));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "ok").into(),
        ));
        inputs.extend(text_reply("done"));
        let (_, fx) = run(config(false, None), inputs);
        assert_eq!(reports(&fx), [(vec![0], Delivery::Delivered { turn: 2 })]);
        assert!(
            fx.iter().any(
                |e| matches!(e, Effect::Emit(Event::ToolResult(r)) if r.content_text() == "ok")
            )
        );
    }

    #[test]
    fn an_interrupt_while_preparing_prepares_the_call_again() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Interrupt(Ticket(0), Message::user("this instead")));
        inputs.push(Input::Prepared(Some(Prepared::new().with_system("stale"))));
        inputs.push(Input::Prepared(None));
        inputs.extend(text_reply("ok"));
        let (_, fx) = run(preparing(), inputs);
        assert_eq!(kinds(&fx)[..4], ["commit", "prepare", "commit", "prepare"]);
        let request = requests(&fx)[0];
        assert_eq!(
            request.system.as_deref(),
            Some("sys"),
            "the stale preparation is dropped"
        );
        assert_eq!(request.messages.last().unwrap().text(), "this instead");
        assert_eq!(reports(&fx), [(vec![0], Delivery::Delivered { turn: 1 })]);
    }

    #[test]
    fn steering_lands_before_the_next_call_and_follow_ups_after_completion() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Steer(Ticket(0), Message::user("steer")));
        inputs.push(Input::FollowUp(Ticket(1), Message::user("later")));
        inputs.extend(text_reply("first"));
        // The steer makes the run continue; the follow-up waits.
        inputs.extend(text_reply("second"));
        // Nothing steers now; the follow-up is applied.
        inputs.extend(text_reply("third"));
        let (s, fx) = run(config(false, Some(10)), inputs);
        let user_texts: Vec<_> = s
            .history
            .iter()
            .filter(|m| m.role == Role::User)
            .map(Message::text)
            .collect();
        assert_eq!(user_texts, ["go", "steer", "later"]);
        assert_eq!(finish(&fx).turns, 3);
    }

    #[test]
    fn max_turns_stops_a_tool_loop() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        let (_, fx) = run(config(false, Some(1)), inputs);
        assert_eq!(finish(&fx).outcome, Outcome::MaxTurns);
    }

    #[test]
    fn without_max_turns_a_tool_loop_continues() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        for id in ["a", "b", "c"] {
            inputs.extend(tool_reply(&[id]));
            inputs.push(Input::ToolFinished(
                id.into(),
                ToolResult::text(id, "r").into(),
            ));
        }
        inputs.extend(text_reply("done"));
        let (_, fx) = run(config(false, None), inputs);
        assert_eq!(
            (finish(&fx).turns, finish(&fx).outcome),
            (4, Outcome::Completed)
        );
    }

    #[test]
    fn abort_mid_response_keeps_the_partial_message() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(text_reply("partial").into_iter().take(2));
        inputs.push(Input::Abort);
        let (s, fx) = run(config(false, Some(5)), inputs);
        let summary = finish(&fx);
        assert_eq!(
            (summary.text().as_str(), summary.outcome),
            ("partial", Outcome::Aborted)
        );
        assert_eq!(s.phase(), Phase::Done);
    }

    #[test]
    fn model_failure_fails_the_run() {
        let inputs = vec![
            Input::Start(vec![Message::user("go")]),
            Input::ModelFailed(Error::new(ErrorKind::Network, "reset")),
        ];
        let (_, fx) = run(config(false, Some(5)), inputs);
        assert!(matches!(fx.last(), Some(Effect::Fail(_))));
    }

    #[test]
    fn stale_inputs_change_nothing() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::ToolFinished(
            "ghost".into(),
            ToolResult::text("ghost", "x").into(),
        ));
        inputs.push(Input::Approval("ghost".into(), Approval::Allow));
        let (s, fx) = run(config(false, Some(5)), inputs);
        assert_eq!(kinds(&fx), ["commit", "call"]);
        assert_eq!(s.phase(), Phase::Calling);
    }

    #[test]
    fn a_stateless_run_commits_nothing_before_its_first_call() {
        let mut inputs = vec![Input::Start(Vec::new())];
        inputs.extend(text_reply("hello"));
        let (s, fx) = run(config(false, Some(5)), inputs);
        assert_eq!(kinds(&fx), ["call", "text", "commit", "turn", "finish"]);
        assert_eq!(s.history.len(), 1);
    }

    fn deciding(max_turns: Option<u32>) -> Arc<Config> {
        Arc::new(Config {
            deciding: true,
            ..(*config(false, max_turns)).clone()
        })
    }

    fn done(id: &str, terminate: bool) -> Input<Message> {
        Input::ToolFinished(
            id.into(),
            ToolDone {
                result: ToolResult::text(id, "r"),
                terminate,
            },
        )
    }

    fn turn(fx: &[Effect<Message>]) -> &Turn {
        fx.iter()
            .find_map(|e| match e {
                Effect::FinishTurn(t) => Some(t),
                _ => None,
            })
            .expect("a FinishTurn effect")
    }

    #[test]
    fn a_request_warning_reaches_the_run_events() {
        let warning = crate::provider::Warning::unsupported("seed", "not sent");
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        let mut reply = text_reply("hello");
        reply.insert(1, Input::Model(StreamEvent::Warning(warning.clone())));
        inputs.extend(reply);
        let (_, fx) = run(config(false, Some(5)), inputs);
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::Emit(Event::Warning(w)) if *w == warning))
        );
        assert_eq!(finish(&fx).outcome, Outcome::Completed);
    }

    #[test]
    fn tool_calls_cut_off_by_the_output_limit_do_not_run() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        let mut reply = tool_reply(&["a", "b"]);
        reply.pop();
        reply.push(Input::Model(StreamEvent::Stop {
            reason: StopReason::MaxTokens,
            state: None,
        }));
        inputs.extend(reply);
        let (s, fx) = run(config(false, Some(5)), inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit", "call", "toolcall", "toolcall", "result", "result", "commit", "turn",
                "call"
            ]
        );
        for effect in &fx {
            if let Effect::Emit(Event::ToolResult(r)) = effect {
                assert!(r.is_error);
                assert_eq!(r.content, [Content::text(TRUNCATED_CALL)]);
            }
        }
        assert_eq!(s.phase(), Phase::Calling);
    }

    #[test]
    fn the_same_cut_off_runs_with_approval_too() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        let mut reply = tool_reply(&["a"]);
        reply.pop();
        reply.push(Input::Model(StreamEvent::Stop {
            reason: StopReason::MaxTokens,
            state: None,
        }));
        inputs.extend(reply);
        let (_, fx) = run(config(true, Some(5)), inputs);
        assert!(
            !kinds(&fx).contains(&"ask"),
            "no approval for a call that will not run"
        );
    }

    #[test]
    fn finish_turn_sees_every_turn_and_can_stop() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        inputs.push(done("b", false));
        inputs.push(done("a", false));
        let (s, fx) = run(deciding(Some(5)), inputs.clone());
        assert_eq!(s.phase(), Phase::Deciding);
        assert_eq!(kinds(&fx).last(), Some(&"decide"));
        let t = turn(&fx);
        assert_eq!(t.number, 1);
        let ids: Vec<&str> = t.results.iter().map(|r| r.call_id.as_str()).collect();
        assert_eq!(ids, ["a", "b"], "request order");
        assert!(!t.terminate);

        inputs.push(Input::Decided(Some(Decision::Stop)));
        let (s, fx) = run(deciding(Some(5)), inputs);
        assert_eq!(finish(&fx).outcome, Outcome::Stopped);
        assert_eq!(
            s.history.len(),
            3,
            "the turn was committed before the decision"
        );
    }

    #[test]
    fn no_decision_keeps_the_loops_rule() {
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        inputs.extend(text_reply("hello"));
        inputs.push(Input::Decided(None));
        let (_, fx) = run(deciding(Some(5)), inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit", "call", "text", "commit", "turn", "decide", "finish"
            ]
        );
        assert_eq!(finish(&fx).outcome, Outcome::Completed);
    }

    #[test]
    fn continue_commits_its_messages_and_the_queued_steering_then_calls() {
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        inputs.extend(text_reply("hello"));
        inputs.push(Input::Steer(Ticket(0), Message::user("steer")));
        inputs.push(Input::Decided(Some(Decision::Continue(vec![
            Message::user("keep going"),
        ]))));
        let (s, fx) = run(deciding(Some(5)), inputs);
        assert_eq!(s.phase(), Phase::Calling);
        let Some(last) = fx.iter().rev().find_map(|e| match e {
            Effect::Emit(Event::Committed(m)) => Some(m),
            _ => None,
        }) else {
            panic!("{fx:?}")
        };
        let texts: Vec<String> = last.iter().map(Message::text).collect();
        assert_eq!(texts, ["keep going", "steer"]);
    }

    #[test]
    fn continue_respects_max_turns() {
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        inputs.extend(text_reply("hello"));
        inputs.push(Input::Decided(Some(Decision::Continue(Vec::new()))));
        let (_, fx) = run(deciding(Some(1)), inputs);
        assert_eq!(finish(&fx).outcome, Outcome::MaxTurns);
    }

    #[test]
    fn a_run_terminates_only_when_every_tool_asks() {
        let mut both = vec![Input::Start(vec![Message::user("go")])];
        both.extend(tool_reply(&["a", "b"]));
        both.push(done("a", true));
        both.push(done("b", true));
        let (_, fx) = run(config(false, Some(5)), both);
        assert_eq!(finish(&fx).outcome, Outcome::Terminated);

        let mut one = vec![Input::Start(vec![Message::user("go")])];
        one.extend(tool_reply(&["a", "b"]));
        one.push(done("a", true));
        one.push(done("b", false));
        let (s, _) = run(config(false, Some(5)), one);
        assert_eq!(
            s.phase(),
            Phase::Calling,
            "one tool cannot cut off its sibling"
        );
    }

    #[test]
    fn a_decision_overrides_a_terminate_request() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(done("a", true));
        let (_, fx) = run(deciding(Some(5)), inputs.clone());
        assert!(turn(&fx).terminate);
        inputs.push(Input::Decided(Some(Decision::Continue(Vec::new()))));
        let (s, _) = run(deciding(Some(5)), inputs);
        assert_eq!(s.phase(), Phase::Calling);
    }

    #[test]
    fn a_denied_call_does_not_terminate() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        inputs.push(Input::Approval("a".into(), Approval::deny("no")));
        inputs.push(Input::Approval("b".into(), Approval::Allow));
        inputs.push(done("b", true));
        let (s, _) = run(config(true, Some(5)), inputs);
        assert_eq!(s.phase(), Phase::Calling);
    }

    #[test]
    fn abort_while_deciding_keeps_the_committed_turn() {
        let mut inputs = vec![Input::Start(vec![Message::user("hi")])];
        inputs.extend(text_reply("hello"));
        inputs.push(Input::Abort);
        let (_, fx) = run(deciding(Some(5)), inputs);
        let summary = finish(&fx);
        assert_eq!(
            (summary.outcome, summary.text().as_str()),
            (Outcome::Aborted, "hello")
        );
    }

    fn preparing() -> Arc<Config> {
        Arc::new(Config {
            preparing: true,
            tools: vec![
                ToolSpec::new("a", "tool a", JsonSchema::new(json!({}))),
                ToolSpec::new("b", "tool b", JsonSchema::new(json!({}))),
            ],
            ..(*config(false, Some(5))).clone()
        })
    }

    fn requests(fx: &[Effect<Message>]) -> Vec<&Request> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::CallModel(req, _) => Some(req),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn prepare_sees_the_upcoming_call() {
        let (_, fx) = run(preparing(), vec![Input::Start(vec![Message::user("go")])]);
        let Some(Effect::Prepare(upcoming)) = fx.last() else {
            panic!("{fx:?}")
        };
        assert_eq!(upcoming.turn, 1);
        assert_eq!(upcoming.tools, ["a", "b"]);
        assert_eq!(upcoming.history.len(), 1);
        assert_eq!(upcoming.model.as_str(), "test/m");
    }

    #[test]
    fn prepared_changes_apply_to_one_call() {
        let changes = Prepared::new()
            .with_system("other")
            .with_tools(["b", "nope"])
            .with_reasoning(crate::provider::Effort::Low)
            .with_tool_choice(crate::provider::ToolChoice::Required)
            .with_provider_options(json!({ "test": { "k": 1 } }));
        let mut inputs = vec![
            Input::Start(vec![Message::user("go")]),
            Input::Prepared(Some(changes)),
        ];
        inputs.extend(tool_reply(&["x"]));
        inputs.push(Input::ToolFinished(
            "x".into(),
            ToolResult::text("x", "r").into(),
        ));
        inputs.push(Input::Prepared(None));
        let (_, fx) = run(preparing(), inputs);
        let reqs = requests(&fx);
        let first = reqs[0];
        assert_eq!(first.system.as_deref(), Some("other"));
        let names: Vec<&str> = first.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["b"]);
        assert_eq!(first.reasoning, Some(crate::provider::Effort::Low));
        assert_eq!(
            first.tool_choice,
            Some(crate::provider::ToolChoice::Required)
        );
        assert_eq!(first.provider_options["test"]["k"], 1);
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Emit(Event::Warning(w)) if w.message.contains("`nope`")
        )));
        // The next call is built from the agent's own configuration again.
        let second = reqs[1];
        assert_eq!(second.system.as_deref(), Some("sys"));
        assert_eq!(second.tools.len(), 2);
        assert_eq!((second.reasoning, second.tool_choice.clone()), (None, None));
    }

    #[test]
    fn every_model_call_starts_a_numbered_turn() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "r").into(),
        ));
        let (_, fx) = run(config(false, Some(5)), inputs);
        let turns: Vec<u32> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Emit(Event::TurnStart { turn, model }) => {
                    assert_eq!(model.as_str(), "test/m");
                    Some(*turn)
                }
                _ => None,
            })
            .collect();
        assert_eq!(turns, [1, 2]);
    }

    #[test]
    fn a_history_that_cuts_a_call_from_its_result_is_refused() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Prepared(None));
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "r").into(),
        ));
        let before = run(preparing(), inputs.clone()).0.history.clone();
        // Keeps the result, drops its call.
        inputs.push(Input::Prepared(Some(
            Prepared::new().with_history(vec![Message::user("summary"), before[2].clone()]),
        )));
        let (s, fx) = run(preparing(), inputs);
        assert_eq!(s.history, before, "the run goes on with the history it had");
        assert!(!kinds(&fx).contains(&"compacted"));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Emit(Event::Warning(w)) if w.message.starts_with(REFUSED_HISTORY)
        )));
    }

    fn with(cfg: &Config, f: impl FnOnce(&mut Config)) -> Arc<Config> {
        let mut c = cfg.clone();
        f(&mut c);
        Arc::new(c)
    }

    /// One response calling the tools `names`, with ids `c0`, `c1`, … and the arguments `args`.
    fn calls_to(names: &[&str], args: &Json) -> Vec<Input<Message>> {
        let mut events = vec![StreamEvent::Start {
            meta: Meta::default(),
        }];
        for (i, name) in names.iter().enumerate() {
            let index = u32::try_from(i).unwrap();
            let call = ToolCall::new(format!("c{i}"), *name, args.clone());
            events.push(StreamEvent::BlockDone {
                index,
                content: Content::ToolCall(call),
            });
        }
        events.push(StreamEvent::Stop {
            reason: StopReason::ToolUse,
            state: None,
        });
        events.into_iter().map(Input::Model).collect()
    }

    fn committed_calls(fx: &[Effect<Message>]) -> Vec<ToolCall> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::Emit(Event::Committed(m)) => Some(m),
                _ => None,
            })
            .flatten()
            .flat_map(|m| m.tool_calls().cloned().collect::<Vec<_>>())
            .collect()
    }

    fn ran(fx: &[Effect<Message>]) -> Vec<ToolCall> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::RunTools(calls) => {
                    Some(calls.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn calls_that_cannot_run_as_written_go_to_repair() {
        let cfg = with(&config(false, Some(5)), |c| c.repairing = true);
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t", "nope"], &json!({})));
        let (s, fx) = run(Arc::clone(&cfg), inputs.clone());
        assert_eq!(s.phase(), Phase::Repairing);
        let Some(Effect::Repair(broken)) = fx.last() else {
            panic!("{fx:?}")
        };
        assert_eq!(broken.len(), 1, "the valid call is not repaired");
        assert_eq!(broken[0].1, "unknown tool `nope`");

        let fixed = ToolCall::new("other-id", "t", json!({ "fixed": true }));
        inputs.push(Input::Repaired("c1".into(), Some(fixed)));
        let (s, fx) = run(cfg, inputs);
        assert_eq!(s.phase(), Phase::RunningTools);
        let ran = ran(&fx);
        assert_eq!(
            ran[1].id.as_str(),
            "c1",
            "the repaired call keeps the original ID"
        );
        assert_eq!(
            (ran[1].name.as_str(), &ran[1].args),
            ("t", &json!({ "fixed": true }))
        );
    }

    #[test]
    fn arguments_that_did_not_parse_go_to_repair_and_none_leaves_the_call() {
        let cfg = with(&config(false, Some(5)), |c| c.repairing = true);
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t"], &json!("{\"city\": ")));
        let (_, fx) = run(Arc::clone(&cfg), inputs.clone());
        let Some(Effect::Repair(broken)) = fx.last() else {
            panic!("{fx:?}")
        };
        assert!(broken[0].1.contains("not a JSON object"));
        inputs.push(Input::Repaired("c0".into(), None));
        let (_, fx) = run(cfg, inputs);
        assert_eq!(ran(&fx)[0].args, json!("{\"city\": "), "left as it was");
    }

    #[test]
    fn without_the_hook_nothing_is_repaired() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["nope"], &json!({})));
        let (_, fx) = run(config(false, Some(5)), inputs);
        assert!(!kinds(&fx).contains(&"repair"));
        assert_eq!(ran(&fx).len(), 1);
    }

    #[test]
    fn a_rewrite_runs_the_new_arguments_and_the_history_records_them() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t"], &json!({ "path": "../etc" })));
        inputs.push(Input::Approval(
            "c0".into(),
            Approval::rewrite(json!({ "path": "/work/etc" })),
        ));
        inputs.push(Input::ToolFinished(
            "c0".into(),
            ToolResult::text("c0", "ok").into(),
        ));
        let (_, fx) = run(config(true, Some(5)), inputs);
        assert_eq!(ran(&fx)[0].args, json!({ "path": "/work/etc" }));
        assert_eq!(committed_calls(&fx)[0].args, json!({ "path": "/work/etc" }));
    }

    fn marked(rule: ApprovalRule, hook: bool) -> Arc<Config> {
        with(&config(false, Some(5)), |c| {
            c.tools
                .push(ToolSpec::new("u", "another", JsonSchema::new(json!({}))));
            c.approval = Approvals::Marked {
                rules: BTreeMap::from([("t".to_owned(), rule)]),
                hook,
            };
        })
    }

    #[test]
    fn only_marked_calls_are_asked_about() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t", "u"], &json!({ "amount": 5_000 })));
        let rule: ApprovalRule = Arc::new(|args: &Json| args["amount"].as_u64() > Some(1_000));
        let (s, fx) = run(marked(rule, true), inputs.clone());
        assert_eq!(s.phase(), Phase::Approving);
        let Some(Effect::AskApproval(asked)) = fx.last() else {
            panic!("{fx:?}")
        };
        let names: Vec<&str> = asked.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["t"]);

        // The rule does not hold: nothing is asked, both run.
        let small: ApprovalRule = Arc::new(|_: &Json| false);
        let (_, fx) = run(marked(small, true), inputs);
        assert!(!kinds(&fx).contains(&"ask"));
        assert_eq!(ran(&fx).len(), 2);
    }

    #[test]
    fn a_marked_call_without_a_hook_is_denied() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t", "u"], &json!({})));
        let (_, fx) = run(marked(Arc::new(|_: &Json| true), false), inputs);
        assert!(!kinds(&fx).contains(&"ask"));
        let names: Vec<String> = ran(&fx).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["u"]);
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Emit(Event::ToolResult(r)) if r.is_error && r.content == [Content::text(APPROVAL_REQUIRED)]
        )));
    }

    /// The calls started by each `RunTools`, by ID.
    fn batches(fx: &[Effect<Message>]) -> Vec<Vec<String>> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::RunTools(calls) => Some(
                    calls
                        .iter()
                        .map(|(c, _)| c.id.as_str().to_owned())
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }

    fn finished(id: &str) -> Input<Message> {
        Input::ToolFinished(id.into(), ToolResult::text(id, "r").into())
    }

    #[test]
    fn an_exclusive_call_runs_alone_and_calls_start_in_order() {
        let cfg = with(&config(false, Some(5)), |c| {
            c.tools
                .push(ToolSpec::new("x", "exclusive", JsonSchema::new(json!({}))));
            c.exclusive = BTreeSet::from(["x".to_owned()]);
        });
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        // c0, c1: t; c2: x (alone); c3: t
        inputs.extend(calls_to(&["t", "t", "x", "t"], &json!({})));
        let (_, fx) = run(Arc::clone(&cfg), inputs.clone());
        assert_eq!(batches(&fx), [vec!["c0", "c1"]]);
        inputs.push(finished("c1"));
        let (_, fx) = run(Arc::clone(&cfg), inputs.clone());
        assert_eq!(batches(&fx).len(), 1, "x waits for c0 too");
        inputs.push(finished("c0"));
        let (_, fx) = run(Arc::clone(&cfg), inputs.clone());
        assert_eq!(batches(&fx)[1], ["c2"]);
        inputs.push(finished("c2"));
        let (_, fx) = run(Arc::clone(&cfg), inputs.clone());
        assert_eq!(batches(&fx)[2], ["c3"]);
        inputs.push(finished("c3"));
        let (s, _) = run(cfg, inputs);
        assert_eq!(s.phase(), Phase::Calling);
    }

    #[test]
    fn a_concurrency_limit_starts_the_next_call_as_one_finishes() {
        let cfg = with(&config(false, Some(5)), |c| c.tool_concurrency = Some(2));
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(calls_to(&["t", "t", "t"], &json!({})));
        inputs.push(finished("c1"));
        let (_, fx) = run(cfg, inputs);
        assert_eq!(batches(&fx), [vec!["c0", "c1"], vec!["c2"]]);
    }

    #[test]
    fn argument_pieces_reach_the_run_as_they_stream() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        let (_, fx) = run(config(false, Some(5)), inputs);
        let pieces: Vec<(&str, &str)> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Emit(Event::ToolInput { id, delta }) => Some((id.as_str(), delta.as_str())),
                _ => None,
            })
            .collect();
        assert!(!pieces.is_empty());
        assert!(pieces.iter().all(|(id, _)| *id == "a"));
    }

    #[test]
    fn compaction_comes_before_every_model_call() {
        let cfg = Arc::new(Config {
            preparing: true,
            ..(*config(false, Some(5))).clone()
        });
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        // Keep the history as it is before the first call; replace it before the second.
        inputs.push(Input::Prepared(None));
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        inputs.push(Input::Prepared(Some(
            Prepared::new().with_history(vec![Message::user("summary")]),
        )));
        inputs.extend(text_reply("done"));
        let (s, fx) = run(cfg, inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit",
                "prepare",
                "call",
                "toolcall",
                "tools",
                "result",
                "commit",
                "turn",
                "prepare",
                "compacted",
                "call",
                "text",
                "commit",
                "turn",
                "finish"
            ]
        );
        // The request after compaction is built from the replaced history.
        let Some(Effect::CallModel(second, _)) = fx
            .iter()
            .filter(|e| matches!(e, Effect::CallModel(_, _)))
            .nth(1)
        else {
            panic!()
        };
        assert_eq!(second.messages.len(), 1);
        assert_eq!(s.history.len(), 2);
    }

    #[test]
    fn progress_is_emitted_only_while_its_call_runs() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Progress("a".into(), json!("early")));
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Progress("a".into(), json!("half")));
        inputs.push(Input::Progress("ghost".into(), json!("?")));
        let (_, fx) = run(config(false, Some(5)), inputs);
        let progress: Vec<_> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Emit(Event::ToolProgress { data, .. }) => Some(data.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(progress, [json!("half")]);
    }

    fn arb_input() -> impl Strategy<Value = Input<Message>> {
        let id = prop::sample::select(vec!["a", "b", "c"]);
        prop_oneof![
            Just(Input::Start(vec![Message::user("p")])),
            Just(Input::Prepared(None)),
            Just(Input::Prepared(Some(
                Prepared::new().with_history(vec![Message::user("summary"),])
            ))),
            id.clone()
                .prop_map(|id| Input::Prepared(Some(Prepared::new().with_history(vec![
                    Message::user("summary"),
                    Message::new(
                        Role::Tool,
                        vec![Content::ToolResult(ToolResult::text(id, "orphan"))]
                    ),
                ])))),
            id.clone()
                .prop_map(|id| Input::Progress(id.into(), json!(1))),
            Just(Input::Model(StreamEvent::TextDelta {
                index: 0,
                text: "x".into()
            })),
            id.clone()
                .prop_map(|id| Input::Model(StreamEvent::ToolCallStart {
                    index: 1,
                    id: id.into(),
                    name: "t".into(),
                    executor: Executor::Client
                })),
            Just(Input::Model(StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: None
            })),
            Just(Input::ModelFailed(Error::new(ErrorKind::Network, "x"))),
            id.clone()
                .prop_map(|id| Input::ToolFinished(id.into(), ToolResult::text(id, "r").into())),
            id.clone()
                .prop_map(|id| Input::Approval(id.into(), Approval::Allow)),
            Just(Input::Steer(Ticket(0), Message::user("s"))),
            Just(Input::Interrupt(Ticket(2), Message::user("i"))),
            Just(Input::FollowUp(Ticket(1), Message::user("f"))),
            Just(Input::Abort),
            Just(Input::Decided(None)),
            id.clone().prop_map(|id| Input::Repaired(
                id.into(),
                Some(ToolCall::new("x", "t", json!({})))
            )),
            id.clone().prop_map(|id| Input::Repaired(id.into(), None)),
            id.clone()
                .prop_map(|id| Input::Approval(id.into(), Approval::rewrite(json!({ "r": 1 })))),
            Just(Input::Decided(Some(Decision::Stop))),
            Just(Input::Decided(Some(Decision::Continue(vec![
                Message::user("c")
            ])))),
            id.clone().prop_map(|id| Input::ToolFinished(
                id.into(),
                ToolDone {
                    result: ToolResult::text(id, "r"),
                    terminate: true
                },
            )),
            Just(Input::Model(StreamEvent::Stop {
                reason: StopReason::MaxTokens,
                state: None
            })),
        ]
    }

    proptest! {
            /// `step` never panics, emits at most one terminal effect, and nothing after it; abort is
            /// reachable from every state.
            #[test]
            fn terminal_effects_are_unique_and_last(
                inputs in prop::collection::vec(arb_input(), 0..40),
                approval in any::<bool>(),
                preparing in any::<bool>(),
                deciding in any::<bool>(),
                repairing in any::<bool>(),
            ) {
                let cfg = Arc::new(Config { preparing, deciding, repairing, ..(*config(approval, Some(3))).clone() });
                let (state, fx) = run(cfg, inputs);
                let terminal: Vec<_> = fx.iter().enumerate()
                    .filter(|(_, e)| matches!(e, Effect::Finish(_) | Effect::Fail(_)))
                    .map(|(i, _)| i)
                    .collect();
                prop_assert!(terminal.len() <= 1);
                if let Some(&i) = terminal.first() {
                    prop_assert_eq!(i, fx.len() - 1);
                    prop_assert_eq!(state.phase(), Phase::Done);
                }
                let (aborted, fx) = step(state.clone(), Input::Abort);
                prop_assert_eq!(aborted.phase(), Phase::Done);
                if state.phase() != Phase::Done {
                    // Queued messages are reported lost, then the run finishes.
                    let (last, before) = fx.split_last().unwrap();
                    prop_assert!(matches!(last, Effect::Finish(s) if s.outcome == Outcome::Aborted));
                    prop_assert!(before.iter().all(|e| matches!(e, Effect::Report(_, d) if !d.is_delivered())));
                }
            }

            /// Whatever the hooks and tools answer, every committed assistant message with client tool
            /// calls is followed, in the same commit, by results for all of them.
            #[test]
            fn no_call_is_committed_without_its_result(
                inputs in prop::collection::vec(arb_input(), 0..60),
                approval in any::<bool>(),
                deciding in any::<bool>(),
                repairing in any::<bool>(),
                marks in any::<bool>(),
            ) {
                let mut cfg = Config { deciding, repairing, ..(*config(approval, Some(4))).clone() };
                if repairing {
                    cfg.exclusive = BTreeSet::from(["t".to_owned()]);
                    cfg.tool_concurrency = Some(1);
                }
                if marks {
                    let rule: ApprovalRule = Arc::new(|args: &Json| args.get("r").is_some());
                    cfg.approval = Approvals::Marked { rules: BTreeMap::from([("t".to_owned(), rule)]), hook: approval };
                }
                let cfg = Arc::new(cfg);
                let (_, fx) = run(cfg, inputs);
                for effect in &fx {
                if let Effect::Emit(Event::Compacted(history)) = effect {
                    prop_assert!(history::check(history).is_ok(), "{history:?}");
                }
            }
            for effect in &fx {
                    let Effect::Emit(Event::Committed(messages)) = effect else { continue };
                    for (i, m) in messages.iter().enumerate() {
                        let calls: Vec<_> = m.tool_calls().filter(|c| c.executor == Executor::Client).collect();
                        if calls.is_empty() {
                            continue;
                        }
                        let answered: Vec<&ToolCallId> = messages
                            .get(i + 1)
                            .map(|next| next.content.iter().filter_map(|c| match c {
                                Content::ToolResult(r) => Some(&r.call_id),
                                _ => None,
                            }).collect())
                            .unwrap_or_default();
                        for call in calls {
                            prop_assert!(answered.contains(&&call.id), "{:?} has no result", call.id);
                        }
                    }
                }
            }
    }

    fn journaling(approval: bool) -> Arc<Config> {
        with(&config(approval, Some(5)), |c| c.journaling = true)
    }

    fn entries(fx: &[Effect<Message>]) -> Vec<&Entry> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::Journal(entry) => Some(entry),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_durable_boundary_is_journaled_before_the_run_goes_past_it() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        inputs.push(Input::Approval("a".into(), Approval::deny("no")));
        inputs.push(Input::Approval("b".into(), Approval::Allow));
        inputs.push(Input::ToolFinished(
            "b".into(),
            ToolResult::text("b", "B").into(),
        ));
        inputs.extend(text_reply("done"));
        let (_, fx) = run(journaling(true), inputs);

        let shapes: Vec<String> = entries(&fx)
            .iter()
            .map(|e| match e {
                Entry::Committed { turn, .. } => format!("committed {turn}"),
                Entry::Response { turn, calls, .. } => format!("response {turn} {}", calls.len()),
                Entry::Finished { result, .. } => format!("finished {}", result.call_id.as_str()),
                other => format!("{other:?}"),
            })
            .collect();
        // `Started` and the finished call's `Finished` belong to the tool task (the shell).
        assert_eq!(
            shapes,
            [
                "committed 0",
                "response 1 2",
                "finished a",
                "committed 1",
                "committed 2"
            ]
        );
        for (i, effect) in fx.iter().enumerate() {
            if let Effect::Journal(Entry::Committed { messages, .. }) = effect {
                assert!(
                    matches!(&fx[i + 1], Effect::Emit(Event::Committed(m)) if m == messages),
                    "a commit is journaled right before its event"
                );
            }
        }
        let position = |f: &dyn Fn(&Effect<Message>) -> bool| fx.iter().position(f).unwrap();
        let response = position(&|e| matches!(e, Effect::Journal(Entry::Response { .. })));
        let tools = position(&|e| matches!(e, Effect::RunTools(_)));
        assert!(
            response < tools,
            "the response is journaled before any call runs"
        );
        match entries(&fx).last() {
            Some(Entry::Committed { usage, turn, .. }) => {
                assert_eq!(usage, &finish(&fx).usage);
                assert_eq!(*turn, finish(&fx).turns);
            }
            other => panic!("expected a commit, got {other:?}"),
        }
    }

    #[test]
    fn without_a_journal_nothing_is_journaled() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        inputs.extend(text_reply("done"));
        let (_, fx) = run(config(false, Some(5)), inputs);
        assert!(entries(&fx).is_empty());
    }

    #[test]
    fn a_turn_whose_calls_are_all_denied_journals_only_its_commit() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Approval("a".into(), Approval::deny("no")));
        let (_, fx) = run(journaling(true), inputs);
        assert!(
            !entries(&fx)
                .iter()
                .any(|e| matches!(e, Entry::Response { .. }))
        );
    }

    #[test]
    fn a_failed_hook_fails_the_run_in_any_phase() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Failed(Error::new(ErrorKind::Tool, "journal full")));
        let (s, fx) = run(journaling(false), inputs);
        assert_eq!(s.phase(), Phase::Done);
        assert!(matches!(fx.last(), Some(Effect::Fail(e)) if e.kind() == ErrorKind::Tool));
    }

    fn resumed(ids: &[&str], finished: &[&str], attempts: &[(&str, u32)]) -> Input<Message> {
        let calls: Vec<ToolCall> = ids
            .iter()
            .map(|id| ToolCall::new(*id, "t", serde_json::json!({})))
            .collect();
        let mut message = Message::assistant("");
        for c in &calls {
            message = message.with(Content::ToolCall(c.clone()));
        }
        Input::Resume(Some(Resumed {
            message,
            calls,
            results: finished
                .iter()
                .map(|id| (ToolCallId::new(*id), ToolResult::text(*id, "before")))
                .collect(),
            terminating: BTreeSet::new(),
            attempts: attempts
                .iter()
                .map(|(id, n)| (ToolCallId::new(*id), *n))
                .collect(),
        }))
    }

    fn resume_run(
        cfg: Arc<Config>,
        inputs: Vec<Input<Message>>,
    ) -> (RunState<Message>, Vec<Effect<Message>>) {
        let start = RunState::new(cfg, vec![Message::user("go")]).resumed(1, Usage::new(7, 3));
        inputs
            .into_iter()
            .fold((start, Vec::new()), |(s, mut all), input| {
                let (s, fx) = step(s, input);
                all.extend(fx);
                (s, all)
            })
    }

    #[test]
    fn a_resumed_turn_runs_its_unfinished_calls_with_their_attempts_then_ends() {
        let mut inputs = vec![resumed(&["a", "b", "c"], &["a"], &[("b", 2), ("c", 1)])];
        inputs.push(Input::ToolFinished(
            "c".into(),
            ToolResult::text("c", "C").into(),
        ));
        inputs.push(Input::ToolFinished(
            "b".into(),
            ToolResult::text("b", "B").into(),
        ));
        inputs.extend(text_reply("done"));
        let (_, fx) = resume_run(config(false, Some(5)), inputs);

        let started: Vec<(String, u32)> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::RunTools(calls) => Some(calls.clone()),
                _ => None,
            })
            .flatten()
            .map(|(c, n)| (c.id.as_str().to_owned(), n))
            .collect();
        assert_eq!(started, [("b".to_owned(), 2), ("c".to_owned(), 1)]);
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::Emit(Event::TurnStart { turn: 1, .. }))),
            "no model call for the resumed turn"
        );
        // The turn commits its results in the model's order, the one from before the crash kept.
        let committed = fx
            .iter()
            .find_map(|e| match e {
                Effect::Emit(Event::Committed(m)) => Some(m.clone()),
                _ => None,
            })
            .unwrap();
        let texts: Vec<String> = committed[1]
            .content
            .iter()
            .filter_map(|c| match c {
                Content::ToolResult(r) => Some(r.content_text()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["before", "B", "C"]);
        let summary = finish(&fx);
        assert_eq!(summary.turns, 2, "the counter goes on from the checkpoint");
        assert_eq!(
            summary.usage.input, 17,
            "the checkpoint's 7, then the last reply's 10"
        );
    }

    #[test]
    fn a_resumed_turn_whose_calls_all_finished_ends_at_once() {
        let mut inputs = vec![resumed(&["a"], &["a"], &[])];
        inputs.extend(text_reply("done"));
        let (_, fx) = resume_run(config(false, Some(5)), inputs);
        assert!(!fx.iter().any(|e| matches!(e, Effect::RunTools(_))));
        assert_eq!(finish(&fx).outcome, Outcome::Completed);
    }

    #[test]
    fn a_resumed_turn_keeps_the_calls_that_asked_to_end_the_run() {
        let Input::Resume(Some(mut r)) = resumed(&["a"], &["a"], &[]) else {
            unreachable!()
        };
        r.terminating.insert(ToolCallId::new("a"));
        let (_, fx) = resume_run(config(false, Some(5)), vec![Input::Resume(Some(r))]);
        assert_eq!(finish(&fx).outcome, Outcome::Terminated);
    }

    #[test]
    fn a_resumed_run_at_its_turn_limit_ends_after_the_turn() {
        let (_, fx) = resume_run(config(false, Some(1)), vec![resumed(&["a"], &["a"], &[])]);
        assert_eq!(finish(&fx).outcome, Outcome::MaxTurns);
    }

    #[test]
    fn a_suspended_call_waits_while_the_others_run_then_the_run_ends_with_its_turn_open() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a", "b"]));
        inputs.push(Input::Approval("a".into(), Approval::Allow));
        inputs.push(Input::Approval("b".into(), Approval::Suspend));
        inputs.push(Input::Steer(Ticket(7), Message::user("hurry")));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        let (s, fx) = run(journaling(true), inputs);
        assert_eq!(s.phase(), Phase::Done);

        let ran: Vec<String> = batches(&fx).concat();
        assert_eq!(ran, ["a"], "only the allowed call runs");
        let shapes: Vec<String> = entries(&fx)
            .iter()
            .map(|e| match e {
                Entry::Committed { turn, .. } => format!("committed {turn}"),
                Entry::Response { calls, .. } => format!("response {}", calls.len()),
                Entry::Suspended { calls } => format!("suspended {}", calls[0].as_str()),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(shapes, ["committed 0", "response 2", "suspended b"]);
        assert!(
            !fx.iter()
                .skip_while(|e| !matches!(e, Effect::Journal(Entry::Response { .. })))
                .any(|e| matches!(e, Effect::Emit(Event::Committed(_)))),
            "the open turn is not committed"
        );

        let checkpoint = fx
            .iter()
            .find_map(|e| match e {
                Effect::Emit(Event::Suspended(c)) => Some(c.clone()),
                _ => None,
            })
            .unwrap();
        let waiting: Vec<&str> = checkpoint
            .awaiting()
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(waiting, ["b"]);
        assert_eq!(checkpoint.history(), [Message::user("go")]);
        assert!(checkpoint.in_doubt().is_empty());

        assert_eq!(finish(&fx).outcome, Outcome::Suspended);
        assert_eq!(finish(&fx).turns, 1);
        assert_eq!(
            reports(&fx),
            [(vec![7], Delivery::not_delivered(Undelivered::Suspended))],
            "a steer cannot enter an open turn"
        );
        let turn_done = fx
            .iter()
            .filter(|e| matches!(e, Effect::Emit(Event::TurnDone { .. })))
            .count();
        assert_eq!(turn_done, 1, "the turn's model call is done");
    }

    #[test]
    fn a_turn_whose_calls_are_all_suspended_ends_at_once() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::Approval("a".into(), Approval::Suspend));
        let (_, fx) = run(config(true, Some(5)), inputs);
        assert!(batches(&fx).is_empty());
        assert_eq!(finish(&fx).outcome, Outcome::Suspended);
    }

    #[test]
    fn resuming_journals_the_open_turn_again_with_its_kept_results() {
        let (_, fx) = resume_run(
            journaling(false),
            vec![resumed(&["a", "b"], &["a"], &[("b", 1)])],
        );
        let shapes: Vec<String> = entries(&fx)
            .iter()
            .map(|e| match e {
                Entry::Response { calls, .. } => format!("response {}", calls.len()),
                Entry::Finished { result, .. } => format!("finished {}", result.call_id.as_str()),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(shapes, ["response 2", "finished a"]);
        let first_journal = fx.iter().position(|e| matches!(e, Effect::Journal(_)));
        let tools = fx.iter().position(|e| matches!(e, Effect::RunTools(_)));
        assert!(first_journal < tools, "recorded before anything runs");
    }
}
