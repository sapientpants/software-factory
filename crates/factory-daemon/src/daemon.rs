//! `sf daemon` (CLI-3, 8.3, 8.4), as far as this build has made it: the
//! start of 8.4, the reconcile of 7.7 on every tick, with the actions that
//! ORCH-9 gives each row, and then the dispatch of one run at a time.
//!
//! - **The start** (8.4, steps 1 and 2). Before anything else the value of
//!   the subscription token is read, and a value that is too short ends the
//!   command (SEC-13), as it ends `sf run`. The store lock is taken: a
//!   `sf run` or a second `sf daemon` on the same store is refused while
//!   the daemon runs, and the daemon is refused while either holds it
//!   (CLI-3). Every activity that the store records as live, of whichever
//!   run, is then reaped as [`reap`] says (AG-18), and each is logged. One
//!   that cannot be reaped ends the daemon, since no stage may start until
//!   the sweep is empty. A run whose row is of a version that the build
//!   does not know is logged and not driven (18.1).
//! - **The recovery** (8.4, step 3). Every non-terminal run that the store
//!   holds when the daemon starts is compared with GitHub before anything
//!   is dispatched: the first tick reads each as the reconcile below reads
//!   a run, whatever the poll listed, which first delivers what the outbox
//!   holds pending for it (ORCH-3) and then answers the rows of 7.7 that it
//!   finds, so that GitHub wins (INV-8). A run at the stage `claim` has its
//!   claim completed first, where the daemon dispatches, since the labels
//!   of its issue may be in the middle of step 4 of 8.2; it is then read as
//!   the others are. A run whose read or completion fails stays to be
//!   recovered, and the next tick tries it again: until none is left, the
//!   daemon claims no issue and drives no run, and it says so once. A run
//!   that is recovered goes on at the start of its recorded stage when the
//!   dispatch drives it, and the keys of 8.5 replay what its row journalled
//!   (ORCH-8): the activity that the kill cut off was abandoned in step 2,
//!   and its stage starts as a new stage execution, with a new export for
//!   a verify (WS-14). The run directory is compared there: the stage
//!   creates what of it is missing, and finds the workspace as the last
//!   session left it (INV-11).
//! - **The level** (SEC-7). The daemon dispatches only at `hardened`, or at
//!   `none` with the fake agent, which only a test sets. At a level below
//!   `hardened`, or where the backend cannot provide the level, it says so
//!   once at its start, claims no issue and starts no stage execution; the
//!   reconcile goes on.
//! - **The intake** (GH-18, GH-19). At once and then every [`INTERVAL`],
//!   each repository of `[[repository]]` (16.4) is polled for the issues
//!   that changed since its watermark, or resynced where one is due, as
//!   its module `intake` says: only what they list is read again.
//! - **The reconcile** (8.3, its first step). On each tick each non-terminal
//!   run of the store is read as ORCH-9 says where its issue is one that
//!   the poll listed, where its row holds a pull request, which is polled
//!   on every tick (GH-18), where its last read failed, and on a tick that
//!   resynced, and the rows of 7.7 that the read finds are answered in
//!   the order of that table, as the driver's read answers them for
//!   `sf run`: a merged pull request finishes the run with the writes of
//!   step 4 of 12.3, a closed issue or `state:triage` cancels it, and
//!   `state:ready` on it is removed. A run that a row stops keeps its stage
//!   and is logged, and its report goes into its status comment as the last
//!   error, once: a tick that finds the same stop again writes nothing and
//!   logs nothing (GH-16). A read that fails leaves the run as it was and
//!   writes nothing, and the next tick reads it again (ORCH-9). A run at the
//!   stage `claim` is not read, but by the recovery: the dispatch completes
//!   its claim.
//! - **The dispatch** (8.3, its last steps, 5.3, 7.3). After the reconcile,
//!   once the recovery is done for every run, where a non-terminal run of
//!   the store holds a slot (7.3), that run is
//!   driven, and no issue is claimed: the limits above one run are M2's (8.3, 22).
//!   A run that ORCH-10 returned to `implement` or that ORCH-11 stopped
//!   keeps its slot and is not driven: it stays there, and is logged once,
//!   until a person takes it on with `sf run`. A run that the reconcile
//!   found on hold or in `needs-human` releases its slot (7.3). Where no
//!   run holds a slot, the issues of the intake that the dispatch may claim,
//!   open and carrying `state:ready`, are sorted as 5.3 orders dispatch and
//!   claimed as 8.2 says, in that order, until one claim is complete. An
//!   issue that step 1 of the claim refuses leaves no run row and nothing on
//!   GitHub, and the next issue is tried in the same tick; the refusal is
//!   logged, once for as long as it reads the same. An issue whose claim
//!   ended either way is not claimed again until the poll lists it again or
//!   a resync finds it. A claim that fails ends the dispatch of the tick,
//!   and the next tick tries it again.
//! - **The drive.** The run is driven by the driver of `sf run` as 8.8 has
//!   it, a stage that leaves the run at the next followed by it in the same
//!   tick, as far as `human_review`, a return or a stop, each logged as
//!   `sf run` reports it. The advisory database is fetched first (VAL-1a).
//!   The `ci` wait is made in the tick, as `sf run` makes it (ORCH-12), and
//!   no other run is read until it ends. It ends at the deadline on the row,
//!   which its first poll arms (8.2, ORCH-3): a daemon that starts during
//!   the wait does not wait once more, as `sf run` does. A drive that fails
//!   leaves the run at its stage, which the next tick starts over (ORCH-8).
//! - **The backoff** (8.6). A drive that a Transient failure ended, after
//!   the gateway's own attempts (GH-14), arms the backoff of the run, as its
//!   module `backoff` says: the run is not driven again before its time,
//!   with no round and no failure counted, and holds its slot meanwhile. At
//!   its start the daemon logs each deadline that the store holds, a
//!   backoff and the end of a `ci` wait, which it arms again from there.
//! - **The shutdown** (19.3). SIGINT and SIGTERM cancel
//!   [`Inputs::shutdown`]. No activity is live during the reconcile or the
//!   claim, so either is dropped as a kill would end it, and the next start
//!   reads again (ORCH-7). A live activity is stopped by the stop sequence
//!   (AG-12) and recorded as ended, as in `sf run`, and the run keeps its
//!   stage. The store, and with it the lock, is released before [`daemon`]
//!   returns.

