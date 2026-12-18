//! The `Hooks` extension point: where an application intervenes in a run.
//!
//! Hides from users: how a hook's `impl Future` is stored and called, and how the layers an agent
//! collects (`Hooks` values and single closures, in the order they were added) run for each hook.

use std::future::Future;
use std::ops::ControlFlow;
use std::sync::Arc;

use super::approval::Approval;
use super::context::RunContext;
use super::journal::Entry;
use super::layers;
use super::message::AppMessage;
use super::prepare::{Prepared, Upcoming};
use super::tools::BoxFuture;
use super::turn::{Decision, Turn};
use crate::provider::{Error, Message, ToolCall, ToolResult};

/// The points where an application intervenes in a run. Every method has a default that changes
/// nothing; implement the ones you need. When each is called, how often and how concurrently is
/// part of the contract (`docs/design/extension-points.md`); a new timing is a new method.
///
/// A `Hooks` value is one layer: an agent may have several, set with
/// [`Agent::hooks`](super::Agent::hooks), and the default methods answer so that a layer without a
/// hook leaves the others' answers as they are.
///
/// ```
/// use agent::core::{Approval, Hooks, RunContext};
/// use agent::provider::ToolCall;
/// use agent::Message;
///
/// struct ReadOnly;
///
/// impl Hooks for ReadOnly {
///     async fn approve(&self, call: ToolCall, _context: RunContext) -> Approval {
///         if call.name.starts_with("read") {
///             Approval::Allow
///         } else {
///             Approval::deny("this agent may only read")
///         }
///     }
/// }
/// ```
pub trait Hooks<M: AppMessage = Message>: Send + Sync + 'static {
    /// Whether a client tool call may run.
    ///
    /// Called once per client tool call, after the response holding it is complete and before any
    /// tool of that turn runs; the calls of one turn are decided concurrently. A denial becomes the
    /// call's error result, with the reason verbatim. `context` is the run's [`RunContext`] (the
    /// signed-in user, say).
    fn approve(
        &self,
        call: ToolCall,
        context: RunContext,
    ) -> impl Future<Output = Approval> + Send {
        let _ = (call, context);
        async { Approval::Allow }
    }

    /// The history to continue with.
    ///
    /// Called before every model call with the history that request would be built from; the call
    /// waits for it. `None` keeps the history; `Some(history)` replaces it from then on, and the run
    /// emits it as `Event::Compacted`.
    fn compact(&self, history: Vec<M>) -> impl Future<Output = Option<Vec<M>>> + Send {
        let _ = history;
        async { None }
    }

    /// A fix for a tool call that cannot run as the model wrote it: it names no tool of the agent,
    /// or its arguments are not a JSON object (text that did not parse). `problem` says which.
    ///
    /// Called once per such call, after the response ended and before approval; the calls of a turn
    /// are repaired concurrently, and the turn waits for all of them. The returned call keeps the
    /// original's ID and replaces it in the history. `None` leaves the call as it is: it then fails
    /// and the model sees the error, as without the hook.
    ///
    /// ```
    /// use agent::core::{Hooks, RunContext};
    /// use agent::provider::ToolCall;
    ///
    /// /// Models sometimes call `read_file` `readFile`.
    /// struct SnakeCase;
    ///
    /// impl Hooks for SnakeCase {
    ///     async fn repair(
    ///         &self,
    ///         mut call: ToolCall,
    ///         _problem: String,
    ///         _context: RunContext,
    ///     ) -> Option<ToolCall> {
    ///         (call.name == "readFile").then(|| {
    ///             call.name = "read_file".into();
    ///             call
    ///         })
    ///     }
    /// }
    /// ```
    fn repair(
        &self,
        call: ToolCall,
        problem: String,
        context: RunContext,
    ) -> impl Future<Output = Option<ToolCall>> + Send {
        let _ = (call, problem, context);
        async { None }
    }

    /// A replacement for a tool call's result before the model and the subscribers see it: trimmed,
    /// redacted, reformatted.
    ///
    /// Called once per call that ran or failed (not for denied or truncated calls), right after it
    /// finished; calls of a turn are processed concurrently. `None` keeps the result. The returned
    /// result keeps the call's ID.
    ///
    /// ```
    /// use agent::core::{Hooks, RunContext};
    /// use agent::provider::{ToolCall, ToolResult};
    ///
    /// /// Keeps tool output under 2 000 characters; the limit is this application's choice.
    /// struct Trim;
    ///
    /// impl Hooks for Trim {
    ///     async fn after_tool(
    ///         &self,
    ///         call: ToolCall,
    ///         result: ToolResult,
    ///         _context: RunContext,
    ///     ) -> Option<ToolResult> {
    ///         let text = format!("{:?}", result.content);
    ///         (text.len() > 2_000).then(|| ToolResult::text(call.id, &text[..2_000]))
    ///     }
    /// }
    /// ```
    fn after_tool(
        &self,
        call: ToolCall,
        result: ToolResult,
        context: RunContext,
    ) -> impl Future<Output = Option<ToolResult>> + Send {
        let _ = (call, result, context);
        async { None }
    }

    /// Changes to the next model call: its model, system prompt, tools, reasoning, tool choice or
    /// provider options, and the history from then on.
    ///
    /// Called once before every model call, after `compact`, on the history `compact` returned; the
    /// call waits for it. `None` changes nothing. A replaced history that separates a tool call from
    /// its result is refused with an `Event::Warning`, and the run goes on with the history it had.
    ///
    /// ```
    /// use agent::core::{Hooks, Prepared, Upcoming};
    ///
    /// /// Offers only `search` until something was found, then every tool.
    /// struct SearchFirst;
    ///
    /// impl Hooks for SearchFirst {
    ///     async fn prepare(&self, upcoming: Upcoming) -> Option<Prepared> {
    ///         (upcoming.turn == 1).then(|| Prepared::new().with_tools(["search"]))
    ///     }
    /// }
    /// ```
    fn prepare(&self, upcoming: Upcoming<M>) -> impl Future<Output = Option<Prepared<M>>> + Send {
        let _ = upcoming;
        async { None }
    }

    /// Whether the run goes on after a turn.
    ///
    /// Called once per turn, after the turn is committed and `Event::TurnDone` is emitted, and
    /// before queued messages are taken; the run waits for it. `None` keeps the loop's rule (go on
    /// while tools ran or messages are queued); [`Decision::Stop`] ends the run with
    /// `Outcome::Stopped`; [`Decision::Continue`] makes another model call after committing its
    /// messages. `max_turns` applies either way.
    ///
    /// ```
    /// use agent::core::{Decision, Hooks, Turn};
    ///
    /// /// Ends the run once the model calls `answer`.
    /// struct UntilAnswer;
    ///
    /// impl Hooks for UntilAnswer {
    ///     async fn finish_turn(&self, turn: Turn) -> Option<Decision> {
    ///         turn.called("answer").then_some(Decision::Stop)
    ///     }
    /// }
    /// ```
    fn finish_turn(&self, turn: Turn) -> impl Future<Output = Option<Decision<M>>> + Send {
        let _ = turn;
        async { None }
    }

    /// Records a durable boundary of the run before the run goes past it: a commit, a
    /// compaction, a response whose calls are about to run, a call about to start, a call's result.
    /// For durable executors (RFC 0014); fold the entries with
    /// [`Checkpoint::apply`](super::Checkpoint::apply).
    ///
    /// The run waits for it. Commits, compactions and responses are journaled one at a time, in
    /// run order; `Started` and `Finished` from the tool tasks, concurrently across calls, each in
    /// its call's order. An error on `Started` keeps the call from running: its result is an error
    /// result with the error's message, journaled as `Finished`. An error on any other entry fails
    /// the run with that error.
    ///
    /// ```
    /// use std::sync::Mutex;
    /// use agent::core::{Entry, Hooks};
    /// use agent::Error;
    ///
    /// /// Keeps the journal in memory; a real one writes to storage that survives the process.
    /// #[derive(Default)]
    /// struct Journal(Mutex<Vec<Entry>>);
    ///
    /// impl Hooks for Journal {
    ///     async fn journal(&self, entry: Entry) -> Result<(), Error> {
    ///         self.0.lock().unwrap().push(entry);
    ///         Ok(())
    ///     }
    /// }
    /// ```
    fn journal(&self, entry: Entry<M>) -> impl Future<Output = Result<(), Error>> + Send {
        let _ = entry;
        async { Ok(()) }
    }
}

