//! The stop of a repository that GitHub shows (13.7, item 2): an issue that
//! carries `factory:stop`, in force under SEC-1, which the daemon checks on
//! every tick.
//!
//! - **The check.** [`Stops::check`] lists the open issues of a repository
//!   that carry the label, and at the daemon's first check of it those of
//!   every state, so that a daemon that starts finds a stop whose issue
//!   someone else closed. Beside them it reads each issue whose stop was in
//!   force at the last check, whatever its state and labels now. Each issue
//!   is read as the decision of SEC-1 reads it (D-65), with the permission
//!   of each of its actors asked anew, and its stop is in force where that
//!   decision says so: by the last act on it of an authorised actor. A label
//!   that fails the check stops nothing, and is logged once.
//! - **What the check holds.** Where a stop is in force, or the check
//!   failed, the repository is held: no issue of it is claimed, no drive of
//!   a run of it starts, and its stage executions are cut through the
//!   tokens of [`Stops::admit`], each a child of the tokens that its drive
//!   was given. A stop cuts them at once, as `sf pause` does (AG-12). A
//!   check that failed drains them, so that no next stage starts, and its
//!   third failure in a row cuts them *(tunable)*. A check that fails while
//!   a stop is in force leaves the stop in force. Every other repository
//!   goes on, and the first check that finds no stop ends the hold.
//! - **The label again.** A stop in force on an issue that does not carry
//!   the label, since someone who is no authorised actor removed it, has the
//!   label applied again, once for each such removal: the list of the next
//!   check, and of a daemon that starts, then finds it.
//! - **Before a publish.** The driver checks once more right before a
//!   `publish` or a `ready` of a run (12.3, step 3, as for the merge), so
//!   that a stop applied since the last tick publishes nothing:
//!   [`Stops::confirm`]. That check can only add a stop. One that fails
//!   rests its run alone and counts no failure, and one that finds no stop
//!   lifts none; a check of a tick that began before a stop that it found
//!   is taken in by none, so that a read older than the stop lifts nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use factory_core::engine::{RunId, Stage};
use factory_core::human_inputs::{Standing, accounts, human_inputs};
use factory_core::labels::STOP;
use factory_core::readiness::Authority;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Priority, Scope};

use crate::run::run_id_text;
use crate::switch::Tokens;

/// The failed checks in a row after which the stage executions of a
/// repository are cut, 3 *(tunable)* (13.7).
pub const FAILURES: u32 = 3;

/// What stops a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// The stops of these issues are in force.
    InForce(Vec<u64>),
    /// The check failed this many times in a row, the last with this error.
    Unchecked { failures: u32, error: String },
    /// The daemon has not read the id of the repository, so that it cannot
    /// tell which stop its runs fall under. [`Stops`] never says it: the
    /// daemon does, of a run whose repository it does not know.
    Unknown,
}

impl Stopped {
    /// What stops the repository, as a line of the log says it.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::InForce(numbers) => {
                format!("the stop of {} holds its repository", issues("", numbers))
            }
            Self::Unchecked { failures, .. } => {
                format!("the stop of its repository cannot be checked, {failures} time(s) in a row")
            }
            Self::Unknown => {
                "the id of its repository is not read yet, so its stop cannot be checked".to_owned()
            }
        }
    }
}

/// What cut the drive of a run: the stop of its repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// A stop in force.
    Stop,
    /// A check that failed.
    Unchecked,
}

/// What the checks of one repository keep.
#[derive(Debug, Default)]
struct Kept {
    /// The issues whose stop is in force, by the last check that succeeded.
    stopped: BTreeSet<u64>,
    /// The failed checks since the last that succeeded, and the last error.
    failures: u32,
    error: String,
    /// Whether a check listed the issues of every state.
    listed_every_state: bool,
    /// The line last logged of each issue whose label fails the check.
    failing: BTreeMap<u64, String>,
    /// Counts the stops that a check right before a publish found: a check
    /// of a tick that began before one of them is taken in by none.
    found_before: u64,
}