mod backoff;
mod intake;

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_agent::session::Token;
use factory_core::config::OperatorConfig;
use factory_core::ecosystem::HostTriple;
use factory_core::engine::{Clock, IdGen, Rest, RunId, Stage};
use factory_core::literal_scan::Scan;
use factory_github::app::App;
use factory_github::timer::{SystemTimer, Timer};
use factory_sandbox::{Level, Sandbox};
use factory_store::{RunRow, SqliteStore, Store as _};
use tokio_util::sync::CancellationToken;

use crate::advisory;
use crate::run::driver::{Advanced, Driver, Going, Parts};
use crate::run::implement::{self, Agent, Sessions};
use crate::run::{self, Found, Outcome, Settled, SystemClock, Uuid7, reap, run_id_text};
use crate::sandbox_exec;

/// The interval of the tick: that of the poll of GH-18, 30 s *(tunable)*.
pub const INTERVAL: Duration = Duration::from_secs(30);

pub use intake::{RESYNC, SETBACK};

/// What `sf daemon` is given besides the configuration, so that a test
/// gives `fake-github`, a fake timer, its own clock, a short interval and a
/// log that it reads.
pub struct Inputs<'a> {
    /// The REST API.
    pub api: &'a str,
    /// The clocks and the waits of the gateway.
    pub timer: Arc<dyn Timer>,
    /// The time of the events that the daemon commits.
    pub clock: &'a dyn Clock,
    /// The triple of this host (4.4).
    pub triple: Option<HostTriple>,
    /// The ids of the runs that the daemon claims.
    pub ids: &'a mut dyn IdGen,
    /// The backend that reaps a live activity (8.4, step 2).
    pub sandbox: Result<&'a dyn Sandbox, &'a str>,
    /// What a stage execution runs with. Without it the daemon dispatches
    /// nothing, as below `hardened` (SEC-7).
    pub sessions: Option<Sessions<'a>>,
    /// The time from the end of one tick to the start of the next.
    pub interval: Duration,
    /// Cancelled when SIGINT or SIGTERM reaches `sf daemon` (19.3).
    pub shutdown: CancellationToken,
    /// Where each line of the log goes.
    pub log: &'a dyn Fn(&str),
}

/// How `sf daemon` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// SIGINT or SIGTERM arrived, and the daemon shut down (19.3).
    ShutDown,
    /// It did not start, or could not go on, for this reason.
    Refused(String),
}

impl Ended {
    /// The status to exit with: 0 for a shutdown, a failure otherwise.
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::ShutDown => ExitCode::SUCCESS,
            Self::Refused(_) => ExitCode::FAILURE,
        }
    }
}

