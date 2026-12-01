//! The clocks and the waits of the gateway, behind a trait so that a test
//! waits for no real minute of a rate limit.

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::BuildHasher as _;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio::time::Instant;

/// A future that a [`Timer`] returns.
pub type Wait<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// The clocks, the waits and the jitter of the gateway (GH-13, GH-14).
pub trait Timer: Send + Sync {
    /// The monotonic time now, which spaces the mutations (GH-13).
    fn now(&self) -> Instant;

    /// The wall-clock time now, which the reset of a rate limit and the
    /// expiry of a token are read against (GH-12, GH-14).
    fn wall(&self) -> SystemTime;

    /// Waits for `duration`.
    fn sleep(&self, duration: Duration) -> Wait<'_>;

    /// A number in `[0, 1)`, a new one at each call, for the jitter of the
    /// backoff (GH-14).
    fn jitter(&self) -> f64;
}

/// The timer of the host: tokio's clock and sleep, the system's wall clock,
/// and a jitter from the random keys of the standard library's hash maps.
#[derive(Debug, Default)]
pub struct SystemTimer {
    count: AtomicU64,
    state: RandomState,
}

impl Timer for SystemTimer {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, duration: Duration) -> Wait<'_> {
        Box::pin(tokio::time::sleep(duration))
    }

    fn jitter(&self) -> f64 {
        let count = self.count.fetch_add(1, Ordering::Relaxed);
        let bits = self.state.hash_one(count) >> 11;
        // 53 bits fit a mantissa: the quotient is below 1.
        #[expect(clippy::cast_precision_loss, reason = "53 bits are exact in an f64")]
        let fraction = bits as f64 / (1_u64 << 53) as f64;
        fraction
    }
}
