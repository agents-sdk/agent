//! Providers: the endpoints a model ID can name, each described by data, not code.
//!
//! Hides from users: where each built-in provider is reached and how it differs from its protocol
//! (its profile), what is known about its models (its catalog), and how a model ID is resolved
//! against both and the environment.
//!
//! A built-in provider is one directory, `agent/providers/<id>/`, found by `build.rs`. Nothing in
//! the source names a provider: adding one is adding a directory, and the provider suite (`suite_tests.rs`) tests it.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        unused_imports,
        reason = "providers are resolved by `agent::model`, which needs `reqwest`"
    )
)]

mod catalog;
mod profile;
mod registry;
#[cfg(test)]
mod suite_tests;

pub(crate) use profile::{KeyHeader, Profile, parse as parse_profile};
#[cfg(feature = "testing")]
pub(crate) use registry::resolve_with;
pub(crate) use registry::{Overrides, Resolved, reach, resolve};