/// `sf daemon` with `config`, as the module says, until `inputs.shutdown`
/// is cancelled or it cannot go on.
pub async fn daemon(config: &OperatorConfig, inputs: Inputs<'_>) -> Ended {
    let Inputs {
        api,
        timer,
        clock,
        triple,
        ids,
        sandbox,
        sessions,
        interval,
        shutdown,
        log,
    } = inputs;
    // SEC-13: before anything else, the lock among it.
    let token = match &config.credentials.subscription_token_file {
        None => None,
        Some(file) => match Token::read(file.as_path()) {
            Ok(token) => Some(token),
            Err(error) => return Ended::Refused(error.to_string()),
        },
    };
    let Some(github) = &config.github else {
        return Ended::Refused(
            "the operator configuration names no `[github]`, and `sf daemon` needs GitHub (16.4)"
                .to_owned(),
        );
    };
    let data_dir = config.data_dir.as_path();
    if let Err(error) = std::fs::create_dir_all(data_dir) {
        return Ended::Refused(format!(
            "cannot create the data directory {}: {error}",
            data_dir.display()
        ));
    }
    // 8.4, step 1.
    let store = match SqliteStore::open(data_dir) {
        Ok(store) => store,
        Err(error) => return Ended::Refused(error.to_string()),
    };
    // 8.4, step 2: whatever a shutdown says, since a live row is the one
    // record of a worker.
    match reap::reap(&store, sandbox, data_dir, clock).await {
        Ok(reaped) => {
            for reaped in &reaped {
                log(&reaped_line(reaped));
            }
        }
        Err(not) => {
            for reaped in &not.reaped {
                log(&reaped_line(reaped));
            }
            return Ended::Refused(not.error);
        }
    }
    // 18.1: named, and not driven.
    match store.unknown_runs() {
        Ok(unknown) => {
            for run in unknown {
                log(&format!(
                    "sf daemon: run {} of issue #{} of repository {} has a row of the \
                     `state_version` {}, which this build does not know, so it is not driven \
                     (18.1)",
                    run_id_text(run.run),
                    run.issue.number,
                    run.issue.repo.0,
                    run.version,
                ));
            }
        }
        Err(error) => return Ended::Refused(error.to_string()),
    }
    let scan = match &token {
        None => Ok(Scan::default()),
        Some(token) => Scan::new([token.value()]),
    };
    let app = scan.map_err(|error| error.to_string()).and_then(|scan| {
        run::app(
            github.app_id,
            github.private_key_file.as_path(),
            api,
            Arc::clone(&timer),
            scan,
        )
    });
    let app = match app {
        Ok(app) => app,
        Err(error) => return Ended::Refused(error),
    };
    // SEC-7: below `hardened` the driver is given nothing to run a stage
    // with, and the daemon reads and answers alone.
    let refused = dispatch_refused(config, sessions.as_ref());
    let sessions = sessions.filter(|_| refused.is_none());
    let driver = Driver::new(Parts {
        app: &app,
        store: &store,
        config,
        clock,
        triple,
        token: token.as_ref(),
        sessions: sessions.as_ref(),
        shutdown: &shutdown,
        timer: timer.as_ref(),
    });
    log(&format!(
        "sf daemon: started on the store {}, polling every {} s (GH-18)",
        data_dir.display(),
        interval.as_secs_f64(),
    ));
    if let Some(why) = &refused {
        log(&format!(
            "sf daemon: {why}, so it claims no issue and starts no stage execution; the poll \
             and the reconcile go on (SEC-7)"
        ));
    }
    let dispatch = Dispatch {
        driver: &driver,
        app: &app,
        store: &store,
        config,
        triple,
        clock,
        timer: timer.as_ref(),
        log,
    };
    let mut ticks = Ticks::new(config);
    // 8.4, step 3: every run that the store holds now, before anything is
    // dispatched.
    match store.active_runs() {
        Ok(runs) => {
            // ORCH-3: the deadlines of the rows, armed again.
            let now = run::timestamp_of(timer.wall());
            for line in backoff::rearmed(&runs, now, &|row| dispatch.target(row)) {
                log(&line);
            }
            ticks.recover(&runs, sessions.is_some());
        }
        Err(error) => return Ended::Refused(error.to_string()),
    }
    loop {
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = ticks.tick(&dispatch, timer.wall()) => {}
        }
        if let Some(sessions) = &sessions {
            // No activity is live during the claim, so a shutdown drops it.
            let next = tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                next = ticks.next(&dispatch, &mut *ids) => next,
            };
            // A live activity is stopped by the stop sequence: the drive is
            // not dropped, and ends where the shutdown cut it off.
            if let Some((run, target)) = next
                && dispatch
                    .drive(
                        run,
                        &target,
                        sessions,
                        (data_dir, timer.as_ref()),
                        &shutdown,
                    )
                    .await
            {
                break;
            }
        }
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = tokio::time::sleep(interval) => {}
        }
    }
    drop(driver);
    drop(store);
    log("sf daemon: shut down on a signal, and the store lock is released (19.3)");
    Ended::ShutDown
}

