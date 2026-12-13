//! The run's shell: feeds `step` its inputs and carries out its effects. Decides nothing.
//!
//! Everything a run waits on — the model response, tool calls, approval hooks, the mailbox — is a
//! future or stream owned here and polled from the run's single drive future, so the library spawns no
//! task and dropping the run (its `RunStream`) cancels all of it (`communication.md`, rule 2).

use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use super::approval::Approval;
use super::control::Control;
use super::event::Event;
use super::message::AppMessage;
use super::step::{Effect, Input, RunState, step};
use super::tool::{BoxFuture, ErasedTool};
use super::tool_cx::ToolCx;
use crate::ai::{Model, ResponseStream};
use crate::provider::pipe::{Receiver, Sender};
use crate::provider::{Error, ToolCall, ToolResult};

pub(crate) type ApproveFn = dyn Fn(ToolCall) -> BoxFuture<Approval> + Send + Sync;
pub(crate) type CommitFn<M> = dyn Fn(Vec<M>) + Send + Sync;

/// What the shell needs to carry out effects.
pub(crate) struct Env<M> {
    pub(crate) model: Model,
    pub(crate) tools: Arc<BTreeMap<String, Arc<dyn ErasedTool>>>,
    pub(crate) approve: Option<Arc<ApproveFn>>,
    pub(crate) commit: Arc<CommitFn<M>>,
    /// Concurrent tool calls (defaults table in `api.md`).
    pub(crate) tool_limit: usize,
}

/// Runs the machine to completion, sending events on `events`.
///
/// Cancellation safe: dropping this future at any await point drops every model call, tool call and
/// hook in flight; history committed so far stays committed.
pub(crate) async fn drive<M: AppMessage>(
    mut state: RunState<M>,
    first: Input<M>,
    env: Env<M>,
    events: Sender<Result<Event, Error>>,
    mailbox: &mut Receiver<Control<M>>,
) {
    let mut sources = Sources {
        model: None,
        tasks: TaskSet::new(env.tool_limit),
        mailbox_open: true,
    };
    let mut queued = VecDeque::from([first]);
    loop {
        let input = match queued.pop_front() {
            Some(input) => input,
            None => poll_fn(|cx| sources.poll_input(cx, mailbox)).await,
        };
        let (next, effects) = step(state, input);
        state = next;
        for effect in effects {
            match effect {
                Effect::CallModel(request) => sources.model = Some(env.model.send(request)),
                Effect::AskApproval(calls) => {
                    for call in calls {
                        let id = call.id.clone();
                        match &env.approve {
                            Some(approve) => {
                                let decision = approve(call);
                                sources.tasks.push(Box::pin(async move {
                                    Input::Approval(id, decision.await)
                                }));
                            }
                            None => queued.push_back(Input::Approval(id, Approval::Allow)),
                        }
                    }
                }
                Effect::RunTools(calls) => {
                    for call in calls {
                        sources.tasks.push(run_tool(&env, &events, call));
                    }
                }
                Effect::Commit(messages) => (env.commit)(messages),
                Effect::Emit(event) => {
                    if events.send(Ok(event)).is_err() {
                        return;
                    }
                }
                Effect::Finish(summary) => {
                    let _ = events.send(Ok(Event::Done(summary)));
                    return;
                }
                Effect::Fail(err) => {
                    let _ = events.send(Err(err));
                    return;
                }
            }
        }
    }
}

fn run_tool<M: AppMessage>(
    env: &Env<M>,
    events: &Sender<Result<Event, Error>>,
    call: ToolCall,
) -> BoxFuture<Input<M>> {
    let tool = env.tools.get(&call.name).cloned();
    let cx = ToolCx::new(call.id.clone(), events.clone());
    Box::pin(async move {
        // Errors are defined away: an unknown tool or a failed call is a result the model sees.
        let result = match tool {
            None => ToolResult::error(call.id.clone(), format!("unknown tool `{}`", call.name)),
            Some(tool) => match tool.call(call.args, cx).await {
                Ok(output) => ToolResult::new(call.id.clone(), output.content),
                Err(err) => ToolResult::error(call.id.clone(), err.to_string()),
            },
        };
        Input::ToolFinished(call.id, result)
    })
}

/// Everything the run is waiting on.
struct Sources<M> {
    model: Option<ResponseStream>,
    tasks: TaskSet<Input<M>>,
    mailbox_open: bool,
}

impl<M: AppMessage> Sources<M> {
    /// The next input, from whichever source is ready. Control messages first, so steering is never
    /// starved by a busy model stream.
    fn poll_input(
        &mut self,
        cx: &mut Context<'_>,
        mailbox: &mut Receiver<Control<M>>,
    ) -> Poll<Input<M>> {
        if self.mailbox_open {
            match mailbox.poll_recv(cx) {
                Poll::Ready(Some(Control::Steer(m))) => return Poll::Ready(Input::Steer(m)),
                Poll::Ready(Some(Control::FollowUp(m))) => return Poll::Ready(Input::FollowUp(m)),
                Poll::Ready(None) => self.mailbox_open = false,
                Poll::Pending => {}
            }
        }
        if let Some(model) = &mut self.model {
            match model.poll_event(cx) {
                Poll::Ready(Some(Ok(event))) => return Poll::Ready(Input::Model(event)),
                Poll::Ready(Some(Err(err))) => {
                    self.model = None;
                    return Poll::Ready(Input::ModelFailed(err));
                }
                // The normalized stream ends right after `Stop`, which the machine has seen.
                Poll::Ready(None) => self.model = None,
                Poll::Pending => {}
            }
        }
        if let Poll::Ready(Some(input)) = self.tasks.poll_next(cx) {
            return Poll::Ready(input);
        }
        Poll::Pending
    }
}

/// Futures owned by the run, at most `limit` running at once, the rest waiting in order.
struct TaskSet<T> {
    running: Vec<BoxFuture<T>>,
    waiting: VecDeque<BoxFuture<T>>,
    limit: usize,
}

impl<T> TaskSet<T> {
    fn new(limit: usize) -> Self {
        Self {
            running: Vec::new(),
            waiting: VecDeque::new(),
            limit: limit.max(1),
        }
    }

    fn push(&mut self, task: BoxFuture<T>) {
        if self.running.len() < self.limit {
            self.running.push(task);
        } else {
            self.waiting.push_back(task);
        }
    }

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        if self.running.is_empty() {
            return Poll::Ready(None);
        }
        for i in 0..self.running.len() {
            if let Poll::Ready(output) = Pin::as_mut(&mut self.running[i]).poll(cx) {
                drop(self.running.swap_remove(i));
                if let Some(next) = self.waiting.pop_front() {
                    self.running.push(next);
                }
                return Poll::Ready(Some(output));
            }
        }
        Poll::Pending
    }
}
