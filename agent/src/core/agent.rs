//! `Agent`: configuration plus conversation state, and `Run`, one prompt's run (`runtime.md`).

use std::collections::BTreeMap;
use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use super::approval::Approval;
use super::control::Control;
use super::drive::{ApproveFn, Env, drive};
use super::event::Summary;
use super::message::AppMessage;
use super::run_stream::RunStream;
use super::step::{Config, Input, RunState};
use super::tool::{BoxFuture, ErasedTool, Tool};
use crate::ai::Model;
use crate::provider::pipe::{self, Receiver, Sender};
use crate::provider::{Error, ErrorKind, Message, ToolCall};

/// Defaults table: `api.md`, "Stability contract". Change only in a major release.
const DEFAULT_MAX_TURNS: u32 = 50;
const TOOL_CONCURRENCY: usize = 8;

/// A model, its tools and a conversation.
///
/// A cheap `Clone` handle: clones share the conversation, so one task can read a run while another
/// steers it. Builder methods configure the handle they are called on.
///
/// ```no_run
/// # async fn demo() -> agent::Result<()> {
/// use agent::Agent;
///
/// let agent = Agent::new(agent::model("openai/gpt-5-mini")?).system("Be brief");
/// let done = agent.prompt("What is ownership in Rust?").await?;
/// println!("{}", done.text());
/// # Ok(())
/// # }
/// ```
pub struct Agent<M: AppMessage = Message> {
    settings: Arc<Settings>,
    shared: Arc<Mutex<Shared<M>>>,
}

#[derive(Clone)]
struct Settings {
    model: Model,
    system: Option<String>,
    tools: BTreeMap<String, Arc<dyn ErasedTool>>,
    max_turns: u32,
    approve: Option<Arc<ApproveFn>>,
}

struct Shared<M> {
    history: Vec<M>,
    /// The active run's mailbox (channel C4) and its id.
    active: Option<(u64, Sender<Control<M>>)>,
    next_run: u64,
}

impl Agent {
    /// An agent with no tools and an empty conversation.
    ///
    /// The history holds [`Message`]s; for application message types use [`Agent::app`].
    #[must_use]
    pub fn new(model: Model) -> Self {
        Self::app(model)
    }
}

impl<M: AppMessage> Agent<M> {
    /// An agent whose history holds application messages `M` (see [`AppMessage`]).
    ///
    /// ```
    /// # use agent::{Agent, Message, Model};
    /// # fn demo(model: Model) {
    /// // `Message` itself is an `AppMessage`; real applications use their own type.
    /// let agent: Agent<Message> = Agent::app(model);
    /// # }
    /// ```
    #[must_use]
    pub fn app(model: Model) -> Self {
        Self {
            settings: Arc::new(Settings {
                model,
                system: None,
                tools: BTreeMap::new(),
                max_turns: DEFAULT_MAX_TURNS,
                approve: None,
            }),
            shared: Arc::new(Mutex::new(Shared {
                history: Vec::new(),
                active: None,
                next_run: 0,
            })),
        }
    }