/// `Hooks` behind a pointer, as the run calls them.
pub(crate) trait ErasedHooks<M>: Send + Sync + 'static {
    fn approve(self: Arc<Self>, call: ToolCall, context: RunContext) -> BoxFuture<Approval>;
    fn compact(self: Arc<Self>, history: Vec<M>) -> BoxFuture<Option<Vec<M>>>;
    fn prepare(self: Arc<Self>, upcoming: Upcoming<M>) -> BoxFuture<Option<Prepared<M>>>;
    fn repair(
        self: Arc<Self>,
        call: ToolCall,
        problem: String,
        context: RunContext,
    ) -> BoxFuture<Option<ToolCall>>;
    fn after_tool(
        self: Arc<Self>,
        call: ToolCall,
        result: ToolResult,
        context: RunContext,
    ) -> BoxFuture<Option<ToolResult>>;
    fn finish_turn(self: Arc<Self>, turn: Turn) -> BoxFuture<Option<Decision<M>>>;
    fn journal(self: Arc<Self>, entry: Entry<M>) -> BoxFuture<Result<(), Error>>;
}

/// A `Hooks` value as the run stores it.
struct Erased<H>(H);

impl<M: AppMessage, H: Hooks<M>> ErasedHooks<M> for Erased<H> {
    fn approve(self: Arc<Self>, call: ToolCall, context: RunContext) -> BoxFuture<Approval> {
        Box::pin(async move { self.0.approve(call, context).await })
    }

