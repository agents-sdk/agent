//! The `Hooks` extension point: where an application intervenes in a run.
//!
//! Hides from users: how a hook's `impl Future` is stored and called, and how closures set with
//! `Agent::approve` / `Agent::compact` / `Agent::finish_turn` combine with a `Hooks` value set with
//! `Agent::hooks`.

use std::future::Future;
use std::sync::Arc;

use super::approval::Approval;
use super::context::RunContext;
use super::message::AppMessage;
use super::prepare::{Prepared, Upcoming};
use super::tools::BoxFuture;
use super::turn::{Decision, Turn};
use crate::provider::{Message, ToolCall, ToolResult};

/// The points where an application intervenes in a run. Every method has a default that changes
/// nothing; implement the ones you need. When each is called, how often and how concurrently is
/// part of the contract (`docs/design/extension-points.md`); a new timing is a new method.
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
}

pub(crate) type ApproveFn = dyn Fn(ToolCall, RunContext) -> BoxFuture<Approval> + Send + Sync;
pub(crate) type CompactFn<M> = dyn Fn(Vec<M>) -> BoxFuture<Option<Vec<M>>> + Send + Sync;
pub(crate) type PrepareFn<M> = dyn Fn(Upcoming<M>) -> BoxFuture<Option<Prepared<M>>> + Send + Sync;
pub(crate) type RepairFn =
    dyn Fn(ToolCall, String, RunContext) -> BoxFuture<Option<ToolCall>> + Send + Sync;
pub(crate) type AfterToolFn =
    dyn Fn(ToolCall, ToolResult, RunContext) -> BoxFuture<Option<ToolResult>> + Send + Sync;
pub(crate) type FinishTurnFn<M> = dyn Fn(Turn) -> BoxFuture<Option<Decision<M>>> + Send + Sync;

/// The hooks of an agent: a `Hooks` value, with any method a closure replaced. Which hooks are set
/// decides whether the run has an approval, a compaction and a decision phase.
pub(crate) struct HookSet<M> {
    base: Option<Arc<dyn ErasedHooks<M>>>,
    approve: Option<Arc<ApproveFn>>,
    compact: Option<Arc<CompactFn<M>>>,
    prepare: Option<Arc<PrepareFn<M>>>,
    repair: Option<Arc<RepairFn>>,
    after_tool: Option<Arc<AfterToolFn>>,
    finish_turn: Option<Arc<FinishTurnFn<M>>>,
}

impl<M> Clone for HookSet<M> {
    fn clone(&self) -> Self {
        Self {
            base: self.base.clone(),
            approve: self.approve.clone(),
            compact: self.compact.clone(),
            prepare: self.prepare.clone(),
            repair: self.repair.clone(),
            after_tool: self.after_tool.clone(),
            finish_turn: self.finish_turn.clone(),
        }
    }
}

impl<M> Default for HookSet<M> {
    fn default() -> Self {
        Self {
            base: None,
            approve: None,
            compact: None,
            prepare: None,
            repair: None,
            after_tool: None,
            finish_turn: None,
        }
    }
}

impl<M: AppMessage> HookSet<M> {
    /// Replaces every hook with `hooks`; closures set before are dropped.
    pub(crate) fn with_hooks(hooks: impl Hooks<M>) -> Self {
        Self {
            base: Some(Arc::new(Erased(hooks))),
            approve: None,
            compact: None,
            prepare: None,
            repair: None,
            after_tool: None,
            finish_turn: None,
        }
    }

    pub(crate) fn set_approve(&mut self, approve: Arc<ApproveFn>) {
        self.approve = Some(approve);
    }

    pub(crate) fn set_compact(&mut self, compact: Arc<CompactFn<M>>) {
        self.compact = Some(compact);
    }

    /// Whether anything decides approvals. A `Hooks` value counts, whichever methods it overrides:
    /// its default allows, so the only cost is one ready future per call.
    pub(crate) fn approves(&self) -> bool {
        self.approve.is_some() || self.base.is_some()
    }

    pub(crate) fn set_finish_turn(&mut self, finish_turn: Arc<FinishTurnFn<M>>) {
        self.finish_turn = Some(finish_turn);
    }

