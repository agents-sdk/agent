//! The run's shell: feeds `step` its inputs and carries out its effects. Decides nothing.
//!
//! Everything a run waits on — the model response, tool calls, hooks, tool progress, the mailbox — is
//! a future or stream owned here and polled from the run's single drive future, so the library
//! spawns no task and dropping the run (its `RunStream`) cancels all of it (`communication.md`,
//! rule 2). Nothing here knows whether a run is stateless or belongs to an `Agent`: every change to
//! the history leaves as an event.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll};

use super::context::RunContext;
use std::collections::BTreeMap;

use super::control::{Control, Kind};
use super::delivery::{Delivery, Ticket, Undelivered};
use super::event::{Event, Outcome, Summary};
use super::hooks::{AfterToolFn, HookSet, JournalFn};
use super::journal::Entry;
use super::message::AppMessage;
use super::observe::Observer;
use super::steering::Notify;
use super::step::{Effect, Input, RunState, ToolDone, step};
use super::tool_cx::{Progress, ToolCx};
use super::tools::{BoxFuture, Tools};
use crate::ai::{Model, ResponseStream};
use crate::provider::pipe::{self, Receiver, Sender};
use crate::provider::{Error, ToolCall, ToolResult};
use std::sync::Arc;

/// What the shell needs to carry out effects.
pub(crate) struct Env<M> {
    pub(crate) model: Model,
    pub(crate) tools: Tools,
    pub(crate) hooks: HookSet<M>,
}

/// Runs the machine to completion, sending events on `events`.
///
/// Steering and follow-ups arrive on `mailbox`. When the run finishes, the mailbox is closed and
/// what was still queued in it is committed, so nothing sent before the close is lost; a send after
/// it fails, and the sender keeps the message.
///
/// Cancellation safe: dropping this future at any await point drops every model call, tool call and
/// hook in flight; history committed so far was already reported.
pub(crate) async fn drive<M: AppMessage>(
    mut state: RunState<M>,
    first: Input<M>,
    env: Env<M>,
    context: RunContext,
    events: Sender<Result<Event<M>, Error>>,
    mut mailbox: Receiver<Control<M>>,
) {
    let (progress, progress_rx) = pipe::pipe();
    let mut sources = Sources {
        model: None,
        tasks: TaskSet::default(),
        mailbox_open: true,
        progress: progress_rx,
        finished: None,
        notify: BTreeMap::new(),
        tickets: 0,
    };
    let mut queued = VecDeque::from([first]);
    let mut observer = Observer::default();
    let journal = env.hooks.journal();
    loop {
        let input = match queued.pop_front() {
            Some(input) => input,
            None => poll_fn(|cx| sources.poll_input(cx, &mut mailbox)).await,
        };
        if let Some(event) = observer.input(&input) {
            if events.send(Ok(event)).is_err() {
                return;
            }
        }
        let (next, effects) = step(state, input);
        state = next;
        for effect in effects {
            for event in observer.effect(&effect) {
                if events.send(Ok(event)).is_err() {
                    return;
                }
            }
            match effect {
                Effect::CallModel(request, model) => {
                    let model = model.as_ref().unwrap_or(&env.model);
                    sources.model = Some(model.send(request));
                }
                Effect::Prepare(upcoming) => {
                    // A call interrupted before it produced anything is dropped here.
                    sources.model = None;
                    let prepared = env.hooks.prepare(upcoming);
                    sources
                        .tasks
                        .push(Box::pin(async move { Input::Prepared(prepared.await) }));
                }
                Effect::Repair(calls) => {
                    for (call, problem) in calls {
                        let id = call.id.clone();
                        let repaired = env.hooks.repair(call, problem, context.clone());
                        sources
                            .tasks
                            .push(Box::pin(async move { Input::Repaired(id, repaired.await) }));
                    }
                }
                Effect::AskApproval(calls) => {
                    for call in calls {
                        let id = call.id.clone();
                        let decision = env.hooks.approve(call, context.clone());
                        sources
                            .tasks
                            .push(Box::pin(async move { Input::Approval(id, decision.await) }));
                    }
                }
                Effect::FinishTurn(turn) => {
                    let decision = env.hooks.finish_turn(turn);
                    sources
                        .tasks
                        .push(Box::pin(async move { Input::Decided(decision.await) }));
                }
                Effect::RunTools(calls) => {
                    let task = Task::new(&env, journal.as_ref(), &progress, &context);
                    for (call, attempt) in calls {
                        sources.tasks.push(task.run(call, attempt));
                    }
                }
                // The run does not go past a durable boundary before it is recorded; while the
                // hook runs, nothing else of the run is polled.
                Effect::Journal(entry) => {
                    if let Err(err) = record(journal.as_ref(), entry).await {
                        return sources.fail(&mut mailbox, &events, err);
                    }
                }
                Effect::Emit(event) => {
                    if events.send(Ok(event)).is_err() {
                        return;
                    }
                }
                Effect::Report(tickets, delivery) => sources.report(tickets, delivery),
                Effect::Finish(summary) => {
                    finish(&mut mailbox, &events, journal.as_ref(), summary).await;
                    return;
                }
                Effect::Fail(err) => return sources.fail(&mut mailbox, &events, err),
            }
        }
    }
}

