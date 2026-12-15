//! The `Hooks` extension point: where an application intervenes in a run.
//!
//! Hides from users: how a hook's `impl Future` is stored and called, and how closures set with
//! `Agent::approve` / `Agent::compact` combine with a `Hooks` value set with `Agent::hooks`.

use std::future::Future;
use std::sync::Arc;

use super::approval::Approval;
use super::message::AppMessage;
use super::tools::BoxFuture;
use crate::provider::{Message, ToolCall};

/// The points where an application intervenes in a run. Every method has a default that changes
/// nothing; implement the ones you need. When each is called, how often and how concurrently is
/// part of the contract (`docs/design/extension-points.md`); a new timing is a new method.
///
/// ```
/// use agent::core::{Approval, Hooks};
/// use agent::provider::ToolCall;
/// use agent::Message;
///
/// struct ReadOnly;
///
/// impl Hooks for ReadOnly {
///     async fn approve(&self, call: ToolCall) -> Approval {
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
    /// call's error result, with the reason verbatim.
    fn approve(&self, call: ToolCall) -> impl Future<Output = Approval> + Send {
        let _ = call;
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
}

/// `Hooks` behind a pointer, as the run calls them.
pub(crate) trait ErasedHooks<M>: Send + Sync + 'static {
    fn approve(self: Arc<Self>, call: ToolCall) -> BoxFuture<Approval>;
    fn compact(self: Arc<Self>, history: Vec<M>) -> BoxFuture<Option<Vec<M>>>;
}

/// A `Hooks` value as the run stores it.
struct Erased<H>(H);

impl<M: AppMessage, H: Hooks<M>> ErasedHooks<M> for Erased<H> {
    fn approve(self: Arc<Self>, call: ToolCall) -> BoxFuture<Approval> {
        Box::pin(async move { self.0.approve(call).await })
    }

    fn compact(self: Arc<Self>, history: Vec<M>) -> BoxFuture<Option<Vec<M>>> {
        Box::pin(async move { self.0.compact(history).await })
    }
}

pub(crate) type ApproveFn = dyn Fn(ToolCall) -> BoxFuture<Approval> + Send + Sync;
pub(crate) type CompactFn<M> = dyn Fn(Vec<M>) -> BoxFuture<Option<Vec<M>>> + Send + Sync;

/// The hooks of an agent: a `Hooks` value, with any method a closure replaced. Which of the two
/// hooks are set decides whether the run has an approval phase and a compaction phase.
pub(crate) struct HookSet<M> {
    base: Option<Arc<dyn ErasedHooks<M>>>,
    approve: Option<Arc<ApproveFn>>,
    compact: Option<Arc<CompactFn<M>>>,
}

impl<M> Clone for HookSet<M> {
    fn clone(&self) -> Self {
        Self {
            base: self.base.clone(),
            approve: self.approve.clone(),
            compact: self.compact.clone(),
        }
    }
}

impl<M> Default for HookSet<M> {
    fn default() -> Self {
        Self {
            base: None,
            approve: None,
            compact: None,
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

    pub(crate) fn compacts(&self) -> bool {
        self.compact.is_some() || self.base.is_some()
    }

    pub(crate) fn approve(&self, call: ToolCall) -> BoxFuture<Approval> {
        match (&self.approve, &self.base) {
            (Some(approve), _) => approve(call),
            (None, Some(base)) => Arc::clone(base).approve(call),
            (None, None) => Box::pin(async { Approval::Allow }),
        }
    }

    pub(crate) fn compact(&self, history: Vec<M>) -> BoxFuture<Option<Vec<M>>> {
        match (&self.compact, &self.base) {
            (Some(compact), _) => compact(history),
            (None, Some(base)) => Arc::clone(base).compact(history),
            (None, None) => Box::pin(async { None }),
        }
    }
}
