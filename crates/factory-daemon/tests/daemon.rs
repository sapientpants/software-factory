//! `sf daemon` against `fake-github` (CLI-3, 8.4, 7.7, ORCH-9, 19.3): the
//! store lock that admits one process, the reap before the first tick, and
//! on every tick the read of each non-terminal run with the answer that
//! ORCH-9 gives what it found, a stop logged and written once, a cancel with
//! nobody running a command, a read that fails and is made again, and the
//! shutdown on SIGTERM during a tick. The finish of a run whose pull request
//! is merged is in `run_implement`, which can bring a run to `human_review`.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::future::Future;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use factory_core::config::{OperatorConfig, SandboxLevel};
use factory_core::dashboard;
use factory_core::ecosystem::{Ecosystem as _, HostTriple, Rust};
use factory_core::engine::{
    ActivityId, Clock, IdGen, IssueKey, RunId, RunStatus, Stage, Timestamp,
};
use factory_core::labels::LABELS;
use factory_daemon::daemon::{self, Ended};
use factory_daemon::run::implement::{self, Agent, Sessions};
use factory_daemon::run::{self, Inputs, Outcome, Target};
use factory_git::GitCli;
use factory_github::app::Repository;
use factory_github::gateway::Budget;
use factory_github::permissions::TABLE;
use factory_github::timer::{SystemTimer, Timer};
use factory_sandbox::{
    BoxFuture, Sandbox, SandboxCaps, SandboxInstance, SandboxPolicy, SandboxRecord,
};
use factory_store::{
    ActivityWrite, NewActivity, NewEvent, RunRow, SqliteStore, Store as _, StoreError, Transition,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{
    Actor, Change, Entry, FakeGitHub, Recorded, Refusal, StoredIssue,
};
use factory_testkit::timer::FakeTimer;
use serde_json::json;
use tokio_util::sync::CancellationToken;

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
const CLAIMED_AT: Timestamp = Timestamp(1_764_000_000_000);

const POLICY: &str = "schema_version = 1\necosystem = \"rust\"\n\
    [models]\nimplement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
    [stages]\nplan = false\n\
    [verify]\ncommands = [\"make test\"]\n\
    [tools]\nnextest = \"0.9.105\"\n";

const TOOLCHAIN: &str = "[toolchain]\nchannel = \"1.100.0\"\n";

const PRICE: &str = "[prices.\"claude-opus-5-5\"]\ninput = 4.0\noutput = 20.0\n\
    cache_read = 0.2\ncache_write_5m = 5.0\ncache_write_1h = 8.0\n";

const BODY: &str = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n\
    - AC-1 (test): WHEN x THE SYSTEM SHALL y.\n";

/// A token value as long as the scan asks, and made up.
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";

/// The interval of the tick in these tests.
const INTERVAL: Duration = Duration::from_millis(10);

/// The longest that a condition of a test is waited for.
const PATIENCE: Duration = Duration::from_secs(20);

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        CLAIMED_AT
    }
}

/// Run ids that rise from the one given.
struct Rising(u128);

impl IdGen for Rising {
    fn run_id(&mut self) -> RunId {
        self.0 += 1;
        RunId(self.0)
    }
}

/// A backend whose reap destroys nothing and succeeds; no test of this file
/// creates an instance of it.
struct Reaps;

impl Sandbox for Reaps {
    fn capabilities(&self) -> SandboxCaps {
        SandboxCaps::default()
    }

    fn create<'a>(
        &'a self,
        _run: RunId,
        _policy: &'a SandboxPolicy,
    ) -> BoxFuture<'a, Result<Box<dyn SandboxInstance>, factory_sandbox::Error>> {
        panic!("the daemon of this build starts no stage execution")
    }

    fn reap<'a>(
        &'a self,
        _record: &'a SandboxRecord,
    ) -> BoxFuture<'a, Result<(), factory_sandbox::Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// A scratch directory, `fake-github` with the scratch repository fit for
