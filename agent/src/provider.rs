//! Protocol spec v1: the types shared by every provider, framework and gateway.
//!
//! This module evolves more conservatively than the rest of the crate:
//! additions only, and every addition goes through an RFC. See `AGENTS.md`.

/// Version of the protocol spec implemented by this module.
/// The conformance suite is released under the same number.
pub const SPEC_VERSION: u32 = 1;