/// The line that the daemon logs of an activity that it reaped.
fn reaped_line(reaped: &reap::Reaped) -> String {
    daemon_text(&reaped.text())
}

/// What the ticks of one daemon remember of the runs that they read.
#[derive(Debug)]
struct Ticks {
    /// What the poll and the resync keep of each repository.
    intake: intake::Intake,
    /// The runs whose last read failed, which the next tick reads again.
    unread: HashSet<RunId>,
    /// The stop that the last read of each run came to, which its status
    /// comment and the log hold already.
    reported: HashMap<RunId, Outcome>,
    /// The runs at `claim` that were logged as not read.
    left: HashSet<RunId>,
    /// The runs that hold a slot and stay where ORCH-10 or ORCH-11 left
    /// them, which were logged as not driven.
    parked: HashSet<RunId>,
    /// The line last logged of each issue that step 1 of the claim refused,
    /// by its repository and number.
    refused: HashMap<(String, u64), String>,
    /// The runs that the store held at the start, for which step 3 of 8.4
    /// is not done yet: until none is left, nothing is dispatched.
    unrecovered: HashSet<RunId>,
    /// Whether the daemon dispatches (SEC-7), and so completes in the
    /// recovery the claim of a run at `claim`.
    dispatches: bool,
    /// Whether the wait of the dispatch for the recovery was logged.
    waiting: bool,
    /// The end of the backoff that each run was logged as waiting for
    /// (8.6).
    backing: HashMap<RunId, factory_core::engine::Timestamp>,
}

impl Ticks {
    /// The ticks of a daemon of `config`, which remember nothing yet.
    fn new(config: &OperatorConfig) -> Self {
        Self {
            intake: intake::Intake::new(config),
            unread: HashSet::new(),
            reported: HashMap::new(),
            left: HashSet::new(),
            parked: HashSet::new(),
            refused: HashMap::new(),
            unrecovered: HashSet::new(),
            dispatches: false,
            waiting: false,
            backing: HashMap::new(),
        }
    }

    /// Takes `runs`, the non-terminal runs of the store at the start, as
    /// those that step 3 of 8.4 recovers, the claim of each at `claim`
    /// completed first where the daemon `dispatches`. Below the level at
    /// which it dispatches, a run at `claim` stays as it is: nothing is
    /// dispatched there, so nothing waits for it.
    fn recover(&mut self, runs: &[RunRow], dispatches: bool) {
        self.dispatches = dispatches;
        self.unrecovered = runs.iter().map(|row| row.id).collect();
    }

    /// One tick at `now`, by the daemon's clock: the intake, and the read
    /// of ORCH-9 for each non-terminal run of the store that it calls for,
    /// with its answer.
    async fn tick(&mut self, dispatch: &Dispatch<'_, '_>, now: std::time::SystemTime) {
        let (driver, log) = (dispatch.driver, dispatch.log);
        // The store first: a poll whose changes no run could be read for
        // would move the watermark past them.
        let runs = match dispatch.store.active_runs() {
            Ok(runs) => runs,
            Err(error) => {
                log(&format!(
                    "sf daemon: the store cannot be read, so nothing is polled and no run is \
                     read on this tick: {error}"
                ));
                return;
            }
        };
        let polled = self.intake.read(driver, dispatch.app, now, log).await;
        let active = |run: &RunId| runs.iter().any(|row| row.id == *run);
        self.reported.retain(|run, _| active(run));
        self.backing.retain(|run, _| active(run));
        self.left.retain(active);
        self.unread.retain(active);
        self.unrecovered.retain(active);
        for row in runs {
            let run = row.id;
            let issue = format!(
                "issue #{} of repository {}",
                row.issue.number, row.issue.repo.0
            );
            let recovering = self.unrecovered.contains(&run);
            // 8.6: a run in its backoff makes no call, its read and the
            // delivery of its writes among them.
            if self.backs_off(dispatch, &row, now) {
                continue;
            }
            if row.stage == Stage::Claim && recovering && self.dispatches {
                // 8.4, step 3, as ORCH-8 has it: the claim first.
                match self.complete(dispatch, &row, &issue, now).await {
                    Completed::Claimed => {}
                    Completed::Stopped => {
                        self.unrecovered.remove(&run);
                        continue;
                    }
                    Completed::Failed => continue,
                }
            } else if row.stage == Stage::Claim {
                if self.left.insert(run) {
                    log(&format!(
                        "sf daemon: run {} of {issue} stands at the stage `claim`, whose \
                         writes the claim completes, so it is not read (8.2)",
                        run_id_text(run),
                    ));
                }
                continue;
            }
            // GH-18: what changed, and the pull request of a run.
            let read = recovering
                || polled.resynced
                || polled.changed.contains(&row.issue)
                || row.pull_request.is_some()
                || self.unread.contains(&run);
            if !read {
                continue;
            }
            let exhausted = dispatch.app.exhausted();
            let settled = driver.settle(run, self.reported.get(&run)).await;
            if settled.is_err() {
                self.unread.insert(run);
            } else {
                self.unread.remove(&run);
                // 8.4, step 3: compared with GitHub, which won.
                self.unrecovered.remove(&run);
            }
            // The repository is known once the read has found it.
            let target = driver.known(row.issue.repo).map_or(issue, |repository| {
                format!("{repository}#{}", row.issue.number)
            });
            match settled {
                Ok(Settled::Ended(outcome)) => {
                    let outcome = *outcome;
                    let ends = matches!(
                        outcome,
                        Outcome::Finished { .. } | Outcome::Cancelled { .. }
                    );
                    if ends {
                        log(&outcome_line(&target, &outcome));
                        self.reported.remove(&run);
                    } else if self.reported.get(&run) != Some(&outcome) {
                        log(&outcome_line(&target, &outcome));
                        self.reported.insert(run, outcome);
                    }
                }
                Ok(Settled::GoesOn { .. }) => {
                    if self.reported.remove(&run).is_some() {
                        log(&format!(
                            "sf daemon: run {} of {target} is no longer stopped, and waits at \
                             the start of the stage `{}`",
                            run_id_text(run),
                            row.stage.name(),
                        ));
                    }
                }
                // 8.6: the read, or the delivery before it, met a Transient
                // failure, and the run backs off before it is read again.
                Err(error) => match backoff::transient(exhausted, dispatch.app.exhausted()) {
                    Some(limit) => dispatch.back_off(run, &target, limit, &error),
                    None => log(&format!(
                        "sf daemon: run {} of {target} keeps the stage `{}`, and nothing is \
                         written: {error}. The next tick reads again (ORCH-9)",
                        run_id_text(run),
                        row.stage.name(),
                    )),
                },
            }
        }
    }
}