/// the factory, and the operator.
struct World {
    dir: PathBuf,
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
    operator: Actor,
    key: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn executable(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn committed() -> Vec<(&'static str, Entry<'static>)> {
    vec![
        ("AGENTS.md", Entry::File(b"# Agents\n")),
        (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
        (Rust.toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ("src/lib.rs", Entry::File(b"")),
    ]
}

/// The lines of a daemon's log.
#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn push(&self, line: &str) {
        self.0.lock().unwrap().push(line.to_owned());
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    /// The lines that hold `text`.
    fn holding(&self, text: &str) -> Vec<String> {
        self.lines()
            .into_iter()
            .filter(|line| line.contains(text))
            .collect()
    }
}

impl World {
    fn new(test: &str) -> Self {
        // Below `/tmp`, whatever `TMPDIR` says: the path of the daemon's
        // socket has to be short enough for a socket (CLI-2).
        let dir = Path::new("/tmp").join(format!("sf-daemon-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = MadeUpKey::generate();
        let file = dir.join("app-key.pem");
        std::fs::write(&file, &key.private_pem).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let fake = FakeGitHub::start().unwrap();
        let table: Vec<_> = TABLE
            .iter()
            .map(|(key, level)| (*key, level.as_str()))
            .collect();
        fake.add_app(APP, "sf-scratch-app", &key, &table);
        fake.install(APP, &[SCRATCH], &table);
        for label in LABELS {
            fake.add_label(SCRATCH, label);
        }
        fake.commit(SCRATCH, &committed());
        let operator = Actor::user("sapientpants", 305_936);
        fake.set_role(SCRATCH, &operator, "admin");
        Self {
            dir,
            fake,
            timer: Arc::new(FakeTimer::new(0.5)),
            operator,
            key: file,
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn config(&self) -> OperatorConfig {
        let toolchains = self.dir.join("toolchains");
        let tools = self.dir.join("tools");
        let directory = toolchains.join("1.100.0-x86_64-unknown-linux-gnu");
        let lookup = Rust.toolchain(TOOLCHAIN.as_bytes(), HOST).unwrap();
        for program in &lookup.programs {
            executable(&directory.join(program));
        }
        std::fs::create_dir_all(directory.join("lib/rustlib")).unwrap();
        std::fs::write(
            directory.join("lib/rustlib/components"),
            "rust-std-x86_64-unknown-linux-gnu\n",
        )
        .unwrap();
        executable(&tools.join("nextest/0.9.105/bin/nextest"));
        let token_file = self.dir.join("token");
        std::fs::write(&token_file, format!("{TOKEN}\n")).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let text = format!(
            "schema_version = 1\ndata_dir = {:?}\ntools_dir = {tools:?}\n\
             [credentials]\nsubscription_token_file = {token_file:?}\n\
             [sandbox]\nlevel = \"process\"\n\
             [github]\napp_id = {APP}\nprivate_key_file = {:?}\n\
             [ecosystem.rust]\ntoolchains_dir = {toolchains:?}\n{PRICE}\
             [[repository]]\nname = \"{SCRATCH}\"\nreview = false\n",
            self.data_dir(),
            self.key,
        );
        OperatorConfig::parse(text.as_bytes()).unwrap()
    }

    fn change(&self, number: u64, change: Change<'_>) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
        self.fake
            .change_issue(SCRATCH, number, Some(&self.operator), change);
    }

    /// `sf run` on the issue `number`, with run ids from `ids`.
    async fn sf_run(&self, number: u64, ids: &mut dyn IdGen) -> run::Report {
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        run::run(
            &self.config(),
            &target,
            Inputs {
                api: self.fake.url(),
                timer: self.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids,
                sessions: None,
                shutdown: CancellationToken::new(),
            },
        )
        .await
    }

    /// An issue of the operator's, approved and claimed by `sf run`, whose
    /// run then stands at `implement`: its row.
    async fn claimed(&self, title: &str, ids: &mut dyn IdGen) -> (u64, RunRow) {
        let number = self
            .fake
            .open_issue(SCRATCH, Some(&self.operator), title, BODY);
        self.change(number, Change::Label("state:ready"));
        let report = self.sf_run(number, ids).await;
        let Outcome::Claimed { run, .. } = report.outcome else {
            panic!("{}", report.text());
        };
        let row = self.row(run);
        assert_eq!(row.stage, Stage::Implement);
        (number, row)
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.data_dir()).unwrap()
    }

    fn row(&self, run: RunId) -> RunRow {
        self.store().run(run).unwrap().unwrap()
    }

    /// Every request that writes to GitHub: neither a read, nor the mint of
    /// a token, nor a GraphQL query, nor a write of the dashboard issue,
    /// which [`World::dashboard_writes`] gives.
    fn writes(&self) -> Vec<String> {
        self.writes_where(|request, boards| !is_dashboard_write(request, boards))
    }

    /// Every request that writes to GitHub: neither a read, nor the mint of
    /// a token, nor a GraphQL query.
    fn all_writes(&self) -> Vec<String> {
        self.writes_where(|_, _| true)
    }

    /// The writes of the dashboard issue (15.5): its create and each edit
    /// of it.
    fn dashboard_writes(&self) -> Vec<String> {
        self.writes_where(is_dashboard_write)
    }

    /// The requests that write to GitHub, as [`World::all_writes`] gives
    /// them, that `keep` keeps, given the numbers of the dashboard issues.
    fn writes_where(&self, keep: impl Fn(&Recorded, &[u64]) -> bool) -> Vec<String> {
        let boards: Vec<u64> = self.dashboards().iter().map(|issue| issue.number).collect();
        self.fake
            .requests()
            .into_iter()
            .filter(|request| {
                request.method != "GET"
                    && !request.path.ends_with("/access_tokens")
                    && request.path != "/graphql"
                    && keep(request, &boards)
            })
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }

    /// The dashboard issues of the scratch repository: the issues whose body
    /// starts with the marker of 15.5.
    fn dashboards(&self) -> Vec<StoredIssue> {
        self.fake
            .issues(SCRATCH)
            .into_iter()
            .filter(|issue| dashboard::is_dashboard(&issue.body))
            .collect()
    }

    /// How many times the head of the work branch of `number` was read:
    /// once by each read of ORCH-9.
    fn reads(&self, number: u64) -> usize {
        let path = format!("/repos/{SCRATCH}/git/ref/heads/factory/issue-{number}");
        self.fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET" && request.path == path)
            .count()
    }

    /// How many polls of GH-18 the daemon sent.
    fn polls(&self) -> usize {
        let path = format!("/repos/{SCRATCH}/issues?state=all&sort=updated&since=");
        self.fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET" && request.path.starts_with(&path))
            .count()
    }

    /// The daemon on this world with `sandbox`, the gateway's timer
    /// `timer` and `log`, until `shutdown` is cancelled.
    async fn daemon(
        &self,
        sandbox: Result<&dyn Sandbox, &str>,
        timer: Arc<dyn Timer>,
        shutdown: CancellationToken,
        log: &Log,
    ) -> Ended {
        let push = |line: &str| log.push(line);
        daemon::daemon(
            &self.config(),
            daemon::Inputs {
                api: self.fake.url(),
                timer,
                clock: &FixedClock,
                triple: Some(HOST),
                ids: &mut Rising(0x0190_0000_0000_7000_8000_0000_0000_9000),
                sandbox,
                sessions: None,
                interval: INTERVAL,
                budget: Budget::DEFAULT,
                shutdown,
                log: &push,
            },
        )
        .await
    }

    /// The daemon on this world beside `test`, which is given the token that
    /// shuts it down and cancels it when it is done: how the daemon ended,
    /// and what `test` came to.
    async fn beside<T>(
        &self,
        log: &Log,
        test: impl AsyncFnOnce(CancellationToken) -> T,
    ) -> (Ended, T) {
        let shutdown = CancellationToken::new();
        let daemon = self.daemon(Ok(&Reaps), self.timer.clone(), shutdown.clone(), log);
        let test = async {
            let came = test(shutdown.clone()).await;
            shutdown.cancel();
            came
        };
        tokio::join!(daemon, test)
    }
}

/// Waits until `holds`, for no longer than [`PATIENCE`].
async fn until(what: &str, holds: impl Fn() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < PATIENCE, "{what} never came to hold");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Bounds `test` by [`PATIENCE`].
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE * 2, test).await.unwrap()
}

/// 8.2, CLI-3: the daemon is refused while another process holds the store
/// lock, and while it runs a `sf run` and a second daemon on the same store
/// are refused. It releases the lock when it shuts down.
#[tokio::test]
async fn the_store_lock_admits_one_process() {
    within(async {
        let world = World::new("lock");
        std::fs::create_dir_all(world.data_dir()).unwrap();
        let held = world.store();
        let log = Log::default();
        let ended = world
            .daemon(
                Ok(&Reaps),
                world.timer.clone(),
                CancellationToken::new(),
                &log,
            )
            .await;
        let Ended::Refused(error) = &ended else {
            panic!("{ended:?}");
        };
        assert!(error.contains("lock"), "{error}");
        assert_eq!(ended.exit_code(), std::process::ExitCode::FAILURE);
        assert!(world.fake.requests().is_empty());
        drop(held);

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("the first tick", || {
                    !log.holding("sf daemon: started").is_empty()
                })
                .await;
                assert!(matches!(
                    SqliteStore::open(&world.data_dir()),
                    Err(StoreError::Locked { .. })
                ));
                let report = world.sf_run(1, &mut Rising(0)).await;
                assert!(report.text().contains("lock"), "{}", report.text());
                let second = Log::default();
                let ended = world
                    .daemon(
                        Ok(&Reaps),
                        world.timer.clone(),
                        CancellationToken::new(),
                        &second,
                    )
                    .await;
                assert!(
                    matches!(&ended, Ended::Refused(error) if error.contains("lock")),
                    "{ended:?}"
                );
            })
            .await;
        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(ended.exit_code(), std::process::ExitCode::SUCCESS);
        // 19.3: the lock is released.
        drop(world.store());
    })
    .await;
}

/// 8.4, step 4: a store that cannot be read ends the daemon at its start,
/// which names `sf rebuild` and sends nothing to GitHub, and `sf rebuild`
/// does not write into it either: each says to move it aside.
#[tokio::test]
async fn a_store_that_cannot_be_read_names_sf_rebuild_and_is_not_written() {
    within(async {
        let world = World::new("corrupt");
        std::fs::create_dir_all(world.data_dir()).unwrap();
        let file = world.data_dir().join(factory_store::STORE_FILE);
        std::fs::write(
            &file,
            "no database, but a file of text that fills a page ".repeat(100),
        )
        .unwrap();
        let log = Log::default();

        let ended = world
            .daemon(
                Ok(&Reaps),
                world.timer.clone(),
                CancellationToken::new(),
                &log,
            )
            .await;

        let Ended::Refused(error) = &ended else {
            panic!("{ended:?}");
        };
        assert!(error.contains("sf rebuild"), "{error}");
        assert!(error.contains("move it aside"), "{error}");
        assert!(world.fake.requests().is_empty());

        let refused = factory_daemon::rebuild::rebuild(
            &world.config(),
            factory_daemon::rebuild::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
            },
        )
        .await
        .unwrap_err();
        assert!(refused.contains("cannot be read"), "{refused}");
        assert!(refused.contains("move it aside"), "{refused}");
        assert!(world.fake.requests().is_empty());
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("no database")
        );
    })
    .await;
}

