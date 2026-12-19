//! The conformance suite: the spec v1 invariants, executable, and the level a provider reaches.
//!
//! Hides from users: the scenarios the suite sends, how each invariant is decided from what comes
//! back, and how verdicts add up to a level. Versioned with
//! [`SPEC_VERSION`](crate::provider::SPEC_VERSION); see `docs/design/conformance.md`.
//!
//! One macro call proves a provider's level in its own test suite:
//!
//! ```no_run
//! use agent::Model;
//! use agent::provider::{Level, ModelId};
//! # #[derive(Clone)] struct MyGateway;
//! # impl agent::provider::Provider for MyGateway {
//! #     fn stream(&self, _: agent::provider::Request) -> agent::provider::EventStream { unimplemented!() }
//! # }
//!
//! // tests/conformance.rs: a #[test] that fails unless the provider reaches L2
//! agent::conformance!(Model::new(MyGateway, ModelId::parse("gateway/qwen3")?), Level::Tools);
//! ```

mod check;
mod registry;
mod report;
mod run;
mod scenario;

pub use registry::Invariant;
pub use report::{Entry, Report, Verdict};
pub use run::run;

/// Every invariant this version of the suite checks, by level.
///
/// ```
/// use agent::provider::Level;
///
/// let l1 = agent::conformance::invariants().iter().filter(|i| i.level == Level::Text).count();
/// assert!(l1 > 0);
/// assert!(agent::conformance::invariants().iter().any(|i| i.id == "stream.start"));
/// ```
#[must_use]
pub fn invariants() -> &'static [Invariant] {
    registry::INVARIANTS
}

/// Defines a `#[test]` named `conformance` that runs the suite against a model and fails unless it
/// reaches a level (default: [`Level::Text`](crate::provider::Level::Text)), printing the report.
///
/// The model expression may use `?`: the test returns `agent::Result<()>`. The test runs the suite
/// on a Tokio current-thread runtime, which the `conformance` feature brings.
#[macro_export]
macro_rules! conformance {
    ($model:expr $(,)?) => {
        $crate::conformance!($model, $crate::provider::Level::Text);
    };
    ($model:expr, $level:expr $(,)?) => {
        #[test]
        fn conformance() -> $crate::Result<()> {
            let model: $crate::Model = $model;
            let report = $crate::__private::block_on($crate::conformance::run(&model))?;
            ::std::println!("{report}");
            report.assert_level($level);
            ::core::result::Result::Ok(())
        }
    };
}
