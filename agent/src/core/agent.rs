//! `Agent`: a configuration (model, system prompt, tools, hooks, limits) and, for `prompt`, a
//! conversation kept in memory (`runtime.md`, `extension-points.md`).
//!
//! The stateless [`Agent::run`] is the primitive. [`Agent::prompt`] is a thin layer over it: it
//! reads the run's events the way any application would, folds `Committed` and `Compacted` into the
//! stored history, and adds the one-active-prompt rule and the steering mailbox.

use std::fmt;
use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::approval::Approval;
use super::context::RunContext;
use super::control::{Control, Kind};
use super::delivery::Delivery;
use super::drive::{Env, drive};
use super::event::Event;
use super::hooks::{
    AfterToolFn, ApproveFn, CompactFn, FinishTurnFn, HookSet, Hooks, JournalFn, PrepareFn, RepairFn,
};
use super::journal::{Checkpoint, Entry};
use super::message::AppMessage;
use super::prepare::{Prepared, Upcoming};
use super::resume;
use super::run::{ContextSlot, Run};
use super::run_stream::RunStream;
use super::snapshot::Snapshot;
use super::steering::Steering;
use super::step::{Approvals, Config, Input, RunState};
use super::tools::{BoxFuture, Tool, ToolSet, Tools};
use super::turn::{Decision, Turn};
use crate::ai::Model;
use crate::provider::pipe::{self, Receiver, Sender};
use crate::provider::{Error, ErrorKind, Message, ToolCall, ToolResult};

/// A model, its tools and hooks, and a conversation.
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
    settings: Arc<Settings<M>>,
    shared: Arc<Mutex<Shared<M>>>,
}

#[derive(Clone)]
struct Settings<M> {
    model: Model,
    system: Option<String>,
    tools: Tools,
    max_turns: Option<u32>,
    tool_concurrency: Option<usize>,
    hooks: HookSet<M>,
    context: RunContext,
}

struct Shared<M> {
    history: Vec<M>,
    /// The active prompt's mailbox (channel C4) and its id.
    active: Option<(u64, Sender<Control<M>>)>,
    next_run: u64,
}