/// Where the recovery's completion of a claim came to.
enum Completed {
    /// The claim is complete, and the run is to be read.
    Claimed,
    /// A write of the claim stopped the run, which keeps its stage.
    Stopped,
    /// It failed, and the next tick tries again.
    Failed,
}

impl Ticks {
    /// Completes the claim of the run of `row`, at `claim` when the daemon
    /// started, as `sf run` completes it (8.2, ORCH-8), and logs where it
    /// came to.
    async fn complete(
        &self,
        dispatch: &Dispatch<'_, '_>,
        row: &RunRow,
        issue: &str,
        now: std::time::SystemTime,
    ) -> Completed {
        let log = dispatch.log;
        let run = row.id;
        let mut going = Going::on_deadlines(now);
        match dispatch.driver.advance(run, &mut going).await {
            Ok(Advanced::Rests(outcome)) => {
                let target = dispatch.target(row);
                if let Outcome::Claimed { stage, branch, .. } = outcome.as_ref() {
                    log(&claimed_line(&target, run, *stage, branch));
                    Completed::Claimed
                } else {
                    log(&outcome_line(&target, &outcome));
                    Completed::Stopped
                }
            }
            Ok(_) => {
                log(&format!(
                    "sf daemon: the driver left the claim of run {} of {issue} incomplete, and \
                     the next tick tries again",
                    run_id_text(run),
                ));
                Completed::Failed
            }
            Err(error) => {
                log(&format!(
                    "sf daemon: the claim of run {} of {issue} cannot be completed, and the next \
                     tick tries again (8.4): {error}",
                    run_id_text(run),
                ));
                Completed::Failed
            }
        }
    }
}

/// Why the daemon dispatches nothing under `config` with `sessions`, or
/// `None` where it dispatches: at `hardened`, or at `none` with the fake
/// agent, with a backend that provides the level (SEC-7).
fn dispatch_refused(config: &OperatorConfig, sessions: Option<&Sessions<'_>>) -> Option<String> {
    let level = sandbox_exec::level(config);
    let fake = sessions.is_some_and(|sessions| matches!(sessions.agent, Agent::Driver { .. }));
    match level {
        Level::Hardened => {}
        Level::None if fake => {}
        Level::None => {
            return Some(
                "the sandbox level `none` is for the fake agent alone, which this daemon does \
                 not run"
                    .to_owned(),
            );
        }
        Level::Process => {
            return Some(format!(
                "the sandbox level `{}` of the operator configuration is below `hardened`, the \
                 one level at which `sf daemon` dispatches",
                level.as_str()
            ));
        }
    }
    let Some(sessions) = sessions else {
        return Some("the daemon was given nothing to run a stage with".to_owned());
    };
    implement::level_refused(sessions.sandbox, config)
}

