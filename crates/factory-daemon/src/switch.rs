//! The local kill switch of 13.7: `sf pause`, `sf drain` and `sf resume`,
//! which the control API turns (CLI-2) and the daemon reads.
//!
//! - **What it holds.** Whether the daemon's dispatch is stopped, paused or
//!   draining, and since when, and how many drives are in flight: the drive
//!   of a run is its stage executions and its wait at `ci`, so where none is
//!   in flight no activity is live.
//! - **What a drive reads.** Each drive takes the switch's two tokens at
//!   its start. `sf pause` cancels both: the cut interrupts each stage
//!   execution under way through the stop sequence, as a shutdown does, and
//!   ends a wait at `ci` (AG-12, 19.3). `sf drain` cancels the second alone:
//!   a drive lets its stage execution end, and starts no next one, and a
//!   wait at `ci` ends. `sf resume` gives the drives to come two new tokens.
//!   The cut is a child of the shutdown, so a shutdown cuts it too.
//! - **What the store keeps.** The daemon records each change of the stop in
//!   the store, so that it outlasts a restart, and the switch says which it
//!   has not recorded yet.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use factory_core::engine::Timestamp;
use factory_github::timer::Timer;
use factory_store::{DispatchStop, Stopped};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::run::timestamp_of;

/// The two tokens that a drive takes at its start.
#[derive(Debug, Clone, Default)]
pub struct Tokens {
    /// Cancelled by `sf pause` and by the shutdown: the stage execution under
    /// way is interrupted.
    pub cut: CancellationToken,
    /// Cancelled by `sf drain` and by `sf pause`: the drive stops at its next
    /// checkpoint.
    pub drain: CancellationToken,
}

impl Tokens {
    /// Whether the drive that holds them is to stop at its checkpoint.
    #[must_use]
    pub fn halted(&self) -> bool {
        self.cut.is_cancelled() || self.drain.is_cancelled()
    }
}

/// What the switch says of the dispatch: its stop, where it is stopped, and
/// how many drives are in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub stop: Option<DispatchStop>,
    pub drives: usize,
}

impl View {
    /// The object `dispatch` of the control API (CLI-2): `state`, which is
    /// `dispatching`, `paused` or `draining`; `since`, in milliseconds of the
    /// Unix epoch, or null where dispatch is not stopped; and `drives`. A
    /// drain is complete where `drives` is 0.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "state": self.stop.map_or("dispatching", |stop| stop.stopped.key()),
            "since": self.stop.map(|stop| stop.since.0),
            "drives": self.drives,
        })
    }
}

/// The switch, as the module says.
pub struct Switch {
    inner: Mutex<Inner>,
    changed: Notify,
    shutdown: CancellationToken,
    timer: Arc<dyn Timer>,
}

struct Inner {
    stop: Option<DispatchStop>,
    tokens: Tokens,
    drives: usize,
    /// Counts the changes of the stop.
    changes: u64,
    /// The change that the store records.
    recorded: u64,
}