    pub(crate) fn finishes_turns(&self) -> bool {
        self.finish_turn.is_some() || self.base.is_some()
    }

    pub(crate) fn set_repair(&mut self, repair: Arc<RepairFn>) {
        self.repair = Some(repair);
    }

    pub(crate) fn set_after_tool(&mut self, after_tool: Arc<AfterToolFn>) {
        self.after_tool = Some(after_tool);
    }

    pub(crate) fn repairs(&self) -> bool {
        self.repair.is_some() || self.base.is_some()
    }

    pub(crate) fn repair(
        &self,
        call: ToolCall,
        problem: String,
        context: RunContext,
    ) -> BoxFuture<Option<ToolCall>> {
        match (&self.repair, &self.base) {
            (Some(repair), _) => repair(call, problem, context),
            (None, Some(base)) => Arc::clone(base).repair(call, problem, context),
            (None, None) => Box::pin(async { None }),
        }
    }

    /// The `after_tool` hook, when there is one.
    pub(crate) fn after_tool(&self) -> Option<Arc<AfterToolFn>> {
        match (&self.after_tool, &self.base) {
            (Some(after_tool), _) => Some(Arc::clone(after_tool)),
            (None, Some(base)) => {
                let base = Arc::clone(base);
                let f: Arc<AfterToolFn> = Arc::new(move |call, result, context| {
                    Arc::clone(&base).after_tool(call, result, context)
                });
                Some(f)
            }
            (None, None) => None,
        }
    }

    pub(crate) fn set_prepare(&mut self, prepare: Arc<PrepareFn<M>>) {
        self.prepare = Some(prepare);
    }

    /// Whether anything runs before a model call (`compact` or `prepare`).
    pub(crate) fn prepares(&self) -> bool {
        self.compact.is_some() || self.prepare.is_some() || self.base.is_some()
    }

    pub(crate) fn approve(&self, call: ToolCall, context: RunContext) -> BoxFuture<Approval> {
        match (&self.approve, &self.base) {
            (Some(approve), _) => approve(call, context),
            (None, Some(base)) => Arc::clone(base).approve(call, context),
            (None, None) => Box::pin(async { Approval::Allow }),
        }
    }

    /// Runs `compact` and then `prepare` on the upcoming call; their changes combined, the history
    /// `prepare` returns winning over the one `compact` returned.
    pub(crate) fn prepare(&self, upcoming: Upcoming<M>) -> BoxFuture<Option<Prepared<M>>> {
        let compact = match (&self.compact, &self.base) {
            (Some(compact), _) => Some(Arc::clone(compact)),
            (None, Some(base)) => {
                let base = Arc::clone(base);
                let f: Arc<CompactFn<M>> =
                    Arc::new(move |history| Arc::clone(&base).compact(history));
                Some(f)
            }
            (None, None) => None,
        };
        let prepare = match (&self.prepare, &self.base) {
            (Some(prepare), _) => Some(Arc::clone(prepare)),
            (None, Some(base)) => {
                let base = Arc::clone(base);
                let f: Arc<PrepareFn<M>> =
                    Arc::new(move |upcoming| Arc::clone(&base).prepare(upcoming));
                Some(f)
            }
            (None, None) => None,
        };
        Box::pin(async move {
            let mut upcoming = upcoming;
            let mut changes: Option<Prepared<M>> = None;
            if let Some(compact) = compact {
                if let Some(history) = compact(upcoming.history.clone()).await {
                    upcoming.history.clone_from(&history);
                    changes = Some(Prepared::new().with_history(history));
                }
            }
            if let Some(prepare) = prepare {
                if let Some(more) = prepare(upcoming).await {
                    changes = Some(changes.unwrap_or_default().then(more));
                }
            }
            changes
        })
    }

    pub(crate) fn finish_turn(&self, turn: Turn) -> BoxFuture<Option<Decision<M>>> {
        match (&self.finish_turn, &self.base) {
            (Some(finish_turn), _) => finish_turn(turn),
            (None, Some(base)) => Arc::clone(base).finish_turn(turn),
            (None, None) => Box::pin(async { None }),
        }
    }
}