/// Commits a live activity of `run`, the `seq`-th, as a `sf run` that was
/// killed leaves it (ORCH-8).
fn left_live(world: &World, run: RunId, seq: u64) {
    let tmp = world.dir.join(format!("tmp-{seq}"));
    world
        .store()
        .commit(
            Transition::event(NewEvent {
                run,
                at: CLAIMED_AT,
                kind: "activity_started".to_owned(),
                detail: "{}".to_owned(),
            })
            .with_activity(ActivityWrite::Start(NewActivity {
                id: ActivityId { run, seq },
                kind: Stage::Implement,
                sandbox: json!({ "level": "none", "tmp": tmp }).to_string(),
                process: None,
                model: None,
                started_at: CLAIMED_AT,
            })),
        )
        .unwrap();
}

/// 8.4, step 2, AG-18: before its first tick the daemon reaps every
/// activity that the store records as live and logs it; one that cannot be
/// reaped ends the daemon before any tick, and its row stays live.
#[tokio::test]
async fn every_live_activity_is_reaped_and_logged_before_the_first_tick() {
    within(async {
        let world = World::new("reap");
        let (number, row) = world.claimed("Title", &mut Rising(0)).await;
        left_live(&world, row.id, 4);
        let reads = world.reads(number);

        let log = Log::default();
        let ended = world
            .daemon(
                Err("no backend here"),
                world.timer.clone(),
                CancellationToken::new(),
                &log,
            )
            .await;
        let Ended::Refused(error) = &ended else {
            panic!("{ended:?}");
        };
        assert!(error.contains("no backend here"), "{error}");
        assert_eq!(world.store().live_activities().unwrap().len(), 1);
        assert_eq!(world.reads(number), reads);

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("a read", || world.reads(number) > reads).await;
            })
            .await;
        assert_eq!(ended, Ended::ShutDown);
        assert!(world.store().live_activities().unwrap().is_empty());
        let lines = log.lines();
        let reaped = lines
            .iter()
            .position(|line| line.contains("sf daemon: reaped stage execution 4"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let started = lines
            .iter()
            .position(|line| line.contains("sf daemon: started"))
            .unwrap();
        assert!(reaped < started, "{lines:#?}");
    })
    .await;
}