/// What the dispatch of every tick of one daemon shares.
struct Dispatch<'a, 'b> {
    driver: &'b Driver<'a>,
    app: &'b App,
    store: &'b SqliteStore,
    config: &'b OperatorConfig,
    triple: Option<HostTriple>,
    clock: &'b dyn Clock,
    /// The clocks of the deadlines on the rows (ORCH-3), the gateway's.
    timer: &'b dyn Timer,
    log: &'b dyn Fn(&str),
}

/// Whether the run `run` released its slot although its stage holds one:
/// the reconcile found it on hold or in `needs-human` (7.3).
fn released(run: RunId, reported: &HashMap<RunId, Outcome>) -> bool {
    matches!(
        reported.get(&run),
        Some(Outcome::Found {
            found: Found::Hold | Found::NeedsHuman,
            ..
        })
    )
}

/// Whether the run of `row` stays where ORCH-10 returned it or ORCH-11
/// stopped it, or where `reported`, the stops that the reconcile found,
/// holds it: it is not driven until a person takes it on.
fn parked(row: &RunRow, reported: &HashMap<RunId, Outcome>) -> bool {
    matches!(row.engine.rest, Some(Rest::Returned | Rest::Stopped(_)))
        || reported.contains_key(&row.id)
}

impl Ticks {
    /// The dispatch of one tick, after its reconcile (8.3): the run that
    /// holds a slot, where it is to be driven, or else the run that the
    /// first issue of the dispatch order that is claimed makes, with the
    /// issue as its log names it. `None` where nothing is to be driven.
    async fn next(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        ids: &mut dyn IdGen,
    ) -> Option<(RunId, String)> {
        let log = dispatch.log;
        // 8.4: nothing is dispatched before step 3 is done for every run.
        if !self.unrecovered.is_empty() {
            if !self.waiting {
                self.waiting = true;
                log(&format!(
                    "sf daemon: {} run(s) that the store held at the start are not yet compared \
                     with GitHub, so no issue is claimed and no run is driven until they are \
                     (8.4, step 3)",
                    self.unrecovered.len(),
                ));
            }
            return None;
        }
        let runs = match dispatch.store.active_runs() {
            Ok(runs) => runs,
            Err(error) => {
                log(&format!(
                    "sf daemon: the store cannot be read, so nothing is dispatched on this \
                     tick: {error}"
                ));
                return None;
            }
        };
        self.parked
            .retain(|run| runs.iter().any(|row| row.id == *run));
        self.backing
            .retain(|run, _| runs.iter().any(|row| row.id == *run));
        // 7.3: one run at a time.
        let holding: Vec<&RunRow> = runs
            .iter()
            .filter(|row| row.stage.holds_slot() && !released(row.id, &self.reported))
            .collect();
        if let Some(row) = holding.iter().find(|row| !parked(row, &self.reported)) {
            return self.due(dispatch, row);
        }
        for row in &holding {
            if self.parked.insert(row.id) {
                log(&format!(
                    "sf daemon: run {} of {} stays at the stage `{}`, where ORCH-10 or ORCH-11 \
                     left it, until a person takes it on, and holds its slot, so no issue is \
                     claimed (7.3)",
                    run_id_text(row.id),
                    dispatch.target(row),
                    row.stage.name(),
                ));
            }
        }
        if !holding.is_empty() {
            return None;
        }
        for target in self.intake.ready() {
            let issue = target.to_string();
            let key = (target.repository.to_string(), target.number);
            let mut others = Vec::new();
            let mut existed = false;
            let claimed = run::claim(
                dispatch.driver,
                dispatch.app,
                dispatch.store,
                dispatch.config,
                &target,
                (dispatch.triple, dispatch.clock, &mut *ids),
                (&mut others, &mut existed),
            )
            .await;
            if claimed.is_ok() {
                self.intake.take(&target);
            }
            match claimed {
                // 8.2, step 1: no run row and nothing on GitHub, and the
                // next issue is tried.
                Ok(outcome @ Outcome::Ended(_)) => {
                    let line = outcome_line(&issue, &outcome);
                    if self.refused.get(&key) != Some(&line) {
                        log(&line);
                        self.refused.insert(key, line);
                    }
                }
                // A run of the issue that holds no slot, which the
                // reconcile reads.
                Ok(Outcome::Exists { .. }) => {}
                Ok(Outcome::Claimed { run, stage, branch }) => {
                    self.refused.remove(&key);
                    log(&claimed_line(&issue, run, stage, &branch));
                    return Some((run, issue));
                }
                // A write of the claim stopped the run (ORCH-11).
                Ok(outcome) => {
                    log(&outcome_line(&issue, &outcome));
                    return None;
                }
                Err(error) => {
                    log(&format!(
                        "sf daemon: the claim of {issue} failed, and the next tick tries again: \
                         {error}"
                    ));
                    return None;
                }
            }
        }
        None
    }
}