    /// The system prompt.
    #[must_use]
    pub fn system(mut self, system: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.settings).system = Some(system.into());
        self
    }

    /// Registers a tool. A tool with the same name replaces the earlier one.
    #[must_use]
    pub fn tool(mut self, tool: impl Tool) -> Self {
        let name = tool.spec().name;
        Arc::make_mut(&mut self.settings)
            .tools
            .insert(name, Arc::new(tool));
        self
    }

    /// The most model calls in one run; a run that reaches it ends with
    /// [`Outcome::MaxTurns`](super::Outcome::MaxTurns). A safety net only: runs end on their own when
    /// the model stops calling tools.
    #[must_use]
    pub fn max_turns(mut self, max_turns: u32) -> Self {
        Arc::make_mut(&mut self.settings).max_turns = max_turns.max(1);
        self
    }

    /// Decides whether each tool call may run.
    ///
    /// Called once per client tool call, after the model's response is complete and before any tool of
    /// that turn runs; the calls of one turn are decided concurrently. A denied call gets an error
    /// result the model can see.
    #[must_use]
    pub fn approve<F, Fut>(mut self, approve: F) -> Self
    where
        F: Fn(ToolCall) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Approval> + Send + 'static,
    {
        let approve: Arc<ApproveFn> =
            Arc::new(move |call| -> BoxFuture<Approval> { Box::pin(approve(call)) });
        Arc::make_mut(&mut self.settings).approve = Some(approve);
        self
    }

    /// Starts a run with `message`. Nothing happens until the run is awaited or streamed.
    ///
    /// One run per agent at a time: while a run is active, the new run fails with
    /// [`ErrorKind::InvalidRequest`]; talk to the active run with [`steer`](Self::steer) and
    /// [`follow_up`](Self::follow_up) instead.
    pub fn prompt(&self, message: impl Into<M>) -> Run {
        let message = message.into();
        let (id, history, mailbox) = {
            let mut shared = lock(&self.shared);
            if shared
                .active
                .as_ref()
                .is_some_and(|(_, tx)| !tx.is_closed())
            {
                let err = Error::new(
                    ErrorKind::InvalidRequest,
                    "this agent already has an active run",
                );
                return Run::new(RunStream::new(pipe::from_items([Err(err)])));
            }
            let (tx, rx) = pipe::pipe();
            let id = shared.next_run;
            shared.next_run += 1;
            shared.active = Some((id, tx));
            (id, shared.history.clone(), rx)
        };
        let settings = &self.settings;
        let config = Arc::new(Config {
            model: settings.model.id().clone(),
            system: settings.system.clone(),
            tools: settings.tools.values().map(|t| t.spec()).collect(),
            max_turns: settings.max_turns,
            approval: settings.approve.is_some(),
        });
        let shared = Arc::clone(&self.shared);
        let commit_to = Arc::clone(&self.shared);
        let env = Env {
            model: settings.model.clone(),
            tools: Arc::new(settings.tools.clone()),
            approve: settings.approve.clone(),
            commit: Arc::new(move |messages| lock(&commit_to).history.extend(messages)),
            tool_limit: TOOL_CONCURRENCY,
        };
        let state = RunState::new(config, history);
        let events = pipe::produced(move |tx| async move {
            let mut guard = ActiveRun {
                shared,
                id,
                mailbox,
            };
            drive(state, Input::Start(message), env, tx, &mut guard.mailbox).await;
        });
        Run::new(RunStream::new(events))
    }

    /// Steers the active run: `message` is added before its next model call, after the current turn's
    /// tools finish. With no active run, it is appended to the conversation.
    pub fn steer(&self, message: impl Into<M>) {
        self.send(Control::Steer(message.into()));
    }

    /// Queues `message` for when the active run would complete; the run then continues with it. With no
    /// active run, it is appended to the conversation.
    pub fn follow_up(&self, message: impl Into<M>) {
        self.send(Control::FollowUp(message.into()));
    }

    /// The conversation so far: whole turns only.
    #[must_use]
    pub fn history(&self) -> Vec<M> {
        lock(&self.shared).history.clone()
    }

    fn send(&self, control: Control<M>) {
        let mut shared = lock(&self.shared);
        // A closed mailbox belongs to a run that was dropped before it started.
        if let Some((_, tx)) = shared.active.as_ref().filter(|(_, tx)| !tx.is_closed()) {
            // The run's drive future holds the receiver; it closes only under this lock (`ActiveRun`).
            let _ = tx.send(control);
            return;
        }
        shared.history.push(control.into_message());
    }
}

impl<M: AppMessage> Clone for Agent<M> {
    fn clone(&self) -> Self {
        Self {
            settings: Arc::clone(&self.settings),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<M: AppMessage> fmt::Debug for Agent<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Agent")
            .field("model", &self.settings.model)
            .field("tools", &self.settings.tools.keys().collect::<Vec<_>>())
            .field("max_turns", &self.settings.max_turns)
            .finish_non_exhaustive()
    }
}

/// Marks the run active for as long as its drive future lives, so dropping the run (or its end)
/// frees the agent. Messages still in the mailbox go to the history, as if sent with no active run.
struct ActiveRun<M: AppMessage> {
    shared: Arc<Mutex<Shared<M>>>,
    id: u64,
    mailbox: Receiver<Control<M>>,
}

impl<M: AppMessage> Drop for ActiveRun<M> {
    fn drop(&mut self) {
        let mut shared = lock(&self.shared);
        if shared.active.as_ref().is_some_and(|(id, _)| *id == self.id) {
            shared.active = None;
        }
        let mut cx = Context::from_waker(Waker::noop());
        while let Poll::Ready(Some(control)) = self.mailbox.poll_recv(&mut cx) {
            shared.history.push(control.into_message());
        }
    }
}

fn lock<M>(shared: &Mutex<Shared<M>>) -> MutexGuard<'_, Shared<M>> {
    // The lock guards plain data updated in single steps; a panic elsewhere leaves it consistent.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One run of an [`Agent`]: `.await` it for the [`Summary`], or call [`stream`](Self::stream) for
/// its events.
///
/// Dropping it before it finishes cancels the run; whole turns already finished stay in the
/// conversation.
#[must_use = "a run does nothing unless awaited or streamed"]
pub struct Run {
    stream: RunStream,
}

impl Run {
    fn new(stream: RunStream) -> Self {
        Self { stream }
    }

    /// The run's events as they happen.
    pub fn stream(self) -> RunStream {
        self.stream
    }
}

impl fmt::Debug for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Run")
    }
}

impl IntoFuture for Run {
    type Output = Result<Summary, Error>;
    type IntoFuture = RunFuture;

    fn into_future(self) -> RunFuture {
        RunFuture(Box::pin(self.stream.collect()))
    }
}

/// The future of an awaited [`Run`]. Dropping it cancels the run.
#[must_use = "futures do nothing unless awaited"]
pub struct RunFuture(Pin<Box<dyn Future<Output = Result<Summary, Error>> + Send>>);

impl Future for RunFuture {
    type Output = Result<Summary, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

impl fmt::Debug for RunFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunFuture")
    }
}