    fn compact(self: Arc<Self>, history: Vec<M>) -> BoxFuture<Option<Vec<M>>> {
        Box::pin(async move { self.0.compact(history).await })
    }

    fn prepare(self: Arc<Self>, upcoming: Upcoming<M>) -> BoxFuture<Option<Prepared<M>>> {
        Box::pin(async move { self.0.prepare(upcoming).await })
    }

    fn repair(
        self: Arc<Self>,
        call: ToolCall,
        problem: String,
        context: RunContext,
    ) -> BoxFuture<Option<ToolCall>> {
        Box::pin(async move { self.0.repair(call, problem, context).await })
    }

    fn after_tool(
        self: Arc<Self>,
        call: ToolCall,
        result: ToolResult,
        context: RunContext,
    ) -> BoxFuture<Option<ToolResult>> {
        Box::pin(async move { self.0.after_tool(call, result, context).await })
    }

    fn finish_turn(self: Arc<Self>, turn: Turn) -> BoxFuture<Option<Decision<M>>> {
        Box::pin(async move { self.0.finish_turn(turn).await })
    }

    fn journal(self: Arc<Self>, entry: Entry<M>) -> BoxFuture<Result<(), Error>> {
        Box::pin(async move { self.0.journal(entry).await })
    }
}

pub(crate) type ApproveFn = dyn Fn(ToolCall, RunContext) -> BoxFuture<Approval> + Send + Sync;
pub(crate) type CompactFn<M> = dyn Fn(Vec<M>) -> BoxFuture<Option<Vec<M>>> + Send + Sync;
pub(crate) type PrepareFn<M> = dyn Fn(Upcoming<M>) -> BoxFuture<Option<Prepared<M>>> + Send + Sync;
pub(crate) type RepairFn =
    dyn Fn(ToolCall, String, RunContext) -> BoxFuture<Option<ToolCall>> + Send + Sync;
pub(crate) type AfterToolFn =
    dyn Fn(ToolCall, ToolResult, RunContext) -> BoxFuture<Option<ToolResult>> + Send + Sync;
pub(crate) type FinishTurnFn<M> = dyn Fn(Turn) -> BoxFuture<Option<Decision<M>>> + Send + Sync;
pub(crate) type JournalFn<M> = dyn Fn(Entry<M>) -> BoxFuture<Result<(), Error>> + Send + Sync;

/// One layer of an agent's hooks: a whole [`Hooks`] value, or one closure.
enum Layer<M> {
    Hooks(Arc<dyn ErasedHooks<M>>),
    Approve(Arc<ApproveFn>),
    Compact(Arc<CompactFn<M>>),
    Prepare(Arc<PrepareFn<M>>),
    Repair(Arc<RepairFn>),
    AfterTool(Arc<AfterToolFn>),
    FinishTurn(Arc<FinishTurnFn<M>>),
    Journal(Arc<JournalFn<M>>),
}

