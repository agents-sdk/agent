//! [`Snapshot`]: an agent's conversation as data, to persist and restore. Pure.

use crate::provider::Message;

/// An agent's conversation at one moment: the committed history and the messages queued for the
/// active prompt that it has not taken yet. Configuration (model, tools, hooks) is code and is not
/// captured; a run in progress is not captured either, because history commits whole turns.
///
/// Serialized as snapshot wire v1 (`{"v": 1, "history": [..], "queued": [..]}`) when `M` is
/// serializable. Restoring appends the queued messages to the history, as steering an idle agent
/// does.
///
/// ```
/// use agent::{Message, Snapshot};
///
/// let snapshot = Snapshot::new(vec![Message::user("hi")]);
/// let json = serde_json::to_string(&snapshot)?;
/// let back: Snapshot = serde_json::from_str(&json)?;
/// assert_eq!(back, snapshot);
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Snapshot<M = Message> {
    /// The conversation: whole turns only.
    pub history: Vec<M>,
    /// Steering and follow-ups sent to the active prompt and not yet taken by it, in sending order.
    pub queued: Vec<M>,
}

impl<M> Snapshot<M> {
    /// A snapshot of `history` with nothing queued.
    ///
    /// ```
    /// use agent::{Message, Snapshot};
    ///
    /// let snapshot = Snapshot::new(vec![Message::user("hi")]);
    /// assert!(snapshot.queued.is_empty());
    /// ```
    #[must_use]
    pub fn new(history: Vec<M>) -> Self {
        Self {
            history,
            queued: Vec::new(),
        }
    }

    /// Sets the queued messages.
    ///
    /// ```
    /// use agent::{Message, Snapshot};
    ///
    /// let snapshot =
    ///     Snapshot::new(vec![Message::user("hi")]).with_queued(vec![Message::user("and then?")]);
    /// assert_eq!(snapshot.queued.len(), 1);
    /// ```
    #[must_use]
    pub fn with_queued(mut self, queued: Vec<M>) -> Self {
        self.queued = queued;
        self
    }

    /// The conversation a restored agent starts from: the history, then the queued messages.
    pub(crate) fn into_history(self) -> Vec<M> {
        let mut history = self.history;
        history.extend(self.queued);
        history
    }
}