impl Ticks {
    /// The run of `row`, which holds the slot, with its issue as the log
    /// names it, where its backoff lets it be driven now (8.6): its time
    /// has come, and the engine was told so, or it has none. `None` where it
    /// waits, which is logged once for each time that it waits for.
    fn due(&mut self, dispatch: &Dispatch<'_, '_>, row: &RunRow) -> Option<(RunId, String)> {
        let now = dispatch.timer.wall();
        (!self.backs_off(dispatch, row, now)).then(|| (row.id, dispatch.target(row)))
    }

    /// Whether the run of `row` waits in its backoff at `now` (8.6), which
    /// is logged once for each time that it waits for. Where the time of its
    /// backoff has come, the engine is told so first, and it waits no more.
    fn backs_off(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        row: &RunRow,
        now: std::time::SystemTime,
    ) -> bool {
        let log = dispatch.log;
        let now = run::timestamp_of(now);
        let waits = backoff::waits_until(dispatch.store, row, now).and_then(|until| match until {
            Some(until) => Ok(Some(until)),
            None => backoff::fire(dispatch.store, dispatch.clock, row, now).map(|_| None),
        });
        match waits {
            Ok(None) => {
                self.backing.remove(&row.id);
                false
            }
            Ok(Some(until)) => {
                if self.backing.insert(row.id, until) != Some(until) {
                    log(&format!(
                        "sf daemon: run {} of {} waits at the stage `{}` in its backoff until {}, \
                         makes no call before then, and holds its slot (8.6, 7.3)",
                        run_id_text(row.id),
                        dispatch.target(row),
                        row.stage.name(),
                        backoff::when(until),
                    ));
                }
                true
            }
            Err(error) => {
                log(&format!(
                    "sf daemon: the backoff of run {} of {} cannot be read, so it makes no call \
                     on this tick: {error}",
                    run_id_text(row.id),
                    dispatch.target(row),
                ));
                true
            }
        }
    }
}

impl Dispatch<'_, '_> {
    /// The issue of the run of `row`, as the log names it: by its
    /// repository where the driver has read it.
    fn target(&self, row: &RunRow) -> String {
        self.driver.known(row.issue.repo).map_or_else(
            || {
                format!(
                    "issue #{} of repository {}",
                    row.issue.number, row.issue.repo.0
                )
            },
            |repository| format!("{repository}#{}", row.issue.number),
        )
    }

    /// Drives the run `run` of the issue `target` as far as it goes in one
    /// tick, after the fetch of the advisory database into `data_dir`
    /// (VAL-1a), and logs where it came to. Whether a shutdown cut it off.
    async fn drive(
        &self,
        run: RunId,
        target: &str,
        sessions: &Sessions<'_>,
        (data_dir, timer): (&std::path::Path, &dyn Timer),
        shutdown: &CancellationToken,
    ) -> bool {
        let log = self.log;
        match run::fetch_advisory(sessions, data_dir, timer.wall(), shutdown).await {
            advisory::Fetched::Interrupted => return true,
            advisory::Fetched::Failed(failure) => {
                log(&daemon_text(&failure.text()));
            }
            advisory::Fetched::Recent | advisory::Fetched::Updated => {}
        }
        let mut going = Going::on_deadlines(timer.wall());
        let exhausted = self.app.exhausted();
        let mut went = run::go_on(self.driver, run, &mut going).await;
        // 8.2: a claim that the drive completed goes on at `implement`.
        if let Ok(Outcome::Claimed { stage, branch, .. }) = &went {
            log(&claimed_line(target, run, *stage, branch));
            if shutdown.is_cancelled() {
                return true;
            }
            went = run::go_on(self.driver, run, &mut going).await;
        }
        match went {
            Ok(outcome) => {
                log(&outcome_line(target, &outcome));
                matches!(outcome, Outcome::Interrupted { .. })
            }
            Err(error) => {
                match backoff::transient(exhausted, self.app.exhausted()) {
                    Some(limit) => self.back_off(run, target, limit, &error),
                    None => log(&format!(
                        "sf daemon: run {} of {target} keeps its stage, which the next tick \
                         starts over (ORCH-8): {error}",
                        run_id_text(run),
                    )),
                }
                shutdown.is_cancelled()
            }
        }
    }

