//! The run state machine (`runtime.md`). Pure: values in, values out.
//!
//! Every behavior of a run is a row of the transition table in `docs/design/runtime.md`; this file is
//! that table. The shell (`drive`) only feeds inputs and carries out effects.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::approval::Approval;
use super::event::{Event, Outcome, Summary};
use super::message::AppMessage;
use super::turn::{Decision, Turn};
use crate::ai::accumulate::Accumulator;
use crate::provider::{
    Content, Error, Executor, Json, Message, ModelId, Request, Role, StopReason, StreamEvent,
    ToolCall, ToolCallId, ToolResult, ToolSpec, Usage,
};

/// Fixed for the whole run.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(crate) model: ModelId,
    pub(crate) system: Option<String>,
    pub(crate) tools: Vec<ToolSpec>,
    /// `None`: no limit.
    pub(crate) max_turns: Option<u32>,
    /// Whether tool calls go through the `approve` hook.
    pub(crate) approval: bool,
    /// Whether the `compact` hook sees the history before every model call.
    pub(crate) compaction: bool,
    /// Whether the `finish_turn` hook decides after every turn.
    pub(crate) deciding: bool,
}

/// The error text of a tool call in a response cut off by the output limit: its arguments may be
/// incomplete, so it is not run. A mechanism message (`architecture.md`, rule 2).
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
    /// The `compact` hook's answer: the history to continue with, or `None` to keep it.
    Compacted(Option<Vec<M>>),
    Model(StreamEvent),
    ModelFailed(Error),
    ToolFinished(ToolCallId, ToolDone),
    /// The `finish_turn` hook's answer.
    Decided(Option<Decision<M>>),
    Approval(ToolCallId, Approval),
    /// A running tool reported progress.
    Progress(ToolCallId, Json),
    Steer(M),
    FollowUp(M),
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
    CallModel(Request),
    /// Run the `compact` hook on this history, then answer with `Input::Compacted`.
    Compact(Vec<M>),
    AskApproval(Vec<ToolCall>),
    RunTools(Vec<ToolCall>),
    /// Run the `finish_turn` hook on this turn, then answer with `Input::Decided`.
    FinishTurn(Turn),
    Emit(Event<M>),
    Finish(Summary),
    Fail(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Compacting,
    Calling,
    Approving,
    RunningTools,
    /// Waiting for the `finish_turn` hook.
    Deciding,
    Done,
}

#[derive(Clone, Debug)]
pub(crate) struct RunState<M> {
    config: Arc<Config>,
    history: Vec<M>,
    phase: Phase,
    response: Accumulator,
    /// The current turn's client tool calls, in the order the model asked for them.
    calls: Vec<ToolCall>,
    results: BTreeMap<ToolCallId, ToolResult>,
    /// The calls of the current turn whose tool asked to end the run.
    terminating: BTreeSet<ToolCallId>,
    decided: BTreeMap<ToolCallId, Approval>,
    steer: Vec<M>,
    follow_up: Vec<M>,
    turns: u32,
    usage: Usage,
    /// The last complete assistant message.
    last: Message,
}

