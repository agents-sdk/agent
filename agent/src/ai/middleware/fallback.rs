//! `Fallback`: call another model when this one fails before any content arrived.

use super::{Middleware, Next, Opening, forward, opening};
use crate::ai::Model;
use crate::provider::{EventStream, Request};

/// Sends the request to another model when the first fails before any content arrived. Added by
/// [`Model::fallback`](crate::Model::fallback); the request's model becomes the other one's.
pub(crate) struct Fallback(pub(crate) Model);

impl Middleware for Fallback {
    fn call(&self, request: Request, next: Next) -> EventStream {
        let other = self.0.clone();
        EventStream::new(move |tx| async move {
            let mut stream = next.run(request.clone());
            match opening(&mut stream).await {
                Opening::Open(held) => forward(&tx, held, stream).await,
                Opening::Failed(_) => forward(&tx, Vec::new(), other.events(request)).await,
            }
        })
    }
}