impl Kept {
    fn stop(&self) -> Option<Stopped> {
        if !self.stopped.is_empty() {
            return Some(Stopped::InForce(self.stopped.iter().copied().collect()));
        }
        (self.failures > 0).then(|| Stopped::Unchecked {
            failures: self.failures,
            error: self.error.clone(),
        })
    }
}

/// A drive under way, with its repository and the tokens that a stop cuts.
#[derive(Debug)]
struct Drive {
    repository: Repository,
    tokens: Tokens,
    by: Option<Cause>,
}

#[derive(Debug, Default)]
struct Inner {
    repositories: HashMap<Repository, Kept>,
    drives: HashMap<RunId, Drive>,
    /// The id of the App's bot account, which the decision of SEC-1 takes.
    bot: Option<u64>,
}

impl Inner {
    /// Cuts each drive of `repository` for `cause`: drains it, and
    /// interrupts it where `interrupt`.
    fn cut(&mut self, repository: &Repository, cause: Cause, interrupt: bool) {
        for drive in self
            .drives
            .values_mut()
            .filter(|drive| drive.repository == *repository)
        {
            drive.tokens.drain.cancel();
            if interrupt {
                drive.tokens.cut.cancel();
            }
            drive.by.get_or_insert(cause);
        }
    }
}

/// What a check takes from what it kept, before it reads.
struct Begun {
    every_state: bool,
    tracked: BTreeSet<u64>,
    found_before: u64,
}

/// An issue whose stop is in force.
struct InForce {
    number: u64,
    /// Whether it carries the label.
    carries: bool,
}

/// An issue whose label fails the check.
struct Failing {
    number: u64,
    /// The login of the actor of its `labeled` event, where GitHub names one.
    actor: Option<String>,
}

/// What a check read.
struct Checked {
    every_state: bool,
    in_force: Vec<InForce>,
    failing: Vec<Failing>,
}

/// The stops of the daemon's repositories, as the module says.
pub struct Stops<'a> {
    inner: Mutex<Inner>,
    log: &'a dyn Fn(&str),
}