/// Runs the journal on `entry`, if the run has one.
///
/// Cancellation safe: dropped, the entry may or may not have been recorded, and the run is gone.
async fn record<M>(journal: Option<&Arc<JournalFn<M>>>, entry: Entry<M>) -> Result<(), Error> {
    match journal {
        Some(journal) => journal(entry).await,
        None => Ok(()),
    }
}

/// Ends a finished run: what was still in its mailbox is committed after the last turn (journaled
/// first, and its senders told), then `Done`.
///
/// Cancellation safe: dropped while journaling, the late messages are neither committed nor
/// reported.
async fn finish<M: AppMessage>(
    mailbox: &mut Receiver<Control<M>>,
    events: &Sender<Result<Event<M>, Error>>,
    journal: Option<&Arc<JournalFn<M>>>,
    summary: Summary,
) {
    let (late, notify): (Vec<M>, Vec<Notify>) = mailbox
        .close()
        .into_iter()
        .map(|c| (c.message, c.notify))
        .unzip();
    if summary.outcome == Outcome::Suspended {
        // The turn is open: nothing may come between its calls and their results.
        for notify in notify {
            let _ = notify.send(Delivery::not_delivered(Undelivered::Suspended));
        }
        let _ = events.send(Ok(Event::Done(summary)));
        return;
    }
    if !late.is_empty() {
        let entry = Entry::Committed {
            messages: late.clone(),
            turn: summary.turns,
            usage: summary.usage.clone(),
        };
        if let Err(err) = record(journal, entry).await {
            for notify in notify {
                let _ = notify.send(Delivery::not_delivered(Undelivered::Failed));
            }
            let _ = events.send(Err(err));
            return;
        }
        let _ = events.send(Ok(Event::Committed(late)));
    }
    for notify in notify {
        let _ = notify.send(Delivery::Appended);
    }
    let _ = events.send(Ok(Event::Done(summary)));
}

/// What a tool task needs from the run.
struct Task<'a, M> {
    tools: &'a Tools,
    after_tool: Option<Arc<AfterToolFn>>,
    journal: Option<&'a Arc<JournalFn<M>>>,
    progress: &'a Sender<Progress>,
    context: &'a RunContext,
}

impl<'a, M: AppMessage> Task<'a, M> {
    fn new(
        env: &'a Env<M>,
        journal: Option<&'a Arc<JournalFn<M>>>,
        progress: &'a Sender<Progress>,
        context: &'a RunContext,
    ) -> Self {
        Self {
            tools: &env.tools,
            after_tool: env.hooks.after_tool(),
            journal,
            progress,
            context,
        }
    }

    /// One call: `Started` journaled, the tool, `after_tool`, `Finished` journaled, then its result
    /// goes to the machine.
    fn run(&self, call: ToolCall, attempt: u32) -> BoxFuture<Input<M>> {
        let tool = self.tools.get(&call.name);
        let after_tool = self.after_tool.clone();
        let journal = self.journal.cloned();
        let cx = ToolCx::new(call.id.clone(), self.progress.clone(), self.context.clone())
            .with_attempt(attempt);
        let context = self.context.clone();
        Box::pin(async move {
            let started = Entry::Started {
                id: call.id.clone(),
                attempt,
            };
            let started = record(journal.as_ref(), started).await;
            // Errors are defined away: an unknown tool, a failed call or a failed `Started` is a
            // result the model sees.
            let done: ToolDone = match (started, tool) {
                (Err(err), _) => ToolResult::error(call.id.clone(), err.to_string()).into(),
                (Ok(()), None) => {
                    let unknown = format!("unknown tool `{}`", call.name);
                    let done = ToolResult::error(call.id.clone(), unknown).into();
                    after(after_tool.as_ref(), &call, done, context).await
                }
                (Ok(()), Some(tool)) => match tool.call(call.args.clone(), cx).await {
                    Ok(output) => {
                        let mut result = ToolResult::new(call.id.clone(), output.content);
                        result.is_error = output.is_error;
                        result.details = output.details;
                        let done = ToolDone {
                            result,
                            terminate: output.terminate,
                        };
                        after(after_tool.as_ref(), &call, done, context).await
                    }
                    Err(err) => {
                        let done = ToolResult::error(call.id.clone(), err.to_string()).into();
                        after(after_tool.as_ref(), &call, done, context).await
                    }
                },
            };
            let finished = Entry::Finished {
                result: done.result.clone(),
                terminate: done.terminate,
            };
            if let Err(err) = record(journal.as_ref(), finished).await {
                return Input::Failed(err);
            }
            Input::ToolFinished(call.id, done)
        })
    }
}