/// 7.7, ORCH-9, ORCH-11: a run that a row stops keeps its stage and is
/// named in the log; its report goes into the status comment once, and the
/// ticks that find the same stop again write nothing and log nothing. Once
/// the cause is gone, the log says so, and the run waits at its stage.
#[tokio::test]
async fn a_stop_is_logged_and_written_once_and_the_run_keeps_its_stage() {
    within(async {
        let world = World::new("stop");
        let (number, row) = world.claimed("Title", &mut Rising(0)).await;
        world.change(number, Change::Label("factory:hold"));
        let written = world.writes();
        let reads = world.reads(number);
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("three reads", || world.reads(number) >= reads + 3).await;
                world.change(number, Change::Unlabel("factory:hold"));
                until("the end of the stop", || {
                    !log.holding("is no longer stopped").is_empty()
                })
                .await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        let held = log.holding("factory:hold");
        assert_eq!(held.len(), 1, "{:#?}", log.lines());
        assert!(held[0].contains(&format!("{SCRATCH}#{number}")), "{held:?}");
        assert!(held[0].contains("keeps its stage"), "{held:?}");
        // One edit of the status comment, with the report as its last error.
        let edits: Vec<_> = world.writes()[written.len()..].to_vec();
        assert_eq!(edits.len(), 1, "{edits:?}");
        assert!(edits[0].starts_with("PATCH "), "{edits:?}");
        let row = world.row(row.id);
        assert_eq!(
            (row.stage, row.status),
            (Stage::Implement, RunStatus::Active)
        );
    })
    .await;
}

/// 7.7, ORCH-9: a closed issue and `state:triage` each cancel their run on
/// a tick, with nobody running a command, and the log names each.
#[tokio::test]
async fn a_closed_issue_and_triage_cancel_their_runs_with_no_command() {
    within(async {
        let world = World::new("cancel");
        let mut ids = Rising(0);
        let (closed, first) = world.claimed("First", &mut ids).await;
        let (triaged, second) = world.claimed("Second", &mut ids).await;
        world.change(closed, Change::Close);
        world.change(triaged, Change::Label("state:triage"));
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                // The daemon holds the store lock: the log is read.
                until("both cancels", || log.holding("cancelled").len() >= 2).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        for (run, number) in [(first.id, closed), (second.id, triaged)] {
            let row = world.row(run);
            assert_eq!(
                (row.stage, row.status),
                (Stage::Implement, RunStatus::Cancelled)
            );
            assert_eq!(
                log.holding(&format!("{SCRATCH}#{number}"))
                    .iter()
                    .filter(|line| line.contains("cancelled"))
                    .count(),
                1,
                "{:#?}",
                log.lines()
            );
            assert_eq!(
                world.fake.issue_labels(SCRATCH, number),
                if number == triaged {
                    vec!["state:triage".to_owned()]
                } else {
                    Vec::new()
                }
            );
        }
        assert_eq!(world.fake.issue_open(SCRATCH, triaged), Some(true));
    })
    .await;
}

/// SEC-7, 8.3: at a level below `hardened` the daemon says so once, claims
/// no issue that carries `state:ready` and starts no stage execution of a
/// run at `implement`; the reconcile goes on and cancels a run whose issue
/// was closed. The run at `implement`, whose issue the polls do not list,
/// is read by the resync of the first tick alone (GH-18).
#[tokio::test]
async fn below_hardened_nothing_is_dispatched_and_the_reconcile_goes_on() {
    within(async {
        let world = World::new("level");
        let mut ids = Rising(0);
        let (number, waiting) = world.claimed("Waits at implement", &mut ids).await;
        let (closed, cancelled) = world.claimed("Closed", &mut ids).await;
        world.change(closed, Change::Close);
        let approved = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Approved", BODY);
        world.change(approved, Change::Label("state:ready"));
        let written = world.writes();
        let reads = world.reads(number);
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("the cancel", || !log.holding("cancelled").is_empty()).await;
                // A few more ticks, which dispatch nothing.
                let polls = world.polls();
                until("more ticks", || world.polls() > polls + 2).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.reads(number), reads + 1, "{:#?}", log.lines());
        let refusals = log.holding("SEC-7");
        assert_eq!(refusals.len(), 1, "{:#?}", log.lines());
        assert!(
            refusals[0].contains("`process`") && refusals[0].contains("below `hardened`"),
            "{refusals:?}"
        );
        assert_eq!(
            world.row(cancelled.id).status,
            RunStatus::Cancelled,
            "the reconcile went on"
        );
        let row = world.row(waiting.id);
        assert_eq!(
            (row.stage, row.status),
            (Stage::Implement, RunStatus::Active)
        );
        assert_eq!(world.store().active_runs().unwrap().len(), 1);
        let issue = IssueKey {
            repo: waiting.issue.repo,
            number: approved,
        };
        assert!(
            world.store().issue_runs(issue).unwrap().is_empty(),
            "no run of the approved issue"
        );
        assert_eq!(world.fake.issue_labels(SCRATCH, approved), ["state:ready"]);
        // The cancel's writes alone; no claim's ref, label or comment.
        let issue_writes: Vec<_> = world.writes()[written.len()..]
            .iter()
            .filter(|write| {
                write.contains(&format!("issue-{approved}"))
                    || write.contains(&format!("issues/{approved}/"))
            })
            .cloned()
            .collect();
        assert!(issue_writes.is_empty(), "{issue_writes:?}");
        // The polls list it, and nothing reads it for a claim.
        assert!(
            world.fake.requests().iter().all(|request| {
                request.path != "/graphql"
                    || request
                        .body
                        .as_ref()
                        .and_then(|body| body.pointer("/variables/number"))
                        != Some(&json!(approved))
            }),
            "the approved issue was read for a claim"
        );
    })
    .await;
}

