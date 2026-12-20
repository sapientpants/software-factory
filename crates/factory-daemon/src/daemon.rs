//! `sf daemon` (CLI-3, 8.3, 8.4), as far as this build has made it: the
//! start of 8.4, the reconcile of 7.7 on every tick, with the actions that
//! ORCH-9 gives each row, and then the dispatch of the runs that hold a slot
//! under the limits of 8.3, each driven beside the others.
//!
//! - **The start** (8.4, steps 1 and 2). Before anything else the value of
//!   the subscription token is read, and a value that is too short ends the
//!   command (SEC-13), as it ends `sf run`. The store lock is taken: a
//!   `sf run` or a second `sf daemon` on the same store is refused while
//!   the daemon runs, and the daemon is refused while either holds it
//!   (CLI-3). A store that cannot be read ends the command, which names
//!   `sf rebuild` (8.4, step 4); a data directory that holds none gets a
//!   new one, as at a first start, since nothing tells a lost store from a
//!   new installation. Every activity that the store records as live, of whichever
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
//! - **The policy** (8.3, its second step, 16.3). Where the daemon
//!   dispatches, each tick then reads the head of the default branch of each
//!   repository, and the policy at it where the head moved, as its module
//!   `pause` says. An invalid policy pauses the claims of that repository
//!   alone, which the first tick that finds a valid one at the head lifts.
//!   A claim that finds the policy at a newer head invalid pauses it too, and
//!   its issue stays among those to claim. The same step audits the
//!   workflows at each head that it reads, from the daemon's start (VAL-6a):
//!   a finding pauses the claims of that repository beside the policy's
//!   pause, which the first head whose audit passes lifts. Where no claim
//!   in a repository has read its policy yet, the limits of 8.3 are those
//!   of the policy at the head as the last tick read it.
//! - **The dispatch** (8.3, its last steps, 5.3, 7.3). After the reconcile,
//!   once the recovery is done for every run, the daemon keeps which runs
//!   hold a slot. A run holds one from its claim while its stage has it hold
//!   one (7.3), and releases it at a stage that holds none, as
//!   `human_review`, and where the reconcile found it on hold or in
//!   `needs-human`, once its drive, if one is in flight, has landed. A run
//!   whose stage holds a slot and that has none, one
//!   whose hold was lifted or that the store held at the start, takes one
//!   where the limits leave room, in the order of the claims, and otherwise
//!   waits at its stage, which is logged once. No more runs hold a slot than
//!   `[limits.slots] global`, and in a repository no more than the lower of
//!   `per_repository` and the `[limits] slots` of its policy (16.4, 16.2,
//!   CFG-1), as the last claim in it read the policy, or as the daemon read
//!   it at the default-branch head where no claim has yet. Each run that
//!   holds a slot is driven where no drive of it is in flight. A run that
//!   ORCH-10 returned to `implement` or that ORCH-11 stopped keeps its slot
//!   and is not driven: it stays there, and is logged once, until `sf retry`
//!   takes it on, or `sf cancel` ends it. While the limits leave room, the issues of
//!   the intake that the dispatch may claim, open and carrying
//!   `state:ready`, are sorted as 5.3 orders dispatch and claimed as 8.2
//!   says, in that order, each run that a claim makes holding a slot; an
//!   issue of a repository at its limit is passed over for the next. So is
//!   an issue of a repository whose review queue is at its limit (rule 5 of
//!   5.3, 8.3): as many of its runs await human review, as
//!   [`Stage::awaits_human_review`] says, as the lower of
//!   `[limits.review_queue] per_repository` and the policy's
//!   `[limits] review_queue` allows. Such an issue is logged once for each
//!   count that it reads, has nothing written to it, and stays among those
//!   to claim, so that the first dispatch that finds the queue below its
//!   limit, after a merge or a cancellation, claims it. A run claimed before
//!   goes on, whatever the queue. Each dispatch first sums the spend of the
//!   UTC day of the daemon's clock from the store, as its module `daily`
//!   says: while a daily limit holds a repository, or every one at the
//!   global limit, an issue of it is passed over as for the review queue,
//!   and a run of it at a stage that runs a session is not driven: it
//!   waits there, keeps a slot that it holds and takes none, logged once
//!   (BUD-2). A drive in
//!   flight finishes its session and goes on through the stages that the
//!   host runs. The next UTC day ends the hold. While the content budget
//!   of the installation of a repository is nearly used in the last hour,
//!   an issue of it is passed over in the same way, and the first dispatch
//!   after the hour has moved on claims it; the writes of the runs under way
//!   are still sent, within the budget (GH-16). Before
//!   its claim the blockers of each issue are read, as GH-23 says (rule 3
//!   of 5.3, P-52): an issue that one of them holds back is passed over as
//!   a refused one is, and the next issue is tried. The close of its last blocker leaves its
//!   `updated_at` as it was, so no poll lists it, and the next resync finds
//!   it and claims it with no change made to it. An
//!   issue that step 1 of the claim refuses leaves no run row and nothing
//!   on GitHub, and the next issue is tried in the same tick; the refusal is
//!   logged, once for as long as it reads the same. An issue whose claim
//!   ended either way is not claimed again until the poll lists it again or
//!   a resync finds it. A claim that fails ends the claims of the tick, and
//!   the next tick tries again.
//! - **The plan-limit pause** (8.3, BUD-9). A session that meets the limit
//!   of the plan reports it to the pause that every session shares, which
//!   interrupts each of them through the stop sequence: its run keeps its
//!   stage, with no round and no failure counted. Each dispatch takes the
//!   reports in and records them in the store, as its module `plan` says,
//!   and while the latest that the store records holds, no issue is claimed
//!   and no stage that runs a session starts, as for a daily limit. A
//!   daemon that starts during the pause finds it there. The first dispatch
//!   after it ends it, and each interrupted stage starts again with a fresh
//!   session.
//! - **The drives** (ORCH-2, INV-6). Each run is driven by the driver of
//!   `sf run` as 8.8 has it, a stage that leaves the run at the next
//!   followed by it in the same drive, as far as `human_review`, a return or
//!   a stop, each logged as `sf run` reports it. The advisory database is
//!   fetched first, by one drive at a time (VAL-1a). The drives of different
//!   runs go on beside each other and beside the ticks, in the one task of
//!   the daemon, as its module `flights` says: the daemon spawns none, and a
//!   run has one drive at a time, so one stage execution at a time. A tick
//!   reads no run whose drive is in flight, and a read that was due for it
//!   is made on the first tick after the drive lands. The `ci` wait is made
//!   in the drive, as `sf run` makes it (ORCH-12). It ends at the deadline
//!   on the row, which its first poll arms (8.2, ORCH-3): a daemon that
//!   starts during the wait does not wait once more, as `sf run` does. A
//!   drive that fails leaves the run at its stage, which the next tick
//!   starts over (ORCH-8).
//! - **A panic** (ORCH-5, 19.3). A panic in the step of a run, in its drive,
//!   in its read or in the completion of its claim, ends that step alone and
//!   is logged: every other run goes on, and the daemon reads and drives the
//!   run no more, which keeps its stage and releases its slot, as a run in
//!   `needs-human` does (7.3), until the next start recovers it (8.4). A
//!   panic in a claim leaves the issue unclaimed until it changes. The
//!   escalation of such a run (ORCH-5) is not built yet.
//! - **The backoff** (8.6). A drive that a Transient failure ended, after
//!   the gateway's own attempts (GH-14), arms the backoff of the run, as its
//!   module `backoff` says. The failures are those of the run's own calls,
//!   which the gateway counts apart for each drive and each read, so that a
//!   run beside it arms none (`gateway::counted`). The run is not driven again before its time,
//!   with no round and no failure counted, and holds its slot meanwhile. At
//!   its start the daemon logs each deadline that the store holds, a
//!   backoff and the end of a `ci` wait, which it arms again from there.
//! - **The control API** (CLI-2). Once the runs of the store are read at
//!   the start, the daemon listens on the socket of the data directory, in
//!   place of one that a killed daemon left, as the module `control` says,
//!   and serves it beside the ticks and the drives in its one task. What it
//!   answers is read from the store and changes nothing that the daemon
//!   does, but for the kill switch below; `POST /v1/refresh` ends the wait
//!   between two ticks. At the
//!   shutdown it takes no more connections, and the socket is removed once
//!   every connection has ended.
//! - **The kill switch** (13.7). `sf pause`, `sf drain` and `sf resume`
//!   turn the switch of the module `switch` through the control API. While
//!   dispatch is stopped the daemon claims no issue and starts no stage,
//!   and the reconcile goes on. A pause interrupts each stage execution
//!   under way through the stop sequence (AG-12), as a shutdown does, and
//!   each run keeps its stage with nothing counted. A drain lets each reach
//!   its checkpoint: a drive starts no next stage once its stage execution
//!   has ended, and a wait at `ci` ends at once. Each change is recorded in
//!   the store, and a daemon that starts finds the stop there. After
//!   `sf resume` each run goes on from its stage.
//! - **The stop of a repository** (13.7, item 2). Each tick first checks
//!   the stop of each repository, as the module `stop` says. Where a stop
//!   is in force, or the check failed, no issue of the repository is
//!   claimed and no run of it is driven: each waits at its stage and keeps
//!   its slot, logged once. A stop interrupts each drive of the repository
//!   under way through the stop sequence, as `sf pause` does, and a check
//!   that failed lets each reach its checkpoint, as a drain does, until the
//!   third failure in a row interrupts it. A run of a stopped repository
//!   whose read would write is not read until the stop ends: one that
//!   stands at `claim`, whose claim the read completes, or one whose outbox
//!   holds a write, which the read delivers first. A run whose repository
//!   the driver has not read the id of is stopped as one whose check
//!   failed, since no check can be told to hold it. Every other repository goes on, and the
//!   first check that finds no stop ends it.
//! - **`sf cancel` and `sf retry`** (CLI-4). The control API hands their
//!   requests to the daemon, and cuts the drive of the run where one is
//!   under way. Each tick first makes them, as its module `asked` says: a
//!   cancel applies `state:triage`, which the reconcile then answers as a
//!   human's label, and a retry clears the rest and the stall and poison
//!   counters of the run, which the reconcile reads before the dispatch
//!   drives it again. The landing of a drive that a request cut ends the
//!   wait between two ticks; one that lands during a tick has its request
//!   made by the next.
//! - **The shutdown** (19.3). SIGINT and SIGTERM cancel
//!   [`Inputs::shutdown`]. No activity is live during the reconcile or the
//!   claim, so either is dropped as a kill would end it, and the next start
//!   reads again (ORCH-7). No drive is dropped: each live activity is
//!   stopped by the stop sequence (AG-12) and recorded as ended, as in
//!   `sf run`, and each run keeps its stage. The store, and with it the lock, is released before [`daemon`]
//!   returns.