/// The `after_tool` layers on a call that ran or failed.
async fn after(
    after_tool: Option<&Arc<AfterToolFn>>,
    call: &ToolCall,
    mut done: ToolDone,
    context: RunContext,
) -> ToolDone {
    if let Some(after_tool) = after_tool {
        if let Some(mut result) = after_tool(call.clone(), done.result.clone(), context).await {
            result.call_id = call.id.clone();
            done.result = result;
        }
    }
    done
}

/// Everything the run is waiting on.
struct Sources<M> {
    model: Option<ResponseStream>,
    tasks: TaskSet<Input<M>>,
    mailbox_open: bool,
    progress: Receiver<Progress>,
    /// A finished task's input, held back until the progress its tool reported on the way has been
    /// delivered: a tool that reports and returns within one poll still has its progress emitted.
    finished: Option<Input<M>>,
    /// Where to report each queued message's delivery, by the ticket the core knows it by.
    notify: BTreeMap<Ticket, Notify>,
    tickets: u64,
}

impl<M: AppMessage> Sources<M> {
    /// Tells the senders of these messages what became of them.
    fn report(&mut self, tickets: Vec<Ticket>, delivery: Delivery) {
        for ticket in tickets {
            if let Some(notify) = self.notify.remove(&ticket) {
                let _ = notify.send(delivery);
            }
        }
    }

    /// The run failed: every message it holds, or that waits in its mailbox, is lost with it, and
    /// the error goes to the run's channel.
    fn fail(
        &mut self,
        mailbox: &mut Receiver<Control<M>>,
        events: &Sender<Result<Event<M>, Error>>,
        err: Error,
    ) {
        let failed = Delivery::not_delivered(Undelivered::Failed);
        let queued = mailbox.close().into_iter().map(|c| c.notify);
        for notify in std::mem::take(&mut self.notify).into_values().chain(queued) {
            let _ = notify.send(failed);
        }
        let _ = events.send(Err(err));
    }

    /// The next input, from whichever source is ready. Control messages first, so steering is never
    /// starved by a busy model stream.
    fn poll_input(
        &mut self,
        cx: &mut Context<'_>,
        mailbox: &mut Receiver<Control<M>>,
    ) -> Poll<Input<M>> {
        if self.mailbox_open {
            match mailbox.poll_recv(cx) {
                Poll::Ready(Some(control)) => {
                    let ticket = Ticket(self.tickets);
                    self.tickets += 1;
                    self.notify.insert(ticket, control.notify);
                    let message = control.message;
                    return Poll::Ready(match control.kind {
                        Kind::Steer => Input::Steer(ticket, message),
                        Kind::Interrupt => Input::Interrupt(ticket, message),
                        Kind::FollowUp => Input::FollowUp(ticket, message),
                    });
                }
                Poll::Ready(None) => self.mailbox_open = false,
                Poll::Pending => {}
            }
        }
        if let Poll::Ready(Some((id, data))) = self.progress.poll_recv(cx) {
            return Poll::Ready(Input::Progress(id, data));
        }
        if let Some(input) = self.finished.take() {
            return Poll::Ready(input);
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
            // The task may have reported progress while it was polled just now.
            if let Poll::Ready(Some((id, data))) = self.progress.poll_recv(cx) {
                self.finished = Some(input);
                return Poll::Ready(Input::Progress(id, data));
            }
            return Poll::Ready(input);
        }
        Poll::Pending
    }
}

/// Futures owned by the run, all running concurrently.
///
/// No concurrency limit: the model decides how many calls a turn makes, and a tool that needs a bound
/// (a rate-limited API) enforces it itself.
struct TaskSet<T> {
    running: Vec<BoxFuture<T>>,
}

impl<T> Default for TaskSet<T> {
    fn default() -> Self {
        Self {
            running: Vec::new(),
        }
    }
}

impl<T> TaskSet<T> {
    fn push(&mut self, task: BoxFuture<T>) {
        self.running.push(task);
    }

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        if self.running.is_empty() {
            return Poll::Ready(None);
        }
        for i in 0..self.running.len() {
            if let Poll::Ready(output) = Pin::as_mut(&mut self.running[i]).poll(cx) {
                drop(self.running.swap_remove(i));
                return Poll::Ready(Some(output));
            }
        }
        Poll::Pending
    }
}
