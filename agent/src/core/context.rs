//! `RunContext`: the application's values for one run, by type. Pure data.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::provider::{Error, ErrorKind};

/// Values the application gives a run — the signed-in user, a database pool, a transaction — that
/// its tools and hooks read by type. One value per type; a later one replaces an earlier one.
///
/// The context never reaches a model, and it is not part of any wire format or snapshot, so it may
/// hold connections and secrets. Set it on the agent for every run (`Agent::context`) or on one run
/// (`Run::context`); a run's value replaces the agent's of the same type. Sub-agents run as tools
/// get their parent's context.
///
/// ```
/// use agent::core::RunContext;
///
/// #[derive(Debug)]
/// struct User {
///     id: u64,
/// }
///
/// let context = RunContext::new().with(User { id: 7 });
/// assert_eq!(context.get::<User>().map(|u| u.id), Some(7));
/// assert!(context.get::<String>().is_none());
/// ```
#[derive(Clone, Default)]
pub struct RunContext {
    values: Arc<BTreeMap<TypeId, Entry>>,
}

#[derive(Clone)]
struct Entry {
    name: &'static str,
    value: Arc<dyn Any + Send + Sync>,
}

impl RunContext {
    /// An empty context.
    ///
    /// ```
    /// assert!(agent::core::RunContext::new().is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The context with `value` added, replacing any value of the same type.
    ///
    /// ```
    /// use agent::core::RunContext;
    ///
    /// let context = RunContext::new().with(1_u32).with(2_u32);
    /// assert_eq!(context.get::<u32>(), Some(&2));
    /// ```
    #[must_use]
    pub fn with<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        Arc::make_mut(&mut self.values).insert(
            TypeId::of::<T>(),
            Entry {
                name: std::any::type_name::<T>(),
                value: Arc::new(value),
            },
        );
        self
    }

    /// The value of type `T`, if there is one.
    ///
    /// ```
    /// let context = agent::core::RunContext::new().with("tenant-a");
    /// assert_eq!(context.get::<&str>(), Some(&"tenant-a"));
    /// ```
    #[must_use]
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.values
            .get(&TypeId::of::<T>())
            .and_then(|entry| entry.value.downcast_ref())
    }

    /// The value of type `T`, or an error that names the type: for tools, where `?` turns it into
    /// an error result the model sees.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Tool`] when the run has no `T`.
    ///
    /// ```
    /// use agent::core::RunContext;
    ///
    /// struct Database;
    ///
    /// let Err(error) = RunContext::new().require::<Database>() else { unreachable!() };
    /// assert!(error.to_string().contains("Database"));
    /// ```
    pub fn require<T: 'static>(&self) -> Result<&T, Error> {
        self.get().ok_or_else(|| {
            Error::new(
                ErrorKind::Tool,
                format!(
                    "the run has no `{}` in its context",
                    std::any::type_name::<T>()
                ),
            )
        })
    }

    /// Whether the context holds no value.
    ///
    /// ```
    /// assert!(!agent::core::RunContext::new().with(1).is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `other`'s values over these: the run's context over the agent's.
    #[must_use]
    pub(crate) fn merged(&self, other: &RunContext) -> RunContext {
        if other.is_empty() {
            return self.clone();
        }
        let mut values = (*self.values).clone();
        values.extend(other.values.iter().map(|(k, v)| (*k, v.clone())));
        RunContext {
            values: Arc::new(values),
        }
    }
}

/// Lists the types it holds; values are not printed (they may be secrets).
impl fmt::Debug for RunContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(self.values.values().map(|entry| entry.name))
            .finish()
    }
}

/// Two contexts are equal when they hold the same values: clones of one context, or both empty.
impl PartialEq for RunContext {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
            || (self.values.len() == other.values.len()
                && self
                    .values
                    .iter()
                    .zip(other.values.iter())
                    .all(|(a, b)| a.0 == b.0 && Arc::ptr_eq(&a.1.value, &b.1.value)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runs_values_replace_the_agents_of_the_same_type() {
        let agent = RunContext::new().with(1_u8).with("agent");
        let run = RunContext::new().with("run");
        let merged = agent.merged(&run);
        assert_eq!(merged.get::<u8>(), Some(&1));
        assert_eq!(merged.get::<&str>(), Some(&"run"));
        assert_eq!(
            agent.get::<&str>(),
            Some(&"agent"),
            "the agent's is unchanged"
        );
    }

    #[test]
    fn debug_names_types_not_values() {
        let context = RunContext::new().with(String::from("secret"));
        let printed = format!("{context:?}");
        assert!(printed.contains("String"), "{printed}");
        assert!(!printed.contains("secret"));
    }

    #[test]
    fn clones_are_equal_and_separate_contexts_with_the_same_value_type_are_not() {
        let a = RunContext::new().with(1);
        assert_eq!(a, a.clone());
        assert_ne!(a, RunContext::new().with(1));
        assert_eq!(RunContext::new(), RunContext::new());
    }
}