impl<M: AppMessage> RunState<M> {
    pub(crate) fn new(config: Arc<Config>, history: Vec<M>) -> Self {
        Self {
            config,
            history,
            phase: Phase::Idle,
            response: Accumulator::new(),
            calls: Vec::new(),
            results: BTreeMap::new(),
            terminating: BTreeSet::new(),
            decided: BTreeMap::new(),
            steer: Vec::new(),
            follow_up: Vec::new(),
            turns: 0,
            usage: Usage::default(),
            last: Message::new(Role::Assistant, Vec::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> Phase {
        self.phase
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
            fx.push(Effect::Finish(summary));
        }
        (Phase::Idle, Input::Start(messages)) => {
            if !messages.is_empty() {
                state.commit(messages, &mut fx);
            }
            state.call_model(&mut fx);
        }
        (Phase::Compacting, Input::Compacted(history)) => {
            if let Some(history) = history {
                state.history.clone_from(&history);
                fx.push(Effect::Emit(Event::Compacted(history)));
            }
            state.request_model(&mut fx);
        }
        (Phase::Calling, Input::Model(event)) => state.on_model(event, &mut fx),
        (Phase::Calling, Input::ModelFailed(err)) => {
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
        (Phase::RunningTools, Input::Progress(id, data)) => {
            if state.calls.iter().any(|c| c.id == id) && !state.results.contains_key(&id) {
                fx.push(Effect::Emit(Event::ToolProgress { id, data }));
            }
        }
        (
            Phase::Compacting
            | Phase::Calling
            | Phase::Approving
            | Phase::RunningTools
            | Phase::Deciding,
            Input::Steer(m),
        ) => {
            state.steer.push(m);
        }
        (
            Phase::Compacting
            | Phase::Calling
            | Phase::Approving
            | Phase::RunningTools
            | Phase::Deciding,
            Input::FollowUp(m),
        ) => {
            state.follow_up.push(m);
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
        } else if self.config.approval {
            self.phase = Phase::Approving;
            fx.push(Effect::AskApproval(self.calls.clone()));
        } else {
            self.phase = Phase::RunningTools;
            fx.push(Effect::RunTools(self.calls.clone()));
        }
    }

    fn on_approval(&mut self, id: ToolCallId, decision: Approval, fx: &mut Vec<Effect<M>>) {
        if !self.calls.iter().any(|c| c.id == id) || self.decided.contains_key(&id) {
            return;
        }
        if let Approval::Deny { reason } = &decision {
            let result = ToolResult::error(id.clone(), reason.clone());
            fx.push(Effect::Emit(Event::ToolResult(result.clone())));
            self.results.insert(id.clone(), result);
        }
        self.decided.insert(id, decision);
        if self.decided.len() < self.calls.len() {
            return;
        }
        let allowed: Vec<ToolCall> = self
            .calls
            .iter()
            .filter(|c| matches!(self.decided.get(&c.id), Some(Approval::Allow)))
            .cloned()
            .collect();
        if allowed.is_empty() {
            self.end_of_turn(fx);
        } else {
            self.phase = Phase::RunningTools;
            fx.push(Effect::RunTools(allowed));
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
        self.results.insert(id, done.result);
        if self.results.len() == self.calls.len() {
            self.end_of_turn(fx);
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
        self.commit(committed, fx);
        let turn_usage = self.response.usage().clone();
        self.usage = std::mem::take(&mut self.usage) + turn_usage.clone();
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
        let mut queued = prepared;
        queued.append(&mut self.steer);
        if !tools_ran && queued.is_empty() {
            queued = std::mem::take(&mut self.follow_up);
        }
        if !queued.is_empty() {
            self.commit(queued, fx);
        }
        self.call_model(fx);
    }

    /// Before every model call the `compact` hook, when there is one, sees the history.
    fn call_model(&mut self, fx: &mut Vec<Effect<M>>) {
        if self.config.compaction {
            self.phase = Phase::Compacting;
            fx.push(Effect::Compact(self.history.clone()));
        } else {
            self.request_model(fx);
        }
    }

    fn request_model(&mut self, fx: &mut Vec<Effect<M>>) {
        self.phase = Phase::Calling;
        self.response = Accumulator::new();
        self.calls.clear();
        let mut request = Request::new(self.config.model.clone()).with_messages(
            self.history
                .iter()
                .filter_map(AppMessage::to_llm)
                .cloned()
                .collect(),
        );
        if let Some(system) = &self.config.system {
            request = request.with_system(system.clone());
        }
        for tool in &self.config.tools {
            request = request.with_tool(tool.clone());
        }
        fx.push(Effect::CallModel(request));
    }

    fn commit(&mut self, messages: Vec<M>, fx: &mut Vec<Effect<M>>) {
        self.history.extend(messages.iter().cloned());
        fx.push(Effect::Emit(Event::Committed(messages)));
    }

    fn finish(&mut self, outcome: Outcome, fx: &mut Vec<Effect<M>>) {
        let summary = self.summary(outcome, false);
        self.phase = Phase::Done;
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
            approval,
            compaction: false,
            deciding: false,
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

    fn kinds(fx: &[Effect<Message>]) -> Vec<&'static str> {
        fx.iter()
            .map(|e| match e {
                Effect::CallModel(_) => "call",
                Effect::AskApproval(_) => "ask",
                Effect::RunTools(_) => "tools",
                Effect::Compact(_) => "compact",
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
        match &fx[1] {
            Effect::CallModel(req) => {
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
            matches!(fx.last(), Some(Effect::RunTools(calls)) if calls.len() == 1 && calls[0].id.as_str() == "b")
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

    #[test]
    fn steering_lands_before_the_next_call_and_follow_ups_after_completion() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        inputs.push(Input::Steer(Message::user("steer")));
        inputs.push(Input::FollowUp(Message::user("later")));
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
        inputs.push(Input::Steer(Message::user("steer")));
        inputs.push(Input::Decided(Some(Decision::Continue(vec![
            Message::user("keep going"),
        ]))));
        let (s, fx) = run(deciding(Some(5)), inputs);
        assert_eq!(s.phase(), Phase::Calling);
        let Some(Effect::Emit(Event::Committed(last))) = fx.iter().rev().nth(1) else {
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

    #[test]
    fn compaction_comes_before_every_model_call() {
        let cfg = Arc::new(Config {
            compaction: true,
            ..(*config(false, Some(5))).clone()
        });
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        // Keep the history as it is before the first call; replace it before the second.
        inputs.push(Input::Compacted(None));
        inputs.extend(tool_reply(&["a"]));
        inputs.push(Input::ToolFinished(
            "a".into(),
            ToolResult::text("a", "A").into(),
        ));
        inputs.push(Input::Compacted(Some(vec![Message::user("summary")])));
        inputs.extend(text_reply("done"));
        let (s, fx) = run(cfg, inputs);
        assert_eq!(
            kinds(&fx),
            [
                "commit",
                "compact",
                "call",
                "toolcall",
                "tools",
                "result",
                "commit",
                "turn",
                "compact",
                "compacted",
                "call",
                "text",
                "commit",
                "turn",
                "finish"
            ]
        );
        // The request after compaction is built from the replaced history.
        let Some(Effect::CallModel(second)) = fx
            .iter()
            .filter(|e| matches!(e, Effect::CallModel(_)))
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
            Just(Input::Compacted(None)),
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
            Just(Input::Steer(Message::user("s"))),
            Just(Input::FollowUp(Message::user("f"))),
            Just(Input::Abort),
            Just(Input::Decided(None)),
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
                compaction in any::<bool>(),
                deciding in any::<bool>(),
            ) {
                let cfg = Arc::new(Config { compaction, deciding, ..(*config(approval, Some(3))).clone() });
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
                    prop_assert!(matches!(fx.as_slice(), [Effect::Finish(s)] if s.outcome == Outcome::Aborted));
                }
            }

            /// Whatever the hooks and tools answer, every committed assistant message with client tool
            /// calls is followed, in the same commit, by results for all of them.
            #[test]
            fn no_call_is_committed_without_its_result(
                inputs in prop::collection::vec(arb_input(), 0..60),
                approval in any::<bool>(),
                deciding in any::<bool>(),
            ) {
                let cfg = Arc::new(Config { deciding, ..(*config(approval, Some(4))).clone() });
                let (_, fx) = run(cfg, inputs);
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
}
