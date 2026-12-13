//! The messages an agent keeps. Pure.

use std::fmt::Debug;

use crate::provider::Message;

/// A message type an [`Agent`](super::Agent) can keep in its history.
///
/// Applications that need entries the model never sees (notices, UI state, bookkeeping) use their own
/// type. `to_llm` decides what reaches the model; `From<Message>` lets the agent record what the model
/// and tools produced.
///
/// ```
/// use agent::core::AppMessage;
/// use agent::Message;
///
/// #[derive(Clone, Debug)]
/// enum Msg {
///     Llm(Message),
///     Notice(String),
/// }
///
/// impl From<Message> for Msg {
///     fn from(m: Message) -> Self {
///         Msg::Llm(m)
///     }
/// }
///
/// impl AppMessage for Msg {
///     fn to_llm(&self) -> Option<&Message> {
///         match self {
///             Msg::Llm(m) => Some(m),
///             Msg::Notice(_) => None,
///         }
///     }
/// }
/// ```
pub trait AppMessage: From<Message> + Clone + Debug + Send + Sync + 'static {
    /// What the model sees of this entry, if anything.
    fn to_llm(&self) -> Option<&Message>;
}

impl AppMessage for Message {
    fn to_llm(&self) -> Option<&Message> {
        Some(self)
    }
}
