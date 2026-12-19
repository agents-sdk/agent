//! Tool-call approval decisions. Pure.

use crate::provider::Json;

/// The text of the error result of a call to a tool marked with [`Tool::needs_approval`] when the
/// agent has no `approve` hook: running it would defeat the mark. A mechanism message.
///
/// [`Tool::needs_approval`]: super::Tool::needs_approval
pub(crate) const APPROVAL_REQUIRED: &str =
    "not run: this tool needs approval, and the agent has no approve hook";

/// The decision of the `approve` hook for one tool call.
///
/// ```
/// use agent::core::Approval;
///
/// let no = Approval::deny("writes outside the workspace");
/// assert!(matches!(no, Approval::Deny { .. }));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Approval {
    /// Run the tool.
    Allow,
    /// Do not run it. The model sees an error result with the reason and may adapt.
    #[non_exhaustive]
    Deny {
        /// The tool result the model sees, verbatim: the framework adds no wording of its own.
        reason: String,
    },
    /// Run the tool with these arguments instead (a path normalized, a limit filled in, a person's
    /// edit before they approve). The history records the call with them, so the model sees what
    /// ran.
    #[non_exhaustive]
    Rewrite {
        /// The arguments to run with.
        args: Json,
    },
    /// Decide later, outside this run (a person who answers tomorrow). The turn's other calls run;
    /// then the run ends with `Outcome::Suspended` and an `Event::Suspended` carrying the
    /// checkpoint, whose [`Checkpoint::decide`](super::Checkpoint::decide) takes the decision and
    /// [`Agent::resume`](super::Agent::resume) goes on. No process waits meanwhile (RFC 0015).
    ///
    /// ```
    /// use agent::core::Approval;
    ///
    /// let ask_later = |amount: u64| {
    ///     if amount > 1_000 { Approval::Suspend } else { Approval::Allow }
    /// };
    /// assert_eq!(ask_later(5_000), Approval::Suspend);
    /// ```
    Suspend,
}

impl Approval {
    /// A denial with a reason for the model.
    ///
    /// ```
    /// use agent::core::Approval;
    ///
    /// // The model sees exactly this text as the tool's result.
    /// let denial = Approval::deny("not on Fridays");
    /// assert!(matches!(denial, Approval::Deny { reason, .. } if reason == "not on Fridays"));
    /// ```
    #[must_use]
    pub fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            reason: reason.into(),
        }
    }

    /// Runs the call with `args` instead of the model's arguments.
    ///
    /// ```
    /// use agent::core::Approval;
    /// use serde_json::json;
    ///
    /// let edited = Approval::rewrite(json!({ "path": "/workspace/notes.md" }));
    /// assert!(matches!(edited, Approval::Rewrite { .. }));
    /// ```
    #[must_use]
    pub fn rewrite(args: Json) -> Self {
        Self::Rewrite { args }
    }
}
