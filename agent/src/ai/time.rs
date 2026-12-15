//! The timer the waiting middleware use (`Retry::backoff`, `Timeout`). Shell: Tokio's, behind the
//! `tokio` feature. A runtime-neutral timer is an open question of RFC 0004.

pub(crate) use tokio::time::Instant;

/// Completes after `wait`. Cancellation safe: dropping it stops waiting.
pub(crate) async fn sleep(wait: std::time::Duration) {
    tokio::time::sleep(wait).await;
}

/// Completes at `deadline`. Cancellation safe: dropping it stops waiting.
pub(crate) async fn sleep_until(deadline: Instant) {
    tokio::time::sleep_until(deadline).await;
}
