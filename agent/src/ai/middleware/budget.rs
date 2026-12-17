//! `Budget`: a spending limit over every call made through a model handle.

use std::sync::{Arc, Mutex, PoisonError};

use super::{Middleware, Next};
use crate::provider::{Error, ErrorKind, EventStream, Request, StreamEvent, Usage};

/// A spending limit over every call made through a model handle and its clones. Add it with
/// [`Model::budget`](crate::Model::budget).
///
/// A call starts only while something is left; what it uses is counted when it ends, or when it is
/// dropped. A call never stops halfway because of the budget, so the last one may go over. The
/// limit is the application's to choose; there is no default.
///
/// ```
/// use agent::ai::middleware::Budget;
///
/// let budget = Budget::tokens(2_000_000);
/// assert_eq!(budget.spent_tokens(), 0);
/// ```
#[derive(Clone, Debug)]
pub struct Budget {
    limit: Limit,
    spent: Arc<Mutex<Usage>>,
}

#[derive(Clone, Copy, Debug)]
enum Limit {
    /// Input (cache included) plus output tokens.
    Tokens(u64),
    /// US dollars, counted only where a provider or a pricing middleware reported a cost.
    Usd(f64),
}

impl Budget {
    /// At most `tokens` input and output tokens, cache reads and writes included.
    ///
    /// ```
    /// use agent::ai::middleware::Budget;
    ///
    /// let model = agent::testing::Faux::new().model().budget(Budget::tokens(2_000_000));
    /// # let _ = model;
    /// ```
    #[must_use]
    pub fn tokens(tokens: u64) -> Self {
        Self::new(Limit::Tokens(tokens))
    }

    /// At most `usd` dollars of reported cost. A call whose cost nobody reported counts nothing:
    /// add a pricing middleware below this one if the provider does not report costs.
    ///
    /// ```
    /// // Counts only costs a provider or a pricing middleware reported.
    /// use agent::ai::middleware::Budget;
    ///
    /// let model = agent::testing::Faux::new().model().budget(Budget::usd(5.0));
    /// # let _ = model;
    /// ```
    #[must_use]
    pub fn usd(usd: f64) -> Self {
        Self::new(Limit::Usd(usd))
    }

    fn new(limit: Limit) -> Self {
        Self {
            limit,
            spent: Arc::default(),
        }
    }

    /// Tokens counted so far.
    ///
    /// ```
    /// use agent::ai::middleware::Budget;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let budget = Budget::tokens(1_000);
    /// // Clones share the count.
    /// let model = Faux::new().say("free").model().budget(budget.clone());
    /// model.prompt("hi").await?;
    /// assert_eq!(budget.spent_tokens(), 0); // Faux reports no usage
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn spent_tokens(&self) -> u64 {
        let spent = self.spent();
        spent.total_input() + spent.output
    }

    fn spent(&self) -> Usage {
        self.spent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn exhausted(&self) -> bool {
        match self.limit {
            Limit::Tokens(limit) => self.spent_tokens() >= limit,
            Limit::Usd(limit) => self.spent().cost.unwrap_or(0.0) >= limit,
        }
    }
}

impl Middleware for Budget {
    fn call(&self, request: Request, next: Next) -> EventStream {
        if self.exhausted() {
            return EventStream::from_events([Err(Error::new(
                ErrorKind::BudgetExceeded,
                "the budget set for this model is spent",
            ))]);
        }
        let counter = Counter {
            spent: Arc::clone(&self.spent),
            last: Usage::default(),
        };
        let mut stream = next.run(request);
        EventStream::new(move |tx| async move {
            let mut counter = counter;
            while let Some(item) = stream.next().await {
                if let Ok(StreamEvent::Usage(usage)) = &item {
                    counter.last = usage.clone();
                }
                let sent = match item {
                    Ok(event) => tx.send(event),
                    Err(err) => tx.fail(err),
                };
                if sent.is_err() {
                    return;
                }
            }
        })
    }
}

/// Adds a call's last reported usage to the budget when the call ends or is dropped.
struct Counter {
    spent: Arc<Mutex<Usage>>,
    last: Usage,
}

impl Drop for Counter {
    fn drop(&mut self) {
        let mut spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
        *spent = std::mem::take(&mut *spent) + std::mem::take(&mut self.last);
    }
}