    /// Arms the backoff of the run `run` of the issue `target`, whose drive
    /// a Transient failure ended with `error`, and logs it (8.6).
    fn back_off(
        &self,
        run: RunId,
        target: &str,
        limit: Option<std::time::SystemTime>,
        error: &str,
    ) {
        let log = self.log;
        match backoff::arm(self.store, self.clock, self.timer, run, limit, error) {
            Ok(armed) => {
                log(&format!(
                    "sf daemon: run {} of {target} met a Transient failure that the retries of \
                 GH-14 did not end, {} in a row: {error}. It keeps the stage `{}`, \
                 with no round and no failure counted, and backs off for {} s, until {} (8.6)",
                    run_id_text(run),
                    armed.failures,
                    armed.row.stage.name(),
                    armed.wait_secs,
                    backoff::when(armed.until),
                ));
                // 19.4: killed during the backoff, which the row holds.
                crate::failpoint::hit("backoff");
            }
            Err(stored) => log(&format!(
                "sf daemon: run {} of {target} met a Transient failure, and its backoff cannot \
                 be kept, so the next tick starts its stage over (ORCH-8): {error}; {stored}",
                run_id_text(run),
            )),
        }
    }
}

/// The line that the daemon logs of a complete claim of the issue
/// `target` (8.2), whose run goes on at `stage`.
fn claimed_line(target: &str, run: RunId, stage: Stage, branch: &str) -> String {
    format!(
        "sf daemon: {target} is claimed as run {}: the ref `{branch}` is created and the issue \
         carries `state:in-progress`, and the run goes on at the stage `{}`",
        run_id_text(run),
        stage.name(),
    )
}

/// The line that the daemon logs of `outcome`, for the issue `target`.
fn outcome_line(target: &str, outcome: &Outcome) -> String {
    let text = run::outcome_text(target, outcome).replace(
        run::NO_REVIEW_WAIT,
        "The daemon reads the run on every tick, and the run holds no slot there (ORCH-9, 7.3).",
    );
    daemon_text(&text)
}

/// `text` of `sf run`, each of its lines that names `sf run` as the one
/// that says it named as `sf daemon`.
fn daemon_text(text: &str) -> String {
    text.trim_end()
        .lines()
        .map(|line| {
            line.strip_prefix("sf run: ")
                .map_or_else(|| line.to_owned(), |rest| format!("sf daemon: {rest}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`daemon`], with the handlers of SIGINT and SIGTERM installed before
/// anything is created: the first of either cancels [`Inputs::shutdown`]
/// (19.3).
pub async fn signalled(config: &OperatorConfig, inputs: Inputs<'_>) -> Ended {
    let interrupts = sandbox_exec::Interrupts::install();
    let shutdown = inputs.shutdown.clone();
    let done = CancellationToken::new();
    let watch = async {
        tokio::select! {
            () = interrupts.received() => shutdown.cancel(),
            () = done.cancelled() => {}
        }
    };
    let command = async {
        let ended = daemon(config, inputs).await;
        done.cancel();
        ended
    };
    tokio::join!(command, watch).0
}

/// `sf daemon`: runs until SIGINT or SIGTERM, with its log on stderr, and
/// exits with 0 after a shutdown and with a failure where it does not start
/// or cannot go on.
pub fn main() -> ExitCode {
    let fail = |error: &str| {
        eprintln!("sf daemon: {error}");
        ExitCode::FAILURE
    };
    let config = match sandbox_exec::operator_config() {
        Ok(config) => config,
        Err(error) => return fail(&error.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(&format!("cannot start the runtime: {error}")),
    };
    let backend =
        sandbox_exec::backend(sandbox_exec::level(&config)).map_err(|error| error.to_string());
    let sandbox = backend.as_ref().map(AsRef::as_ref).map_err(String::as_str);
    let git = match run::host_git() {
        Ok(git) => git,
        Err(error) => return fail(&error),
    };
    let log = |line: &str| eprintln!("{line}");
    let mut ids = Uuid7::new(SystemClock);
    let inputs = Inputs {
        api: factory_github::gateway::API,
        timer: Arc::new(SystemTimer::default()),
        clock: &SystemClock,
        triple: HostTriple::THIS,
        ids: &mut ids,
        sandbox,
        sessions: Some(Sessions {
            sandbox,
            connect: implement::resolve,
            git: &git,
            remote: &implement::github_remote,
            agent: Agent::Claude {
                tested: factory_agent::claude::TESTED_RANGE,
            },
            idle: crate::session::IDLE,
            batch_interval: crate::session::BATCH_INTERVAL,
            advisory: Some(&implement::advisory_remote),
        }),
        interval: INTERVAL,
        shutdown: CancellationToken::new(),
        log: &log,
    };
    let ended = runtime.block_on(signalled(&config, inputs));
    if let Ended::Refused(error) = &ended {
        eprintln!("sf daemon: {error}");
    }
    ended.exit_code()
}
