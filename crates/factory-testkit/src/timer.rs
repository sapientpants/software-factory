//! A timer for the gateway whose waits take no real time (GH-13, GH-14).

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use factory_github::timer::{Timer, Wait};
use tokio::time::Instant;

/// A timer whose clocks move only by the waits it is asked for, which it
/// records and ends at once.
#[derive(Debug)]
pub struct FakeTimer {
    start: Instant,
    wall: SystemTime,
    jitter: f64,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    elapsed: Duration,
    sleeps: Vec<Duration>,
}

impl FakeTimer {
    /// A timer that starts at the system's time now, with `jitter` as each
    /// jitter.
    #[must_use]
    pub fn new(jitter: f64) -> Self {
        Self {
            start: Instant::now(),
            wall: SystemTime::now(),
            jitter,
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The waits asked for, in order.
    #[must_use]
    pub fn sleeps(&self) -> Vec<Duration> {
        self.state().sleeps.clone()
    }

    /// Moves both clocks on by `duration` without a wait.
    pub fn advance(&self, duration: Duration) {
        self.state().elapsed += duration;
    }
}

impl Timer for FakeTimer {
    fn now(&self) -> Instant {
        self.start + self.state().elapsed
    }

    fn wall(&self) -> SystemTime {
        self.wall + self.state().elapsed
    }

    fn sleep(&self, duration: Duration) -> Wait<'_> {
        let mut state = self.state();
        state.elapsed += duration;
        state.sleeps.push(duration);
        Box::pin(tokio::task::yield_now())
    }

    fn jitter(&self) -> f64 {
        self.jitter
    }
}
