//! What `sf cancel` and `sf retry` ask of the daemon through the control API
//! (CLI-4, CLI-2), until the daemon takes it.
//!
//! - **The requests.** The API hands each request to the daemon here and
//!   wakes it; the daemon takes them on its next turn, in the order in which
//!   they came, and makes each as CLI-4 says. The API writes nothing: the
//!   run's state is the daemon's alone (ORCH-2).
//! - **The cut of one run.** Each drive takes, besides the tokens of the kill
//!   switch (13.7), a cut of its own, a child of the switch's. A request for
//!   a run whose drive is under way cancels that cut at once: the stage
//!   execution under way is interrupted through the stop sequence, as a
//!   pause interrupts it (AG-12), and every other drive goes on. A drive
//!   that starts while a request for its run waits to be taken is cut at
//!   its start. The daemon then makes the request once the drive has
//!   landed.
//! - **What a run takes.** [`retry_refused`] says which active run takes no
//!   retry, for the API that answers the request and for the daemon that
//!   makes it, and [`turn`] when the daemon makes a request it took.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use factory_core::engine::{RunId, Stage};
use factory_store::RunRow;
use tokio_util::sync::CancellationToken;

use crate::switch::Tokens;

/// A request of the control API for one run (CLI-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// `sf cancel`: as a human applying `state:triage`.
    Cancel,
    /// `sf retry`: the recorded stage starts again, with its stall and
    /// poison counters cleared.
    Retry,
}

impl Ask {
    /// The name of the request, as its endpoint and its answer write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Retry => "retry",
        }
    }

    /// The command that sends it, as the operator types it.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Cancel => "sf cancel",
            Self::Retry => "sf retry",
        }
    }

    /// What the run is once the daemon has made it, as the command's error
    /// says it is not.
    #[must_use]
    pub const fn done(self) -> &'static str {
        match self {
            Self::Cancel => "cancelled",
            Self::Retry => "retried",
        }
    }

    /// Where the operator sees that the daemon made it.
    #[must_use]
    pub const fn shown(self) -> &'static str {
        match self {
            Self::Cancel => "`sf status` shows the run until it is cancelled",
            Self::Retry => "the run's journal shows the retry",
        }
    }
}

/// When the daemon makes a request it took (CLI-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// The run's drive is under way: it is cut, and the request waits for
    /// it to land.
    Landing,
    /// A cancel of a run at `claim` waits until the claim is complete, since
    /// step 4 of 8.2 takes every other state label off the issue,
    /// `state:triage` among them.
    Claiming,
    /// The request is made now.
    Now,
}

/// When the daemon makes `ask` of the run of `row`, whose drive is under
/// way where `flying`.
#[must_use]
pub fn turn(row: &RunRow, ask: Ask, flying: bool) -> Turn {
    if flying {
        Turn::Landing
    } else if ask == Ask::Cancel && row.stage == Stage::Claim {
        Turn::Claiming
    } else {
        Turn::Now
    }
}

/// Why the active run of `row` takes no retry, or `None` where it takes one
/// (CLI-4): a hit stopped it, which starts no stage again (SEC-13); it is in
/// `needs-human`, whose way on is the resume of 7.5.1; or it stands at
/// `claim` or in `human_review`, where no stage execution of it waits to
/// start again.
#[must_use]
pub fn retry_refused(row: &RunRow) -> Option<String> {
    if row.hit.is_some() {
        return Some(
            "a hit of the literal-token scan stopped it, and it starts no stage again; \
             `sf cancel` ends it (SEC-13)"
                .to_owned(),
        );
    }
    if row.engine.escalation.is_some() {
        return Some(
            "it is in `needs-human`, whose way on is the resume of 7.5.1: an answer, and \
             `state:ready` applied by an authorised actor"
                .to_owned(),
        );
    }
    match row.stage {
        Stage::Claim => {
            Some("it stands at `claim`, whose writes the daemon completes (8.2)".to_owned())
        }
        Stage::HumanReview => Some(
            "it waits in `human_review` for a review, and no stage execution of it waits to \
             start again (7.3)"
                .to_owned(),
        ),
        _ => None,
    }
}

/// The requests that the daemon has not taken yet, and the cut of each
/// drive under way, as the module says.
#[derive(Debug, Default)]
pub struct Asks {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    asked: Vec<(RunId, Ask)>,
    /// The cut of each drive under way, and the request that cut it.
    cuts: HashMap<RunId, (CancellationToken, Option<Ask>)>,
}

