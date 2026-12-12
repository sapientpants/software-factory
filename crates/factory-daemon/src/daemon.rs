//! `sf daemon` (CLI-3, 8.3, 8.4), as far as this build has made it: the
//! start of 8.4 and the reconcile of 7.7 on every tick, with the actions
//! that ORCH-9 gives each row. It claims nothing and starts no stage
//! execution.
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
//! - **The tick** (8.3, its first step). At once and then every
//!   [`INTERVAL`] (GH-18), each non-terminal run of the store is read as
//!   ORCH-9 says, and the rows of 7.7 that the read finds are answered in
//!   the order of that table, as the driver's read answers them for
//!   `sf run`: a merged pull request finishes the run with the writes of
//!   step 4 of 12.3, a closed issue or `state:triage` cancels it, and
//!   `state:ready` on it is removed. A run that a row stops keeps its stage
//!   and is logged, and its report goes into its status comment as the last
//!   error, once: a tick that finds the same stop again writes nothing and
//!   logs nothing (GH-16). A read that fails leaves the run as it was and
//!   writes nothing, and the next tick reads again (ORCH-9). A run at the
//!   stage `claim` is not read: the claim is completed by the dispatch that
//!   claims, which this build does not have, and the run is logged once.
//! - **What it leaves.** The test-merge of 12.3 on every tick, the review
//!   that starts a round, and every stage execution are not made: a run
//!   that goes on stays at the start of its stage.
//! - **The shutdown** (19.3). SIGINT and SIGTERM cancel
//!   [`Inputs::shutdown`]. No activity is live during a tick, so the tick
//!   in flight is dropped as a kill would end it, and the next start reads
//!   again (ORCH-7). The store, and with it the lock, is released before
//!   [`daemon`] returns.

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_agent::session::Token;
use factory_core::config::OperatorConfig;
use factory_core::engine::{Clock, RunId, Stage};
use factory_core::literal_scan::Scan;
use factory_github::timer::{SystemTimer, Timer};
use factory_sandbox::Sandbox;
use factory_store::{SqliteStore, Store as _};
use tokio_util::sync::CancellationToken;

use crate::run::driver::{Driver, Parts};
use crate::run::{self, Outcome, Settled, SystemClock, reap, run_id_text};
use crate::sandbox_exec;

/// The interval of the tick: that of the poll of GH-18, 30 s *(tunable)*.
pub const INTERVAL: Duration = Duration::from_secs(30);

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
    /// The backend that reaps a live activity (8.4, step 2).
    pub sandbox: Result<&'a dyn Sandbox, &'a str>,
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
        sandbox,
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
    // The driver is given nothing to run a stage with: the daemon of this
    // build reads and answers, and starts no stage execution.
    let driver = Driver::new(Parts {
        app: &app,
        store: &store,
        config,
        clock,
        triple: None,
        token: token.as_ref(),
        sessions: None,
        shutdown: &shutdown,
        timer: timer.as_ref(),
    });
    log(&format!(
        "sf daemon: started on the store {}, reading every non-terminal run every {} s \
         (GH-18)",
        data_dir.display(),
        interval.as_secs_f64(),
    ));
    let mut ticks = Ticks::default();
    loop {
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = ticks.tick(&driver, &store, log) => {}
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
    reaped.text().replacen("sf run: ", "sf daemon: ", 1)
}

/// What the ticks of one daemon remember of the runs that they read.
#[derive(Debug, Default)]
struct Ticks {
    /// The stop that the last read of each run came to, which its status
    /// comment and the log hold already.
    reported: HashMap<RunId, Outcome>,
    /// The runs at `claim` that were logged as not read.
    left: HashSet<RunId>,
}

impl Ticks {
    /// One tick: the read of ORCH-9 for each non-terminal run of `store`,
    /// and its answer.
    async fn tick(&mut self, driver: &Driver<'_>, store: &SqliteStore, log: &dyn Fn(&str)) {
        let runs = match store.active_runs() {
            Ok(runs) => runs,
            Err(error) => {
                log(&format!(
                    "sf daemon: the store cannot be read, so no run is read on this tick: \
                     {error}"
                ));
                return;
            }
        };
        self.reported
            .retain(|run, _| runs.iter().any(|row| row.id == *run));
        self.left
            .retain(|run| runs.iter().any(|row| row.id == *run));
        for row in runs {
            let run = row.id;
            let issue = format!(
                "issue #{} of repository {}",
                row.issue.number, row.issue.repo.0
            );
            if row.stage == Stage::Claim {
                if self.left.insert(run) {
                    log(&format!(
                        "sf daemon: run {} of {issue} stands at the stage `claim`, whose \
                         writes the claim completes, so it is not read (8.2)",
                        run_id_text(run),
                    ));
                }
                continue;
            }
            let settled = driver.settle(run, self.reported.get(&run)).await;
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
                Err(error) => log(&format!(
                    "sf daemon: run {} of {target} keeps the stage `{}`, and nothing is \
                     written: {error}. The next tick reads again (ORCH-9)",
                    run_id_text(run),
                    row.stage.name(),
                )),
            }
        }
    }
}

/// The line that the daemon logs of `outcome`, for the issue `target`.
fn outcome_line(target: &str, outcome: &Outcome) -> String {
    let text = run::outcome_text(target, outcome);
    text.trim_end().replacen("sf run: ", "sf daemon: ", 1)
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
    let log = |line: &str| eprintln!("{line}");
    let inputs = Inputs {
        api: factory_github::gateway::API,
        timer: Arc::new(SystemTimer::default()),
        clock: &SystemClock,
        sandbox: backend.as_ref().map(AsRef::as_ref).map_err(String::as_str),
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