impl Agent {
    /// An agent with no tools and an empty conversation.
    ///
    /// The history holds [`Message`]s; for application message types use [`Agent::app`].
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("Hello!").model());
    /// let summary = agent.prompt("Hi").await?;
    /// assert_eq!(summary.text(), "Hello!");
    /// # Ok(()) }
    /// ```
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
                tools: Tools::new(),
                max_turns: None,
                tool_concurrency: None,
                hooks: HookSet::default(),
                context: RunContext::new(),
            }),
            shared: Arc::new(Mutex::new(Shared {
                history: Vec::new(),
                active: None,
                next_run: 0,
            })),
        }
    }

    /// The system prompt.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("Bonjour");
    /// let agent = Agent::new(faux.model()).system("Answer in French");
    /// agent.prompt("Hello").await?;
    /// assert_eq!(faux.requests()[0].system.as_deref(), Some("Answer in French"));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn system(mut self, system: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.settings).system = Some(system.into());
        self
    }

    /// Adds a tool. A tool with the same name replaces the earlier one.
    ///
    /// ```
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// use agent::testing::Faux;
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("weather", json!({ "city": "Oslo" })).say("Sunny.");
    /// let agent = Agent::new(faux.model()).tool(WeatherTool);
    /// agent.prompt("Weather in Oslo?").await?;
    /// assert_eq!(faux.requests()[0].tools[0].name, "weather");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn tool(mut self, tool: impl Tool) -> Self {
        let settings = Arc::make_mut(&mut self.settings);
        settings.tools = std::mem::take(&mut settings.tools).tool(tool);
        self
    }

    /// Adds a set of tools: a `#[tools] impl`, a [`Tools`] value, or any [`ToolSet`].
    ///
    /// ```
    /// use agent::{Agent, tools};
    ///
    /// struct Notes;
    ///
    /// #[tools]
    /// impl Notes {
    ///     /// Add a note
    ///     fn add(&self, text: String) -> String {
    ///         format!("saved: {text}")
    ///     }
    ///     /// Count the notes
    ///     fn count(&self) -> u32 {
    ///         0
    ///     }
    /// }
    ///
    /// let agent = Agent::new(agent::testing::Faux::new().model()).tools(Notes);
    /// # let _ = agent;
    /// ```
    #[must_use]
    pub fn tools(mut self, set: impl ToolSet) -> Self {
        let settings = Arc::make_mut(&mut self.settings);
        settings.tools = std::mem::take(&mut settings.tools).tools(set);
        self
    }

    /// Limits model calls per run; a run that reaches the limit ends with
    /// [`Outcome::MaxTurns`](super::Outcome::MaxTurns).
    ///
    /// There is no limit by default: a run ends when the model stops calling tools. How many turns
    /// are acceptable is the application's decision, not the framework's.
    ///
    /// ```
    /// use agent::core::Outcome;
    /// use agent::testing::Faux;
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Look up the weather for a city
    /// #[tool]
    /// fn weather(city: String) -> String {
    ///     format!("Sunny in {city}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// // A model that never stops calling tools is cut off after the limit.
    /// let faux = Faux::new()
    ///     .call("weather", json!({ "city": "Oslo" }))
    ///     .call("weather", json!({ "city": "Oslo" }))
    ///     .call("weather", json!({ "city": "Oslo" }));
    /// let agent = Agent::new(faux.model()).tool(WeatherTool).max_turns(2);
    /// let summary = agent.prompt("Weather?").await?;
    /// assert_eq!(summary.outcome, Outcome::MaxTurns);
    /// assert_eq!(summary.turns, 2);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn max_turns(mut self, max_turns: u32) -> Self {
        Arc::make_mut(&mut self.settings).max_turns = Some(max_turns.max(1));
        self
    }

    /// Limits how many tool calls of a turn run at once; the others wait, in the model's order.
    ///
    /// There is no limit by default: every call of a turn runs at once. A limit is the
    /// application's decision (a rate-limited API, a small machine); a tool that must never overlap
    /// with others is marked [`exclusive`](super::Tool::exclusive) instead.
    ///
    /// ```
    /// use agent::Agent;
    ///
    /// let agent = Agent::new(agent::testing::Faux::new().model()).tool_concurrency(4);
    /// # let _ = agent;
    /// ```
    #[must_use]
    pub fn tool_concurrency(mut self, limit: usize) -> Self {
        Arc::make_mut(&mut self.settings).tool_concurrency = Some(limit.max(1));
        self
    }

    /// Adds `value` to the [`RunContext`] of every run of this agent: what its tools and hooks
    /// share across runs (a database pool, a client). A value of the same type set on a run
    /// ([`Run::context`]) replaces it for that run.
    ///
    /// ```
    /// use agent::Agent;
    ///
    /// struct Pool; // a database pool, say
    ///
    /// let agent = Agent::new(agent::testing::Faux::new().model()).context(Pool);
    /// # let _ = agent;
    /// ```
    #[must_use]
    pub fn context<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        let settings = Arc::make_mut(&mut self.settings);
        settings.context = std::mem::take(&mut settings.context).with(value);
        self
    }

    /// Adds `hooks` as a layer. An agent's hooks are layers run in the order they were added, each
    /// closure set with [`approve`](Self::approve), [`prepare`](Self::prepare), … being a layer of
    /// one method. How the layers' answers combine is fixed per hook:
    ///
    /// | Hook | Rule |
    /// | --- | --- |
    /// | `approve` | each layer sees the call as rewritten so far; the first `Deny` or `Suspend` ends the chain |
    /// | `repair` | the first layer that repairs the call ends the chain |
    /// | `after_tool` | each layer sees the result the ones before it left |
    /// | `compact`, then `prepare` | each layer sees what the ones before it left; per setting, the last wins |
    /// | `finish_turn` | any `Stop` stops; the messages of every `Continue` are committed, in order |
    ///
    /// A bundle of tools and hooks is a function `fn(Agent) -> Agent`; two libraries that each add a
    /// hook do not overwrite each other:
    ///
    /// ```
    /// use agent::{Agent, Approval};
    ///
    /// mod guard {
    ///     use agent::{Agent, Approval};
    ///     /// Never lets the model delete.
    ///     pub fn install(agent: Agent) -> Agent {
    ///         agent.approve(|call, _| async move {
    ///             if call.name == "delete" { Approval::deny("deleting is off") } else { Approval::Allow }
    ///         })
    ///     }
    /// }
    ///
    /// mod audit {
    ///     use agent::{Agent, Approval};
    ///     /// Logs every call it is asked about.
    ///     pub fn install(agent: Agent) -> Agent {
    ///         agent.approve(|call, _| async move {
    ///             eprintln!("tool call: {}", call.name);
    ///             Approval::Allow
    ///         })
    ///     }
    /// }
    ///
    /// let agent = audit::install(guard::install(Agent::new(agent::testing::Faux::new().model())));
    /// # let _ = agent;
    /// ```
    #[must_use]
    pub fn hooks(mut self, hooks: impl Hooks<M>) -> Self {
        Arc::make_mut(&mut self.settings).hooks.add_hooks(hooks);
        self
    }

    /// Adds a [`Hooks::approve`] layer (see [`hooks`](Self::hooks) for how layers combine): whether each client tool call may run.
    ///
    /// ```
    /// use agent::core::Approval;
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Delete a file
    /// #[tool]
    /// fn delete(path: String) -> String {
    ///     format!("deleted {path}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let faux = Faux::new().call("delete", json!({ "path": "/etc/hosts" })).say("I could not.");
    /// let agent = Agent::new(faux.model())
    ///     .tool(DeleteTool)
    ///     .approve(|call, _context| async move {
    ///         if call.args["path"].as_str().is_some_and(|p| p.starts_with("/tmp/")) {
    ///             Approval::Allow
    ///         } else {
    ///             Approval::deny("only files under /tmp may be deleted")
    ///         }
    ///     });
    /// let run = Transcript::of(agent.prompt("Delete /etc/hosts")).await;
    /// assert!(run.tool_results()[0].is_error);
    /// # }
    /// ```
    #[must_use]
    pub fn approve<F, Fut>(mut self, approve: F) -> Self
    where
        F: Fn(ToolCall, RunContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Approval> + Send + 'static,
    {
        let approve: Arc<ApproveFn> = Arc::new(move |call, context| -> BoxFuture<Approval> {
            Box::pin(approve(call, context))
        });
        Arc::make_mut(&mut self.settings).hooks.add_approve(approve);
        self
    }

    /// Adds a [`Hooks::compact`] layer (see [`hooks`](Self::hooks) for how layers combine): the history to continue with, before every model call.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Agent, Message};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// // Keep the first message and the last four; whole turns only in real code (see the guide).
    /// let model = Faux::new().say("ok").model();
    /// let agent = Agent::new(model).compact(|history: Vec<Message>| async move {
    ///     (history.len() > 20).then(|| {
    ///         let mut kept = vec![history[0].clone()];
    ///         kept.extend_from_slice(&history[history.len() - 4..]);
    ///         kept
    ///     })
    /// });
    /// agent.prompt("hi").await?;
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn compact<F, Fut>(mut self, compact: F) -> Self
    where
        F: Fn(Vec<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Vec<M>>> + Send + 'static,
    {
        let compact: Arc<CompactFn<M>> =
            Arc::new(move |history| -> BoxFuture<Option<Vec<M>>> { Box::pin(compact(history)) });
        Arc::make_mut(&mut self.settings).hooks.add_compact(compact);
        self
    }

    /// Adds a [`Hooks::repair`] layer (see [`hooks`](Self::hooks) for how layers combine): a fix for a tool call that names no tool of the agent or
    /// whose arguments did not parse.
    ///
    /// ```
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Read a file
    /// #[tool]
    /// fn read_file(path: String) -> String {
    ///     format!("contents of {path}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let faux = Faux::new().call("readFile", json!({ "path": "a.txt" })).say("done");
    /// let agent = Agent::new(faux.model())
    ///     .tool(ReadFileTool)
    ///     .repair(|mut call, _problem, _context| async move {
    ///         (call.name == "readFile").then(|| {
    ///             call.name = "read_file".into();
    ///             call
    ///         })
    ///     });
    /// let run = Transcript::of(agent.prompt("Read a.txt")).await;
    /// assert!(!run.tool_results()[0].is_error);
    /// # }
    /// ```
    #[must_use]
    pub fn repair<F, Fut>(mut self, repair: F) -> Self
    where
        F: Fn(ToolCall, String, RunContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<ToolCall>> + Send + 'static,
    {
        let repair: Arc<RepairFn> = Arc::new(
            move |call, problem, context| -> BoxFuture<Option<ToolCall>> {
                Box::pin(repair(call, problem, context))
            },
        );
        Arc::make_mut(&mut self.settings).hooks.add_repair(repair);
        self
    }

    /// Adds a [`Hooks::after_tool`] layer (see [`hooks`](Self::hooks) for how layers combine): a replacement for a tool call's result.
    ///
    /// ```
    /// use agent::provider::ToolResult;
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Look up a customer
    /// #[tool]
    /// fn customer(id: String) -> String {
    ///     format!("{id}: Ada Lovelace, card 4111 1111 1111 1111")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let faux = Faux::new().call("customer", json!({ "id": "c1" })).say("done");
    /// let agent = Agent::new(faux.model())
    ///     .tool(CustomerTool)
    ///     .after_tool(|call, _result, _context| async move {
    ///         // The application's redaction rule.
    ///         Some(ToolResult::text(call.id, "c1: Ada Lovelace, card ****"))
    ///     });
    /// let run = Transcript::of(agent.prompt("Who is c1?")).await;
    /// let sent = format!("{:?}", faux.requests()[1].messages.last().unwrap());
    /// assert!(!sent.contains("4111"));
    /// # let _ = run;
    /// # }
    /// ```
    #[must_use]
    pub fn after_tool<F, Fut>(mut self, after_tool: F) -> Self
    where
        F: Fn(ToolCall, ToolResult, RunContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<ToolResult>> + Send + 'static,
    {
        let after_tool: Arc<AfterToolFn> = Arc::new(
            move |call, result, context| -> BoxFuture<Option<ToolResult>> {
                Box::pin(after_tool(call, result, context))
            },
        );
        Arc::make_mut(&mut self.settings)
            .hooks
            .add_after_tool(after_tool);
        self
    }

    /// Adds a [`Hooks::journal`] layer (see [`hooks`](Self::hooks) for how layers combine): records
    /// each durable boundary of a run before the run goes past it, for durable executors.
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::testing::{Faux, Transcript};
    /// use agent::Agent;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let entries: Arc<Mutex<Vec<Entry>>> = Arc::default();
    /// let log = Arc::clone(&entries);
    /// let agent = Agent::new(Faux::new().say("hi").model()).journal(move |entry| {
    ///     let log = Arc::clone(&log);
    ///     async move {
    ///         log.lock().unwrap().push(entry); // a real journal writes to durable storage
    ///         Ok(())
    ///     }
    /// });
    /// Transcript::of(agent.prompt("Hello")).await;
    /// let entries = entries.lock().unwrap().clone();
    /// let checkpoint = entries.into_iter().fold(Checkpoint::default(), Checkpoint::apply);
    /// assert_eq!(checkpoint.history().len(), 2); // the prompt and the answer
    /// # }
    /// ```
    #[must_use]
    pub fn journal<F, Fut>(mut self, journal: F) -> Self
    where
        F: Fn(Entry<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), Error>> + Send + 'static,
    {
        let journal: Arc<JournalFn<M>> =
            Arc::new(move |entry| -> BoxFuture<Result<(), Error>> { Box::pin(journal(entry)) });
        Arc::make_mut(&mut self.settings).hooks.add_journal(journal);
        self
    }

    /// Adds a [`Hooks::prepare`] layer (see [`hooks`](Self::hooks) for how layers combine): changes to each model call before it is made.
    ///
    /// ```
    /// use agent::core::Prepared;
    /// use agent::provider::ToolChoice;
    /// use agent::testing::Faux;
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Search the notes
    /// #[tool]
    /// fn search(query: String) -> String {
    ///     format!("found: {query}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let cheap = Faux::new().call("search", json!({ "query": "rust" }));
    /// let strong = Faux::new().say("Rust is a systems language.");
    /// let fallback = strong.model();
    /// let agent = Agent::new(cheap.model()).tool(SearchTool).prepare(move |upcoming| {
    ///     // The cheap model searches; the strong one writes the answer, without tools.
    ///     let strong = fallback.clone();
    ///     async move {
    ///         (upcoming.turn > 1)
    ///             .then(|| Prepared::new().with_model(strong).with_tool_choice(ToolChoice::None))
    ///     }
    /// });
    /// let summary = agent.prompt("What is Rust?").await?;
    /// assert_eq!(summary.text(), "Rust is a systems language.");
    /// assert_eq!(strong.requests()[0].tool_choice, Some(ToolChoice::None));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn prepare<F, Fut>(mut self, prepare: F) -> Self
    where
        F: Fn(Upcoming<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Prepared<M>>> + Send + 'static,
    {
        let prepare: Arc<PrepareFn<M>> =
            Arc::new(move |upcoming| -> BoxFuture<Option<Prepared<M>>> {
                Box::pin(prepare(upcoming))
            });
        Arc::make_mut(&mut self.settings).hooks.add_prepare(prepare);
        self
    }

    /// Adds a [`Hooks::finish_turn`] layer (see [`hooks`](Self::hooks) for how layers combine): whether the run goes on after each turn.
    ///
    /// ```
    /// use agent::core::{Decision, Outcome};
    /// use agent::testing::Faux;
    /// use agent::{Agent, tool};
    /// use serde_json::json;
    ///
    /// /// Give the final answer
    /// #[tool]
    /// fn answer(text: String) -> String {
    ///     text
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().call("answer", json!({ "text": "42" }));
    /// let agent = Agent::new(faux.model())
    ///     .tool(AnswerTool)
    ///     .finish_turn(|turn| async move { turn.called("answer").then_some(Decision::Stop) });
    /// let summary = agent.prompt("What is 6 × 7?").await?;
    /// assert_eq!(summary.outcome, Outcome::Stopped);
    /// assert_eq!(faux.requests().len(), 1); // no second model call
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn finish_turn<F, Fut>(mut self, finish_turn: F) -> Self
    where
        F: Fn(Turn) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Decision<M>>> + Send + 'static,
    {
        let finish_turn: Arc<FinishTurnFn<M>> =
            Arc::new(move |turn| -> BoxFuture<Option<Decision<M>>> { Box::pin(finish_turn(turn)) });
        Arc::make_mut(&mut self.settings)
            .hooks
            .add_finish_turn(finish_turn);
        self
    }

    /// Runs this agent's configuration on `history`, which should end with the message to answer.
    ///
    /// Stateless: the agent's own conversation is neither read nor written, no lock is taken, and
    /// any number of these may run at once. Every change the run makes to the history is an event
    /// (`Committed`, `Compacted`); the application keeps the history.
    ///
    /// ```no_run
    /// # async fn demo(agent: agent::Agent, mut stored: Vec<agent::Message>) -> agent::Result<()> {
    /// use agent::{Event, Message};
    ///
    /// stored.push(Message::user("What changed since yesterday?"));
    /// let mut run = agent.run(stored.clone()).stream();
    /// while let Some(event) = run.next().await {
    ///     match event? {
    ///         Event::Committed(messages) => stored.extend(messages), // persist here
    ///         Event::Compacted(history) => stored = history,
    ///         _ => {}
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn run(&self, history: Vec<M>) -> Run<M> {
        // A mailbox nobody can send to: a stateless run is steered by nobody.
        let (_, mailbox) = pipe::pipe();
        let state = self.state(history);
        let (events, context) = self.start(state, Input::Start(Vec::new()), mailbox);
        Run::new(RunStream::new(events)).with_slot(context)
    }

    /// Continues a run from `checkpoint`, the fold of its [`journal`](Self::journal) entries: the
    /// stateless [`run`](Self::run), started inside the turn the checkpoint left open, or on its
    /// history when no turn is open.
    ///
    /// In the open turn, a finished or [settled](Checkpoint::settle) call keeps its result; a call
    /// that never started runs; a call that started and did not finish runs again, with
    /// [`ToolCx::attempt`](super::ToolCx::attempt) one higher, if its tool is
    /// [`Replay::Safe`](super::Replay::Safe). Any other such call is an [`ErrorKind::InvalidRequest`]
    /// here, before anything runs: its effect may have happened, and only the application can say
    /// what it returned. The turn counter and usage go on from the checkpoint; the resumed turn's
    /// `TurnDone` reports no usage, which was counted before the crash. Resume a run that crashed,
    /// not one that ended: an aborted run leaves its turn open too.
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    /// use agent::core::{Checkpoint, Entry};
    /// use agent::provider::ToolResult;
    /// use agent::testing::{Faux, Transcript};
    /// use agent::{Agent, Message, tool};
    /// use serde_json::json;
    ///
    /// /// Send an email
    /// #[tool]
    /// fn send(to: String) -> String {
    ///     format!("sent to {to}")
    /// }
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// // A journal from a run that crashed while `send` ran: the call started, its result never came.
    /// let journal: Arc<Mutex<Vec<Entry>>> = Arc::default();
    /// let log = Arc::clone(&journal);
    /// let faux = Faux::new().call("send", json!({ "to": "ada" }));
    /// let crashing = Agent::new(faux.model()).tool(SendTool).journal(move |entry| {
    ///     let log = Arc::clone(&log);
    ///     async move {
    ///         let started = matches!(entry, Entry::Started { .. });
    ///         log.lock().unwrap().push(entry);
    ///         if started {
    ///             std::future::pending::<()>().await; // the process dies here
    ///         }
    ///         Ok(())
    ///     }
    /// });
    /// let mut run = crashing.run(vec![Message::user("Email Ada")]).stream();
    /// let _ = tokio::time::timeout(std::time::Duration::from_millis(50), run.next()).await;
    /// drop(run);
    ///
    /// let entries = journal.lock().unwrap().clone();
    /// let checkpoint = entries.into_iter().fold(Checkpoint::default(), Checkpoint::apply);
    /// let (call, _) = checkpoint.in_doubt()[0];
    /// // `send` is not replay-safe: the application finds out what happened and says so.
    /// let settled = ToolResult::error(call.id.clone(), "interrupted; the email may have been sent");
    ///
    /// let agent = Agent::new(Faux::new().say("I may have emailed Ada; please check.").model())
    ///     .tool(SendTool);
    /// assert!(agent.resume(checkpoint.clone()).is_err(), "unsettled");
    /// let run = Transcript::of(agent.resume(checkpoint.settle(settled))?).await;
    /// run.assert_valid();
    /// assert_eq!(run.text(), "I may have emailed Ada; please check.");
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`] when a call of the open turn started, did not finish, was not
    /// settled, and its tool is not [`Replay::Safe`](super::Replay::Safe) (or the agent has no
    /// such tool); the message names the calls.
    pub fn resume(&self, checkpoint: Checkpoint<M>) -> Result<Run<M>, Error> {
        let (history, turns, usage, open) = checkpoint.into_parts();
        let open = open
            .map(|open| resume::plan(&open, |name| self.settings.tools.replay(name)))
            .transpose()?;
        let first = Input::Resume(open);
        let state = self.state(history).resumed(turns, usage);
        let (_, mailbox) = pipe::pipe();
        let (events, context) = self.start(state, first, mailbox);
        Ok(Run::new(RunStream::new(events)).with_slot(context))
    }

    /// Starts a run on the stored conversation with `message` added. Nothing happens until the run
    /// is awaited or streamed.
    ///
    /// One prompt per agent at a time: while one is active, a new one fails with
    /// [`ErrorKind::InvalidRequest`]; talk to the active one with [`steer`](Self::steer) and
    /// [`follow_up`](Self::follow_up) instead.
    ///
    /// ```
    /// use agent::Agent;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("4").say("8").model());
    /// assert_eq!(agent.prompt("2 + 2?").await?.text(), "4");
    /// assert_eq!(agent.prompt("And doubled?").await?.text(), "8"); // the conversation continues
    /// assert_eq!(agent.history().len(), 4);
    /// # Ok(()) }
    /// ```
    pub fn prompt(&self, message: impl Into<M>) -> Run<M> {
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
        let state = self.state(history);
        let (mut inner, context) = self.start(state, Input::Start(vec![message]), mailbox);
        let shared = Arc::clone(&self.shared);
        let events = pipe::produced(move |tx| async move {
            let _active = ActiveRun {
                shared: Arc::clone(&shared),
                id,
            };
            while let Some(item) = poll_fn(|cx| inner.poll_recv(cx)).await {
                if let Ok(event) = &item {
                    record(&shared, event);
                }
                if tx.send(item).is_err() {
                    return;
                }
            }
        });
        Run::new(RunStream::new(events)).with_slot(context)
    }

    /// Steers the active prompt: `message` is added before its next model call, after the current
    /// turn's tools finish. With no active prompt, it is appended to the conversation. `.await` the
    /// returned [`Steering`] to learn which happened ([`Delivery`]); dropping it changes nothing.
    ///
    /// ```
    /// use agent::core::Delivery;
    /// use agent::testing::Faux;
    /// use agent::{Agent, Event};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// let agent = Agent::new(Faux::new().say("first").say("second").model());
    /// let mut run = agent.prompt("go").stream();
    /// let mut steering = None;
    /// while let Some(event) = run.next().await {
    ///     if let Ok(Event::TurnStart { turn: 1, .. }) = event {
    ///         steering = Some(agent.steer("and in French, please"));
    ///     }
    /// }
    /// // A model call saw it (`Delivered { turn: 2 }`), or the prompt had already completed and
    /// // the message waits in the conversation for the next one.
    /// let delivery = steering.unwrap().await;
    /// assert!(matches!(delivery, Delivery::Delivered { turn: 2 } | Delivery::Appended));
    /// # }
    /// ```
    pub fn steer(&self, message: impl Into<M>) -> Steering {
        self.send(Kind::Steer, message.into())
    }

    /// [`steer`](Self::steer), and if the active prompt's model call has produced no output yet,
    /// that call is dropped and made again with `message`. Once output has started, or while tools
    /// or hooks run, it is an ordinary steer: running tools are never interrupted. Usage the
    /// dropped call already reported still counts.
    ///
    /// ```
    /// use agent::core::Delivery;
    /// use agent::testing::Faux;
    /// use agent::Agent;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// // No prompt is running: like `steer`, the message is appended to the conversation.
    /// let agent = Agent::new(Faux::new().model());
    /// assert_eq!(agent.interrupt("stop, use Celsius").await, Delivery::Appended);
    /// # }
    /// ```
    pub fn interrupt(&self, message: impl Into<M>) -> Steering {
        self.send(Kind::Interrupt, message.into())
    }

    /// Queues `message` for when the active prompt would complete; the run then continues with it.
    /// With no active prompt, or when the prompt ends another way (stopped, terminated, at its
    /// turn limit), it is appended to the conversation. See [`Steering`].
    ///
    /// ```
    /// use agent::core::Delivery;
    /// use agent::testing::Faux;
    /// use agent::{Agent, Message};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// // No prompt is running, so the message is appended to the conversation.
    /// let agent = Agent::new(Faux::new().model());
    /// let delivery = agent.follow_up(Message::user("Then summarize it")).await;
    /// assert_eq!(delivery, Delivery::Appended);
    /// assert_eq!(agent.history()[0].text(), "Then summarize it");
    /// # }
    /// ```
    pub fn follow_up(&self, message: impl Into<M>) -> Steering {
        self.send(Kind::FollowUp, message.into())
    }

    /// The conversation so far: whole turns only.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Agent, Message};
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let agent = Agent::new(Faux::new().say("Hello").model());
    /// agent.prompt("Hi").await?;
    /// let texts: Vec<String> = agent.history().iter().map(Message::text).collect();
    /// assert_eq!(texts, ["Hi", "Hello"]);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn history(&self) -> Vec<M> {
        lock(&self.shared).history.clone()
    }

    /// The conversation as data, to persist: the history, and what was sent to the active prompt
    /// that it has not taken yet. See [`Snapshot`].
    ///
    /// ```
    /// # use agent::{Agent, Message, Model, Snapshot};
    /// # fn demo(model: Model, stored: &str) -> agent::Result<()> {
    /// let agent = Agent::new(model.clone());
    /// let json = serde_json::to_string(&agent.snapshot()).expect("messages serialize");
    ///
    /// // later, perhaps in another process
    /// let snapshot: Snapshot = serde_json::from_str(&json).expect("snapshot wire v1");
    /// let agent = Agent::new(model).restore(snapshot);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn snapshot(&self) -> Snapshot<M> {
        let shared = lock(&self.shared);
        let queued = shared.active.as_ref().map_or_else(Vec::new, |(_, tx)| {
            tx.pending()
                .into_iter()
                .map(|control| control.message)
                .collect()
        });
        Snapshot::new(shared.history.clone()).with_queued(queued)
    }

    /// Replaces the conversation with `snapshot`'s: its history, then its queued messages, as
    /// steering an idle agent appends them. Restore before prompting: a prompt already running
    /// keeps the history it started with and appends its turns after the restored ones.
    ///
    /// ```
    /// use agent::testing::Faux;
    /// use agent::{Agent, Message, Snapshot};
    ///
    /// let snapshot = Snapshot::new(vec![Message::user("hi"), Message::assistant("hello")]);
    /// let agent = Agent::new(Faux::new().model()).restore(snapshot);
    /// assert_eq!(agent.history().len(), 2);
    /// ```
    #[must_use]
    pub fn restore(self, snapshot: Snapshot<M>) -> Self {
        lock(&self.shared).history = snapshot.into_history();
        self
    }

    /// The events of a run of this configuration on `history`, beginning with `first` committed.
    /// A new run's state on `history`, with this agent's configuration.
    fn state(&self, history: Vec<M>) -> RunState<M> {
        let settings = &self.settings;
        let config = Arc::new(Config {
            model: settings.model.id().clone(),
            system: settings.system.clone(),
            tools: settings.tools.specs(),
            max_turns: settings.max_turns,
            approval: {
                let rules = settings.tools.approval_rules();
                let hook = settings.hooks.approves();
                if !rules.is_empty() {
                    Approvals::Marked { rules, hook }
                } else if hook {
                    Approvals::All
                } else {
                    Approvals::Off
                }
            },
            repairing: settings.hooks.repairs(),
            exclusive: settings.tools.exclusive(),
            tool_concurrency: settings.tool_concurrency,
            preparing: settings.hooks.prepares(),
            deciding: settings.hooks.finishes_turns(),
            journaling: settings.hooks.journals(),
        });
        RunState::new(config, history)
    }

    fn start(
        &self,
        state: RunState<M>,
        first: Input<M>,
        mailbox: Receiver<Control<M>>,
    ) -> (Receiver<Result<Event<M>, Error>>, ContextSlot) {
        let settings = &self.settings;
        let env = Env {
            model: settings.model.clone(),
            tools: settings.tools.clone(),
            hooks: settings.hooks.clone(),
        };
        // `Run::context` adds to the slot until the run is first polled; the run reads it then.
        let slot: ContextSlot = Arc::new(Mutex::new(settings.context.clone()));
        let read = Arc::clone(&slot);
        let events = pipe::produced(move |tx| async move {
            let context = read.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let state = state.with_context(context.clone());
            drive(state, first, env, context, tx, mailbox).await;
        });
        (events, slot)
    }

    fn send(&self, kind: Kind, message: M) -> Steering {
        let (notify, steering) = Steering::pending();
        let mut shared = lock(&self.shared);
        if let Some((_, tx)) = &shared.active {
            let control = Control {
                kind,
                message: message.clone(),
                notify: notify.clone(),
            };
            // A refused send means the run closed its mailbox: it is finishing, or never started.
            if tx.send(control).is_ok() {
                return steering;
            }
        }
        shared.history.push(message);
        let _ = notify.send(Delivery::Appended);
        steering
    }
}

/// Folds a run's history events into the stored conversation.
fn record<M: AppMessage>(shared: &Mutex<Shared<M>>, event: &Event<M>) {
    match event {
        Event::Committed(messages) => lock(shared).history.extend(messages.iter().cloned()),
        Event::Compacted(history) => lock(shared).history.clone_from(history),
        _ => {}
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
            .field("tools", &self.settings.tools)
            .field("max_turns", &self.settings.max_turns)
            .finish_non_exhaustive()
    }
}

/// Marks a prompt active for as long as its stream lives, so dropping it, or its end, frees the
/// agent.
struct ActiveRun<M> {
    shared: Arc<Mutex<Shared<M>>>,
    id: u64,
}

impl<M> Drop for ActiveRun<M> {
    fn drop(&mut self) {
        let mut shared = lock(&self.shared);
        if shared.active.as_ref().is_some_and(|(id, _)| *id == self.id) {
            shared.active = None;
        }
    }
}

fn lock<M>(shared: &Mutex<Shared<M>>) -> MutexGuard<'_, Shared<M>> {
    // The lock guards plain data updated in single steps; a panic elsewhere leaves it consistent.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