impl Asks {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands `ask` for the run `run` to the daemon, and cuts the drive of
    /// the run where one is under way.
    pub fn ask(&self, run: RunId, ask: Ask) {
        let mut inner = self.lock();
        inner.asked.push((run, ask));
        cut(&mut inner, run, ask);
    }

    /// The requests handed since the last take, in the order in which they
    /// came.
    #[must_use]
    pub fn take(&self) -> Vec<(RunId, Ask)> {
        std::mem::take(&mut self.lock().asked)
    }

    /// The tokens of a drive of the run `run` that starts with `tokens`, the
    /// switch's: the same, each a child, so that a request for the run cuts
    /// its drive alone. Where a request for the run waits to be taken, the
    /// drive is cut at its start.
    #[must_use]
    pub fn admit(&self, run: RunId, tokens: &Tokens) -> Tokens {
        let own = Tokens {
            cut: tokens.cut.child_token(),
            drain: tokens.drain.child_token(),
        };
        let mut inner = self.lock();
        inner.cuts.insert(run, (own.cut.clone(), None));
        let waiting: Vec<Ask> = inner
            .asked
            .iter()
            .filter(|(asked, _)| *asked == run)
            .map(|(_, ask)| *ask)
            .collect();
        for ask in waiting {
            cut(&mut inner, run, ask);
        }
        own
    }

    /// Cuts the drive of the run `run` for `ask`, where one is under way.
    pub fn cut(&self, run: RunId, ask: Ask) {
        cut(&mut self.lock(), run, ask);
    }

    /// The request that cut the drive of the run `run`, where one did.
    #[must_use]
    pub fn cut_by(&self, run: RunId) -> Option<Ask> {
        self.lock().cuts.get(&run).and_then(|(_, by)| *by)
    }

    /// Forgets the cut of the drive of the run `run`, which has landed.
    pub fn landed(&self, run: RunId) {
        self.lock().cuts.remove(&run);
    }
}

/// Cuts the drive of the run `run` in `inner` for `ask`, where one is under
/// way. A cancel stays the cause where a retry follows it.
fn cut(inner: &mut Inner, run: RunId, ask: Ask) {
    if let Some((token, by)) = inner.cuts.get_mut(&run) {
        token.cancel();
        if *by != Some(Ask::Cancel) {
            *by = Some(ask);
        }
    }
}

#[cfg(test)]
mod tests {
    use factory_core::engine::RunId;

    use super::{Ask, Asks};
    use crate::switch::Tokens;

    /// CLI-4: a request handed before the drive of its run starts, and not
    /// yet taken, cuts the drive at its start; a drive of another run goes
    /// on.
    #[test]
    fn a_drive_that_starts_after_a_request_is_cut_at_its_start() {
        let asks = Asks::default();
        asks.ask(RunId(1), Ask::Retry);
        let one = asks.admit(RunId(1), &Tokens::default());
        let two = asks.admit(RunId(2), &Tokens::default());
        assert!(one.cut.is_cancelled());
        assert!(!two.cut.is_cancelled());
        assert_eq!(asks.cut_by(RunId(1)), Some(Ask::Retry));
        // A cancel takes the place of the retry, and a retry not of it.
        asks.ask(RunId(1), Ask::Cancel);
        asks.ask(RunId(1), Ask::Retry);
        assert_eq!(asks.cut_by(RunId(1)), Some(Ask::Cancel));
        asks.landed(RunId(1));
        assert_eq!(asks.cut_by(RunId(1)), None);
    }

    /// CLI-4: the daemon cuts a drive that started after the request was
    /// taken, and that drive alone.
    #[test]
    fn a_cut_reaches_the_drive_of_its_run_alone() {
        let asks = Asks::default();
        let one = asks.admit(RunId(1), &Tokens::default());
        let two = asks.admit(RunId(2), &Tokens::default());
        asks.cut(RunId(1), Ask::Retry);
        assert!(one.cut.is_cancelled() && !one.drain.is_cancelled());
        assert!(!two.cut.is_cancelled());
        assert_eq!(asks.cut_by(RunId(1)), Some(Ask::Retry));
        assert_eq!(asks.cut_by(RunId(2)), None);
        // A run with no drive under way has nothing to cut.
        asks.cut(RunId(3), Ask::Cancel);
        assert_eq!(asks.cut_by(RunId(3)), None);
    }
}
