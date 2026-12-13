//! Unified model calls: `model(..)`, wire protocols, model catalog, middleware.
//!
//! Hides from users: how each vendor streams, when it reports usage, how tool arguments arrive, and
//! how a stream of events becomes a message.

#![allow(
    dead_code,
    unused_imports,
    reason = "the call path (`agent::model`, `Model`) is not wired up yet"
)]

mod accumulate;
mod normalize;
pub(crate) mod protocols;
mod sse;