/// SEC-7: the level `none` is for the fake agent alone. A daemon given it
/// with the Claude agent says so once and claims no issue that carries
/// `state:ready`.
#[tokio::test]
async fn at_none_with_the_claude_agent_nothing_is_dispatched() {
    within(async {
        let world = World::new("none");
        let approved = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Approved", BODY);
        world.change(approved, Change::Label("state:ready"));
        let mut config = world.config();
        config.sandbox.level = SandboxLevel::None;
        let git = GitCli::new("/usr/bin/git");
        let remote = |_: &Repository| Err("no test fetches".to_owned());
        let log = Log::default();
        let push = |line: &str| log.push(line);
        let shutdown = CancellationToken::new();
        let mut ids = Rising(0);
        let daemon = daemon::daemon(
            &config,
            daemon::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
                triple: Some(HOST),
                ids: &mut ids,
                sandbox: Ok(&Reaps),
                sessions: Some(Sessions {
                    sandbox: Ok(&Reaps),
                    connect: implement::resolve,
                    git: &git,
                    remote: &remote,
                    agent: Agent::Claude { tested: &[] },
                    idle: Duration::from_secs(3_600),
                    batch_interval: Duration::ZERO,
                    advisory: None,
                }),
                interval: INTERVAL,
                budget: Budget::DEFAULT,
                shutdown: shutdown.clone(),
                log: &push,
            },
        );
        let watch = async {
            until("the refusal", || !log.holding("SEC-7").is_empty()).await;
            // A few ticks.
            tokio::time::sleep(INTERVAL * 10).await;
            shutdown.cancel();
        };
        let (ended, ()) = tokio::join!(daemon, watch);

        assert_eq!(ended, Ended::ShutDown);
        let refusals = log.holding("SEC-7");
        assert_eq!(refusals.len(), 1, "{:#?}", log.lines());
        assert!(
            refusals[0].contains("`none` is for the fake agent alone"),
            "{refusals:?}"
        );
        assert!(world.store().active_runs().unwrap().is_empty());
        assert_eq!(world.fake.issue_labels(SCRATCH, approved), ["state:ready"]);
        assert!(world.writes().is_empty(), "{:?}", world.writes());
    })
    .await;
}

