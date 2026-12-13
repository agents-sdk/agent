//! Tool-call approval decisions. Pure.

/// The decision of the `approve` hook for one tool call.
///
/// ```
/// use agent::core::Approval;
///
/// let no = Approval::deny("writes outside the workspace");
/// assert!(matches!(no, Approval::Deny { .. }));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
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
}

impl Approval {
    /// A denial with a reason for the model.
    #[must_use]
    pub fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            reason: reason.into(),
        }
    }
}
