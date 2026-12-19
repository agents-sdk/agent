//! [`Report`]: the verdict on every invariant, and the level they add up to. Pure.

use std::fmt;

use super::registry::{INVARIANTS, Invariant, SEALED};
use crate::provider::{Level, SPEC_VERSION};

/// What the suite concluded about one invariant.
///
/// ```
/// use agent::testing::Cassette;
/// use agent::conformance::Verdict;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
/// let cassette = Cassette::from_json(json)?;
/// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
/// let failed: Vec<&str> = report
///     .entries()
///     .iter()
///     .filter(|e| matches!(e.verdict, Verdict::Fail(_)))
///     .map(|e| e.invariant.id)
///     .collect();
/// println!("failed: {failed:?}");
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verdict {
    /// Every observation that bears on it holds.
    Pass,
    /// It does not hold; why, with the scenario and the event.
    Fail(String),
}

/// One invariant and its verdict.
///
/// ```
/// use agent::testing::Cassette;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
/// let cassette = Cassette::from_json(json)?;
/// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
/// for entry in report.entries() {
///     println!("{} {:?}", entry.invariant.id, entry.verdict);
/// }
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Entry {
    /// The invariant.
    pub invariant: &'static Invariant,
    /// The verdict.
    pub verdict: Verdict,
}

/// The result of a conformance run: a verdict on every invariant of spec v1, and the level reached.
///
/// ```
/// # async fn demo(model: agent::Model) {
/// use agent::provider::Level;
///
/// let report = agent::conformance::run(&model).await;
/// println!("{report}");                  // "spec v1 · L2", then one line per invariant
/// assert!(report.level() >= Some(Level::Tools));
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    entries: Vec<Entry>,
}

impl Report {
    /// A report from a verdict for each invariant id; an invariant without one fails.
    pub(crate) fn new(verdict: impl Fn(&'static Invariant) -> Option<Verdict>) -> Self {
        let entries = INVARIANTS
            .iter()
            .map(|invariant| Entry {
                invariant,
                verdict: verdict(invariant).unwrap_or_else(|| Verdict::Fail("not observed".into())),
            })
            .collect();
        Self { entries }
    }

    /// Every invariant of the suite with its verdict, by level.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
    /// let cassette = Cassette::from_json(json)?;
    /// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
    /// assert_eq!(report.entries().len(), agent::conformance::invariants().len());
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The highest sealed level whose invariants, and those of every level below, all pass. `None`
    /// when an L1 invariant fails.
    ///
    /// ```
    /// use agent::testing::Cassette;
    /// use agent::provider::Level;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
    /// let cassette = Cassette::from_json(json)?;
    /// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
    /// assert!(report.level() >= Some(Level::Tools));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn level(&self) -> Option<Level> {
        SEALED
            .iter()
            .copied()
            .take_while(|level| {
                self.entries
                    .iter()
                    .filter(|entry| entry.invariant.level == *level)
                    .all(|entry| entry.verdict == Verdict::Pass)
            })
            .last()
    }

    /// The invariants that failed.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
    /// let cassette = Cassette::from_json(json)?;
    /// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
    /// for entry in report.failures() {
    ///     eprintln!("{}: {:?}", entry.invariant.id, entry.verdict);
    /// }
    /// # Ok(()) }
    /// ```
    pub fn failures(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.verdict != Verdict::Pass)
    }

    /// Panics, with the report, unless `level` is reached.
    ///
    /// # Panics
    ///
    /// When [`level`](Self::level) is below `level`.
    ///
    /// ```
    /// use agent::testing::Cassette;
    /// use agent::provider::Level;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/conformance/v1/openai_chat.json");
    /// let cassette = Cassette::from_json(json)?;
    /// let report = agent::conformance::run(&cassette.replay("deepseek/deepseek-chat")?).await;
    /// report.assert_level(Level::Tools); // panics with the report if not
    /// # Ok(()) }
    /// ```
    #[track_caller]
    pub fn assert_level(&self, level: Level) {
        assert!(
            self.level() >= Some(level),
            "the provider does not reach spec v{SPEC_VERSION} · {level}\n{self}"
        );
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.level() {
            Some(level) => writeln!(f, "spec v{SPEC_VERSION} · {level}")?,
            None => writeln!(f, "spec v{SPEC_VERSION} · no level")?,
        }
        for entry in &self.entries {
            let invariant = entry.invariant;
            match &entry.verdict {
                Verdict::Pass => writeln!(f, "  pass  {} {}", invariant.level, invariant.id)?,
                Verdict::Fail(why) => {
                    writeln!(f, "  FAIL  {} {}: {why}", invariant.level, invariant.id)?;
                }
            }
        }
        Ok(())
    }
}
