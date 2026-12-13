//! Unified model calls: `model(..)`, wire protocols, model catalog, middleware.
//!
//! Hides from users: how each vendor streams, when it reports usage, how tool arguments arrive, and
//! how a stream of events becomes a message.

mod accumulate;
