//! Channel C5 (`communication.md`): what a running tool can say to, and learn from, its run.

use std::fmt;

use super::event::Event;
use crate::provider::pipe::Sender;
use crate::provider::{Error, Json, ToolCallId};

/// A tool call's connection to its run. Owned and cheap to clone; add it as a tool parameter only
/// when the tool needs it.
///
/// - [`progress`](Self::progress) reports progress as [`Event::ToolProgress`];
/// - [`is_cancelled`](Self::is_cancelled) / [`cancelled`](Self::cancelled) tell whether the run was
///   dropped. A tool's future is dropped on cancellation anyway; these exist for work the tool hands
///   to threads or processes of its own.
#[derive(Clone)]
pub struct ToolCx {
    call_id: ToolCallId,
    events: Sender<Result<Event, Error>>,
}

impl ToolCx {
    pub(crate) fn new(call_id: ToolCallId, events: Sender<Result<Event, Error>>) -> Self {
        Self { call_id, events }
    }

    /// The ID of this tool call.
    #[must_use]
    pub fn call_id(&self) -> &ToolCallId {
        &self.call_id
    }

    /// Reports progress as data of the tool's choosing (`"halfway"`, `0.5`, `json!({..})`). Ignored if
    /// the run is gone.
    pub fn progress(&self, data: impl Into<Json>) {
        let _ = self.events.send(Ok(Event::ToolProgress {
            id: self.call_id.clone(),
            data: data.into(),
        }));
    }

    /// Whether the run was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.events.is_closed()
    }

    /// Completes when the run is cancelled.
    ///
    /// Cancellation safe.
    pub async fn cancelled(&self) {
        self.events.closed().await;
    }
}

impl fmt::Debug for ToolCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolCx")
            .field("call_id", &self.call_id)
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::pipe;
    use std::task::{Context, Poll, Waker};

    #[test]
    fn progress_reaches_the_run_and_cancellation_reaches_the_tool() {
        let (tx, mut rx) = pipe::pipe();
        let cx = ToolCx::new("call_1".into(), tx.clone());
        cx.progress("halfway");
        let mut task_cx = Context::from_waker(Waker::noop());
        match rx.poll_recv(&mut task_cx) {
            Poll::Ready(Some(Ok(Event::ToolProgress { id, data }))) => {
                assert_eq!((id.as_str(), data.as_str()), ("call_1", Some("halfway")));
            }
            other => panic!("{other:?}"),
        }
        assert!(!cx.is_cancelled());
        drop(rx);
        assert!(cx.is_cancelled());
        cx.progress("ignored after cancellation");
    }
}