impl<M> Clone for Layer<M> {
    fn clone(&self) -> Self {
        match self {
            Self::Hooks(h) => Self::Hooks(Arc::clone(h)),
            Self::Approve(f) => Self::Approve(Arc::clone(f)),
            Self::Compact(f) => Self::Compact(Arc::clone(f)),
            Self::Prepare(f) => Self::Prepare(Arc::clone(f)),
            Self::Repair(f) => Self::Repair(Arc::clone(f)),
            Self::AfterTool(f) => Self::AfterTool(Arc::clone(f)),
            Self::FinishTurn(f) => Self::FinishTurn(Arc::clone(f)),
            Self::Journal(f) => Self::Journal(Arc::clone(f)),
        }
    }
}

/// An agent's hooks: layers in the order they were added. Each hook runs through the layers that
/// have it, combined by the rules in [`super::layers`].
pub(crate) struct HookSet<M> {
    layers: Vec<Layer<M>>,
}

impl<M> Clone for HookSet<M> {
    fn clone(&self) -> Self {
        Self {
            layers: self.layers.clone(),
        }
    }
}

impl<M> Default for HookSet<M> {
    fn default() -> Self {
        Self { layers: Vec::new() }
    }
}

impl<M: AppMessage> HookSet<M> {
    pub(crate) fn add_hooks(&mut self, hooks: impl Hooks<M>) {
        self.layers.push(Layer::Hooks(Arc::new(Erased(hooks))));
    }

    pub(crate) fn add_approve(&mut self, f: Arc<ApproveFn>) {
        self.layers.push(Layer::Approve(f));
    }

    pub(crate) fn add_compact(&mut self, f: Arc<CompactFn<M>>) {
        self.layers.push(Layer::Compact(f));
    }

    pub(crate) fn add_prepare(&mut self, f: Arc<PrepareFn<M>>) {
        self.layers.push(Layer::Prepare(f));
    }

    pub(crate) fn add_repair(&mut self, f: Arc<RepairFn>) {
        self.layers.push(Layer::Repair(f));
    }

    pub(crate) fn add_after_tool(&mut self, f: Arc<AfterToolFn>) {
        self.layers.push(Layer::AfterTool(f));
    }

    pub(crate) fn add_finish_turn(&mut self, f: Arc<FinishTurnFn<M>>) {
        self.layers.push(Layer::FinishTurn(f));
    }

    pub(crate) fn add_journal(&mut self, f: Arc<JournalFn<M>>) {
        self.layers.push(Layer::Journal(f));
    }

    fn has(&self, wanted: impl Fn(&Layer<M>) -> bool) -> bool {
        self.layers
            .iter()
            .any(|layer| matches!(layer, Layer::Hooks(_)) || wanted(layer))
    }

    pub(crate) fn approves(&self) -> bool {
        self.has(|l| matches!(l, Layer::Approve(_)))
    }

    pub(crate) fn repairs(&self) -> bool {
        self.has(|l| matches!(l, Layer::Repair(_)))
    }

    pub(crate) fn prepares(&self) -> bool {
        self.has(|l| matches!(l, Layer::Compact(_) | Layer::Prepare(_)))
    }

    pub(crate) fn finishes_turns(&self) -> bool {
        self.has(|l| matches!(l, Layer::FinishTurn(_)))
    }

    pub(crate) fn journals(&self) -> bool {
        self.has(|l| matches!(l, Layer::Journal(_)))
    }