impl Switch {
    /// A switch whose dispatch is stopped by `stop`, as the store records it,
    /// whose cut is a child of `shutdown`, and which reads the time of a
    /// change from `timer`.
    #[must_use]
    pub fn new(
        stop: Option<DispatchStop>,
        shutdown: CancellationToken,
        timer: Arc<dyn Timer>,
    ) -> Self {
        let tokens = fresh(&shutdown);
        if let Some(stop) = stop {
            cancel(&tokens, stop.stopped);
        }
        Self {
            inner: Mutex::new(Inner {
                stop,
                tokens,
                drives: 0,
                changes: 0,
                recorded: 0,
            }),
            changed: Notify::new(),
            shutdown,
            timer,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `sf pause`: dispatch stops, and each stage execution under way is
    /// interrupted. A pause replaces a drain, and a pause stays as it is.
    pub fn pause(&self) -> View {
        self.stop(Stopped::Paused, |stop| stop == Some(Stopped::Paused))
    }

    /// `sf drain`: dispatch stops, and each stage execution under way goes
    /// on to its checkpoint. A dispatch that is stopped already stays as it
    /// is, since nothing that a pause interrupted is under way.
    pub fn drain(&self) -> View {
        self.stop(Stopped::Draining, |stop| stop.is_some())
    }

    /// Stops dispatch by `stopped`, but where `stays` holds of the stop.
    fn stop(&self, stopped: Stopped, stays: impl Fn(Option<Stopped>) -> bool) -> View {
        let mut inner = self.lock();
        if !stays(inner.stop.map(|stop| stop.stopped)) {
            inner.stop = Some(DispatchStop {
                stopped,
                since: self.now(),
            });
            cancel(&inner.tokens, stopped);
            inner.changes += 1;
            self.changed.notify_one();
        }
        view(&inner)
    }

    /// `sf resume`: the daemon dispatches again, and the drives to come take
    /// new tokens.
    pub fn resume(&self) -> View {
        let mut inner = self.lock();
        if inner.stop.is_some() {
            inner.stop = None;
            inner.tokens = fresh(&self.shutdown);
            inner.changes += 1;
            self.changed.notify_one();
        }
        view(&inner)
    }

    /// What the switch says now.
    #[must_use]
    pub fn view(&self) -> View {
        view(&self.lock())
    }

    /// Whether the daemon dispatches: no stop holds.
    #[must_use]
    pub fn dispatches(&self) -> bool {
        self.lock().stop.is_none()
    }

    /// The tokens that a drive takes at its start.
    #[must_use]
    pub fn tokens(&self) -> Tokens {
        self.lock().tokens.clone()
    }

    /// The tokens of a drive about to start, counted at once among those in
    /// flight, so that no drain is answered as complete before it lands;
    /// `None` where a stop holds, and no drive starts.
    #[must_use]
    pub fn admit(&self) -> Option<Tokens> {
        let mut inner = self.lock();
        if inner.stop.is_some() {
            return None;
        }
        inner.drives += 1;
        Some(inner.tokens.clone())
    }

    /// Takes `drives` as the count of the drives in flight.
    pub fn set_drives(&self, drives: usize) {
        self.lock().drives = drives;
    }

    /// Waits for a change of the stop, which [`Switch::unrecorded`] gives.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    /// The stop that the store does not record yet, with the change that it
    /// is, or `None` where the store records the stop of the switch.
    #[must_use]
    pub fn unrecorded(&self) -> Option<(u64, Option<DispatchStop>)> {
        let inner = self.lock();
        (inner.recorded != inner.changes).then_some((inner.changes, inner.stop))
    }

    /// Takes the change `change` as the one that the store records.
    pub fn recorded(&self, change: u64) {
        let mut inner = self.lock();
        inner.recorded = inner.recorded.max(change);
    }

    fn now(&self) -> Timestamp {
        timestamp_of(self.timer.wall())
    }
}

/// The tokens of a dispatch that is not stopped, the cut a child of
/// `shutdown`.
fn fresh(shutdown: &CancellationToken) -> Tokens {
    Tokens {
        cut: shutdown.child_token(),
        drain: CancellationToken::new(),
    }
}

/// Cancels what `stopped` cancels of `tokens`.
fn cancel(tokens: &Tokens, stopped: Stopped) {
    tokens.drain.cancel();
    if stopped == Stopped::Paused {
        tokens.cut.cancel();
    }
}

fn view(inner: &Inner) -> View {
    View {
        stop: inner.stop,
        drives: inner.drives,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use factory_github::timer::SystemTimer;

    use super::*;

    fn switch(stop: Option<DispatchStop>) -> (Switch, CancellationToken) {
        let shutdown = CancellationToken::new();
        let timer: Arc<dyn Timer> = Arc::new(SystemTimer::default());
        (Switch::new(stop, shutdown.clone(), timer), shutdown)
    }

    #[test]
    fn a_pause_cuts_the_drives_and_a_drain_lets_them_reach_a_checkpoint() {
        let (switch, _) = switch(None);
        let before = switch.tokens();
        assert!(switch.dispatches());
        assert_eq!(switch.view().json()["state"], "dispatching");
        assert!(switch.view().json()["since"].is_null());

        let drained = switch.drain();
        assert_eq!(drained.stop.unwrap().stopped, Stopped::Draining);
        assert!(!switch.dispatches());
        assert!(before.drain.is_cancelled() && !before.cut.is_cancelled());
        assert!(before.halted());

        let paused = switch.pause();
        assert_eq!(paused.stop.unwrap().stopped, Stopped::Paused);
        assert!(paused.stop.unwrap().since >= drained.stop.unwrap().since);
        assert!(before.cut.is_cancelled());

        // A drain leaves a pause as it is, and a pause a pause.
        assert_eq!(switch.drain(), paused);
        assert_eq!(switch.pause(), paused);

        let resumed = switch.resume();
        assert_eq!(resumed.stop, None);
        let after = switch.tokens();
        assert!(!after.halted());
        assert!(switch.dispatches());
        assert_eq!(switch.resume(), resumed);
    }

    #[test]
    fn each_change_is_to_be_recorded_once() {
        let (switch, _) = switch(None);
        assert_eq!(switch.unrecorded(), None);
        switch.pause();
        let (first, stop) = switch.unrecorded().unwrap();
        assert_eq!(stop.unwrap().stopped, Stopped::Paused);
        switch.resume();
        let (second, stop) = switch.unrecorded().unwrap();
        assert_eq!(stop, None);
        // A record of the first change leaves the second to be recorded.
        switch.recorded(first);
        assert_eq!(switch.unrecorded(), Some((second, None)));
        switch.recorded(second);
        assert_eq!(switch.unrecorded(), None);
    }

    #[test]
    fn a_stop_that_the_store_records_holds_from_the_start() {
        let since = Timestamp(1_000);
        let (switch, shutdown) = switch(Some(DispatchStop {
            stopped: Stopped::Paused,
            since,
        }));
        assert!(switch.tokens().cut.is_cancelled());
        assert_eq!(switch.unrecorded(), None);
        switch.set_drives(2);
        assert_eq!(
            switch.view().json(),
            json!({ "state": "paused", "since": 1_000, "drives": 2 })
        );
        switch.resume();
        let tokens = switch.tokens();
        assert!(!tokens.halted());
        // A shutdown cuts the drives of a dispatch that is not stopped.
        shutdown.cancel();
        assert!(tokens.cut.is_cancelled());
    }

    #[test]
    fn a_drive_is_admitted_and_counted_while_no_stop_holds() {
        let (switch, _) = switch(None);
        let tokens = switch.admit().unwrap();
        assert!(!tokens.halted());
        assert_eq!(switch.admit().map(|_| ()), Some(()));
        assert_eq!(switch.view().drives, 2);
        switch.drain();
        assert!(switch.admit().is_none());
        assert_eq!(switch.view().drives, 2);
        assert!(tokens.halted());
    }

    #[tokio::test]
    async fn a_change_wakes_the_daemon() {
        let (switch, _) = switch(None);
        // Nothing wakes it before a change.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), switch.changed())
                .await
                .is_err()
        );
        switch.drain();
        tokio::time::timeout(Duration::from_secs(5), switch.changed())
            .await
            .unwrap();
    }
}