mod asked;
mod backoff;
mod daily;
mod dashboard;
mod flights;
mod intake;
mod pause;
mod plan;

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_agent::session::Token;
use factory_core::config::{Limit, OperatorConfig};
use factory_core::ecosystem::HostTriple;
use factory_core::engine::{Clock, IdGen, RepoId, Rest, RunId, Stage, Stop, Timestamp};
use factory_core::literal_scan::Scan;
use factory_core::policy;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Budget, counted};
use factory_github::timer::{SystemTimer, Timer};
use factory_sandbox::{Level, Sandbox};
use factory_store::{Reader, RunRow, SqliteStore, Store as _, StoreError};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use self::flights::{Flights, Landed};
use crate::advisory;
use crate::asks::{Ask, Asks};
use crate::control;
use crate::run::driver::{Advanced, Driver, Going, Parts};
use crate::run::implement::{self, Agent, Sessions};
use crate::run::{self, Found, Outcome, Settled, SystemClock, Uuid7, reap, run_id_text};
use crate::sandbox_exec;
use crate::session::PlanLimit;
use crate::stop::{self, Stopped, Stops};
use crate::switch::{Switch, Tokens};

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
    /// The content budget of GH-16: [`Budget::DEFAULT`] outside a test.
    pub budget: Budget,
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
        budget,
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
    // 8.4, step 1. A store that cannot be read is no cache that the daemon
    // can go on from, and it rebuilds none itself (8.4, step 4).
    let store = match SqliteStore::open(data_dir) {
        Ok(store) => store,
        Err(error @ (StoreError::Sqlite(_) | StoreError::NotWal(_))) => {
            return Ended::Refused(format!(
                "the store {} cannot be read: {error}; move it aside, which keeps what of its \
                 journal can be read (13.8), and run `sf rebuild` before `sf daemon` again \
                 (8.4)",
                data_dir.join(factory_store::STORE_FILE).display()
            ));
        }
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
    // 13.7: a stop of the dispatch outlasts a restart.
    let stopped = match store.dispatch() {
        Ok(stopped) => stopped,
        Err(error) => return Ended::Refused(error.to_string()),
    };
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
            budget,
            &store,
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
    // 8.3: the plan-limit pause that every session shares.
    let plan = PlanLimit::default();
    // 13.7: the stop of each repository, which the driver checks once more
    // before a publish.
    let stops = Stops::new(log);
    let driver = Driver::new(Parts {
        app: &app,
        store: &store,
        config,
        clock,
        triple,
        token: token.as_ref(),
        sessions: sessions.as_ref(),
        shutdown: &shutdown,
        plan: Some(&plan),
        timer: timer.as_ref(),
        stops: Some(&stops),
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
    let switch = Arc::new(Switch::new(stopped, shutdown.clone(), Arc::clone(&timer)));
    // CLI-4: what the control API hands the daemon of its runs.
    let asks = Arc::new(Asks::default());
    if let Some(stop) = stopped {
        log(&switch_line(Some(stop), "as the store records it"));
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
        advisory: tokio::sync::Mutex::new(()),
        plan: &plan,
        switch: &switch,
        asks: &asks,
        stops: &stops,
    };
    let mut ticks = Ticks::new(config);
    ticks.refused.clone_from(&refused);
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
    // CLI-2: the control API, once the store lock is held (8.4), in place
    // of a socket that a killed daemon left.
    let refresh = Arc::new(Notify::new());
    let reader = match Reader::open(data_dir) {
        Ok(reader) => reader,
        Err(error) => return Ended::Refused(error.to_string()),
    };
    let socket = control::socket(data_dir);
    let listener = match control::bind(data_dir) {
        Ok(listener) => listener,
        Err(error) => {
            return Ended::Refused(format!(
                "cannot listen on the socket {}: {error} (CLI-2)",
                socket.display()
            ));
        }
    };
    let api = control::Api::new(
        config,
        reader,
        driver.names(),
        (Arc::clone(&refresh), Arc::clone(&switch), Arc::clone(&asks)),
        shutdown.clone(),
        control::FOLLOW,
    );
    log(&format!(
        "sf daemon: the control API listens on the socket {} (CLI-2)",
        socket.display()
    ));
    let serving = async {
        if let Err(error) = control::serve(listener, Arc::new(api), shutdown.clone()).await {
            log(&format!(
                "sf daemon: the control API stopped, and the daemon goes on without it: {error} \
                 (CLI-2)"
            ));
        }
    };
    // ORCH-2: the drives of the runs go on beside each other in this task,
    // through the ticks and the waits between them.
    let mut flights = Flights::default();
    let ticking = async {
        'ticks: loop {
            let flying = flights.runs();
            let mut landed = Vec::new();
            // 13.7: a change of the switch during the tick, `sf resume` among
            // them, skips the wait that follows it.
            let mut switched = false;
            let started = {
                let tick = async {
                    // One time for the whole tick: a backoff that its reconcile
                    // found running is not over by its dispatch (8.6).
                    let now = timer.wall();
                    ticks.tick(&dispatch, now, &flying).await;
                    // No activity is live during the claim, so a shutdown
                    // drops it. 13.7: nor while the kill switch stops it.
                    let started = if sessions.is_some() && ticks.dispatches(&switch, log) {
                        ticks.dispatch(&dispatch, &mut *ids, &flying, now).await
                    } else {
                        Vec::new()
                    };
                    // 15.5: what the tick found, and the nudges of PR-3.
                    ticks.dashboards(&dispatch, now).await;
                    started
                };
                // On the heap: the claim and the reads make a large future.
                let mut tick = Box::pin(tick);
                loop {
                    tokio::select! {
                        biased;
                        () = shutdown.cancelled() => break 'ticks,
                        started = &mut tick => break started,
                        flight = flights.next() => {
                            landed.push(flight);
                            switch.set_drives(flights.len());
                        }
                        // 13.7: a stop is recorded at once, also in a tick.
                        () = switch.changed() => {
                            record(&dispatch, &switch);
                            switched = true;
                        }
                    }
                }
            };
            for flight in landed {
                ticks.landed(&dispatch, flight);
            }
            // 13.7: a stop that came during the tick starts no drive.
            if let Some(sessions) = &sessions {
                for (run, target) in started {
                    let Some(tokens) = switch.admit() else {
                        break;
                    };
                    // CLI-4: a cut of its own, which a request cuts alone.
                    let tokens = asks.admit(run, &tokens);
                    // 13.7: and one that the hold of its repository cuts,
                    // where a check since the dispatch found none.
                    let Some(tokens) = dispatch
                        .repository_of(ticks.slots.get(&run).copied())
                        .and_then(|repository| stops.admit(run, &repository, &tokens))
                    else {
                        asks.landed(run);
                        continue;
                    };
                    let drive = dispatch.drive(run, target.clone(), sessions, data_dir, tokens);
                    flights.launch(run, target, drive);
                }
                switch.set_drives(flights.len());
            }
            if switched {
                continue;
            }
            let mut wait = std::pin::pin!(tokio::time::sleep(interval));
            loop {
                tokio::select! {
                    biased;
                    () = shutdown.cancelled() => break 'ticks,
                    () = &mut wait => break,
                    // CLI-2: `POST /v1/refresh`.
                    () = refresh.notified() => break,
                    flight = flights.next() => {
                        let run = flight.0;
                        ticks.landed(&dispatch, flight);
                        switch.set_drives(flights.len());
                        // CLI-4: the request waited for this drive.
                        if ticks.asked.contains_key(&run) {
                            break;
                        }
                    }
                    // 13.7: recorded, and `sf resume` dispatches at once.
                    () = switch.changed() => {
                        record(&dispatch, &switch);
                        break;
                    }
                }
            }
        }
        // 19.3: a live activity is stopped by the stop sequence: no drive is
        // dropped, and each ends where the shutdown cut it off.
        while !flights.is_empty() {
            let flight = flights.next().await;
            ticks.landed(&dispatch, flight);
            switch.set_drives(flights.len());
        }
    };
    tokio::join!(ticking, serving);
    // CLI-2: no client finds a socket that nothing listens on.
    let _ = std::fs::remove_file(&socket);
    // 13.7: a change of the stop that came since the last record.
    record(&dispatch, &switch);
    // 8.3: a report of the plan's limit that came since the last dispatch
    // is recorded, for the next start.
    ticks.plan.read(&store, &plan, clock.now(), log);
    drop(flights);
    drop(driver);
    drop(store);
    log("sf daemon: shut down on a signal, and the store lock is released (19.3)");
    Ended::ShutDown
}

/// The line that the daemon logs of an activity that it reaped.
fn reaped_line(reaped: &reap::Reaped) -> String {
    daemon_text(&reaped.text())
}

impl Ticks {
    /// 13.7: checks the stop of each repository of `[[repository]]`, once
    /// on every tick. The run of a repository is known by the id that the
    /// poll reads of it (GH-18), before the runs are read.
    async fn check_stops(dispatch: &Dispatch<'_, '_>) {
        for entry in &dispatch.config.repositories {
            if let Some(repository) = Repository::parse(&entry.name) {
                dispatch.stops.check(dispatch.app, &repository).await;
            }
        }
    }

    /// Whether the run of `row`, of the issue `issue`, is not read on this
    /// tick while a stop holds its repository (13.7): its read would write,
    /// since it stands at `claim`, whose writes the claim completes, or its
    /// outbox holds a write, or cannot be read, which the read delivers
    /// first (8.4). Logged once for as long as it waits.
    fn defers(&mut self, dispatch: &Dispatch<'_, '_>, row: &RunRow, issue: &str) -> bool {
        let stop = dispatch.stop_of(row.issue.repo).filter(|_| {
            let pending = dispatch.store.pending_writes(row.id).ok();
            stop::read_writes(row.stage, pending.map(|pending| !pending.is_empty()))
        });
        let Some(stop) = stop else {
            self.deferred.remove(&row.id);
            return false;
        };
        if self.deferred.insert(row.id) {
            (dispatch.log)(&format!(
                "sf daemon: run {} of {issue} has writes to make or to deliver, which its read \
                 would make, so it is not read while {} (13.7, 8.4)",
                run_id_text(row.id),
                stop.text(),
            ));
        }
        true
    }
}

/// The line that says that the issue `target` is passed over while `stop`
/// stops its repository (13.7).
fn stop_line(target: &str, stop: &Stopped) -> String {
    format!(
        "sf daemon: {target} is passed over: {} (13.7). It keeps `state:ready`, nothing is \
         written to it, and it is claimed once the stop ends",
        stop.text(),
    )
}

/// What the ticks of one daemon remember of the runs that they read.
#[derive(Debug)]
struct Ticks {
    /// What the poll and the resync keep of each repository.
    intake: intake::Intake,
    /// The runs whose last read failed, or which were in flight when a read
    /// was due, which the next tick reads again.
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
    /// or that the dispatch passed over for its blockers (GH-23) or for the
    /// review queue of its repository (rule 5 of 5.3), by its repository and
    /// number.
    passed: HashMap<(String, u64), String>,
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
    /// The runs that hold a slot (7.3), each with its repository.
    slots: HashMap<RunId, RepoId>,
    /// The runs that wait in their stage for a slot, which were logged as
    /// waiting (7.3).
    queued: HashSet<RunId>,
    /// The runs whose step panicked, which this daemon reads and drives no
    /// more (ORCH-5).
    panicked: HashSet<RunId>,
    /// The id of each repository that a claim was tried in, by its name.
    repositories: HashMap<String, RepoId>,
    /// The `[limits]` of the policy of each repository, for the limits of
    /// 8.3 that it lowers (CFG-1), as the last claim in it read them.
    policies: HashMap<RepoId, policy::Limits>,
    /// The head of the default branch of each repository, its policy, and
    /// the pause of its dispatch that an invalid one makes (16.3).
    heads: pause::Heads,
    /// What the spend of the UTC day holds of the dispatch (BUD-2).
    daily: daily::Daily,
    /// The runs that wait at a stage that runs a session while a daily
    /// limit holds their repository, or the plan-limit pause holds, which
    /// were logged as waiting (BUD-2, 8.3).
    held: HashSet<RunId>,
    /// What the plan-limit pause holds of the dispatch (8.3).
    plan: plan::Plan,
    /// Whether the stop of the kill switch was logged as holding the
    /// dispatch (13.7).
    switched: bool,
    /// The requests of `sf cancel` and `sf retry` that wait for the drive
    /// of their run to land, or to be tried again (CLI-4).
    asked: HashMap<RunId, Ask>,
    /// The runs whose cancel `sf cancel` asked for, whose issue carries
    /// `state:triage` and which the read of ORCH-9 has not cancelled yet:
    /// none is driven (CLI-4).
    cancelling: HashSet<RunId>,
    /// The runs at `claim` whose cancel was logged as waiting for the claim
    /// to complete (CLI-4).
    claim_waits: HashSet<RunId>,
    /// The repositories whose capability probe a claim made or read since
    /// the daemon started: a later claim makes it where it is due (4.3).
    probed: HashSet<RepoId>,
    /// The runs that wait at their stage while the stop of their repository
    /// holds it, which were logged as waiting (13.7).
    stopped: HashSet<RunId>,
    /// The runs of a stopped repository whose read would write, which wait
    /// to be read until the stop ends, logged as waiting (13.7).
    deferred: HashSet<RunId>,
    /// The dashboard issue of each repository and the nudges of PR-3
    /// (15.5).
    boards: dashboard::Boards,
    /// Why the daemon claims no issue and starts no stage, where it does
    /// not (SEC-7), as the dashboard shows it.
    refused: Option<String>,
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
            passed: HashMap::new(),
            unrecovered: HashSet::new(),
            dispatches: false,
            waiting: false,
            backing: HashMap::new(),
            slots: HashMap::new(),
            queued: HashSet::new(),
            panicked: HashSet::new(),
            repositories: HashMap::new(),
            policies: HashMap::new(),
            heads: pause::Heads::default(),
            daily: daily::Daily::default(),
            held: HashSet::new(),
            plan: plan::Plan::default(),
            switched: false,
            asked: HashMap::new(),
            cancelling: HashSet::new(),
            claim_waits: HashSet::new(),
            probed: HashSet::new(),
            stopped: HashSet::new(),
            deferred: HashSet::new(),
            boards: dashboard::Boards::default(),
            refused: None,
        }
    }

    /// Writes the dashboard issue of each repository whose id a list has
    /// read, and makes each nudge that is due, at `now` (15.5, PR-3). It
    /// runs on every tick, during a stop of 13.7 and while the kill switch
    /// holds the dispatch, since it starts no work.
    async fn dashboards(&mut self, dispatch: &Dispatch<'_, '_>, now: std::time::SystemTime) {
        let repos = self
            .intake
            .repositories()
            .into_iter()
            .filter_map(|(repository, id, queue)| {
                let id = id?;
                let mut paused = self.heads.reasons(&repository.to_string());
                if self.daily.holds(id) {
                    paused.push("a daily limit of the spend holds it (BUD-2)".to_owned());
                }
                if self.plan.holds(dispatch.plan) {
                    paused.push("the plan's limit holds every repository (8.3)".to_owned());
                }
                Some(dashboard::Repo {
                    repository,
                    id,
                    queue,
                    paused,
                })
            })
            .collect();
        self.boards
            .update(dispatch, repos, self.refused.as_deref(), now)
            .await;
    }

    /// Whether the dispatch of this tick goes on: no stop of the kill switch
    /// holds it (13.7). The first tick that a stop holds logs it, once for
    /// each stop.
    fn dispatches(&mut self, switch: &Switch, log: &dyn Fn(&str)) -> bool {
        if switch.dispatches() {
            self.switched = false;
            return true;
        }
        if !self.switched
            && let Some(stop) = switch.view().stop
        {
            self.switched = true;
            log(&format!(
                "sf daemon: dispatch is {} since {}, so no issue is claimed and no stage \
                 starts until `sf resume`; the reconcile goes on (13.7)",
                stop.stopped.key(),
                plan::when(stop.since),
            ));
        }
        false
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
    /// with its answer. A run in `flying`, whose drive is in flight, is not
    /// read: a read that is due for it is made on the first tick after its
    /// drive lands.
    async fn tick(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        now: std::time::SystemTime,
        flying: &HashSet<RunId>,
    ) {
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
        // 13.7: the stop of each repository, before its runs are read and
        // anything is dispatched.
        Self::check_stops(dispatch).await;
        // CLI-4: the requests of the control API, before the runs are read.
        self.take_asks(dispatch, &runs, flying).await;
        let polled = self.intake.read(driver, dispatch.app, now, log).await;
        let active = |run: &RunId| runs.iter().any(|row| row.id == *run);
        self.cancelling.retain(active);
        self.claim_waits.retain(active);
        self.reported.retain(|run, _| active(run));
        self.backing.retain(|run, _| active(run));
        self.left.retain(active);
        self.unread.retain(active);
        self.unrecovered.retain(active);
        self.panicked.retain(active);
        self.deferred.retain(active);
        for row in runs {
            let run = row.id;
            let issue = format!(
                "issue #{} of repository {}",
                row.issue.number, row.issue.repo.0
            );
            // ORCH-5: a run whose step panicked is left as it is.
            if self.panicked.contains(&run) {
                continue;
            }
            // GH-18: what changed, and the pull request of a run.
            let due = || {
                polled.resynced || polled.changed.contains(&row.issue) || row.pull_request.is_some()
            };
            // INV-6: its drive reads it, and the tick after it lands.
            if flying.contains(&run) {
                if due() {
                    self.unread.insert(run);
                }
                continue;
            }
            let recovering = self.unrecovered.contains(&run);
            // 8.6: a run in its backoff makes no call, its read and the
            // delivery of its writes among them.
            if self.backs_off(dispatch, &row, now) {
                continue;
            }
            // 13.7: a read that would write, a claim that it completes or a
            // write of the outbox that it delivers, waits for the end of the
            // stop of its repository.
            if self.defers(dispatch, &row, &issue) {
                if due() {
                    self.unread.insert(run);
                }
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
            let read = recovering || due() || self.unread.contains(&run);
            if !read {
                continue;
            }
            let reported = self.reported.get(&run);
            let caught = flights::caught(counted(driver.settle(run, reported))).await;
            let (settled, exhausted) = match caught {
                Ok(settled) => settled,
                Err(panic) => {
                    self.panicked(dispatch, run, &dispatch.target(&row), &panic);
                    continue;
                }
            };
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
                Err(error) => match backoff::transient(exhausted) {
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

    /// Takes in what the drive of the run `run`, of the issue `target`,
    /// came to: where it panicked, the run is driven no more (ORCH-5).
    fn landed(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        (run, target, landed): (RunId, String, Landed),
    ) {
        dispatch.asks.landed(run);
        dispatch.stops.landed(run);
        if let Err(panic) = landed {
            self.panicked(dispatch, run, &target, &panic);
        }
    }

    /// Takes the run `run`, of the issue `target`, whose step panicked with
    /// `panic`, as one that this daemon reads and drives no more, and logs
    /// it (ORCH-5, 19.3).
    fn panicked(&mut self, dispatch: &Dispatch<'_, '_>, run: RunId, target: &str, panic: &str) {
        self.panicked.insert(run);
        // 8.4: the recovery waits for it no more, and 7.3: it releases its
        // slot, as a run in `needs-human` does.
        self.unrecovered.remove(&run);
        self.slots.remove(&run);
        (dispatch.log)(&format!(
            "sf daemon: the step of run {} of {target} panicked: {panic}. Every other run goes \
             on; this daemon reads and drives the run no more, and it keeps its stage and \
             releases its slot until the next start of the daemon recovers it (ORCH-5, 19.3, \
             7.3, 8.4)",
            run_id_text(run),
        ));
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
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        row: &RunRow,
        issue: &str,
        now: std::time::SystemTime,
    ) -> Completed {
        let log = dispatch.log;
        let run = row.id;
        let mut going = Going::on_deadlines(now);
        let advanced = match flights::caught(dispatch.driver.advance(run, &mut going)).await {
            Ok(advanced) => advanced,
            Err(panic) => {
                self.panicked(dispatch, run, &dispatch.target(row), &panic);
                return Completed::Failed;
            }
        };
        match advanced {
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
    /// Held by the fetch of the advisory database, of which the data
    /// directory holds one clone for every run (VAL-1a, 9.1).
    advisory: tokio::sync::Mutex<()>,
    /// The plan-limit pause that every session shares (8.3).
    plan: &'b PlanLimit,
    /// The kill switch, which a request of the control API turns (13.7).
    switch: &'b Switch,
    /// The requests of `sf cancel` and `sf retry`, and the cut of each
    /// drive (CLI-4).
    asks: &'b Asks,
    /// The stop of each repository (13.7).
    stops: &'b Stops<'b>,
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
/// holds it: it is not driven until `sf retry` takes it on (CLI-4). A run whose stage
/// execution an interrupt ended, a shutdown or the plan-limit pause, is no
/// such run: its drive starts the stage again, with no round and no failure
/// counted (ORCH-8, 8.3).
fn parked(row: &RunRow, reported: &HashMap<RunId, Outcome>) -> bool {
    let rests = match row.engine.rest {
        Some(Rest::Stopped(Stop::Interrupted)) => false,
        Some(Rest::Returned | Rest::Stopped(_)) => true,
        _ => false,
    };
    rests || reported.contains_key(&row.id)
}

impl Ticks {
    /// The dispatch of one tick, after its reconcile (8.3, 7.3): the runs
    /// to be driven, each with its issue as the log names it. Each run that
    /// its stage has hold a slot, and that has none, takes one where the
    /// limits leave room, in the order of the claims, and waits in its stage
    /// otherwise. Each run that holds a slot is then driven, but a run in
    /// `flying`, whose drive is in flight. While the limits leave room, the
    /// issues of the intake are then claimed in the dispatch order of 5.3,
    /// each run that a claim makes holding a slot. `now` is the time of the
    /// tick, by the daemon's clock, which its reconcile read too.
    async fn dispatch(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        ids: &mut dyn IdGen,
        flying: &HashSet<RunId>,
        now: std::time::SystemTime,
    ) -> Vec<(RunId, String)> {
        let log = dispatch.log;
        let runs = match dispatch.store.active_runs() {
            Ok(runs) => runs,
            Err(error) => {
                log(&format!(
                    "sf daemon: the store cannot be read, so nothing is dispatched on this \
                     tick: {error}"
                ));
                return Vec::new();
            }
        };
        // 13.7: a stopped repository, nothing of which is dispatched.
        let stopped = |row: &RunRow| dispatch.stop_of(row.issue.repo).is_some();
        // 8.4: nothing is dispatched before step 3 is done for every run,
        // but one of a stopped repository, which is compared once its stop
        // ends, and before anything of it is dispatched.
        let unrecovered = self
            .unrecovered
            .iter()
            .filter(|run| !runs.iter().any(|row| row.id == **run && stopped(row)))
            .count();
        if unrecovered > 0 {
            if !self.waiting {
                self.waiting = true;
                log(&format!(
                    "sf daemon: {unrecovered} run(s) that the store held at the start are not \
                     yet compared with GitHub, so no issue is claimed and no run is driven until \
                     they are (8.4, step 3)",
                ));
            }
            return Vec::new();
        }
        // 8.3, 16.3, VAL-6a: the policy and the workflows of each
        // repository, read again where the head of its default branch moved.
        self.heads
            .validate(dispatch.app, dispatch.config, log)
            .await;
        // BUD-2: the spend of the UTC day, by the clock that stamps it.
        let name = |repo: RepoId| {
            dispatch.driver.known(repo).map_or_else(
                || format!("repository {}", repo.0),
                |repository| repository.to_string(),
            )
        };
        self.daily.read(
            dispatch.store,
            &dispatch.config.limits.daily,
            dispatch.clock.now(),
            &name,
            log,
        );
        // 8.3: the reports of the plan's limit, and the pause that the store
        // records.
        self.plan
            .read(dispatch.store, dispatch.plan, dispatch.clock.now(), log);
        let active = |run: &RunId| runs.iter().any(|row| row.id == *run);
        self.parked.retain(active);
        self.queued.retain(active);
        self.held.retain(active);
        self.backing.retain(|run, _| active(run));
        self.stopped.retain(active);
        // 7.3: the stage of a run says whether it holds a slot, and a run on
        // hold or in `needs-human` releases its own.
        let wants = |row: &RunRow| {
            row.stage.holds_slot()
                && !released(row.id, &self.reported)
                && !self.panicked.contains(&row.id)
        };
        // A run whose drive is in flight keeps its slot until the drive
        // lands, whatever stage its row has come to meanwhile.
        let kept: HashSet<RunId> = runs
            .iter()
            .filter(|row| wants(row))
            .map(|row| row.id)
            .chain(flying.iter().copied())
            .collect();
        self.slots.retain(|run, _| kept.contains(run));
        // BUD-2: a session that runs finishes its stage, and none starts
        // while a daily limit holds the repository. A run reaches the
        // dispatch at `claim` only with a claim to complete, which the
        // recovery completes first, so its next stage is `implement`.
        // 8.3: and none starts anywhere while the plan-limit pause holds.
        let daily = &self.daily;
        let paused = self.plan.holds(dispatch.plan);
        let held =
            |row: &RunRow| row.stage.runs_session() && (paused || daily.holds(row.issue.repo));
        // A run whose drive is in flight waits for nothing: its session
        // finishes its stage.
        let waits = |row: &&RunRow| wants(row) && held(row) && !flying.contains(&row.id);
        for row in runs.iter().filter(waits) {
            if !self.held.insert(row.id) {
                continue;
            }
            match self.plan.until().filter(|_| paused) {
                Some(until) => log(&format!(
                    "sf daemon: run {} of {} waits at the stage `{}` until {}, the end of the \
                     pause for the limit of the plan, since the stage runs a session; it holds \
                     its slot where it has one, and takes none (8.3, 7.3)",
                    run_id_text(row.id),
                    dispatch.target(row),
                    row.stage.name(),
                    plan::when(until),
                )),
                None => log(&format!(
                    "sf daemon: run {} of {} waits at the stage `{}` until the next UTC day, \
                     since a daily limit holds its repository and the stage runs a session; \
                     it holds its slot where it has one, and takes none (BUD-2, 7.3)",
                    run_id_text(row.id),
                    dispatch.target(row),
                    row.stage.name(),
                )),
            }
        }
        self.held
            .retain(|run| runs.iter().any(|row| row.id == *run && held(row)));
        // A held run takes no slot that another repository could use, nor
        // does one of a repository that a stop holds (13.7).
        let mut waiting: Vec<&RunRow> = runs
            .iter()
            .filter(|row| {
                wants(row) && !held(row) && !stopped(row) && !self.slots.contains_key(&row.id)
            })
            .collect();
        waiting.sort_by_key(|row| (row.claimed_at, row.id));
        for row in waiting {
            let repo = row.issue.repo;
            let repository = dispatch.driver.known(repo);
            match self.room(dispatch, repo, repository.as_ref()).await {
                Ok(()) => {
                    self.slots.insert(row.id, repo);
                    if self.queued.remove(&row.id) {
                        log(&format!(
                            "sf daemon: run {} of {} takes a slot again, at the stage `{}` \
                             (7.3)",
                            run_id_text(row.id),
                            dispatch.target(row),
                            row.stage.name(),
                        ));
                    }
                }
                Err(full) => {
                    if self.queued.insert(row.id) {
                        log(&format!(
                            "sf daemon: run {} of {} waits at the stage `{}` for a slot: {full} \
                             (7.3, 8.3)",
                            run_id_text(row.id),
                            dispatch.target(row),
                            row.stage.name(),
                        ));
                    }
                }
            }
        }
        let mut drives = Vec::new();
        for row in &runs {
            if !self.slots.contains_key(&row.id) || flying.contains(&row.id) {
                continue;
            }
            // 13.7: it waits at its stage, and keeps its slot.
            if let Some(stop) = dispatch.stop_of(row.issue.repo) {
                if self.stopped.insert(row.id) {
                    log(&format!(
                        "sf daemon: run {} of {} waits at the stage `{}` while {}; it holds its \
                         slot, and goes on from its stage once the stop ends (13.7, 7.3)",
                        run_id_text(row.id),
                        dispatch.target(row),
                        row.stage.name(),
                        stop.text(),
                    ));
                }
                continue;
            }
            self.stopped.remove(&row.id);
            if parked(row, &self.reported) {
                if self.parked.insert(row.id) {
                    log(&format!(
                        "sf daemon: run {} of {} stays at the stage `{}`, where ORCH-10 or \
                         ORCH-11 left it, until `sf retry` or `sf cancel` takes it on, and \
                         holds its slot (7.3, CLI-4)",
                        run_id_text(row.id),
                        dispatch.target(row),
                        row.stage.name(),
                    ));
                }
                continue;
            }
            // CLI-4: a request waits to be made, or the read to cancel it.
            if self.held.contains(&row.id)
                || self.asked.contains_key(&row.id)
                || self.cancelling.contains(&row.id)
            {
                continue;
            }
            if let Some(due) = self.due(dispatch, row, now) {
                drives.push(due);
            }
        }
        // 8.3: the runs of each repository that await human review.
        let mut queues: HashMap<RepoId, u64> = HashMap::new();
        for row in &runs {
            if row.stage.awaits_human_review(&row.rounds) {
                *queues.entry(row.issue.repo).or_default() += 1;
            }
        }
        // 7.3: a run that waits for a slot has taken one before an issue
        // does, where the limits leave room for it.
        self.claim(dispatch, ids, &mut drives, &queues).await;
        drives
    }

    /// Claims the issues of the intake in the dispatch order of 5.3, as 8.2
    /// says, while the limits leave room (8.3), and puts each run that a
    /// claim makes into `drives`. `queues` holds the runs of each
    /// repository that await human review, and an issue of a repository
    /// whose queue is at its limit is passed over and kept for a later
    /// dispatch (rule 5 of 5.3). A claim that fails ends the claims of the
    /// tick, and the next tick tries again.
    async fn claim(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        ids: &mut dyn IdGen,
        drives: &mut Vec<(RunId, String)>,
        queues: &HashMap<RepoId, u64>,
    ) {
        let log = dispatch.log;
        for target in self.intake.ready() {
            // 13.7: a stop that came during the tick claims no further issue.
            if !dispatch.switch.dispatches() {
                return;
            }
            let issue = target.to_string();
            // 13.7: kept among the issues to claim, with nothing read or
            // written, until the hold of its repository ends.
            if let Some(stop) = dispatch.stops.stop_of(&target.repository) {
                self.pass_over(log, &target, stop_line(&issue, &stop));
                continue;
            }
            // 8.3: kept among the issues to claim, with nothing read or
            // written, until the plan-limit pause ends. A report that came
            // during this dispatch holds it too, before the next takes it in.
            if self.plan.holds(dispatch.plan) {
                if let Some(until) = self.plan.until() {
                    self.pass_over(log, &target, plan_line(&issue, until));
                }
                continue;
            }
            // 8.3: the limit of the repository, before its issue is read.
            let name = target.repository.to_string();
            // 16.3, VAL-6a: kept among the issues to claim, with nothing read
            // or written, until a tick has audited a head of the repository,
            // a valid policy stands at the head and its workflow audit
            // passes.
            if self.heads.holds(&name) {
                continue;
            }
            let repo = match self.repositories.get(&name) {
                Some(repo) => *repo,
                None => match dispatch.driver.repository_id(&target.repository).await {
                    Ok(repo) => *self.repositories.entry(name.clone()).or_insert(repo),
                    Err(error) => {
                        log(&format!(
                            "sf daemon: the claim of {issue} failed, and the next tick tries \
                             again: {} cannot be read: {error}",
                            target.repository,
                        ));
                        return;
                    }
                },
            };
            // 5.2, 15.5: the dashboard issue is no work item, whatever
            // labels a human gives it.
            if let Err(error) = self.boards.know(dispatch, repo, &target.repository).await {
                log(&format!(
                    "sf daemon: the claim of {issue} failed, and the next tick tries again: the \
                     dashboard issue of {} cannot be looked up: {error} (5.2, 15.5)",
                    target.repository,
                ));
                return;
            }
            if self.boards.is_dashboard(repo, target.number) {
                self.pass_over(log, &target, dashboard_line(&issue));
                continue;
            }
            let key = (target.repository.to_string(), target.number);
            // BUD-2: kept among the issues to claim, with nothing read or
            // written, until the next UTC day.
            if self.daily.holds(repo) {
                self.pass_over(log, &target, daily_line(&issue));
                continue;
            }
            // GH-16: kept among the issues to claim, with nothing written,
            // until the hour has moved on past the content that its
            // installation created.
            match dispatch.app.content_nearly_used(&target.repository).await {
                Ok(false) => {}
                Ok(true) => {
                    self.pass_over(log, &target, budget_line(&issue));
                    continue;
                }
                Err(error) => {
                    log(&format!(
                        "sf daemon: the claim of {issue} failed, and the next tick tries again: \
                         the installation of {} cannot be read: {error}",
                        target.repository,
                    ));
                    return;
                }
            }
            // A repository at its limit: the next issue may be of another.
            if self
                .room(dispatch, repo, Some(&target.repository))
                .await
                .is_err()
            {
                continue;
            }
            // Rule 5 of 5.3: kept among the issues to claim, with nothing
            // written, until the queue is below its limit.
            let queued = queues.get(&repo).copied().unwrap_or_default();
            if let Some(full) = self
                .queue_full(dispatch, repo, &target.repository, queued)
                .await
            {
                let line = queue_line(&issue, &full);
                if self.passed.get(&key) != Some(&line) {
                    log(&line);
                    self.passed.insert(key, line);
                }
                continue;
            }
            // GH-23: an issue that a blocker holds back is passed over with
            // nothing written, and the next one is tried.
            let blockers = match dispatch
                .app
                .blockers(&target.repository, target.number)
                .await
            {
                Ok(blockers) => blockers.holding(),
                Err(error) => {
                    log(&format!(
                        "sf daemon: the claim of {issue} failed, and the next tick tries \
                         again: its blockers cannot be read: {error}"
                    ));
                    return;
                }
            };
            if !blockers.is_empty() {
                self.intake.take(&target);
                let line = passed_over_line(&issue, &blockers);
                if self.passed.get(&key) != Some(&line) {
                    log(&line);
                    self.passed.insert(key, line);
                }
                continue;
            }
            let mut others = Vec::new();
            let mut existed = false;
            let mut policy = None;
            // 4.3: at the daemon's start, and then where it is due.
            let probing = if self.probed.contains(&repo) {
                run::Probing::WhenDue
            } else {
                run::Probing::Always
            };
            let claimed = flights::caught(run::claim(
                dispatch.driver,
                dispatch.app,
                dispatch.store,
                dispatch.config,
                &target,
                (dispatch.triple, dispatch.clock, &mut *ids, probing),
                (&mut others, &mut existed, &mut policy),
            ))
            .await;
            // Every claim that ends with an outcome made or read the probe.
            if matches!(claimed, Ok(Ok(_))) {
                self.probed.insert(repo);
            }
            // 8.3: the policy that this claim read holds from the next.
            if let Some(limits) = policy {
                self.policies.insert(repo, limits);
            }
            let claimed = match claimed {
                Ok(claimed) => claimed,
                Err(panic) => {
                    // ORCH-5: not claimed again until the issue changes.
                    self.intake.take(&target);
                    log(&format!(
                        "sf daemon: the claim of {issue} panicked: {panic}. Every other run \
                         goes on, and the issue is not claimed again until it changes (ORCH-5, \
                         19.3)"
                    ));
                    continue;
                }
            };
            // 16.3: the claim found the policy at a newer head invalid, and
            // the issue is claimed once a valid one stands there.
            if let Ok(Outcome::Ended(run::Ended::Policy { commit, fault })) = &claimed {
                self.heads
                    .invalid(&name, commit.clone(), fault.clone(), log);
                continue;
            }
            if claimed.is_ok() {
                self.intake.take(&target);
            }
            match claimed {
                // 8.2, step 1: no run row and nothing on GitHub, and the
                // next issue is tried.
                Ok(outcome @ Outcome::Ended(_)) => {
                    let line = outcome_line(&issue, &outcome);
                    if self.passed.get(&key) != Some(&line) {
                        log(&line);
                        self.passed.insert(key, line);
                    }
                }
                // A run of the issue that holds no slot, which the
                // reconcile reads.
                Ok(Outcome::Exists { .. }) => {}
                Ok(Outcome::Claimed { run, stage, branch }) => {
                    self.passed.remove(&key);
                    self.slots.insert(run, repo);
                    log(&claimed_line(&issue, run, stage, &branch));
                    drives.push((run, issue));
                }
                // A write of the claim stopped the run (ORCH-11), which
                // takes its slot on the next tick.
                Ok(outcome) => {
                    log(&outcome_line(&issue, &outcome));
                    return;
                }
                Err(error) => {
                    log(&format!(
                        "sf daemon: the claim of {issue} failed, and the next tick tries again: \
                         {error}"
                    ));
                    return;
                }
            }
        }
    }

    /// Logs `line`, which says why the issue `target` is passed over and
    /// kept among those to claim, once for as long as it reads the same.
    fn pass_over(&mut self, log: &dyn Fn(&str), target: &run::Target, line: String) {
        let key = (target.repository.to_string(), target.number);
        if self.passed.get(&key) != Some(&line) {
            log(&line);
            self.passed.insert(key, line);
        }
    }

    /// Whether the limits of 8.3 leave room for one more run that holds a
    /// slot in the repository `repo`, which is `repository` where the driver
    /// knows it: `Err` with what is full where they do not. The limit of
    /// the repository is the lower of the operator's and its policy's
    /// (CFG-1), as [`Ticks::limits`] reads the policy.
    async fn room(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: RepoId,
        repository: Option<&Repository>,
    ) -> Result<(), String> {
        let slots = &dispatch.config.limits.slots;
        let global = slots.global.get();
        let holding = self.slots.len() as u64;
        if holding >= global {
            return Err(format!(
                "{holding} run(s) hold a slot, and the global limit is {global}"
            ));
        }
        let policy = self.limits(dispatch, repo, repository).await.slots;
        let limit = lowered(slots.per_repository, policy);
        let in_repository = self.slots.values().filter(|held| **held == repo).count() as u64;
        if in_repository >= limit {
            return Err(format!(
                "{in_repository} run(s) of its repository hold a slot, and its limit is {limit}"
            ));
        }
        Ok(())
    }
}

impl Ticks {
    /// Why no issue of the repository `repo`, which is `repository`, may be
    /// claimed, where `queued` of its runs await human review and its queue
    /// is at its limit (8.3, rule 5 of 5.3), or `None` where it is below.
    /// The limit is the lower of the operator's and its policy's (CFG-1),
    /// as [`Ticks::limits`] reads the policy.
    async fn queue_full(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: RepoId,
        repository: &Repository,
        queued: u64,
    ) -> Option<String> {
        let operator = dispatch.config.limits.review_queue.per_repository;
        let policy = self
            .limits(dispatch, repo, Some(repository))
            .await
            .review_queue;
        let limit = lowered(operator, policy);
        (queued >= limit).then(|| {
            format!(
                "{queued} pull request(s) of its repository await human review, and the limit \
                 of its review queue is {limit}"
            )
        })
    }

    /// The `[limits]` of the policy of the repository `repo`, which is
    /// `repository` where the driver knows it, for the limits of 8.3 that it
    /// lowers (CFG-1): as the last claim in it read them, or as the daemon
    /// reads them at the head of its default branch where none has yet.
    /// Where that read fails, or the repository is not known, the policy
    /// lowers none on this tick, and the operator's limits hold.
    async fn limits(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: RepoId,
        repository: Option<&Repository>,
    ) -> policy::Limits {
        if let Some(limits) = self.policies.get(&repo) {
            return limits.clone();
        }
        let Some(repository) = repository else {
            return policy::Limits::default();
        };
        // 16.3: as the last tick read the policy at the head.
        if let Some(limits) = self.heads.limits(&repository.to_string()) {
            return limits.clone();
        }
        match dispatch.driver.policy_limits(repository).await {
            Ok(limits) => self.policies.entry(repo).or_insert(limits).clone(),
            Err(error) => {
                (dispatch.log)(&format!(
                    "sf daemon: the policy of {repository} cannot be read for the limits of 8.3 \
                     that it lowers, so the operator's hold on this tick: {error}"
                ));
                policy::Limits::default()
            }
        }
    }
}

impl Ticks {
    /// The run of `row`, which holds the slot, with its issue as the log
    /// names it, where its backoff lets it be driven at `now` (8.6): its
    /// time has come, and the engine was told so, or it has none. `None`
    /// where it waits, which is logged once for each time that it waits for.
    fn due(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        row: &RunRow,
        now: std::time::SystemTime,
    ) -> Option<(RunId, String)> {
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
    /// What stops the repository of the id `repo` (13.7): its stop, a
    /// check of it that failed, or, where the driver has not read its id,
    /// [`Stopped::Unknown`], since no check can then be told to hold it.
    fn stop_of(&self, repo: RepoId) -> Option<Stopped> {
        match self.driver.known(repo) {
            Some(repository) => self.stops.stop_of(&repository),
            None => Some(Stopped::Unknown),
        }
    }

    /// The repository of the id `repo`, where the driver has read it.
    fn repository_of(&self, repo: Option<RepoId>) -> Option<Repository> {
        repo.and_then(|repo| self.driver.known(repo))
    }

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

    /// Drives the run `run` of the issue `target` as far as it goes, after
    /// the fetch of the advisory database into `data_dir` (VAL-1a), and logs
    /// where it came to. It goes on beside the drives of other runs, and a
    /// Transient failure of its own calls alone arms its backoff (8.6).
    async fn drive(
        &self,
        run: RunId,
        target: String,
        sessions: &Sessions<'_>,
        data_dir: &std::path::Path,
        tokens: Tokens,
    ) {
        let log = self.log;
        // 13.7: the cut of the kill switch, which a shutdown cancels too.
        let shutdown = &tokens.cut;
        let fetched = {
            // VAL-1a: one clone, fetched by one run at a time.
            let _fetching = self.advisory.lock().await;
            run::fetch_advisory(sessions, data_dir, self.timer.wall(), shutdown).await
        };
        match fetched {
            advisory::Fetched::Interrupted => return,
            advisory::Fetched::Failed(failure) => {
                log(&daemon_text(&failure.text()));
            }
            advisory::Fetched::Recent | advisory::Fetched::Updated => {}
        }
        let (went, exhausted) = counted(async {
            let mut going = Going {
                switch: Some(tokens.clone()),
                ..Going::on_deadlines(self.timer.wall())
            };
            let mut went = run::go_on(self.driver, run, &mut going).await;
            // 8.2: a claim that the drive completed goes on at `implement`.
            if let Ok(Outcome::Claimed { stage, branch, .. }) = &went {
                log(&claimed_line(&target, run, *stage, branch));
                if self.driver.shut_down() {
                    return None;
                }
                went = run::go_on(self.driver, run, &mut going).await;
            }
            Some(went)
        })
        .await;
        let shut = self.driver.shut_down();
        match went {
            None => {}
            // CLI-4: `sf cancel` or `sf retry` cut it.
            Some(Ok(Outcome::Interrupted {
                run: Some(run),
                stage: Some(stage),
                ..
            })) if !shut && let Some(ask) = self.asks.cut_by(run) => {
                log(&format!(
                    "sf daemon: run {} of {target}: `{}` interrupted it at the stage `{}`, which \
                     it keeps with no round and no failure counted, and the daemon makes the {} \
                     on its next turn (CLI-4)",
                    run_id_text(run),
                    ask.command(),
                    stage.name(),
                    ask.name(),
                ));
            }
            // 13.7: the hold of its repository cut it.
            Some(Ok(Outcome::Interrupted {
                run: Some(run),
                stage: Some(stage),
                ..
            })) if !shut && let Some(cause) = self.stops.cut_by(run) => {
                log(&stop::interrupted_line(
                    &target,
                    run,
                    stage,
                    cause,
                    tokens.cut.is_cancelled(),
                ));
            }
            // 13.7: `sf pause` interrupted it, or the drain stopped it at its
            // checkpoint.
            Some(Ok(Outcome::Interrupted {
                run: Some(run),
                stage: Some(stage),
                ..
            })) if !shut && tokens.halted() => {
                log(&switched_line(
                    &target,
                    run,
                    stage,
                    tokens.cut.is_cancelled(),
                ));
            }
            // 8.3: no shutdown, so the plan-limit pause interrupted it.
            Some(Ok(Outcome::Interrupted {
                run: Some(run),
                stage: Some(stage),
                ..
            })) if !shut => {
                log(&plan::interrupted_line(&target, run, stage.name()));
            }
            Some(Ok(outcome)) => log(&outcome_line(&target, &outcome)),
            Some(Err(error)) => match backoff::transient(exhausted) {
                Some(limit) => self.back_off(run, &target, limit, &error),
                None => log(&format!(
                    "sf daemon: run {} of {target} keeps its stage, which the next tick starts \
                     over (ORCH-8): {error}",
                    run_id_text(run),
                )),
            },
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

/// Records in the store the change of the kill switch `switch` that it
/// does not record yet, and logs it (13.7). A record that fails is logged,
/// and tried again at the next change and at the shutdown.
fn record(dispatch: &Dispatch<'_, '_>, switch: &Switch) {
    let Some((change, stop)) = switch.unrecorded() else {
        return;
    };
    let log = dispatch.log;
    match dispatch.store.record_dispatch(stop) {
        Ok(()) => {
            switch.recorded(change);
            log(&switch_line(stop, "and the store records it"));
        }
        Err(error) => log(&format!(
            "sf daemon: the stop of the dispatch cannot be recorded in the store, so a restart \
             would not find it: {error} (13.7)"
        )),
    }
}

/// The line that says what the kill switch holds, `stop`, `how` it is
/// known (13.7).
fn switch_line(stop: Option<factory_store::DispatchStop>, how: &str) -> String {
    match stop {
        None => {
            format!("sf daemon: dispatch resumes, {how}: each run goes on from its stage (13.7)")
        }
        Some(stop) => {
            let what = match stop.stopped {
                factory_store::Stopped::Paused => {
                    "each stage execution under way is interrupted through the stop sequence"
                }
                factory_store::Stopped::Draining => {
                    "each stage execution under way goes on to its checkpoint"
                }
            };
            format!(
                "sf daemon: dispatch is {} since {}, {how}: no issue is claimed and no stage \
                 starts until `sf resume`, {what}, and the reconcile goes on (13.7)",
                stop.stopped.key(),
                plan::when(stop.since),
            )
        }
    }
}

/// The line that says that the kill switch stopped the drive of run `run`
/// of the issue `target` at the stage `stage`: `sf pause` interrupted it
/// where `paused`, and a drain stopped it at its checkpoint otherwise
/// (13.7).
fn switched_line(target: &str, run: RunId, stage: Stage, paused: bool) -> String {
    let how = if paused {
        "`sf pause` interrupted it at the stage"
    } else {
        "the drain stopped it at its checkpoint, at the start of the stage"
    };
    format!(
        "sf daemon: run {} of {target}: {how} `{}`, which it keeps with no round and no failure \
         counted, and it goes on from there after `sf resume` (13.7)",
        run_id_text(run),
        stage.name(),
    )
}

/// The line that says that the issue `target` is passed over for what
/// `holding` names (GH-23).
fn passed_over_line(target: &str, holding: &[String]) -> String {
    format!(
        "sf daemon: {target} is passed over: it is blocked by {} (rule 3 of 5.3). It keeps \
         `state:ready`, and is read again when a poll lists it or the next resync finds it \
         (GH-18, GH-19)",
        holding.join("; "),
    )
}

/// The limit of a repository where the operator's is `operator` and its
/// policy's `policy`: the lower of the two, and the operator's where the
/// policy names none (CFG-1).
fn lowered(operator: Limit, policy: Option<Limit>) -> u64 {
    let operator = operator.get();
    policy.map_or(operator, |policy| policy.get().min(operator))
}

/// The line that says that the issue `target` is passed over because the
/// review queue of its repository is `full` (rule 5 of 5.3, 8.3).
fn queue_line(target: &str, full: &str) -> String {
    format!(
        "sf daemon: {target} is passed over: {full} (rule 5 of 5.3, 8.3). It keeps \
         `state:ready`, nothing is written to it, and it is claimed once the queue is below \
         the limit"
    )
}

/// The line that says that the issue `target` is passed over while the
/// plan-limit pause holds, until `until` (8.3).
fn plan_line(target: &str, until: Timestamp) -> String {
    format!(
        "sf daemon: {target} is passed over: the pause for the limit of the plan holds until {}. \
         It keeps `state:ready`, nothing is written to it, and the first dispatch after the \
         pause claims it (8.3)",
        plan::when(until),
    )
}

/// The line that says that the issue `target`, the dashboard issue of its
/// repository, is passed over (5.2, 15.5).
fn dashboard_line(target: &str) -> String {
    format!(
        "sf daemon: {target} is the dashboard issue of its repository, which is no work item, \
         so it is not claimed (5.2, 15.5)"
    )
}

/// The line that says that the issue `target` is passed over while a
/// daily limit holds its repository (BUD-2).
fn daily_line(target: &str) -> String {
    format!(
        "sf daemon: {target} is passed over: a daily limit holds its repository until the next \
         UTC day (BUD-2, 8.3). It keeps `state:ready`, nothing is written to it, and it is \
         claimed once the next UTC day begins"
    )
}

/// The line that says that the issue `target` is passed over while the
/// content budget of its installation is nearly used (GH-16).
fn budget_line(target: &str) -> String {
    format!(
        "sf daemon: {target} is passed over: the content budget of the installation of its \
         repository is nearly used in the last hour (GH-16, 8.3). It keeps `state:ready`, \
         nothing is written to it, and it is claimed once the hour has moved on; the writes of \
         the runs under way are still sent"
    )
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
        budget: Budget::DEFAULT,
        shutdown: CancellationToken::new(),
        log: &log,
    };
    let ended = runtime.block_on(signalled(&config, inputs));
    if let Ended::Refused(error) = &ended {
        eprintln!("sf daemon: {error}");
    }
    ended.exit_code()
}