    fn journalers(&self) -> Vec<Arc<JournalFn<M>>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Journal(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<JournalFn<M>> = Arc::new(move |entry| Arc::clone(&h).journal(entry));
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    /// Every `journal` layer as one function, in order, until one fails; `None` when no layer has
    /// the hook, so the run skips it.
    pub(crate) fn journal(&self) -> Option<Arc<JournalFn<M>>> {
        let chain = self.journalers();
        if chain.is_empty() {
            return None;
        }
        let chain: Arc<[Arc<JournalFn<M>>]> = chain.into();
        let f: Arc<JournalFn<M>> = Arc::new(move |entry| {
            let chain = Arc::clone(&chain);
            Box::pin(async move {
                for layer in chain.iter() {
                    layer(entry.clone()).await?;
                }
                Ok(())
            })
        });
        Some(f)
    }

    fn approvers(&self) -> Vec<Arc<ApproveFn>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Approve(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<ApproveFn> =
                        Arc::new(move |call, context| Arc::clone(&h).approve(call, context));
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    fn repairers(&self) -> Vec<Arc<RepairFn>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Repair(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<RepairFn> = Arc::new(move |call, problem, context| {
                        Arc::clone(&h).repair(call, problem, context)
                    });
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    fn after_tools(&self) -> Vec<Arc<AfterToolFn>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::AfterTool(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<AfterToolFn> = Arc::new(move |call, result, context| {
                        Arc::clone(&h).after_tool(call, result, context)
                    });
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    fn compacters(&self) -> Vec<Arc<CompactFn<M>>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Compact(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<CompactFn<M>> =
                        Arc::new(move |history| Arc::clone(&h).compact(history));
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    fn preparers(&self) -> Vec<Arc<PrepareFn<M>>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::Prepare(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<PrepareFn<M>> =
                        Arc::new(move |upcoming| Arc::clone(&h).prepare(upcoming));
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    fn finishers(&self) -> Vec<Arc<FinishTurnFn<M>>> {
        self.layers
            .iter()
            .filter_map(|layer| match layer {
                Layer::FinishTurn(f) => Some(Arc::clone(f)),
                Layer::Hooks(h) => {
                    let h = Arc::clone(h);
                    let f: Arc<FinishTurnFn<M>> =
                        Arc::new(move |turn| Arc::clone(&h).finish_turn(turn));
                    Some(f)
                }
                _ => None,
            })
            .collect()
    }

    /// Every `approve` layer, in order: rewrites chain, the first deny ends.
    pub(crate) fn approve(&self, call: ToolCall, context: RunContext) -> BoxFuture<Approval> {
        let chain = self.approvers();
        Box::pin(async move {
            let mut state = (call, false);
            for layer in chain {
                let answer = layer(state.0.clone(), context.clone()).await;
                match layers::approve(state, answer) {
                    ControlFlow::Continue(next) => state = next,
                    ControlFlow::Break(denied) => return denied,
                }
            }
            layers::approve_done(state)
        })
    }

    /// Every `repair` layer, in order, until one repairs the call.
    pub(crate) fn repair(
        &self,
        call: ToolCall,
        problem: String,
        context: RunContext,
    ) -> BoxFuture<Option<ToolCall>> {
        let chain = self.repairers();
        Box::pin(async move {
            let mut call = call;
            for layer in chain {
                let answer = layer(call.clone(), problem.clone(), context.clone()).await;
                match layers::repair(call, answer) {
                    ControlFlow::Continue(same) => call = same,
                    ControlFlow::Break(repaired) => return Some(repaired),
                }
            }
            None
        })
    }

    /// Every `after_tool` layer as one function, each seeing the result the ones before it left;
    /// `None` when no layer has the hook, so the tool task skips it.
    pub(crate) fn after_tool(&self) -> Option<Arc<AfterToolFn>> {
        let chain = self.after_tools();
        if chain.is_empty() {
            return None;
        }
        let chain: Arc<[Arc<AfterToolFn>]> = chain.into();
        let f: Arc<AfterToolFn> = Arc::new(move |call, result, context| {
            let chain = Arc::clone(&chain);
            Box::pin(async move {
                let mut state = (result, false);
                for layer in chain.iter() {
                    let answer = layer(call.clone(), state.0.clone(), context.clone()).await;
                    state = layers::after_tool(state, answer);
                }
                layers::after_tool_done(state)
            })
        });
        Some(f)
    }

    /// Every `compact` layer, then every `prepare` layer, each in order and each seeing what the
    /// ones before it left.
    pub(crate) fn prepare(&self, upcoming: Upcoming<M>) -> BoxFuture<Option<Prepared<M>>> {
        let (compacters, preparers) = (self.compacters(), self.preparers());
        Box::pin(async move {
            let mut history = (upcoming.history.clone(), false);
            for layer in compacters {
                let answer = layer(history.0.clone()).await;
                history = layers::compact(history, answer);
            }
            let mut state = layers::prepare_start(upcoming, history);
            for layer in preparers {
                let answer = layer(state.0.clone()).await;
                state = layers::prepare(state, answer);
            }
            state.1
        })
    }

    /// Every `finish_turn` layer, in order: any `Stop` stops; `Continue` messages add up.
    pub(crate) fn finish_turn(&self, turn: Turn) -> BoxFuture<Option<Decision<M>>> {
        let chain = self.finishers();
        Box::pin(async move {
            let mut decision = None;
            for layer in chain {
                let answer = layer(turn.clone()).await;
                match layers::finish_turn(decision, answer) {
                    ControlFlow::Continue(next) => decision = next,
                    ControlFlow::Break(stop) => return Some(stop),
                }
            }
            decision
        })
    }
}