/// ORCH-9, GH-18: a read that fails leaves the run as it was and writes
/// nothing; the next tick reads again and answers what it finds, also where
/// the poll no longer lists the issue.
#[tokio::test]
async fn a_read_that_fails_writes_nothing_and_the_next_tick_reads_again() {
    within(async {
        let world = World::new("read");
        let (number, row) = world.claimed("Title", &mut Rising(0)).await;
        world.change(number, Change::Label("state:triage"));
        // The change is final, and behind the watermark of the first tick.
        world.fake.advance(Duration::from_secs(2));
        world.timer.advance(Duration::from_secs(2));
        let written = world.writes();
        world.fake.refuse_once(
            "GET",
            &format!("/repos/{SCRATCH}/git/ref/heads/factory/issue-{number}"),
            &Refusal::new(403, &[], "Resource not accessible by integration"),
        );
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                // The daemon holds the store lock: the log is read.
                until("the cancel", || !log.holding("cancelled").is_empty()).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.row(row.id).status, RunStatus::Cancelled);
        let lines = log.lines();
        let failed = lines
            .iter()
            .position(|line| line.contains("The next tick reads again"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        assert!(lines[failed].contains("403"), "{}", lines[failed]);
        assert!(lines[failed].contains("keeps the stage `implement`"));
        let cancelled = lines
            .iter()
            .position(|line| line.contains("cancelled"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        assert!(failed < cancelled, "{lines:#?}");
        // The cancel's writes alone, the final status comment the last:
        // the failed read wrote nothing.
        let writes = world.writes()[written.len()..].to_vec();
        assert_eq!(writes.len(), 2, "{writes:?}");
        assert_eq!(
            writes[0],
            format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Ain-progress")
        );
        assert!(writes[1].starts_with("PATCH "), "{writes:?}");
    })
    .await;
}

/// 19.3, the row "End to end" of 19.4: a daemon that is sent SIGTERM during
/// a tick, whose read waits in the backoff of a Transient failure, shuts
/// down within 30 s and releases the lock, and exits with 0.
#[tokio::test]
async fn sigterm_during_a_tick_ends_the_daemon_in_time() {
    within(async {
        let world = World::new("sigterm");
        let (_, row) = world.claimed("Title", &mut Rising(0)).await;
        let written = world.writes();
        // The gateway's own timer: each retry waits for real (GH-14).
        world
            .fake
            .refuse_next(6, &Refusal::new(502, &[], "Bad Gateway"));
        let reads = world.fake.requests().len();
        let log = Log::default();
        let push = |line: &str| log.push(line);
        let config = world.config();
        let mut ids = Rising(0x0190_0000_0000_7000_8000_0000_0000_9000);
        let daemon = daemon::signalled(
            &config,
            daemon::Inputs {
                api: world.fake.url(),
                timer: Arc::new(SystemTimer::default()),
                clock: &FixedClock,
                triple: Some(HOST),
                ids: &mut ids,
                sandbox: Ok(&Reaps),
                sessions: None,
                interval: INTERVAL,
                budget: Budget::DEFAULT,
                shutdown: CancellationToken::new(),
                log: &push,
            },
        );
        let signal = async {
            until("a request of the tick", || {
                world.fake.requests().len() > reads
            })
            .await;
            let sent = Instant::now();
            factory_testkit::kill::sigterm(std::process::id()).unwrap();
            sent
        };
        let (ended, sent) = tokio::join!(daemon, signal);
        assert_eq!(ended, Ended::ShutDown);
        assert!(
            sent.elapsed() < Duration::from_secs(30),
            "{:?}",
            sent.elapsed()
        );
        assert!(!log.holding("released").is_empty(), "{:#?}", log.lines());
        // The tick in flight was dropped: nothing was written, and the run
        // keeps its stage.
        assert_eq!(world.writes(), written);
        assert_eq!(world.row(row.id).stage, Stage::Implement);
    })
    .await;
}

/// 8.2: a run at the stage `claim`, whose writes a refused label left, is
/// not read, and the log names it once however many ticks pass.
#[tokio::test]
async fn a_run_at_claim_is_logged_once_and_not_read() {
    within(async {
        let world = World::new("claim");
        let number = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Title", BODY);
        world.change(number, Change::Label("state:ready"));
        world.fake.refuse_once(
            "POST",
            &format!("/repos/{SCRATCH}/issues/{number}/labels"),
            &Refusal::new(403, &[], "Resource not accessible by integration"),
        );
        let report = world.sf_run(number, &mut Rising(0)).await;
        let run = world.store().active_runs().unwrap()[0].id;
        assert_eq!(world.row(run).stage, Stage::Claim, "{}", report.text());
        let requests = world.fake.requests().len();
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                // Ticks pass: the interval is 10 ms.
                tokio::time::sleep(Duration::from_millis(200)).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(log.holding("`claim`").len(), 1, "{:#?}", log.lines());
        // Nothing of the run is read: the requests are the start's alone.
        assert_eq!(world.reads(number), 0);
        assert!(
            world.fake.requests()[requests..]
                .iter()
                .all(|request| !request.path.contains(&format!("issues/{number}"))),
        );
        assert_eq!(world.row(run).stage, Stage::Claim);
    })
    .await;
}

/// The variable that has this test binary run [`daemon::main`].
const MAIN: &str = "SF_TEST_DAEMON_MAIN";

/// Every request that the daemon sent after the first `from`.
fn sent_after(world: &World, from: usize) -> Vec<String> {
    world.fake.requests()[from..]
        .iter()
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// GH-18, GH-19: the first tick resyncs, and reads every run. Once a second
/// has passed, so that what the claim wrote is final, `fake-github` receives
/// the poll and nothing else across the ticks on which nothing changed: no
/// issue, no run and no token is read. Each poll asks `since` the `Date` of
/// the last answer, set back by a second. Beside it each tick lists the open
/// issues that carry a stop (13.7), which here are none.
#[tokio::test]
async fn across_ticks_on_which_nothing_changed_only_the_poll_is_sent() {
    within(async {
        let world = World::new("quiet");
        let (number, _) = world.claimed("Waits at implement", &mut Rising(0)).await;
        world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Not approved", BODY);
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("the resync", || !log.holding("is resynced").is_empty()).await;
                // A second passes: what the claim wrote is final.
                world.fake.advance(Duration::from_secs(1));
                world.timer.advance(Duration::from_secs(1));
                let polls = world.polls();
                until("three polls", || world.polls() >= polls + 3).await;
                let from = world.fake.requests().len();
                let reads = world.reads(number);
                let polls = world.polls();
                until("three more polls", || world.polls() >= polls + 3).await;
                assert_eq!(world.reads(number), reads);
                let since = format!(
                    "since={}",
                    factory_testkit::fake_github::iso(world.fake.now() - daemon::SETBACK)
                );
                let sent = sent_after(&world, from);
                assert!(!sent.is_empty());
                let stops = format!(
                    "GET /repos/{SCRATCH}/issues?state=open&labels=factory%3Astop&per_page=100&page=1"
                );
                for request in &sent {
                    assert!(
                        *request == stops
                            || request.starts_with(&format!(
                                "GET /repos/{SCRATCH}/issues?state=all&sort=updated&{since}&"
                            )),
                        "{sent:#?}"
                    );
                }
                assert!(sent.contains(&stops), "{sent:#?}");
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        let resynced = log.holding("is resynced");
        assert_eq!(resynced.len(), 1, "{:#?}", log.lines());
        assert!(
            resynced[0].contains("2 open issues, of which 0 carry `state:ready`"),
            "{resynced:?}"
        );
    })
    .await;
}

/// GH-19: a change that the poll does not list, made in `fake-github`
/// behind the watermark, is found by the next resync, an hour by the
/// daemon's clock after the last: `state:triage` on the issue of a run then
/// cancels it, which no poll before did.
#[tokio::test]
async fn a_change_behind_the_watermark_is_found_by_the_next_resync() {
    within(async {
        let world = World::new("resync");
        let (number, row) = world.claimed("Triaged unseen", &mut Rising(0)).await;
        let log = Log::default();

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("the resync", || !log.holding("is resynced").is_empty()).await;
                world.fake.advance(Duration::from_secs(5));
                world.timer.advance(Duration::from_secs(5));
                let polls = world.polls();
                until("two polls", || world.polls() >= polls + 2).await;
                let behind = world.fake.now() - Duration::from_secs(3);
                world.fake.change_issue_at(
                    SCRATCH,
                    number,
                    Some(&world.operator),
                    Change::Label("state:triage"),
                    behind,
                );
                let polls = world.polls();
                until("three polls", || world.polls() >= polls + 3).await;
                assert!(log.holding("cancelled").is_empty(), "{:#?}", log.lines());

                world.fake.advance(daemon::RESYNC);
                world.timer.advance(daemon::RESYNC);
                until("the cancel", || !log.holding("cancelled").is_empty()).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(log.holding("is resynced").len(), 2, "{:#?}", log.lines());
        let lines = log.lines();
        let second = lines
            .iter()
            .rposition(|line| line.contains("is resynced"))
            .unwrap();
        let cancelled = lines
            .iter()
            .position(|line| line.contains("cancelled"))
            .unwrap();
        assert!(second < cancelled, "{lines:#?}");
        assert_eq!(world.row(row.id).status, RunStatus::Cancelled);
    })
    .await;
}

/// `sf daemon` exits with a failure where it cannot read the operator
/// configuration: the test binary runs [`daemon::main`] again as a process
/// of its own, with an empty `HOME`.
#[test]
fn main_fails_where_there_is_no_operator_configuration() {
    if std::env::var_os(MAIN).is_some() {
        let code = daemon::main();
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    let home = std::env::temp_dir().join(format!("sf-daemon-{}-main", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let code = runtime.block_on(async {
        let mut command = factory_daemon::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "main_fails_where_there_is_no_operator_configuration",
                "--exact",
            ])
            .env("HOME", &home)
            .env(MAIN, "1")
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        while process.next_line().await.unwrap().is_some() {}
        process.wait().await.unwrap().code()
    });
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(code, Some(1));
}

/// The variable that has this test binary run `rebuild::main`.
const REBUILD_MAIN: &str = "SF_TEST_REBUILD_MAIN";

/// `sf rebuild` without an operator configuration reads nothing and fails
/// (8.4).
#[test]
fn rebuild_main_fails_where_there_is_no_operator_configuration() {
    if std::env::var_os(REBUILD_MAIN).is_some() {
        let code = factory_daemon::rebuild::main(true);
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    let home = std::env::temp_dir().join(format!("sf-daemon-{}-rebuild-main", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let code = runtime.block_on(async {
        let mut command = factory_daemon::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "rebuild_main_fails_where_there_is_no_operator_configuration",
                "--exact",
            ])
            .env("HOME", &home)
            .env(REBUILD_MAIN, "1")
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        while process.next_line().await.unwrap().is_some() {}
        process.wait().await.unwrap().code()
    });
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(code, Some(1));
}

/// Whether `request` writes the dashboard issue, one of `boards`: its
/// create or an edit of it.
fn is_dashboard_write(request: &Recorded, boards: &[u64]) -> bool {
    (request.method == "POST"
        && request.path == format!("/repos/{SCRATCH}/issues")
        && request
            .body
            .as_ref()
            .and_then(|body| body["body"].as_str())
            .is_some_and(dashboard::is_dashboard))
        || boards
            .iter()
            .any(|board| request.path == format!("/repos/{SCRATCH}/issues/{board}"))
}

/// The `dashboards` row of the scratch repository, read from the store's
/// file, with its repository's id: none before a daemon wrote the
/// dashboard.
fn dashboard_row(world: &World) -> Option<(i64, Option<i64>, String)> {
    let db = rusqlite::Connection::open(world.data_dir().join(factory_store::STORE_FILE)).unwrap();
    db.query_row("SELECT repo_id, issue, state FROM dashboards", [], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .ok()
}

/// Sets the `dashboards` row of the scratch repository to a create that has
/// no result, recorded at `at`, as a daemon killed after it sent the create
/// leaves it (8.5).
fn creating_since(world: &World, at: Timestamp) {
    let db = rusqlite::Connection::open(world.data_dir().join(factory_store::STORE_FILE)).unwrap();
    let changed = db
        .execute(
            "UPDATE dashboards SET issue = NULL, state = 'pending', recorded_at = ?1",
            [at.0],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

impl World {
    /// The daemon until the dashboard of the scratch repository holds
    /// `text`, and a few ticks more.
    async fn until_dashboard(&self, log: &Log, text: &str) -> Ended {
        let (ended, ()) = self
            .beside(log, async |_| {
                until("the dashboard", || {
                    self.dashboards()
                        .iter()
                        .any(|issue| issue.body.contains(text))
                })
                .await;
                let polls = self.polls();
                until("more ticks", || self.polls() > polls + 2).await;
            })
            .await;
        ended
    }

    /// How many issues the App created.
    fn creates(&self) -> usize {
        let create = format!("POST /repos/{SCRATCH}/issues");
        self.all_writes()
            .iter()
            .filter(|write| **write == create)
            .count()
    }
}

/// 15.5, 8.5, 5.2: the daemon creates the dashboard issue of its repository
/// with no label and pins it, writes nothing while its body reads the same,
/// and edits it in place when what it shows changes: here the queue. A
/// daemon started again writes no second issue, and neither does one whose
/// store is empty, which finds the issue by its marker. A human's
/// `state:ready` on the dashboard issue claims nothing.
#[tokio::test]
async fn the_dashboard_is_created_once_pinned_and_edited_in_place() {
    within(async {
        let world = World::new("board");
        let first = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "First", BODY);
        world.change(first, Change::Label("state:ready"));
        let log = Log::default();

        let ended = world
            .until_dashboard(&log, &format!("## Queue\n\n#{first}\n"))
            .await;

        assert_eq!(ended, Ended::ShutDown);
        let boards = world.dashboards();
        assert_eq!(boards.len(), 1, "{boards:?}");
        let board = &boards[0];
        assert_eq!(board.title, dashboard::TITLE);
        assert!(board.labels.is_empty(), "{:?}", board.labels);
        assert_eq!(board.author.as_deref(), Some("sf-scratch-app[bot]"));
        assert_eq!(world.fake.pinned(SCRATCH), [board.number]);
        for expected in [
            "Sandbox level: `process`, at which the daemon dispatches nothing",
            "## Active runs\n\nNone.",
            "## Waiting on a human\n\nNone.",
        ] {
            assert!(
                board.body.contains(expected),
                "{expected:?} in {}",
                board.body
            );
        }
        // Several ticks, one write.
        assert_eq!(
            world.dashboard_writes(),
            [format!("POST /repos/{SCRATCH}/issues")]
        );
        assert_eq!(
            log.holding("the dashboard issue of").len(),
            1,
            "{:#?}",
            log.lines()
        );

        // The queue changes: the issue is edited in place.
        let second = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Second", BODY);
        world.change(second, Change::Label("state:ready"));
        // The operator marks the dashboard ready, which claims nothing.
        world.change(board.number, Change::Label("state:ready"));
        let ended = world
            .until_dashboard(&log, &format!("## Queue\n\n#{first}, #{second}\n"))
            .await;
        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.dashboards().len(), 1);
        let edit = format!("PATCH /repos/{SCRATCH}/issues/{}", board.number);
        assert_eq!(
            world.dashboard_writes(),
            [format!("POST /repos/{SCRATCH}/issues"), edit.clone()]
        );
        assert!(world.store().active_runs().unwrap().is_empty());

        // An empty store: the issue is found by its marker and edited.
        std::fs::remove_dir_all(world.data_dir()).unwrap();
        let ended = world.until_dashboard(&log, "## Queue").await;
        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.dashboards().len(), 1);
        assert_eq!(world.creates(), 1);
        let (_, issue, state) = dashboard_row(&world).unwrap();
        assert_eq!(
            (issue, state.as_str()),
            (Some(i64::try_from(board.number).unwrap()), "done")
        );
    })
    .await;
}

/// 8.5, 15.5: a daemon killed after GitHub took the create of the dashboard
/// issue, before the store had its result, leaves one issue: the daemon
/// that starts finds it by its marker, edits it and pins it.
#[tokio::test]
async fn a_daemon_killed_after_the_create_leaves_one_dashboard() {
    within(async {
        let world = World::new("board-kill");
        let log = Log::default();
        let ended = world.until_dashboard(&log, dashboard::MARKER).await;
        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.creates(), 1);
        let number = world.dashboards()[0].number;
        // The row as the kill left it: the create recorded, no result.
        creating_since(
            &world,
            factory_daemon::run::timestamp_of(world.timer.wall()),
        );

        let ended = world.until_dashboard(&log, dashboard::MARKER).await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.creates(), 1, "{:#?}", world.all_writes());
        assert_eq!(world.dashboards().len(), 1);
        assert_eq!(world.fake.pinned(SCRATCH), [number]);
        let (_, issue, state) = dashboard_row(&world).unwrap();
        assert_eq!(
            (issue, state.as_str()),
            (Some(i64::try_from(number).unwrap()), "done")
        );
    })
    .await;
}

/// 8.5, P-56: a create of the dashboard issue that has no result, and that
/// the lookup does not find, makes no second create until the lag of the
/// list has passed since it was recorded; then the issue is created.
#[tokio::test]
async fn a_create_without_a_result_waits_for_the_lag_of_the_list() {
    within(async {
        let world = World::new("board-lag");
        let log = Log::default();
        let ended = world.until_dashboard(&log, dashboard::MARKER).await;
        assert_eq!(ended, Ended::ShutDown);
        let first = world.dashboards()[0].number;
        // A create that did not reach GitHub, as the lookup sees it: the
        // issue that the first daemon made is a dashboard no longer.
        world.change(first, Change::Body("Not a dashboard."));
        creating_since(
            &world,
            factory_daemon::run::timestamp_of(world.timer.wall()),
        );

        let (ended, ()) = world
            .beside(&log, async |_| {
                until("the wait", || !log.holding("is not listed yet").is_empty()).await;
                let polls = world.polls();
                until("more ticks", || world.polls() > polls + 2).await;
                assert_eq!(world.creates(), 1, "no second create within the lag");
                world
                    .timer
                    .advance(Duration::from_millis(dashboard::CREATE_LAG));
                until("the create", || world.dashboards().len() == 1).await;
            })
            .await;

        assert_eq!(ended, Ended::ShutDown);
        assert_eq!(world.creates(), 2);
        let made = world.dashboards()[0].number;
        assert_ne!(made, first);
        assert_eq!(
            log.holding("is not listed yet").len(),
            1,
            "{:#?}",
            log.lines()
        );
    })
    .await;
}

/// DASH-3: a write of the dashboard issue that GitHub refuses is logged
/// once, and a later tick writes the body again.
#[tokio::test]
async fn a_refused_write_of_the_dashboard_is_logged_once_and_made_again() {
    within(async {
        let world = World::new("board-refused");
        let log = Log::default();
        let ended = world.until_dashboard(&log, dashboard::MARKER).await;
        assert_eq!(ended, Ended::ShutDown);
        let board = world.dashboards()[0].number;
        let path = format!("/repos/{SCRATCH}/issues/{board}");
        let refusal = Refusal::new(422, &[], "Validation Failed");
        world.fake.refuse_once("PATCH", &path, &refusal);
        world.fake.refuse_once("PATCH", &path, &refusal);
        let first = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "First", BODY);
        world.change(first, Change::Label("state:ready"));

        let ended = world
            .until_dashboard(&log, &format!("## Queue\n\n#{first}\n"))
            .await;

        assert_eq!(ended, Ended::ShutDown);
        let failed = log.holding("is not written, and the next tick writes again");
        assert_eq!(failed.len(), 1, "{:#?}", log.lines());
        assert!(
            failed[0].contains(SCRATCH) && failed[0].contains("15.5"),
            "{failed:?}"
        );
    })
    .await;
}