impl<'a> Stops<'a> {
    /// The stops of a daemon that logs with `log`, of which none is known
    /// before the first check.
    #[must_use]
    pub fn new(log: &'a dyn Fn(&str)) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            log,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What stops `repository`, by its last check, or `None`.
    #[must_use]
    pub fn stop_of(&self, repository: &Repository) -> Option<Stopped> {
        self.lock()
            .repositories
            .get(repository)
            .and_then(Kept::stop)
    }

    /// The check of `repository` on a tick, as the module says: takes in
    /// what it found, applies a label again where it is to be, and logs each
    /// change.
    pub async fn check(&self, app: &App, repository: &Repository) {
        let begun = self.begin(repository, true);
        let checked = self.read(app, repository, &begun).await;
        let again = self.take(repository, begun.found_before, checked);
        for number in again {
            let scope = Scope {
                run: None,
                priority: Priority::Transition,
            };
            match app.add_labels(scope, repository, number, &[STOP]).await {
                Ok(()) => (self.log)(&format!(
                    "sf daemon: {repository}#{number} keeps its stop, whose label someone who is \
                     no authorised actor removed, and the label is applied again (13.7, SEC-1)"
                )),
                Err(error) => (self.log)(&format!(
                    "sf daemon: {repository}#{number} keeps its stop, whose label someone who is \
                     no authorised actor removed, and the label cannot be applied again: {error} \
                     (13.7)"
                )),
            }
        }
    }

    /// The check of `repository` right before a publish of the run `run`
    /// (12.3, step 3): whether the run is to rest at its stage. It can only
    /// add a stop: one that it finds is in force at once, and each drive of
    /// the repository is cut. A check of it that fails rests this run alone
    /// and counts no failure, and one that finds no stop lifts none: the
    /// check of the tick decides both.
    pub async fn confirm(&self, app: &App, repository: &Repository, run: RunId) -> bool {
        let begun = self.begin(repository, false);
        let checked = self.read(app, repository, &begun).await;
        self.take_before_publish(repository, run, checked)
    }

    /// Takes in what the check of `repository` right before a publish of
    /// the run `run` came to, as [`Stops::confirm`] says: whether the run
    /// rests at its stage.
    fn take_before_publish(
        &self,
        repository: &Repository,
        run: RunId,
        checked: Result<Checked, String>,
    ) -> bool {
        let mut lines = Vec::new();
        let rests = {
            let mut inner = self.lock();
            match checked {
                Err(error) => {
                    if let Some(drive) = inner.drives.get_mut(&run) {
                        drive.by.get_or_insert(Cause::Unchecked);
                    }
                    lines.push(format!(
                        "sf daemon: the stop of {repository} cannot be checked right before the \
                         publish of run {}: {error}. The run rests at its stage, and the check of \
                         the next tick decides (13.7)",
                        run_id_text(run),
                    ));
                    true
                }
                Ok(checked) => {
                    let kept = inner.repositories.entry(repository.clone()).or_default();
                    let found: BTreeSet<u64> =
                        checked.in_force.iter().map(|issue| issue.number).collect();
                    if !found.is_subset(&kept.stopped) {
                        let before = kept.stop();
                        kept.stopped.extend(found);
                        kept.found_before += 1;
                        lines.extend(change_line(
                            repository,
                            before.as_ref(),
                            kept.stop().as_ref(),
                        ));
                        inner.cut(repository, Cause::Stop, true);
                    }
                    inner
                        .repositories
                        .get(repository)
                        .and_then(Kept::stop)
                        .is_some()
                }
            }
        };
        for line in lines {
            (self.log)(&line);
        }
        rests
    }

    /// What a check of `repository` takes from what it kept: on a tick, the
    /// issues of every state where none listed them yet.
    fn begin(&self, repository: &Repository, tick: bool) -> Begun {
        let inner = self.lock();
        let kept = inner.repositories.get(repository);
        Begun {
            every_state: tick && kept.is_none_or(|kept| !kept.listed_every_state),
            tracked: kept.map(|kept| kept.stopped.clone()).unwrap_or_default(),
            found_before: kept.map_or(0, |kept| kept.found_before),
        }
    }

    /// The read of one check of `repository`.
    async fn read(
        &self,
        app: &App,
        repository: &Repository,
        begun: &Begun,
    ) -> Result<Checked, String> {
        let bot = self.lock().bot;
        let bot = match bot {
            Some(bot) => bot,
            None => {
                let bot = app
                    .bot_id(repository)
                    .await
                    .map_err(|error| format!("the App's bot account cannot be read: {error}"))?;
                self.lock().bot = Some(bot);
                bot
            }
        };
        let listing = app
            .labelled_issues(repository, STOP, begun.every_state)
            .await
            .map_err(|error| format!("the issues that carry `{STOP}` cannot be listed: {error}"))?;
        let numbers: BTreeSet<u64> = listing
            .issues
            .iter()
            .map(|issue| issue.number)
            .chain(begun.tracked.iter().copied())
            .collect();
        let mut checked = Checked {
            every_state: begun.every_state,
            in_force: Vec::new(),
            failing: Vec::new(),
        };
        for number in numbers {
            let issue = app
                .read_inputs(repository, number)
                .await
                .map_err(|error| format!("issue #{number} cannot be read: {error}"))?;
            let mut authority = Authority::default();
            app.read_authority(repository, accounts(&issue), &mut authority)
                .await
                .map_err(|error| {
                    format!(
                        "the permissions of the actors of issue #{number} cannot be read: {error}"
                    )
                })?;
            match human_inputs(&issue, &authority, bot).stop {
                Standing::InForce(_) => checked.in_force.push(InForce {
                    number,
                    carries: issue.carries(STOP),
                }),
                Standing::Fails { actor } => checked.failing.push(Failing {
                    number,
                    actor: actor.map(|actor| actor.login.clone()),
                }),
                Standing::Absent => {}
            }
        }
        Ok(checked)
    }

    /// Takes in what the check of a tick of `repository` came to, which
    /// began where the checks before a publish had found `found_before`
    /// stops; cuts the drives that its stop cuts, and logs each change. The
    /// issues whose label is to be applied again. A check that began before
    /// a stop that a check before a publish found is taken in by none, since
    /// it may not have seen that stop: the next tick checks again.
    fn take(
        &self,
        repository: &Repository,
        found_before: u64,
        checked: Result<Checked, String>,
    ) -> Vec<u64> {
        let mut lines = Vec::new();
        let mut again = Vec::new();
        {
            let mut inner = self.lock();
            let kept = inner.repositories.entry(repository.clone()).or_default();
            if kept.found_before != found_before {
                return again;
            }
            let before = kept.stop();
            match checked {
                Ok(checked) => {
                    if checked.every_state {
                        kept.listed_every_state = true;
                    }
                    kept.stopped = checked.in_force.iter().map(|issue| issue.number).collect();
                    kept.failures = 0;
                    again = checked
                        .in_force
                        .iter()
                        .filter(|issue| !issue.carries)
                        .map(|issue| issue.number)
                        .collect();
                    let failing: BTreeMap<u64, String> = checked
                        .failing
                        .into_iter()
                        .map(|issue| {
                            let line = failing_line(repository, issue.number, issue.actor);
                            (issue.number, line)
                        })
                        .collect();
                    for (number, line) in &failing {
                        if kept.failing.get(number) != Some(line) {
                            lines.push(line.clone());
                        }
                    }
                    kept.failing = failing;
                }
                Err(error) => {
                    kept.failures += 1;
                    kept.error = error;
                }
            }
            let after = kept.stop();
            lines.extend(change_line(repository, before.as_ref(), after.as_ref()));
            match &after {
                Some(Stopped::InForce(_)) => inner.cut(repository, Cause::Stop, true),
                Some(Stopped::Unchecked { failures, .. }) => {
                    inner.cut(repository, Cause::Unchecked, *failures >= FAILURES);
                }
                Some(Stopped::Unknown) | None => {}
            }
        }
        for line in lines {
            (self.log)(&line);
        }
        again
    }

    /// The tokens of a drive of the run `run` of `repository` about to start
    /// with `tokens`: the same, each a child, so that a stop of the
    /// repository cuts the drives of it alone. `None` where a stop of the
    /// repository stands, and no drive of it starts.
    #[must_use]
    pub fn admit(&self, run: RunId, repository: &Repository, tokens: &Tokens) -> Option<Tokens> {
        let mut inner = self.lock();
        if inner
            .repositories
            .get(repository)
            .and_then(Kept::stop)
            .is_some()
        {
            return None;
        }
        let own = Tokens {
            cut: tokens.cut.child_token(),
            drain: tokens.drain.child_token(),
        };
        inner.drives.insert(
            run,
            Drive {
                repository: repository.clone(),
                tokens: own.clone(),
                by: None,
            },
        );
        Some(own)
    }

    /// What cut the drive of the run `run`, where a stop did.
    #[must_use]
    pub fn cut_by(&self, run: RunId) -> Option<Cause> {
        self.lock().drives.get(&run).and_then(|drive| drive.by)
    }

    /// Forgets the drive of the run `run`, which has landed.
    pub fn landed(&self, run: RunId) {
        self.lock().drives.remove(&run);
    }
}

/// Whether the read of a run at `stage` would write to GitHub: it completes
/// the claim of a run that stands at `claim` (ORCH-8), and delivers first
/// what the outbox holds for the run (8.4). `pending` says whether the
/// outbox holds a write, or is `None` where the store cannot say, which
/// counts as one.
#[must_use]
pub fn read_writes(stage: Stage, pending: Option<bool>) -> bool {
    stage == Stage::Claim || pending.unwrap_or(true)
}

/// The line that says that the stop of its repository, for `cause`, cut the
/// drive of run `run` of the issue `target` at the stage `stage`: it
/// interrupted the stage where `cut`, and stopped the drive at its
/// checkpoint otherwise (13.7).
#[must_use]
pub fn interrupted_line(target: &str, run: RunId, stage: Stage, cause: Cause, cut: bool) -> String {
    let why = match cause {
        Cause::Stop => "the stop of its repository".to_owned(),
        Cause::Unchecked if cut => format!(
            "the check of the stop of its repository, which failed {FAILURES} times in a row,"
        ),
        Cause::Unchecked => "the check of the stop of its repository, which failed,".to_owned(),
    };
    let how = if cut {
        "interrupted it at the stage"
    } else {
        "stopped it at its checkpoint, at the start of the stage"
    };
    format!(
        "sf daemon: run {} of {target}: {why} {how} `{}`, which it keeps with no round and no \
         failure counted, and it goes on from there once the stop ends (13.7)",
        run_id_text(run),
        stage.name(),
    )
}

/// The issues `numbers`, each after `prefix`, as a line of the log names
/// them.
fn issues(prefix: &str, numbers: &[u64]) -> String {
    numbers
        .iter()
        .map(|number| format!("{prefix}#{number}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The line that says that the label of `repository`#`number` fails the
/// check of SEC-1, whose `labeled` event has `actor` where GitHub names one.
fn failing_line(repository: &Repository, number: u64, actor: Option<String>) -> String {
    let by = actor.map_or_else(
        || "an actor that GitHub does not name".to_owned(),
        |login| format!("`{login}`, who is no authorised actor"),
    );
    format!(
        "sf daemon: {repository}#{number} carries `{STOP}`, which fails the check of SEC-1: its \
         last change is by {by}, so it stops nothing, and nothing is written to it (13.7)"
    )
}

/// The line that says how the stop of `repository` changed from `before`
/// to `after`, or `None` where it says nothing new.
fn change_line(
    repository: &Repository,
    before: Option<&Stopped>,
    after: Option<&Stopped>,
) -> Option<String> {
    match (before, after) {
        (Some(Stopped::InForce(was)), Some(Stopped::InForce(now))) if was == now => None,
        (_, Some(Stopped::InForce(now))) => Some(format!(
            "sf daemon: the stop of {} is in force (13.7): every stage execution of {repository} \
             is interrupted through the stop sequence, no issue of it is claimed, no stage of it \
             starts, and nothing of it is published or merged, until an authorised actor removes \
             the label or closes the issue; every other repository goes on",
            issues(&repository.to_string(), now),
        )),
        (_, Some(Stopped::Unchecked { failures, error })) => {
            let interrupt = *failures == FAILURES;
            (*failures == 1 || interrupt).then(|| {
                let what = if interrupt {
                    "so every stage execution of it under way is interrupted through the stop \
                     sequence"
                        .to_owned()
                } else {
                    format!(
                        "and its stage executions under way are interrupted after {FAILURES} \
                         failed checks in a row"
                    )
                };
                format!(
                    "sf daemon: the stop of {repository} cannot be checked, {failures} time(s) in \
                     a row: {error}. No issue of it is claimed, no stage of it starts and nothing \
                     of it is published or merged until a check succeeds, {what} (13.7)"
                )
            })
        }
        (Some(Stopped::InForce(_)), None) => Some(format!(
            "sf daemon: no stop holds {repository} any more (13.7): an authorised actor lifted \
             it, and each run of it goes on from its stage"
        )),
        (Some(Stopped::Unchecked { .. }), None) => Some(format!(
            "sf daemon: the stop of {repository} is checked again, and none is in force: each \
             run of it goes on from its stage (13.7)"
        )),
        (_, Some(Stopped::Unknown)) | (Some(Stopped::Unknown) | None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const REPOSITORY: &str = "sapientpants/sf-scratch";
    const OTHER: &str = "sapientpants/sf-second";

    fn repository(name: &str) -> Repository {
        Repository::parse(name).unwrap()
    }

    fn found(in_force: &[(u64, bool)], failing: &[(u64, Option<&str>)]) -> Result<Checked, String> {
        Ok(Checked {
            every_state: true,
            in_force: in_force
                .iter()
                .map(|&(number, carries)| InForce { number, carries })
                .collect(),
            failing: failing
                .iter()
                .map(|(number, actor)| Failing {
                    number: *number,
                    actor: actor.map(str::to_owned),
                })
                .collect(),
        })
    }

    /// The check of a tick of `REPOSITORY`, begun and taken in at once.
    fn take(stops: &Stops<'_>, checked: Result<Checked, String>) -> Vec<u64> {
        let here = repository(REPOSITORY);
        let begun = stops.begin(&here, true);
        stops.take(&here, begun.found_before, checked)
    }

    fn failed() -> Result<Checked, String> {
        Err("the list failed".to_owned())
    }

    fn admitted(stops: &Stops<'_>, run: u128, name: &str) -> Tokens {
        stops
            .admit(RunId(run), &repository(name), &Tokens::default())
            .unwrap()
    }

    /// 13.7: a stop in force cuts every drive of its repository at once, and
    /// those of another not; no drive of it starts until a check finds none,
    /// which is logged, as the start of the stop is.
    #[test]
    fn a_stop_cuts_the_drives_of_its_repository_alone_until_it_is_lifted() {
        let lines = RefCell::new(Vec::<String>::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());
        let stops = Stops::new(&log);
        assert_eq!(take(&stops, found(&[], &[])), Vec::<u64>::new());
        let here = admitted(&stops, 1, REPOSITORY);
        let there = admitted(&stops, 2, OTHER);
        assert!(lines.borrow().is_empty());

        take(&stops, found(&[(7, true)], &[]));
        assert!(here.cut.is_cancelled() && here.drain.is_cancelled());
        assert!(!there.halted());
        assert_eq!(stops.cut_by(RunId(1)), Some(Cause::Stop));
        assert_eq!(stops.cut_by(RunId(2)), None);
        assert_eq!(
            stops.stop_of(&repository(REPOSITORY)),
            Some(Stopped::InForce(vec![7]))
        );
        assert_eq!(stops.stop_of(&repository(OTHER)), None);
        assert!(
            stops
                .admit(RunId(3), &repository(REPOSITORY), &Tokens::default())
                .is_none()
        );
        // The same stop again says nothing new.
        take(&stops, found(&[(7, true)], &[]));
        let taken = lines.take();
        assert_eq!(taken.len(), 1, "{taken:#?}");
        // A second stop beside it is said, with both.
        take(&stops, found(&[(7, true), (8, true)], &[]));
        let both = lines.take();
        assert_eq!(both.len(), 1, "{both:#?}");
        assert!(
            both[0].starts_with(&format!(
                "sf daemon: the stop of {REPOSITORY}#7, {REPOSITORY}#8 is in force (13.7)"
            )),
            "{both:#?}"
        );
        take(&stops, found(&[(7, true)], &[]));
        lines.take();
        assert!(
            taken[0].starts_with(&format!(
                "sf daemon: the stop of {REPOSITORY}#7 is in force (13.7)"
            )),
            "{taken:#?}"
        );

        take(&stops, found(&[], &[]));
        assert_eq!(stops.stop_of(&repository(REPOSITORY)), None);
        assert_eq!(
            lines.take(),
            [format!(
                "sf daemon: no stop holds {REPOSITORY} any more (13.7): an authorised actor \
                 lifted it, and each run of it goes on from its stage"
            )]
        );
        let again = admitted(&stops, 3, REPOSITORY);
        assert!(!again.halted());
        stops.landed(RunId(1));
        assert_eq!(stops.cut_by(RunId(1)), None);
    }

    /// 13.7: a check that fails drains the drives of its repository, so that
    /// no next stage starts, and the third in a row interrupts them; each is
    /// logged at the first failure and at the third, and a check that
    /// succeeds ends the hold.
    #[test]
    fn a_failed_check_drains_and_the_third_in_a_row_interrupts() {
        let lines = RefCell::new(Vec::<String>::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());
        let stops = Stops::new(&log);
        let drive = admitted(&stops, 1, REPOSITORY);
        take(&stops, failed());
        assert!(drive.drain.is_cancelled() && !drive.cut.is_cancelled());
        assert_eq!(stops.cut_by(RunId(1)), Some(Cause::Unchecked));
        take(&stops, failed());
        assert!(!drive.cut.is_cancelled());
        take(&stops, failed());
        assert!(drive.cut.is_cancelled());
        assert_eq!(
            stops.stop_of(&repository(REPOSITORY)),
            Some(Stopped::Unchecked {
                failures: 3,
                error: "the list failed".to_owned()
            })
        );
        take(&stops, failed());
        let taken = lines.take();
        assert_eq!(taken.len(), 2, "{taken:#?}");
        assert!(taken[0].contains("cannot be checked, 1 time(s) in a row: the list failed"));
        assert!(taken[1].contains("cannot be checked, 3 time(s) in a row"));
        assert!(taken[1].contains("so every stage execution of it under way is interrupted"));

        take(&stops, found(&[], &[]));
        assert_eq!(stops.stop_of(&repository(REPOSITORY)), None);
        assert_eq!(
            lines.take(),
            [format!(
                "sf daemon: the stop of {REPOSITORY} is checked again, and none is in force: \
                 each run of it goes on from its stage (13.7)"
            )]
        );
    }

    /// 13.7: a check that fails while a stop is in force leaves the stop in
    /// force, and the next that succeeds decides.
    #[test]
    fn a_failed_check_leaves_a_stop_in_force() {
        let log = |_: &str| {};
        let stops = Stops::new(&log);
        take(&stops, found(&[(7, true)], &[]));
        for _ in 0..FAILURES {
            take(&stops, failed());
        }
        assert_eq!(
            stops.stop_of(&repository(REPOSITORY)),
            Some(Stopped::InForce(vec![7]))
        );
        take(&stops, found(&[], &[]));
        assert_eq!(stops.stop_of(&repository(REPOSITORY)), None);
    }

    /// SEC-1, 13.7: a label that fails the check stops nothing and is logged
    /// once for as long as it reads the same; a stop in force whose label is
    /// gone is named to be applied again.
    #[test]
    fn a_failing_label_is_logged_once_and_a_removed_one_applied_again() {
        let lines = RefCell::new(Vec::<String>::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());
        let stops = Stops::new(&log);
        for _ in 0..2 {
            assert!(take(&stops, found(&[], &[(4, Some("octocat")), (5, None)])).is_empty());
        }
        assert_eq!(stops.stop_of(&repository(REPOSITORY)), None);
        assert_eq!(
            lines.take(),
            [
                format!(
                    "sf daemon: {REPOSITORY}#4 carries `factory:stop`, which fails the check of \
                     SEC-1: its last change is by `octocat`, who is no authorised actor, so it \
                     stops nothing, and nothing is written to it (13.7)"
                ),
                format!(
                    "sf daemon: {REPOSITORY}#5 carries `factory:stop`, which fails the check of \
                     SEC-1: its last change is by an actor that GitHub does not name, so it stops \
                     nothing, and nothing is written to it (13.7)"
                ),
            ]
        );
        assert_eq!(take(&stops, found(&[(4, true), (6, false)], &[])), [6]);
        assert_eq!(
            stops.stop_of(&repository(REPOSITORY)),
            Some(Stopped::InForce(vec![4, 6]))
        );
    }

    /// 12.3, step 3, 13.7: the check right before a publish adds a stop that
    /// it finds, which cuts each drive of the repository; a check of a tick
    /// that began before it lifts nothing, and one that fails before a
    /// publish rests its run alone and counts no failure.
    #[test]
    fn the_check_before_a_publish_only_adds_a_stop() {
        let log = |_: &str| {};
        let stops = Stops::new(&log);
        let here = repository(REPOSITORY);
        take(&stops, found(&[], &[]));
        let publishing = admitted(&stops, 1, REPOSITORY);
        let other = admitted(&stops, 2, REPOSITORY);

        assert!(stops.take_before_publish(&here, RunId(1), failed()));
        assert_eq!(stops.stop_of(&here), None);
        assert_eq!(stops.cut_by(RunId(1)), Some(Cause::Unchecked));
        assert!(!other.halted());
        assert!(!stops.take_before_publish(&here, RunId(1), found(&[], &[])));

        // A check of a tick begins, and finds no stop, but one before a
        // publish finds one first.
        let begun = stops.begin(&here, true);
        assert!(stops.take_before_publish(&here, RunId(1), found(&[(7, true)], &[])));
        assert!(publishing.cut.is_cancelled() && other.cut.is_cancelled());
        assert_eq!(stops.cut_by(RunId(2)), Some(Cause::Stop));
        assert!(
            stops
                .take(&here, begun.found_before, found(&[], &[]))
                .is_empty()
        );
        assert_eq!(stops.stop_of(&here), Some(Stopped::InForce(vec![7])));
        // The next check of a tick decides.
        take(&stops, found(&[], &[]));
        assert_eq!(stops.stop_of(&here), None);
    }

    /// 13.7, 8.4, ORCH-8: the read of a run writes where the run stands at
    /// `claim`, where its outbox holds a write, and where the store cannot
    /// say; that of any other run writes nothing of its own.
    #[test]
    fn a_read_writes_for_a_claim_or_a_write_of_the_outbox() {
        assert!(read_writes(Stage::Claim, Some(false)));
        assert!(read_writes(Stage::Implement, Some(true)));
        assert!(read_writes(Stage::Implement, None));
        assert!(!read_writes(Stage::Implement, Some(false)));
    }

    /// 13.7: the line of a drive that a stop cut says what cut it, a stop
    /// or a check that failed, and whether it interrupted the stage or
    /// stopped the drive at its checkpoint.
    #[test]
    fn the_line_of_a_cut_drive_says_what_cut_it_and_how() {
        let line = |cause, cut| interrupted_line("o/r#1", RunId(1), Stage::Implement, cause, cut);
        let run = run_id_text(RunId(1));
        let kept = "`implement`, which it keeps with no round and no failure counted, and it \
                    goes on from there once the stop ends (13.7)";
        assert_eq!(
            line(Cause::Stop, true),
            format!(
                "sf daemon: run {run} of o/r#1: the stop of its repository interrupted it at the \
                 stage {kept}"
            )
        );
        assert_eq!(
            line(Cause::Unchecked, true),
            format!(
                "sf daemon: run {run} of o/r#1: the check of the stop of its repository, which \
                 failed 3 times in a row, interrupted it at the stage {kept}"
            )
        );
        assert_eq!(
            line(Cause::Unchecked, false),
            format!(
                "sf daemon: run {run} of o/r#1: the check of the stop of its repository, which \
                 failed, stopped it at its checkpoint, at the start of the stage {kept}"
            )
        );
    }
}
