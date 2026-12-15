//! The run state machine (`runtime.md`). Pure: values in, values out.
//!
//! Every behavior of a run is a row of the transition table in `docs/design/runtime.md`; this file is
//! that table. The shell (`drive`) only feeds inputs and carries out effects.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::approval::Approval;
use super::event::{Event, Outcome, Summary};
use super::message::AppMessage;
use crate::ai::accumulate::Accumulator;
use crate::provider::{
    Content, Error, Executor, Json, Message, ModelId, Request, Role, StreamEvent, ToolCall,
    ToolCallId, ToolResult, ToolSpec, Usage,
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
}

#[derive(Clone, Debug)]
pub(crate) enum Input<M> {
    /// Begin: commit these messages (none for a stateless run), then call the model.
    Start(Vec<M>),
    /// The `compact` hook's answer: the history to continue with, or `None` to keep it.
    Compacted(Option<Vec<M>>),
    Model(StreamEvent),
    ModelFailed(Error),
    ToolFinished(ToolCallId, ToolResult),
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
        (Phase::RunningTools, Input::ToolFinished(id, result)) => {
            state.on_tool_finished(id, result, &mut fx);
        }
        (Phase::RunningTools, Input::Progress(id, data)) => {
            if state.calls.iter().any(|c| c.id == id) && !state.results.contains_key(&id) {
                fx.push(Effect::Emit(Event::ToolProgress { id, data }));
            }
        }
        (
            Phase::Compacting | Phase::Calling | Phase::Approving | Phase::RunningTools,
            Input::Steer(m),
        ) => {
            state.steer.push(m);
        }
        (
            Phase::Compacting | Phase::Calling | Phase::Approving | Phase::RunningTools,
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
        self.decided.clear();
        if self.calls.is_empty() {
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

    fn on_tool_finished(&mut self, id: ToolCallId, result: ToolResult, fx: &mut Vec<Effect<M>>) {
        if !self.calls.iter().any(|c| c.id == id) || self.results.contains_key(&id) {
            return;
        }
        fx.push(Effect::Emit(Event::ToolResult(result.clone())));
        self.results.insert(id, result);
        if self.results.len() == self.calls.len() {
            self.end_of_turn(fx);
        }
    }

    /// The end-of-turn rule from `runtime.md`.
    fn end_of_turn(&mut self, fx: &mut Vec<Effect<M>>) {
        let mut committed = vec![M::from(self.last.clone())];
        if !self.calls.is_empty() {
            let results = self
                .calls
                .iter()
                .filter_map(|c| self.results.get(&c.id).cloned())
                .map(Content::ToolResult)
                .collect();
            committed.push(M::from(Message::new(Role::Tool, results)));
        }
        self.commit(committed, fx);
        let turn_usage = self.response.usage().clone();
        self.usage = std::mem::take(&mut self.usage) + turn_usage.clone();
        fx.push(Effect::Emit(Event::TurnDone { usage: turn_usage }));

        let tools_ran = !self.calls.is_empty();
        let proceed = tools_ran || !self.steer.is_empty() || !self.follow_up.is_empty();
        if !proceed {
            self.finish(Outcome::Completed, fx);
            return;
        }
        if self.config.max_turns.is_some_and(|max| self.turns >= max) {
            self.finish(Outcome::MaxTurns, fx);
            return;
        }
        let mut queued = std::mem::take(&mut self.steer);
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
        inputs.push(Input::ToolFinished("b".into(), ToolResult::text("b", "B")));
        inputs.push(Input::ToolFinished("a".into(), ToolResult::text("a", "A")));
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
        inputs.push(Input::ToolFinished("a".into(), ToolResult::text("a", "A")));
        let (_, fx) = run(config(false, Some(1)), inputs);
        assert_eq!(finish(&fx).outcome, Outcome::MaxTurns);
    }

    #[test]
    fn without_max_turns_a_tool_loop_continues() {
        let mut inputs = vec![Input::Start(vec![Message::user("go")])];
        for id in ["a", "b", "c"] {
            inputs.extend(tool_reply(&[id]));
            inputs.push(Input::ToolFinished(id.into(), ToolResult::text(id, "r")));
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
            ToolResult::text("ghost", "x"),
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
        inputs.push(Input::ToolFinished("a".into(), ToolResult::text("a", "A")));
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
                .prop_map(|id| Input::ToolFinished(id.into(), ToolResult::text(id, "r"))),
            id.prop_map(|id| Input::Approval(id.into(), Approval::Allow)),
            Just(Input::Steer(Message::user("s"))),
            Just(Input::FollowUp(Message::user("f"))),
            Just(Input::Abort),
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
        ) {
            let cfg = Arc::new(Config { compaction, ..(*config(approval, Some(3))).clone() });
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
    }
}
