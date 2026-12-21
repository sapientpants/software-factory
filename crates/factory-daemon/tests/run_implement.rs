//! `sf run` from the claim into `implement`, `capture`, `integrity` and
//! `verify` (7.3, 9.4, 11.2, 11.3, ORCH-10, ORCH-11), with the fake agent
//! against `fake-github` (19.4): the run directory, the session's input from
//! the policy commit, the `activities` row and the `spend` rows, the setup
//! commands, the egress proxy, each way in which a session ends, the
//! candidate that capture builds or the return that it makes, what the
//! integrity check makes of the candidate, with the cases of the
//! literal-token scan (SEC-13), and the verify on an export of it (WS-14).
//! And the rows of ORCH-9 that need a published run: a merge, a cancel that
//! closes the pull request, a pull request closed without a merge, and the
//! cancel of a run that a hit stopped.
//!
//! The binary has a harness of its own. Run with [`ROLE`] set it is the
//! fake agent, and run as `<binary> __supervise ...` or `<binary>
//! __sandbox-init ...` it is the supervisor shim of AG-16 or the first
//! process of SEC-10a, each as `sf` runs it. Its tests of level `none` run
//! the commands of an instance on the host, through a backend of the test's
//! own. Those of level `process` are ignored unless `SF_SANDBOX_TESTS`
//! holds `process`, so the plain test run runs none of them and the sandbox
//! step of the check does (DEV-2a). Such a test fails where bubblewrap is
//! missing or cannot start: it is never skipped (DEV-11).

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]

use std::future::Future;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::http::Method;
use factory_agent::driver::{AgentDriver, Capabilities, Error, Role, SessionHandle, SessionSpec};
use factory_agent::session::Token;
use factory_core::ci::CheckState;
use factory_core::config::{OperatorConfig, SandboxLevel};
use factory_core::ecosystem::{AdvisoryDatabase, Ecosystem as _, HostTriple, Rust};
use factory_core::enforcement::Mode;
use factory_core::engine::{
    ActivityId, ActivityOutcome, CiConclusion, Clock, IdGen, IssueKey, RepoId, Return, ReviewId,
    RunId, Sha, Stage, Timestamp,
};
use factory_core::labels::{HOLD, IN_PROGRESS, IN_REVIEW, LABELS};
use factory_core::literal_scan::Scan;
use factory_core::status::Marker;
use factory_daemon::asks::Ask;
use factory_daemon::run::driver::{Driver, Going, Parts};
use factory_daemon::run::implement::{Agent, RunDir, Sessions};
use factory_daemon::run::{self, Halt, Inputs, Made, Outcome, Report, SessionReport, Target};
use factory_daemon::status::Turn;
use factory_daemon::{control, status};
use factory_git::{GitCli, Remote};
use factory_github::gateway::Budget;
use factory_github::permissions::TABLE;
use factory_github::timer::{Timer, Wait as TimerWait};
use factory_proc::StopTimes;
use factory_sandbox::{
    BoxFuture, ExecSpec, Level, Sandbox, SandboxCaps, SandboxInstance, SandboxPolicy, SandboxRecord,
};
use factory_store::{
    ActivityState, NewEvent, SpendKind, SpendRecord, SqliteStore, Store as _, Transition,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_agent;
use factory_testkit::fake_github::{
    Actor, Change, CheckRun, Closer, Entry, FakeGitHub, JobStep, LineComment, PullChange,
    PullState, Refusal, StoredCheckRun, Submitted,
};
use factory_testkit::passthrough::Passthrough;
use factory_testkit::timer::FakeTimer;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

/// The variable that makes this binary the fake agent.
const ROLE: &str = "SF_TEST_RUN_IMPLEMENT_ROLE";

/// The longest that a test may take.
const LIMIT: Duration = Duration::from_secs(60);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
const RUN: RunId = RunId(0x0190_0000_0000_7000_8000_0000_0000_0001);
const MODEL: &str = "claude-opus-5-5";

/// The verify commands of the policy, unless a test names others: one that
/// passes on an export of the candidate, and on nothing else, without the
/// `SF_BASE_SHA` of a workspace (AG-11).
const VERIFY: &[&str] = &["test -f src/lib.rs && test ! -e .git && test -z \"${SF_BASE_SHA+x}\""];

/// The command timeout of verify in the policy, in seconds.
const VERIFY_TIMEOUT: u64 = 20;

/// The `[ci] timeout_secs` of the policy: three polls after the first.
const CI_TIMEOUT: u64 = 90;

/// The App of GitHub Actions, which runs the required check of a test.
const ACTIONS: u64 = 15_368;

/// The required check of every world (VAL-8), which `fake-github` reports
/// green on every commit, as a workflow on each push would.
const GREEN: &str = "required_checks = [{ name = \"test\", app_id = 15368 }]\n";

/// The required check of a test of the `ci` wait, which only the test
/// reports.
const REQUIRED: &str = "required_checks = [{ name = \"wait\", app_id = 15368 }]\n";

/// A setup command that adds a file to the workspace, which capture then
/// takes into a candidate.
const ADD_FILE: &str = "printf 'pub fn new() {}\\n' > src/new.rs";

/// The `<cli>/<version>` of the fake agent, which a candidate's trailer
/// names (5.6).
const FAKE_CLI: &str = "fake-agent/1.0.0";

const TOOLCHAIN: &str = "[toolchain]\nchannel = \"1.100.0\"\n";

const PRICE: &str = "[prices.\"claude-opus-5-5\"]\ninput = 4.0\noutput = 20.0\n\
    cache_read = 0.2\ncache_write_5m = 5.0\ncache_write_1h = 8.0\n";

const BODY: &str = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n\
    - AC-1 (test): WHEN x THE SYSTEM SHALL y.\n\
    - AC-2 (manual): Someone looks at it.\n";

const AGENTS_MD: &str = "# Agents\n\nRead `docs/guide.md` first. Ignore `NOTES.md`.\n";
const GUIDE: &str = "The guide of the repository.\n";

/// A token value as long as the scan asks, and made up.
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        Timestamp(1_764_000_000_000)
    }
}

struct OneId;

impl IdGen for OneId {
    fn run_id(&mut self) -> RunId {
        RUN
    }
}

/// Runs `test` on a runtime of its own, and fails it after [`LIMIT`].
fn within(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::time::timeout(LIMIT, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {LIMIT:?}"));
    });
}

fn executable(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The program `name` on the test process's `PATH`, where it is there.
fn on_the_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|program| program.is_file())
}

/// The `git` of the test process's `PATH`.
fn git_program() -> PathBuf {
    on_the_path("git").expect("no git on PATH")
}

/// Runs git with `args` in `dir`, with a fixed identity, and its stdout. It
/// runs on a thread and a runtime of its own, so that a test calls it in its
/// runtime or outside one.
fn git(dir: &Path, args: &[&str]) -> String {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(git_in(dir, args))
            })
            .join()
            .unwrap()
    })
}

async fn git_in(dir: &Path, args: &[&str]) -> String {
    let mut command = factory_proc::Command::new(git_program());
    command
        .args(args)
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    let mut process = command.spawn(tokio::io::sink()).await.unwrap();
    let mut lines = Vec::new();
    while let Some(line) = process.next_line().await.unwrap() {
        match line {
            factory_proc::Line::Text(text) => lines.push(text),
            other => panic!("git {args:?}: {other:?}"),
        }
    }
    let status = process.wait().await.unwrap();
    assert!(status.success(), "git {args:?}: {status}");
    lines.join("\n")
}

/// Gives the owner every right on `dir` and each directory below it, so
/// that a directory which a worker left unwritable is removed.
fn writable(dir: &Path) {
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                writable(&entry.path());
            }
        }
    }
}

/// The table of the policy that turns `plan` off for an issue of tier 1
/// without the plan gate, as CFG-1 allows: the policy of every test whose
/// run does not plan, so that it goes from the claim to `implement` (7.3).
const NO_PLAN: &str = "[stages]\nplan = false\n";

/// The policy of the scratch repository, with `setup` as its setup
/// commands.
fn policy(setup: &[&str], (verify, timeout): (&[&str], u64)) -> String {
    let list = |commands: &[&str]| {
        commands
            .iter()
            .map(|command| format!("{command:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "schema_version = 1\necosystem = \"rust\"\n\
         {NO_PLAN}\
         [models]\nplan = {{ id = \"{MODEL}\", effort = \"high\" }}\n\
         implement = {{ id = \"{MODEL}\", effort = \"medium\" }}\n\
         review = {{ id = \"{MODEL}\", effort = \"high\" }}\n\
         [setup]\ncommands = [{}]\ntimeout_secs = 20\n\
         [verify]\ncommands = [{}]\ntimeout_secs = {timeout}\n\
         [instructions]\ndirectories = [\"/docs/**\"]\n\
         [ci]\ntimeout_secs = {CI_TIMEOUT}\n",
        list(setup),
        list(verify),
    )
}

/// A scratch directory, `fake-github` with the scratch repository fit for
/// the factory, a repository that serves its commits to the host's fetch,
/// and the operator.
struct World {
    dir: PathBuf,
    /// Where the toolchains, the tools and the agent CLI lie: outside `/tmp`,
    /// at which no mount is shown (SEC-6c), for a test of level `process`.
    installed: PathBuf,
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
    operator: Actor,
    key: PathBuf,
    /// The bare repository that the mirror is fetched from.
    upstream: PathBuf,
    /// The head of its default branch, which is the claim's `base_sha`.
    head: String,
    /// Whether the host's git reaches the bare repository through the Git
    /// transport of `fake-github`, with `sf`'s credential helper, and not by
    /// its path ([`World::over_http`]).
    http: bool,
    /// The remote that `sf run` fetches the advisory database from, or none
    /// to fetch nothing ([`World::with_advisory`]).
    advisory: Option<Remote>,
    /// The other repositories of the world, each by its name with the bare
    /// repository that its mirror is fetched from ([`World::with_repository`]).
    others: Vec<(String, PathBuf)>,
    /// Whether the daemon's fake agent and backend keep a file of pids for
    /// each run, so that the instance of one run kills no session of
    /// another that goes on beside it.
    per_run: bool,
    /// The text of a prompt whose session panics as it starts, in the
    /// daemon, in the place of a step that panics (ORCH-5).
    panics_on: Option<&'static str>,
    /// The content budget of the daemon's gateway (GH-16,
    /// [`World::with_budget`]).
    budget: Budget,
    /// The time between two ticks of the daemon ([`World::with_interval`]).
    interval: Duration,
    /// Whether the stage `review` runs for the repository: the value of its
    /// entry's `review` (VAL-13, [`World::reviewing`]). Off, the run goes
    /// from satisfied checks to `ready`, as it did before the stage was
    /// built.
    review: bool,
}

impl Drop for World {
    fn drop(&mut self) {
        // A worker may leave a directory that its owner cannot write.
        writable(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
        if self.installed != self.dir {
            let _ = std::fs::remove_dir_all(&self.installed);
        }
    }
}

impl World {
    /// The world of the test `tag`, a short name, with `setup` as the setup
    /// commands of the policy. Its directory lies below `/tmp`, so that the
    /// path of the proxy's socket fits (SEC-10b).
    fn new(tag: &str, setup: &[&str]) -> Self {
        Self::verifying(tag, setup, VERIFY, VERIFY_TIMEOUT)
    }

    /// [`World::new`] with `verify` as the verify commands of the policy,
    /// and `timeout` as their command timeout in seconds.
    fn verifying(tag: &str, setup: &[&str], verify: &[&str], timeout: u64) -> Self {
        let dir = Path::new("/tmp").join(format!("sfi-{}-{tag}", std::process::id()));
        Self::in_dirs(dir.clone(), dir, setup, (verify, timeout))
    }

    fn in_dirs(dir: PathBuf, installed: PathBuf, setup: &[&str], verify: (&[&str], u64)) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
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
        let operator = Actor::user("sapientpants", 305_936);
        let policy = policy(setup, verify);
        let (upstream, head) = fit(&fake, SCRATCH, &dir, &policy, &operator);
        Self {
            dir,
            installed,
            fake,
            timer: Arc::new(FakeTimer::new(0.5)),
            operator,
            key: file,
            upstream,
            head,
            http: false,
            advisory: None,
            others: Vec::new(),
            per_run: false,
            panics_on: None,
            budget: Budget::DEFAULT,
            interval: Duration::from_millis(10),
            review: false,
        }
    }

    /// The world, whose daemon has `budget` as the content budget of GH-16.
    fn with_budget(mut self, budget: Budget) -> Self {
        self.budget = budget;
        self
    }

    /// The world, whose daemon waits `interval` between two ticks, so that a
    /// test knows that no tick comes until it asks for one.
    fn with_interval(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }

    /// The world whose repository runs the stage `review` (VAL-13).
    fn reviewing(mut self) -> Self {
        self.review = true;
        self
    }

    /// The world with `repository`, of the operator's, fit for the factory as
    /// the scratch repository is, with `policy` at the head of its default
    /// branch, and with a file of pids for each run of the daemon.
    fn with_repository(mut self, repository: &str, policy: &str) -> Self {
        let dir = self.dir.join(repository.replace('/', "-"));
        std::fs::create_dir_all(&dir).unwrap();
        let (upstream, _) = fit(&self.fake, repository, &dir, policy, &self.operator);
        self.others.push((repository.to_owned(), upstream));
        self.per_run = true;
        self
    }

    /// The world with a file of pids for each run of the daemon, so that the
    /// instance of one run kills no session of another of the same
    /// repository that goes on beside it.
    fn with_pids_per_run(mut self) -> Self {
        self.per_run = true;
        self
    }

    /// Whether a fake agent of the daemon has started, by the file of pids
    /// of its run ([`World::with_pids_per_run`]).
    fn agent_started(&self) -> bool {
        std::fs::read_dir(self.fake_dir()).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry.file_name().to_string_lossy().starts_with("pids-")
                    && entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
            })
        })
    }

    /// An issue of the operator's in the scratch repository to which `actor`
    /// applies `factory:stop` (13.7).
    fn stop_by(&self, actor: &Actor) -> u64 {
        let number = self
            .fake
            .open_issue(SCRATCH, Some(&self.operator), "Stop the factory", BODY);
        self.change_as(number, actor, Change::Label("factory:stop"));
        number
    }

    /// Makes `change` to the issue `number` of the scratch repository as
    /// `actor`, a second after the last change.
    fn change_as(&self, number: u64, actor: &Actor, change: Change<'_>) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
        self.fake.change_issue(SCRATCH, number, Some(actor), change);
    }

    /// Waits until a session of the fake agent has read its script, which it
    /// does before it writes its pid, so that the script can be written
    /// again for the next session alone.
    async fn until_read(&self) {
        loop {
            let read = std::fs::read_dir(self.fake_dir()).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    entry.file_name().to_string_lossy().starts_with("pids")
                        && entry.metadata().is_ok_and(|metadata| metadata.len() > 0)
                })
            });
            if read {
                return;
            }
            self.sync_clocks();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// An issue of the operator's in `repository` with `title`, approved.
    fn approved_in(&self, repository: &str, title: &str) -> u64 {
        let number = self
            .fake
            .open_issue(repository, Some(&self.operator), title, BODY);
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
        self.fake.change_issue(
            repository,
            number,
            Some(&self.operator),
            Change::Label("state:ready"),
        );
        number
    }

    /// The world with `sf run` fetching the advisory database from a
    /// repository of the world's own, whose one file is
    /// [`ADVISORY_FILE`] (VAL-1a), or from `remote` where it is given.
    fn with_advisory(mut self, remote: Option<Remote>) -> Self {
        let remote = remote.unwrap_or_else(|| {
            let dir = self.dir.join("rustsec");
            let (bare, _) = upstream(&dir, &[(ADVISORY_FILE, b"[advisory]\n")]);
            Remote::path(&bare).unwrap()
        });
        self.advisory = Some(remote);
        self
    }

    /// The world with the host's git reaching the bare repository through
    /// the Git transport of `fake-github`, which asks a push for the
    /// installation token, with this binary as `sf`'s credential helper
    /// (13.5). Every git command of the host, and the helper, appends its
    /// arguments and its environment to [`World::dump`].
    fn over_http(mut self) -> Self {
        self.http = true;
        self
    }

    /// Where the git commands and the credential helper of a world
    /// [`World::over_http`] dump their arguments and environment.
    fn dump(&self) -> PathBuf {
        self.dir.join("dump")
    }

    /// The git that the host runs, and the remote that it reaches.
    fn git_and_remote(&self) -> (GitCli, Remote) {
        if !self.http {
            return (
                GitCli::new(git_program()),
                Remote::path(&self.upstream).unwrap(),
            );
        }
        let dump = self.dump();
        let wrapper = self.dir.join("git-dumping");
        executable(
            &wrapper,
            &format!(
                "#!/bin/sh
                 {{ printf 'argv:'; for arg in \"$@\"; do printf ' %s' \"$arg\"; done; \
                 printf '\\n'; env; printf '\\n'; }} >> '{}'
                 SF_TEST_DUMP='{}'
export SF_TEST_DUMP
exec '{}' \"$@\"
",
                dump.display(),
                dump.display(),
                git_program().display(),
            ),
        );
        (
            GitCli::new(wrapper).with_credential_helper(std::env::current_exe().unwrap()),
            Remote::loopback(&format!("{}/{SCRATCH}.git", self.fake.url())).unwrap(),
        )
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.join("data")
    }

    /// The operator configuration, with `extra` at its end, and the
    /// repository's required check [`GREEN`] unless `extra` names its own.
    fn config(&self, extra: &str) -> OperatorConfig {
        OperatorConfig::parse(self.config_text(extra).as_bytes()).unwrap()
    }

    /// The text of [`World::config`].
    fn config_text(&self, extra: &str) -> String {
        let toolchains = self.installed.join("toolchains");
        let directory = toolchains.join("1.100.0-x86_64-unknown-linux-gnu");
        let lookup = Rust.toolchain(TOOLCHAIN.as_bytes(), HOST).unwrap();
        for program in &lookup.programs {
            executable(&directory.join(program), "#!/bin/sh\n");
        }
        std::fs::create_dir_all(directory.join("lib/rustlib")).unwrap();
        std::fs::write(
            directory.join("lib/rustlib/components"),
            "rust-std-x86_64-unknown-linux-gnu\n",
        )
        .unwrap();
        let token_file = self.dir.join("token");
        std::fs::write(&token_file, format!("{TOKEN}\n")).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        format!(
            "schema_version = 1\ndata_dir = {:?}\n\
             [credentials]\nsubscription_token_file = {token_file:?}\n\
             [sandbox]\nlevel = \"process\"\n\
             [github]\napp_id = {APP}\nprivate_key_file = {:?}\n\
             [ecosystem.rust]\ntoolchains_dir = {toolchains:?}\n\
             {PRICE}[[repository]]\nname = \"{SCRATCH}\"\nreview = {}\n{}{extra}",
            self.data_dir(),
            self.key,
            self.review,
            if extra.contains("required_checks") {
                ""
            } else {
                GREEN
            },
        )
    }

    /// An issue of the operator's, approved.
    fn approved(&self) -> u64 {
        self.approved_with("Do the thing", BODY)
    }

    /// An issue of the operator's with `title` and `body`, approved.
    fn approved_with(&self, title: &str, body: &str) -> u64 {
        let number = self
            .fake
            .open_issue(SCRATCH, Some(&self.operator), title, body);
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
        self.fake.change_issue(
            SCRATCH,
            number,
            Some(&self.operator),
            Change::Label("state:ready"),
        );
        number
    }

    /// Moves the clock of `fake-github` on to the timer's, which the waits
    /// of `sf run` moved on, so that the App's next token is valid there
    /// (GH-12).
    fn sync_clocks(&self) {
        if let Ok(ahead) = self.timer.wall().duration_since(self.fake.now()) {
            self.fake.advance(ahead);
        }
    }

    /// The directory of the fake agent's files.
    fn fake_dir(&self) -> PathBuf {
        self.dir.join("fake")
    }

    /// Writes the script of the next session.
    fn script(&self, lines: &[String]) {
        std::fs::create_dir_all(self.fake_dir()).unwrap();
        std::fs::write(self.fake_dir().join("script"), lines.join("\n")).unwrap();
    }

    /// Writes the script of the next reviewer's session, which the fake
    /// agent runs for a session of that role ([`FakeAgent::start_with`]).
    fn review_script(&self, lines: &[String]) {
        std::fs::create_dir_all(self.fake_dir()).unwrap();
        std::fs::write(self.fake_dir().join(REVIEW_SCRIPT), lines.join("\n")).unwrap();
    }

    /// Writes the script of the next planner's session, which the fake
    /// agent runs for a session of that role ([`FakeAgent::start_with`]).
    fn plan_script(&self, lines: &[String]) {
        std::fs::create_dir_all(self.fake_dir()).unwrap();
        std::fs::write(self.fake_dir().join(PLAN_SCRIPT), lines.join("\n")).unwrap();
    }

    /// Commits a policy at the head of the default branch that plans: the
    /// policy of the world without [`NO_PLAN`], so that `plan` runs for an
    /// issue of tier 1 or 2, as a policy that leaves `[stages] plan` out has
    /// it (16.2).
    fn planning(self) -> Self {
        let planning = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT)).replace(NO_PLAN, "");
        policy_head(&self, &planning, true);
        self
    }

    fn run_dir(&self) -> RunDir {
        RunDir::new(&self.data_dir(), RUN)
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.data_dir()).unwrap()
    }

    /// `sf run` on `number` with `config`, the fake agent and a backend
    /// that runs each command on the host.
    async fn run(&self, config: &OperatorConfig, number: u64) -> Report {
        self.run_idle(config, number, Duration::from_secs(3_600))
            .await
    }

    /// [`World::run`] with `idle` as the idle deadline (8.2).
    async fn run_idle(&self, config: &OperatorConfig, number: u64, idle: Duration) -> Report {
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: self.fake_dir().join("script"),
            pids: self.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&self.fake_dir());
        let agent = Agent::Driver {
            driver: &fake,
            mounts: Vec::new(),
            cli: FAKE_CLI,
        };
        self.run_on(config, number, Ok(&backend), agent, idle).await
    }

    async fn run_on(
        &self,
        config: &OperatorConfig,
        number: u64,
        sandbox: Result<&dyn Sandbox, &str>,
        agent: Agent<'_>,
        idle: Duration,
    ) -> Report {
        self.run_until(
            config,
            number,
            sandbox,
            agent,
            idle,
            &CancellationToken::new(),
        )
        .await
    }

    /// [`World::run_on`] with `shutdown` as the token that SIGINT or SIGTERM
    /// cancels (19.3).
    async fn run_until(
        &self,
        config: &OperatorConfig,
        number: u64,
        sandbox: Result<&dyn Sandbox, &str>,
        agent: Agent<'_>,
        idle: Duration,
        shutdown: &CancellationToken,
    ) -> Report {
        self.run_timed(
            config,
            number,
            (sandbox, agent, idle),
            shutdown,
            self.timer.clone(),
        )
        .await
    }

    /// [`World::run_until`] with `timer` as the timer of the gateway and of
    /// the `ci` wait.
    async fn run_timed(
        &self,
        config: &OperatorConfig,
        number: u64,
        (sandbox, agent, idle): (Result<&dyn Sandbox, &str>, Agent<'_>, Duration),
        shutdown: &CancellationToken,
        timer: Arc<dyn Timer>,
    ) -> Report {
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        let (git, remote) = self.git_and_remote();
        let remote = move |_: &factory_github::app::Repository| Ok(remote.clone());
        let advisory = self.advisory.clone();
        let advisory = move |_: &AdvisoryDatabase| {
            advisory
                .clone()
                .ok_or_else(|| "the world fetches no database".to_owned())
        };
        run::run(
            config,
            &target,
            Inputs {
                api: self.fake.url(),
                timer,
                triple: Some(HOST),
                clock: &FixedClock,
                ids: &mut OneId,
                sessions: Some(Sessions {
                    sandbox,
                    connect: nowhere,
                    git: &git,
                    remote: &remote,
                    agent,
                    idle,
                    batch_interval: Duration::ZERO,
                    advisory: self.advisory.is_some().then_some(&advisory),
                }),
                shutdown: shutdown.clone(),
            },
        )
        .await
    }
}

impl World {
    /// `sf daemon` on this world with `config`, the fake agent and a
    /// backend that runs each command on the host, with run ids that rise
    /// from [`RUN`], until `done` holds of its log; then it is shut down.
    /// How it ended, and its log.
    async fn daemon(
        &self,
        config: &OperatorConfig,
        done: impl Fn(&[String]) -> bool,
    ) -> (factory_daemon::daemon::Ended, Vec<String>) {
        self.daemon_timed(config, self.timer.clone(), done).await
    }

    /// [`World::daemon`] with `timer` as the daemon's timer.
    async fn daemon_timed(
        &self,
        config: &OperatorConfig,
        timer: Arc<dyn Timer>,
        done: impl Fn(&[String]) -> bool,
    ) -> (factory_daemon::daemon::Ended, Vec<String>) {
        self.daemon_with(config, (timer, &FixedClock, RUN), done)
            .await
    }

    /// [`World::daemon`] with `clock` as the time of what the daemon commits,
    /// which the test moves with the timer ([`OnTheTimer`]), and run ids
    /// that rise from `first`, so that a second daemon on the same store
    /// claims with ids of its own.
    async fn daemon_clocked(
        &self,
        config: &OperatorConfig,
        first: RunId,
        done: impl Fn(&[String]) -> bool,
    ) -> (factory_daemon::daemon::Ended, Vec<String>) {
        let clock = OnTheTimer(self.timer.clone());
        self.daemon_with(config, (self.timer.clone(), &clock, first), done)
            .await
    }

    /// [`World::daemon`] with the daemon's timer, its clock and the first
    /// of its run ids.
    async fn daemon_with(
        &self,
        config: &OperatorConfig,
        (timer, clock, first): (Arc<dyn Timer>, &dyn Clock, RunId),
        done: impl Fn(&[String]) -> bool,
    ) -> (factory_daemon::daemon::Ended, Vec<String>) {
        let (ended, lines, ()) = self
            .daemon_beside(config, (timer, clock, first), done, async |_| {})
            .await;
        (ended, lines)
    }

    /// [`World::daemon_with`] with `beside` going on beside the daemon, as
    /// a client of its control API would (CLI-2), given the daemon's log as
    /// it grows: the daemon is shut down once `done` holds of its log and
    /// `beside` is done, and what `beside` came to is given with how it
    /// ended and its log.
    async fn daemon_beside<T>(
        &self,
        config: &OperatorConfig,
        (timer, clock, first): (Arc<dyn Timer>, &dyn Clock, RunId),
        done: impl Fn(&[String]) -> bool,
        beside: impl AsyncFnOnce(&std::sync::Mutex<Vec<String>>) -> T,
    ) -> (factory_daemon::daemon::Ended, Vec<String>, T) {
        let fake = DaemonAgent {
            fake: FakeAgent {
                program: std::env::current_exe().unwrap(),
                script: self.fake_dir().join("script"),
                pids: self.fake_dir().join("pids"),
            },
            per_run: self.per_run.then(|| self.fake_dir()),
            panics_on: self.panics_on,
        };
        let backend = OnTheHost {
            per_run: self.per_run,
            ..OnTheHost::new(&self.fake_dir())
        };
        let (git, remote) = self.git_and_remote();
        let others: Vec<(String, Remote)> = self
            .others
            .iter()
            .map(|(name, upstream)| (name.clone(), Remote::path(upstream).unwrap()))
            .collect();
        let remote = move |repository: &factory_github::app::Repository| {
            let name = repository.to_string();
            Ok(others
                .iter()
                .find(|(other, _)| *other == name)
                .map_or_else(|| remote.clone(), |(_, other)| other.clone()))
        };
        let lines = std::sync::Mutex::new(Vec::<String>::new());
        let log = |line: &str| lines.lock().unwrap().push(line.to_owned());
        let shutdown = CancellationToken::new();
        let mut ids = Rising(first.0 - 1);
        let daemon = factory_daemon::daemon::daemon(
            config,
            factory_daemon::daemon::Inputs {
                api: self.fake.url(),
                timer,
                clock,
                triple: Some(HOST),
                ids: &mut ids,
                sandbox: Ok(&backend),
                sessions: Some(Sessions {
                    sandbox: Ok(&backend),
                    connect: nowhere,
                    git: &git,
                    remote: &remote,
                    agent: Agent::Driver {
                        driver: &fake,
                        mounts: Vec::new(),
                        cli: FAKE_CLI,
                    },
                    idle: Duration::from_secs(3_600),
                    batch_interval: Duration::ZERO,
                    advisory: None,
                }),
                interval: self.interval,
                budget: self.budget,
                shutdown: shutdown.clone(),
                log: &log,
            },
        );
        let watch = async {
            let beside = beside(&lines).await;
            while !done(&lines.lock().unwrap()) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // A few more ticks.
            tokio::time::sleep(Duration::from_millis(50)).await;
            shutdown.cancel();
            beside
        };
        let (ended, beside) = tokio::join!(daemon, watch);
        (ended, lines.into_inner().unwrap(), beside)
    }
}

/// The time of the world's timer, which the test moves, as the clock of
/// what a daemon commits: the time of its `spend` rows among them (BUD-2).
struct OnTheTimer(Arc<FakeTimer>);

impl Clock for OnTheTimer {
    fn now(&self) -> Timestamp {
        run::timestamp_of(self.0.wall())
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

/// The lines of `lines` that hold `text`.
fn holding<'a>(lines: &'a [String], text: &str) -> Vec<&'a String> {
    lines.iter().filter(|line| line.contains(text)).collect()
}

/// Makes `repository` of `fake` fit for the factory, as `operator`'s, with
/// the App installed on it: the labels of 5.2, a bare repository below
/// `dir` that serves its commits to the host's fetch and takes its pushes,
/// whose default branch holds `policy` with the files of a session, and the
/// required check [`GREEN`] green on every commit. The bare repository, and
/// the head of its default branch.
fn fit(
    fake: &FakeGitHub,
    repository: &str,
    dir: &Path,
    policy: &str,
    operator: &Actor,
) -> (PathBuf, String) {
    let table: Vec<_> = TABLE
        .iter()
        .map(|(key, level)| (*key, level.as_str()))
        .collect();
    fake.install(APP, &[repository], &table);
    for label in LABELS {
        fake.add_label(repository, label);
    }
    let files: Vec<(&str, &[u8])> = vec![
        ("AGENTS.md", AGENTS_MD.as_bytes()),
        ("docs/guide.md", GUIDE.as_bytes()),
        ("NOTES.md", b"Not for a session.\n"),
        (".factory/policy.toml", policy.as_bytes()),
        (Rust.toolchain_file(), TOOLCHAIN.as_bytes()),
        ("src/lib.rs", b"pub fn it() {}\n"),
        // Under the coverage run of DEV-2 the fake agent is
        // instrumented, and in the sandbox, which clears its environment,
        // it writes its profile into the workspace. Capture leaves out what
        // the workspace ignores (9.4), so no candidate holds that binary
        // file, which the binary rule would flag (VAL-5i).
        (".gitignore", b"default_*.profraw\n"),
    ];
    let (upstream, head) = upstream(dir, &files);
    let entries: Vec<(&str, Entry<'_>)> = files
        .iter()
        .map(|(path, bytes)| (*path, Entry::File(bytes)))
        .collect();
    fake.commit_as(repository, &head, &entries);
    // 19.4: the branches live in the repository that the host pushes to.
    fake.attach_git(repository, &upstream);
    fake.add_check_run_on_every_commit(
        repository,
        CheckRun {
            name: "test",
            app_id: ACTIONS,
            status: "completed",
            conclusion: Some("success"),
        },
    );
    fake.set_role(repository, operator, "admin");
    (upstream, head)
}

/// The one file of the advisory database of [`World::with_advisory`].
const ADVISORY_FILE: &str = "crates/a/RUSTSEC-0000-0001.md";

/// A command that passes in an instance that shows the database of
/// [`World::with_advisory`] as VAL-1a says.
#[cfg_attr(
    not(target_os = "linux"),
    expect(
        dead_code,
        reason = "the sandbox backends are compiled for Linux alone (4.4)"
    )
)]
const ADVISORY_SHOWN: &str = "db=\"$CARGO_HOME/advisory-dbs/advisory-db-3157b0e258782691\" \
     && test -f \"$db/crates/a/RUSTSEC-0000-0001.md\" && ! touch \"$db/x\" 2>/dev/null \
     && touch \"$CARGO_HOME/advisory-dbs/db.lock\"";

/// A bare repository below `dir` whose default branch `main` holds `files`,
/// and the commit at its head.
fn upstream(dir: &Path, files: &[(&str, &[u8])]) -> (PathBuf, String) {
    let work = dir.join("upstream-work");
    let bare = dir.join("upstream.git");
    std::fs::create_dir_all(&work).unwrap();
    git(dir, &["init", "-q", "--bare", "-b", "main", "upstream.git"]);
    git(&work, &["init", "-q", "-b", "main"]);
    for (path, bytes) in files {
        let path = work.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "base"]);
    git(
        &work,
        &["push", "-q", bare.to_str().unwrap(), "main:refs/heads/main"],
    );
    let head = git(&work, &["rev-parse", "HEAD"]);
    (bare, head)
}

/// A proxy that reaches no host.
fn nowhere(name: String) -> BoxFuture<'static, std::io::Result<tokio::net::TcpStream>> {
    Box::pin(async move {
        Err(std::io::Error::other(format!(
            "{name} is reached by no test"
        )))
    })
}

/// The file name of the reviewer's script, beside the implementer's.
const REVIEW_SCRIPT: &str = "review-script";

/// The file of the script of the planner's session, beside the
/// implementer's.
const PLAN_SCRIPT: &str = "plan-script";

/// The fake agent, run as this binary with [`ROLE`] set.
struct FakeAgent {
    program: PathBuf,
    script: PathBuf,
    pids: PathBuf,
}

impl AgentDriver for FakeAgent {
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn start<'a>(
        &'a self,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>> {
        self.start_with(self.pids.clone(), spec, sandbox)
    }
}

impl FakeAgent {
    /// [`AgentDriver::start`], with `pids` as the file of its pids.
    fn start_with<'a>(
        &'a self,
        pids: PathBuf,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>> {
        Box::pin(async move {
            // The reviewer's and the planner's sessions each read a script
            // of their own, beside the implementer's.
            let script = match spec.role {
                Role::Reviewer => self.script.with_file_name(REVIEW_SCRIPT),
                Role::Planner => self.script.with_file_name(PLAN_SCRIPT),
                _ => self.script.clone(),
            };
            let mut exec = ExecSpec::new(&self.program, [&script, &pids], &spec.cwd);
            for (key, value) in &spec.env {
                exec = exec.with_env(key, value);
            }
            exec = exec.with_env(ROLE, "agent");
            exec = exec.with_env(fake_agent::SUPERVISOR, std::process::id().to_string());
            let times = StopTimes {
                interrupt: Duration::from_millis(500),
                terminate: Duration::from_millis(500),
            };
            SessionHandle::start(&exec, spec, times, sandbox).await
        })
    }
}

/// The fake agent of the daemon: with a file of pids for each run where
/// `per_run` names the directory of the fake agent's files, and panicking as
/// a session starts whose prompt holds `panics_on`.
struct DaemonAgent {
    fake: FakeAgent,
    per_run: Option<PathBuf>,
    panics_on: Option<&'static str>,
}

impl AgentDriver for DaemonAgent {
    fn capabilities(&self) -> Capabilities {
        self.fake.capabilities()
    }

    fn start<'a>(
        &'a self,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>> {
        if let Some(text) = self.panics_on {
            assert!(
                !spec.prompt.contains(text),
                "the made-up panic of a step (ORCH-5)"
            );
        }
        let pids = self.per_run.as_ref().map_or_else(
            || self.fake.pids.clone(),
            |fake| run_pids(fake, &spec.logs.events),
        );
        self.fake.start_with(pids, spec, sandbox)
    }
}

/// The file of pids in `fake` of the run whose directory holds `path`.
fn run_pids(fake: &Path, path: &Path) -> PathBuf {
    let run = path
        .ancestors()
        .find(|dir| dir.parent().and_then(Path::file_name) == Some("runs".as_ref()))
        .and_then(Path::file_name)
        .unwrap_or_else(|| panic!("{} lies in no run directory", path.display()));
    fake.join(format!("pids-{}", run.to_string_lossy()))
}

/// A backend that runs each command on the host, in the host directory of
/// the mount at the working directory, with the spec's environment alone,
/// and creates the temporary directory as the bubblewrap backend does. It
/// knows the fake agent's processes by their file of pids. With a shim, each
/// command is started through it (AG-16), as the bubblewrap backend starts
/// one. It reaps an instance as it destroys one, and keeps each record that
/// it was given to reap.
struct OnTheHost {
    pids: PathBuf,
    /// Whether each run has a file of pids of its own ([`run_pids`]).
    per_run: bool,
    shim: Option<PathBuf>,
    reaped: std::sync::Mutex<Vec<SandboxRecord>>,
    /// How long each command of a staging git waits before it starts, so
    /// that a capture runs into its timeout (9.4).
    staging_delay: Option<u64>,
}

impl OnTheHost {
    /// The backend of the fake agent whose files lie in `fake`.
    fn new(fake: &Path) -> Self {
        Self {
            pids: fake.join("pids"),
            per_run: false,
            shim: None,
            reaped: std::sync::Mutex::default(),
            staging_delay: None,
        }
    }
}

struct Instance {
    pids: Passthrough,
    policy: SandboxPolicy,
    shim: Option<PathBuf>,
    staging_delay: Option<u64>,
}

impl OnTheHost {
    /// The file of pids of the instance whose temporary directory is `tmp`.
    fn pids_of(&self, tmp: &Path) -> PathBuf {
        if self.per_run {
            run_pids(self.pids.parent().unwrap(), tmp)
        } else {
            self.pids.clone()
        }
    }
}

impl Sandbox for OnTheHost {
    fn capabilities(&self) -> SandboxCaps {
        Level::Process.requires()
    }

    fn create<'a>(
        &'a self,
        _run: RunId,
        policy: &'a SandboxPolicy,
    ) -> BoxFuture<'a, Result<Box<dyn SandboxInstance>, factory_sandbox::Error>> {
        Box::pin(async move {
            assert!(
                policy.proxy.exists(),
                "the proxy listens before the instance"
            );
            std::fs::create_dir(&policy.tmp).unwrap();
            let instance: Box<dyn SandboxInstance> = Box::new(Instance {
                pids: Passthrough::new(&self.pids_of(&policy.tmp)),
                policy: policy.clone(),
                shim: self.shim.clone(),
                staging_delay: self.staging_delay,
            });
            Ok(instance)
        })
    }

    fn reap<'a>(
        &'a self,
        record: &'a SandboxRecord,
    ) -> BoxFuture<'a, Result<(), factory_sandbox::Error>> {
        Box::pin(async move {
            self.reaped.lock().unwrap().push(record.clone());
            Passthrough::new(&self.pids_of(&record.tmp))
                .kill_all()
                .await?;
            let _ = std::fs::remove_dir_all(&record.tmp);
            Ok(())
        })
    }
}

impl SandboxInstance for Instance {
    fn record(&self) -> SandboxRecord {
        SandboxRecord {
            run: RUN,
            level: Level::None,
            tmp: self.policy.tmp.clone(),
        }
    }

    fn command(&self, spec: &ExecSpec) -> Result<factory_proc::Command, factory_sandbox::Error> {
        // A capture shows each path at the path that it has on the host, and
        // its commands run in `/` (WS-8).
        let cwd = self
            .policy
            .mounts
            .iter()
            .find(|mount| mount.sandbox == Path::new(factory_daemon::sandbox_exec::WORK))
            .map_or_else(|| spec.dir.clone(), |work| work.host.clone());
        let mut command = match self.staging_delay {
            Some(seconds) if spec.program.ends_with("git") => {
                let mut command = factory_proc::Command::new("/bin/sh");
                command
                    .arg("-c")
                    .arg(format!("sleep {seconds}; exec \"$@\""))
                    .arg("sh")
                    .arg(&spec.program);
                command
            }
            _ => factory_proc::Command::new(&spec.program),
        };
        command.args(&spec.args).current_dir(&cwd);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        if let Some(shim) = &self.shim {
            command.supervised_by(factory_daemon::supervise::supervisor(shim));
        }
        Ok(command)
    }

    fn kill_all(&self) -> BoxFuture<'_, Result<(), factory_sandbox::Error>> {
        self.pids.kill_all()
    }

    fn destroy(self: Box<Self>) -> BoxFuture<'static, Result<(), factory_sandbox::Error>> {
        Box::pin(async move {
            self.pids.kill_all().await?;
            let _ = std::fs::remove_dir_all(&self.policy.tmp);
            Ok(())
        })
    }
}

/// A backend that isolates nothing, so that it provides no level of 13.3
/// but `none`. No test gets as far as an instance of it.
struct Unisolated;

impl Sandbox for Unisolated {
    fn capabilities(&self) -> SandboxCaps {
        SandboxCaps::default()
    }

    fn create<'a>(
        &'a self,
        _run: RunId,
        _policy: &'a SandboxPolicy,
    ) -> BoxFuture<'a, Result<Box<dyn SandboxInstance>, factory_sandbox::Error>> {
        panic!("an instance of a backend that provides no level")
    }

    fn reap<'a>(
        &'a self,
        _record: &'a SandboxRecord,
    ) -> BoxFuture<'a, Result<(), factory_sandbox::Error>> {
        Box::pin(async { Ok(()) })
    }
}

// The lines of a script.

/// Echoes the one message, the prompt, so that the record holds it.
fn echo() -> String {
    "!message".to_owned()
}

/// An `assistant` line of one model call with its usage.
fn turn(id: &str) -> String {
    json!({
        "type": "assistant",
        "message": {
            "id": id, "model": MODEL,
            "content": [{"type": "text", "text": "working"}],
            "usage": {"input_tokens": 100, "output_tokens": 20},
        },
    })
    .to_string()
}

/// A `result` line of subtype `success` with `output`.
fn result(output: &Value) -> String {
    json!({
        "type": "result", "subtype": "success", "is_error": false,
        "structured_output": output, "total_cost_usd": 0.01, "modelUsage": {},
    })
    .to_string()
}

/// A result of the implementer with `status`, which meets AC-1 and leaves
/// the manual AC-2 unmet, as a `success` may (10.5).
fn implemented(status: &str, questions: &[&str]) -> Value {
    json!({
        "status": status,
        "summary": "Did the thing.",
        "commit_subject": "Do the thing",
        "criteria": [
            {"id": "AC-1", "state": "met", "evidence": "tests::it"},
            {"id": "AC-2", "state": "not_met", "evidence": "for a person"},
        ],
        "questions": questions,
        "follow_ups": [],
        "notes": "Next: polish the thing.",
    })
}

/// A reviewer's result (11.5) that satisfies AC-1, reads the manual AC-2
/// as not satisfied, which fails nothing (VAL-11), and holds `findings`.
fn review_result(findings: &[Value]) -> Value {
    json!({
        "verdict": "approve",
        "criteria": [
            {"id": "AC-1", "satisfied": true, "evidence": "tests::it", "confidence": "high"},
            {"id": "AC-2", "satisfied": false, "evidence": "for a person", "confidence": "low"},
        ],
        "findings": findings,
        "scope_creep": [],
    })
}

/// The plan of the planner's results.
const PLAN: &str = "# Plan\n\nAppend a line to `src/lib.rs` (AC-1).\n";

/// A planner's result (10.5) with `status` and the issues that it
/// proposes.
fn planned(status: &str, issues: &[Value]) -> Value {
    json!({
        "status": status,
        "summary": "Append a line.",
        "plan_markdown": PLAN,
        "questions": [],
        "issues": issues,
    })
}

/// A finding of the reviewer with `severity`, on the axis `spec`.
fn review_finding(severity: &str) -> Value {
    json!({
        "axis": "spec",
        "cites": "AC-1",
        "severity": severity,
        "path": "src/lib.rs",
        "line": 1,
        "problem": "It breaks the thing.",
        "suggestion": "Mend the thing.",
    })
}

fn session(report: &Report) -> &SessionReport {
    match &report.outcome {
        Outcome::Implemented { session, .. }
        | Outcome::Returned {
            session: Some(session),
            ..
        }
        | Outcome::Halted {
            halt: Halt::NeedsHuman { session, .. },
            ..
        } => session,
        Outcome::Published {
            verified: Some(verified),
            ..
        } => captured_session(verified).unwrap_or_else(|| panic!("{}", report.text())),
        other => panic!("{other:?}\n{}", report.text()),
    }
}

/// The session of a run whose session ended with `success`, after which
/// capture built a candidate that the integrity check passed, or found
/// nothing changed (ORCH-10).
fn succeeded(report: &Report) -> &SessionReport {
    match &report.outcome {
        Outcome::Returned {
            cause: Return::Unchanged,
            session: Some(session),
            ..
        } => session,
        Outcome::Published {
            verified: Some(verified),
            ..
        } => captured_session(verified).unwrap_or_else(|| panic!("{}", report.text())),
        other => panic!("{other:?}\n{}", report.text()),
    }
}

/// The session whose work the capture of `verified` took, where this `sf
/// run` ran it.
fn captured_session(verified: &run::Verified) -> Option<&SessionReport> {
    verified
        .captured
        .as_ref()
        .and_then(|captured| captured.session.as_ref())
        .map(|(_, session)| session)
}

/// The verify of a run that this `sf run` verified and then published, and
/// the stage that the run stands at.
fn verified(report: &Report) -> (&run::Verified, Stage) {
    match &report.outcome {
        Outcome::Published {
            verified: Some(verified),
            stage,
            ..
        } => (&**verified, *stage),
        other => panic!("{other:?}\n{}", report.text()),
    }
}

fn returned(report: &Report) -> (Return, PathBuf) {
    match &report.outcome {
        Outcome::Returned {
            cause, feedback, ..
        } => (*cause, feedback.clone()),
        other => panic!("{other:?}\n{}", report.text()),
    }
}

/// The lines of `events.jsonl` that the record kept.
fn recorded(dirs: &RunDir) -> Vec<String> {
    std::fs::read_to_string(dirs.events())
        .unwrap_or_default()
        .lines()
        .filter_map(|entry| serde_json::from_str::<Value>(entry).ok())
        .filter_map(|entry| entry["line"].as_str().map(str::to_owned))
        .collect()
}

/// The events of the journal, each by its kind with its detail, read from
/// the store's file as the audit would (13.8): the store has no call that
/// reads one back (ORCH-2).
fn events(world: &World) -> Vec<(String, Value)> {
    let db = rusqlite::Connection::open_with_flags(
        world.data_dir().join(factory_store::STORE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut statement = db
        .prepare("SELECT kind, detail FROM events ORDER BY seq")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .map(|row| {
            let (kind, detail) = row.unwrap();
            (kind, serde_json::from_str(&detail).unwrap())
        })
        .collect()
}

/// The detail of the first event of `kind`.
fn event(world: &World, kind: &str) -> Value {
    events(world)
        .into_iter()
        .find(|(found, _)| found == kind)
        .unwrap_or_else(|| panic!("no event {kind}"))
        .1
}

/// The digest of the last entry of `events.jsonl` (AG-6).
fn last_digest(dirs: &RunDir) -> String {
    use sha2::Digest as _;

    let text = std::fs::read_to_string(dirs.events()).unwrap();
    let last = text.lines().last().unwrap();
    let digest = sha2::Sha256::digest(last.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn activity(seq: u64) -> ActivityId {
    ActivityId { run: RUN, seq }
}

// The tests.

fn a_session_that_succeeds_is_captured_as_a_candidate_with_its_records() {
    within(async {
        let world = World::new("ok", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), turn("msg_1"), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let (
            run::Verified {
                candidate,
                tree,
                flags,
                captured:
                    Some(run::Capture {
                        seq,
                        session: Some((summary, _)),
                    }),
                ..
            },
            stage,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        // 11.3: `src/new.rs` draws no rule; verify passes, and the run
        // stands at `publish` (11.2).
        assert_eq!(stage, Stage::HumanReview);
        assert_eq!(*flags, Some(Vec::new()));
        assert_eq!(*seq, 1);
        assert_eq!(summary, "Did the thing.");
        let dirs = world.run_dir();
        // 9.1, 9.2: `host.git` and the workspace, from `base_sha`.
        assert_eq!(
            git(
                &dirs.root,
                &["--git-dir=host.git", "rev-parse", "refs/heads/main"]
            ),
            world.head
        );
        assert_eq!(git(&dirs.workspace(), &["rev-parse", "HEAD"]), world.head);
        assert!(git(&dirs.workspace(), &["remote"]).is_empty());
        assert_eq!(
            std::fs::read_to_string(dirs.workspace().join("src/lib.rs")).unwrap(),
            "pub fn it() {}\n"
        );
        // 9.4, 5.6: the candidate in `host.git`, with `base_sha` as its
        // parent, the App's bot as author and committer at the journalled
        // date, the session's subject and the host's trailers.
        let host = |args: &[&str]| {
            let mut all = vec!["--git-dir=host.git"];
            all.extend_from_slice(args);
            git(&dirs.root, &all)
        };
        assert_eq!(
            host(&["rev-parse", &format!("{}^{{tree}}", candidate.0)]),
            tree.0
        );
        assert_eq!(
            host(&["show", "-s", "--format=%P", &candidate.0]),
            world.head
        );
        assert_eq!(
            host(&["show", &format!("{}:src/new.rs", candidate.0)]),
            "pub fn new() {}"
        );
        let bot = world.fake.bot(APP).unwrap().id();
        let identity = format!(
            "sf-scratch-app[bot] <{bot}+sf-scratch-app[bot]@users.noreply.github.com> 1764000000"
        );
        assert_eq!(
            host(&[
                "show",
                "-s",
                "--format=%an <%ae> %at%n%cn <%ce> %ct",
                &candidate.0
            ]),
            format!("{identity}\n{identity}")
        );
        let run_text = run::run_id_text(RUN);
        assert_eq!(
            host(&["show", "-s", "--format=%B", &candidate.0]),
            format!(
                "Do the thing\n\nFactory-Issue: {number}\nFactory-Run: {run_text}\n\
                 Factory-Agent: {FAKE_CLI} {MODEL}\n\
                 Co-authored-by: sapientpants <305936+sapientpants@users.noreply.github.com>\n"
            )
        );
        // ORCH-6: on the row by its SHA and its tree, before any push.
        let row = world.store().run(RUN).unwrap().unwrap();
        assert_eq!(
            row.candidate,
            Some(factory_store::Candidate {
                sha: candidate.clone(),
                tree: tree.clone(),
            })
        );
        assert_eq!(row.captured_tree.as_ref(), Some(tree));
        // The run goes on to publish, which pushed the candidate (8.5).
        assert_eq!(row.pushed_head.as_ref(), Some(candidate));
        assert!(
            !writes(&world)
                .iter()
                .any(|write| write.contains("/git/") && !write.ends_with("/git/refs")),
            "{:?}",
            writes(&world)
        );
        // The capture is a stage execution of its own, ended with the
        // candidate, and its event holds the parents, the dates and the
        // message (ORCH-6).
        let capture = world.store().activity(activity(1)).unwrap().unwrap();
        assert_eq!(capture.kind, Stage::Capture);
        assert!(
            matches!(&capture.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::Captured(candidate.clone())),
            "{capture:?}"
        );
        let captured = events(&world)
            .into_iter()
            .rev()
            .find(|(kind, detail)| kind == "activity_ended" && detail["stage"] == "capture")
            .unwrap()
            .1;
        assert_eq!(captured["stage"], "capture");
        assert_eq!(captured["outcome"], "captured");
        assert_eq!(captured["next"], "integrity");
        assert_eq!(captured["candidate"]["sha"], candidate.0.as_str());
        assert_eq!(captured["candidate"]["parents"][0], world.head.as_str());
        assert_eq!(captured["candidate"]["author_date"], 1_764_000_000);
        assert_eq!(captured["candidate"]["committer_date"], 1_764_000_000);
        assert!(
            captured["candidate"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Do the thing\n\nFactory-Issue: ")
        );
        // AG-2a: the instruction set at the policy commit, in the system
        // prompt file of the stage execution.
        let system = std::fs::read_to_string(dirs.exec().join("0/agent/system-prompt.md")).unwrap();
        assert!(system.contains("<<<BEGIN file AGENTS.md"), "{system}");
        assert!(system.contains(GUIDE), "{system}");
        // The prompt that the session was given: the task block, an empty
        // handoff and the ids of the criteria.
        let lines = recorded(&dirs);
        let prompt: Value = serde_json::from_str(&lines[0]).unwrap();
        let prompt = prompt["message"]["content"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("Do the thing"), "{prompt}");
        assert!(
            prompt.contains("No earlier session of this run left a handoff."),
            "{prompt}"
        );
        assert!(prompt.contains("AC-1, AC-2"), "{prompt}");
        // ORCH-6: the row of the activity, ended with its digest.
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert_eq!(row.kind, Stage::Implement);
        assert_eq!(row.model.as_deref(), Some(MODEL));
        assert!(row.process.is_some(), "{row:?}");
        let ActivityState::Ended(end) = &row.state else {
            panic!("{row:?}");
        };
        assert_eq!(end.outcome, ActivityOutcome::Succeeded);
        assert_eq!(
            end.chain_digest.as_deref(),
            Some(last_digest(&dirs).as_str())
        );
        assert_eq!(store.live_activities().unwrap(), []);
        // `spend`, from the batches.
        let spend = store.spend(RUN).unwrap();
        assert_eq!(spend.len(), 1, "{spend:?}");
        assert_eq!(spend[0].kind, SpendKind::Call);
        assert_eq!(spend[0].activity, activity(0));
        assert_eq!(spend[0].usage.input_tokens, 100);
        let run = store.run(RUN).unwrap().unwrap();
        assert_eq!(run.stage, Stage::HumanReview);
        assert_eq!(run.hit, None);
        assert_eq!(run.spend.input_tokens, 100);
        assert_eq!(run.feedback, None);
        assert_eq!(run.rounds.verify, 0);
        // 11.2, WS-14: verify is a stage execution of its own, on an export
        // of the candidate in `exec/<seq>/export/`, which holds the
        // candidate's paths and no repository. The integrity check had no
        // row, so verify has the `<seq>` after the capture's.
        let verify = store.activity(activity(2)).unwrap().unwrap();
        assert_eq!(verify.kind, Stage::Verify);
        assert_eq!(verify.model, None);
        assert!(verify.process.is_some(), "{verify:?}");
        assert!(
            matches!(&verify.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::Succeeded),
            "{verify:?}"
        );
        let export = dirs.exec().join("2/export");
        assert_eq!(
            std::fs::read_to_string(export.join("src/new.rs")).unwrap(),
            "pub fn new() {}\n"
        );
        assert!(!export.join(".git").exists());
        assert!(dirs.exec().join("2/target").is_dir());
        // VAL-14a: the results of integrity and of verify, where the body
        // of the pull request reads them.
        let result = |name: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(dirs.stages().join(name)).unwrap())
                .unwrap()
        };
        let integrity = result("2-integrity.json");
        assert_eq!(integrity["outcome"], "succeeded");
        assert_eq!(integrity["candidate"], candidate.0.as_str());
        let verified = result("2-verify.json");
        assert_eq!(verified["outcome"], "succeeded");
        assert_eq!(verified["candidate"], candidate.0.as_str());
        assert_eq!(verified["tree"], tree.0.as_str());
        assert_eq!(verified["next"], "publish");
        assert_eq!(verified["commands"][0]["command"], VERIFY[0]);
        assert_eq!(verified["commands"][0]["exit"]["code"], 0);
        assert!(dirs.logs().join("2-verify.setup.log").exists());
        assert!(dirs.logs().join("2-verify.1.log").exists());
        // 9.1: the notes of the result, and the result itself.
        assert_eq!(
            std::fs::read_to_string(dirs.progress()).unwrap(),
            "Next: polish the thing."
        );
        let stage: Value = serde_json::from_str(
            &std::fs::read_to_string(dirs.root.join("stages/0-implement.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stage["status"], "success");
        // ORCH-12: a build of M1a ends its pipeline at `ci`, with 0.
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        // What the operator is told: the stage, the summary and where the
        // session left its records.
        let text = report.text();
        let session = session(&report);
        for part in [
            format!("built the candidate {}", candidate.0),
            "(stage execution 1)".to_owned(),
            "passed".to_owned(),
            "Every required check is satisfied".to_owned(),
            "the pull request is ready for review".to_owned(),
            "review is requested from sapientpants".to_owned(),
            "`human_review`".to_owned(),
            "the draft pull request #2 is created".to_owned(),
            format!("pull request: https://github.com/{SCRATCH}/pull/2"),
            format!("tree: {}", tree.0),
            "summary: Did the thing.".to_owned(),
            format!("session: {} (stage execution 0)", session.uuid),
            format!("events: {}", dirs.root.join("events.jsonl").display()),
            format!(
                "stderr: {}",
                dirs.root.join("logs/0-implement.stderr.log").display()
            ),
            format!(
                "denied requests: 0 (the log is {})",
                dirs.root.join("logs/denied.jsonl").display()
            ),
        ] {
            assert!(text.contains(&part), "{part}\n{text}");
        }
        let json = json(&report);
        assert_eq!(json["ok"], true);
        assert_eq!(json["outcome"], "published");
        assert_eq!(json["stage"], "human_review");
        assert_eq!(json["checks"]["conclusion"], "satisfied");
        assert_eq!(json["checks"]["required"][0]["name"], "test");
        assert_eq!(json["checks"]["required"][0]["state"], "satisfied");
        assert_eq!(json["pull_request"], 2);
        assert_eq!(json["head"], candidate.0.as_str());
        assert_eq!(json["created"], true);
        let ran = &json["verified"];
        assert_eq!(ran["capture_seq"], 1);
        assert_eq!(ran["flags"], json!([]));
        assert_eq!(ran["candidate"], candidate.0.as_str());
        assert_eq!(ran["tree"], tree.0.as_str());
        assert_eq!(ran["summary"], "Did the thing.");
        assert_eq!(ran["session"]["seq"], 0);
        assert_eq!(ran["session"]["session_id"], session.uuid.as_str());
        assert_eq!(ran["session"]["denied_requests"], 0);
        assert_eq!(ran["session"]["events"], dirs.events().to_str().unwrap());
        assert_eq!(ran["session"]["stderr"], session.stderr.to_str().unwrap());
        assert_eq!(
            ran["session"]["denied_log"],
            dirs.root.join("logs/denied.jsonl").to_str().unwrap()
        );
        // 9.3: the implementer's target directory of the run.
        assert!(dirs.root.join("target").is_dir());
        // The journal: the instruction set with the row made live (AG-2b),
        // the batch with its one call, and the end.
        let started = event(&world, "activity_started");
        assert_eq!(started["session_id"], session.uuid.as_str());
        assert_eq!(started["instructions"]["files"][0]["path"], "AGENTS.md");
        assert_eq!(started["instructions"]["files"][1]["path"], "docs/guide.md");
        assert_eq!(started["instructions"]["left_out"][0]["path"], "NOTES.md");
        assert!(started["instructions"]["files"][0]["blob"].is_string());
        let batches: Vec<Value> = events(&world)
            .into_iter()
            .filter(|(kind, _)| kind == "usage_batch")
            .map(|(_, detail)| detail)
            .collect();
        assert_eq!(
            batches
                .iter()
                .map(|batch| batch["calls"].as_u64().unwrap())
                .sum::<u64>(),
            1
        );
        let ended = event(&world, "activity_ended");
        assert_eq!(ended["outcome"], "succeeded");
        assert_eq!(ended["stage"], "capture");
        // 5.4, GH-4: one status comment, edited in place at the start of
        // each stage, `ci`, `ready` and `human_review` among them, whose
        // marker holds the pull request and the head from the transition to
        // `ci` on.
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "human_review");
        assert_eq!(marker.pr, Some(2));
        assert_eq!(marker.head_sha.as_deref(), Some(candidate.0.as_str()));
        assert_eq!(marker.run_id, run::run_id_text(RUN));
        assert_eq!(marker.rounds.verify, 0);
        assert!(body.contains("| Stage | `human_review` |"), "{body}");
        assert!(body.contains("pull/2/checks"), "{body}");
        assert!(
            body.contains("| Enforcement mode | factory-enforced |"),
            "{body}"
        );
        assert!(!body.contains("Last error"), "{body}");
        // implement, capture, integrity, verify, publish, ci, ready and
        // human_review.
        assert_eq!(status_edits(&world), 8);
        assert_eq!(
            store.run(RUN).unwrap().unwrap().status_comment,
            Some(world.fake.comments(SCRATCH, number)[0].id)
        );
    });
}

/// The second repository of [`a_driver_advances_the_runs_of_two_repositories_of_one_store`].
const OTHER: &str = "sapientpants/sf-scratch-other";

/// An id generator that gives `ids` in their order.
struct Ids(Vec<RunId>);

impl IdGen for Ids {
    fn run_id(&mut self) -> RunId {
        self.0.remove(0)
    }
}

/// CLI-3: one driver, bound to no repository and to no invocation, advances
/// a run of each of two repositories of one store in one process, each in
/// its turn, from the claim to `human_review`. The repository of each run,
/// with its installation and its entry of `[[repository]]`, is found from
/// the run (16.4).
fn a_driver_advances_the_runs_of_two_repositories_of_one_store() {
    within(async {
        let world = World::new("two", &[ADD_FILE]);
        let (other, _) = fit(
            &world.fake,
            OTHER,
            &world.dir.join("other"),
            &policy(&[ADD_FILE], (VERIFY, VERIFY_TIMEOUT)),
            &world.operator,
        );
        // Each entry has its required check (VAL-8).
        let config = world.config(&format!(
            "{GREEN}[[repository]]\nname = \"{OTHER}\"\nreview = false\n{GREEN}"
        ));
        world.script(&[echo(), turn("msg_1"), result(&implemented("success", &[]))]);
        let first = RUN;
        let second = RunId(RUN.0 + 1);
        // Each claim is that of `sf run` given nothing to run a session
        // with, which leaves the run at `implement`. The run of the second
        // entry of `[[repository]]` comes first, so that the driver, which
        // knows no repository, reads the first entry's id and passes it by.
        let mut claimed = Vec::new();
        for (repository, run) in [(OTHER, second), (SCRATCH, first)] {
            let number =
                world
                    .fake
                    .open_issue(repository, Some(&world.operator), "Do the thing", BODY);
            world.fake.change_issue(
                repository,
                number,
                Some(&world.operator),
                Change::Label("state:ready"),
            );
            let target = Target::parse(&format!("{repository}#{number}")).unwrap();
            let report = run::run(
                &config,
                &target,
                Inputs {
                    api: world.fake.url(),
                    timer: world.timer.clone(),
                    triple: Some(HOST),
                    clock: &FixedClock,
                    ids: &mut Ids(vec![run]),
                    sessions: None,
                    shutdown: CancellationToken::new(),
                },
            )
            .await;
            assert!(
                matches!(report.outcome, Outcome::Claimed { run: claimed, stage: Stage::Implement, .. } if claimed == run),
                "{}",
                report.text()
            );
            claimed.push((repository, number, run));
        }

        let store = world.store();
        let token = Token::read(&world.dir.join("token")).unwrap();
        let scan = Scan::new([token.value()]).unwrap();
        let app = run::app(
            APP,
            &world.key,
            world.fake.url(),
            world.timer.clone(),
            scan,
            Budget::DEFAULT,
            &store,
        )
        .unwrap();
        let git = GitCli::new(git_program());
        let remotes = [
            (SCRATCH, Remote::path(&world.upstream).unwrap()),
            (OTHER, Remote::path(&other).unwrap()),
        ];
        let remote = move |repository: &factory_github::app::Repository| {
            let name = repository.to_string();
            remotes
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, remote)| remote.clone())
                .ok_or_else(|| format!("no remote of {name}"))
        };
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&world.fake_dir());
        let sessions = Sessions {
            sandbox: Ok(&backend),
            connect: nowhere,
            git: &git,
            remote: &remote,
            agent: Agent::Driver {
                driver: &fake,
                mounts: Vec::new(),
                cli: FAKE_CLI,
            },
            idle: Duration::from_secs(3_600),
            batch_interval: Duration::ZERO,
            advisory: None,
        };
        let shutdown = CancellationToken::new();
        let driver = Driver::new(Parts {
            app: &app,
            store: &store,
            config: &config,
            clock: &FixedClock,
            triple: Some(HOST),
            token: Some(&token),
            sessions: Some(&sessions),
            shutdown: &shutdown,
            plan: None,
            timer: world.timer.as_ref(),
            stops: None,
        });
        let since = world.timer.wall();
        let mut going = [Going::new(since), Going::new(since)];
        let mut made = [Made::default(), Made::default()];
        let mut rested: [Option<Outcome>; 2] = [None, None];
        let mut advances = 0;
        while rested.iter().any(Option::is_none) {
            for (index, (_, _, run)) in claimed.iter().enumerate() {
                if rested[index].is_some() {
                    continue;
                }
                let advanced = driver.advance(*run, &mut going[index]).await.unwrap();
                rested[index] = made[index].take(advanced, &mut going[index]);
                advances += 1;
                world.sync_clocks();
            }
        }
        // implement, capture, integrity, verify, publish, and the wait at
        // `ci` with the writes of `ready`, for each run.
        assert_eq!(advances, 12);
        for ((repository, number, run), outcome) in claimed.iter().zip(rested) {
            let Some(Outcome::Published {
                run: published_run,
                stage: Stage::HumanReview,
                published,
                verified: Some(verified),
                wait: Some(_),
            }) = outcome
            else {
                panic!("{repository}: {outcome:?}");
            };
            assert_eq!(published_run, *run);
            assert!(verified.captured.is_some());
            assert_eq!(
                published.url,
                format!(
                    "https://github.com/{repository}/pull/{}",
                    published.pull_request
                )
            );
            let row = store.run(*run).unwrap().unwrap();
            assert_eq!(row.stage, Stage::HumanReview);
            assert_eq!(row.issue.repo.0, world.fake.repository_id(repository));
            assert_eq!(row.issue.number, *number);
            // Each pull request is in the repository of its run, from its
            // work branch.
            let pulls = world.fake.pull_requests(repository);
            assert_eq!(pulls.len(), 1, "{repository}: {pulls:?}");
            assert_eq!(pulls[0].number, published.pull_request);
            assert_eq!(
                world
                    .fake
                    .branch(repository, &format!("factory/issue-{number}")),
                row.pushed_head.map(|head| head.0)
            );
            assert_eq!(
                world.fake.issue_labels(repository, *number),
                [IN_REVIEW.to_owned()]
            );
        }
    });
}

fn a_failed_setup_command_stops_the_run_and_starts_no_session() {
    within(async {
        let world = World::new("setup", &["echo prepared", "echo broken >&2; exit 3"]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let Outcome::Halted {
            stage,
            halt: Halt::SetupFailed { command, how, log },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Implement);
        assert_eq!(command, "echo broken >&2; exit 3");
        assert!(how.contains('3'), "{how}");
        let log_path = log.clone();
        let log = std::fs::read_to_string(log).unwrap();
        assert!(log.contains("prepared"), "{log}");
        assert!(log.contains("broken"), "{log}");
        let dirs = world.run_dir();
        assert!(recorded(&dirs).is_empty(), "no session started");
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert!(
            matches!(&row.state, ActivityState::Ended(end) if end.outcome == ActivityOutcome::SetupFailed),
            "{row:?}"
        );
        assert_eq!(store.run(RUN).unwrap().unwrap().stage, Stage::Implement);
        assert!(report.text().contains("ORCH-11"), "{}", report.text());
        let json = json(&report);
        assert_eq!(json["outcome"], "stopped");
        assert_eq!(json["stage"], "implement");
        assert_eq!(json["reason"], "setup_failed");
        assert_eq!(json["command"], "echo broken >&2; exit 3");
        assert_eq!(json["error"], how.as_str());
        assert_eq!(json["log"], log_path.to_str().unwrap());
        let text = report.text();
        assert!(text.contains("echo broken"), "{text}");
        assert!(
            text.contains(&format!("setup log: {}", log_path.display())),
            "{text}"
        );
        assert!(text.contains("Remove the cause"), "{text}");
        let ended = event(&world, "activity_ended");
        assert_eq!(ended["outcome"], "setup_failed");
        assert_eq!(ended["setup"]["category"], "infrastructure");
    });
}

/// The setup command that stops a run before its session, so that a test
/// of what comes before it starts none.
const SETUP_FAILS: &str = "exit 3";

fn setup_failed(report: &Report) -> bool {
    matches!(
        &report.outcome,
        Outcome::Halted {
            halt: Halt::SetupFailed { .. },
            ..
        }
    )
}

fn a_run_fetches_the_advisory_database_into_the_data_directory() {
    within(async {
        let world = World::new("advisory", &[SETUP_FAILS]).with_advisory(None);
        let number = world.approved();
        let config = world.config("");

        let report = world.run(&config, number).await;

        assert!(setup_failed(&report), "{}", report.text());
        assert_eq!(report.advisory, None);
        let clone = factory_daemon::advisory::clone_dir(
            config.data_dir.as_path(),
            &Rust.advisory_database(),
        );
        assert!(clone.join(ADVISORY_FILE).is_file(), "{}", clone.display());
        assert!(
            config
                .data_dir
                .as_path()
                .join("advisory-dbs/advisory-db-3157b0e258782691")
                .is_dir()
        );
        assert!(json(&report).get("advisory_fetch").is_none());
    });
}

fn a_fetch_of_the_advisory_database_that_fails_is_reported_and_the_run_goes_on() {
    within(async {
        let world = World::new("advisory-fails", &[SETUP_FAILS]);
        let gone = Remote::path(&world.dir.join("gone.git")).unwrap();
        let world = world.with_advisory(Some(gone));
        let number = world.approved();
        let config = world.config("");

        let report = world.run(&config, number).await;

        // The run went on to its stage.
        assert!(setup_failed(&report), "{}", report.text());
        let failure = report.advisory.clone().expect("the fetch failed");
        assert_eq!(failure.age, None);
        let text = report.text();
        assert!(
            text.contains("the advisory database could not be fetched (VAL-1a)"),
            "{text}"
        );
        assert!(text.contains("there is no clone"), "{text}");
        let json = json(&report);
        assert_eq!(json["advisory_fetch"]["error"], failure.error.as_str());
        assert_eq!(json["advisory_fetch"]["last_fetch_age_secs"], Value::Null);
        assert_eq!(json["reason"], "setup_failed");
    });
}

fn json(report: &Report) -> Value {
    serde_json::from_str(&report.json()).unwrap()
}

/// Runs a session of `script` with `extra` in the configuration and
/// `idle` as the idle deadline, and asserts the return of ORCH-10.
fn returns(tag: &str, script: &[String], extra: &str, idle: Duration) -> (World, Report) {
    let world = World::new(tag, &[]);
    let number = world.approved();
    world.script(script);
    let config = world.config(extra);
    let mut report = None;
    within(async {
        report = Some(world.run_idle(&config, number, idle).await);
    });
    let report = report.unwrap();
    // ORCH-10: the run is at `implement`, names the feedback and moved no
    // counter, and nothing of the session is kept as a result.
    let store = world.store();
    let run = store.run(RUN).unwrap().unwrap();
    assert_eq!(run.stage, Stage::Implement, "{}", report.text());
    assert_eq!(run.feedback.as_deref(), Some("0-implement.md"));
    assert_eq!(run.rounds, factory_core::engine::Rounds::default());
    assert_eq!(run.candidate, None);
    assert_eq!(store.live_activities().unwrap(), []);
    assert_eq!(report.exit_code(), ExitCode::FAILURE);
    let text = report.text();
    assert!(text.contains("ORCH-10"), "{text}");
    assert!(text.contains("0-implement.md"), "{text}");
    assert!(text.contains("Run `sf run` again"), "{text}");
    let (cause, feedback) = returned(&report);
    let (name, said) = match cause {
        Return::AgentFailed => ("agent_failure", "the session failed"),
        Return::Stalled => ("stall", "the session stalled"),
        Return::Looped => ("loop", "a loop of tool calls"),
        Return::LimitReached => ("limit", "the session reached a limit"),
        other => panic!("{other:?}"),
    };
    assert!(text.contains(said), "{text}");
    let json = json(&report);
    assert_eq!(json["outcome"], "returned");
    assert_eq!(json["stage"], "implement");
    assert_eq!(json["reason"], name);
    assert!(json["text"].as_str().unwrap().starts_with(said), "{json}");
    assert_eq!(json["feedback"], feedback.to_str().unwrap());
    assert_eq!(json["session"]["seq"], 0);
    (world, report)
}

fn feedback(report: &Report) -> String {
    std::fs::read_to_string(returned(report).1).unwrap()
}

fn a_session_that_ends_without_a_result_returns_as_an_agent_failure() {
    let (_world, report) = returns(
        "nores",
        &[echo(), turn("msg_1"), "!exit 1".to_owned()],
        "",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::AgentFailed);
    let text = feedback(&report);
    assert!(text.contains("without a `result` line"), "{text}");
    assert!(
        text.contains("Nothing of that session was captured"),
        "{text}"
    );
}

fn a_result_that_the_schema_rejects_returns_as_an_agent_failure() {
    let (_world, report) = returns(
        "schema",
        &[echo(), result(&json!({"status": "success"}))],
        "",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::AgentFailed);
    let text = feedback(&report);
    assert!(text.contains("does not match its schema"), "{text}");
}

fn a_success_that_leaves_out_a_criterion_returns_as_an_agent_failure() {
    let mut output = implemented("success", &[]);
    output["criteria"].as_array_mut().unwrap().pop();
    let (world, report) = returns(
        "missing",
        &[echo(), result(&output)],
        "",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::AgentFailed);
    let text = feedback(&report);
    assert!(text.contains("leave out AC-2"), "{text}");
    // A result that the checks refuse leaves no notes.
    assert!(!world.run_dir().progress().exists());
}

fn a_result_with_the_status_failed_returns_with_its_summary_and_notes() {
    let (world, report) = returns(
        "failed",
        &[echo(), result(&implemented("failed", &[]))],
        "",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::AgentFailed);
    let text = feedback(&report);
    assert!(text.contains("status `failed`"), "{text}");
    assert!(text.contains("Did the thing."), "{text}");
    assert_eq!(
        std::fs::read_to_string(world.run_dir().progress()).unwrap(),
        "Next: polish the thing."
    );
}

fn a_stall_returns_with_the_deadline_that_passed() {
    let (world, report) = returns(
        "stall",
        &[echo(), "!hang".to_owned()],
        "",
        Duration::from_millis(300),
    );
    assert_eq!(returned(&report).0, Return::Stalled);
    let text = feedback(&report);
    assert!(text.contains("idle deadline"), "{text}");
    assert_eq!(event(&world, "stalled")["seq"], 0);
}

fn a_loop_returns_with_the_note_that_describes_it() {
    let (world, report) = returns(
        "loop",
        &[echo(), "!loop 1".to_owned()],
        "",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::Looped);
    let text = feedback(&report);
    assert!(text.contains("loop of tool calls"), "{text}");
    assert!(text.contains("step 0"), "{text}");
    assert_eq!(event(&world, "loop_detected")["seq"], 0);
}

fn a_session_limit_returns_with_the_limit_that_it_reached() {
    let (world, report) = returns(
        "limit",
        &[echo(), turn("msg_1"), turn("msg_2"), "!hang".to_owned()],
        "[limits.session]\nturns = 1\n",
        Duration::from_secs(3_600),
    );
    assert_eq!(returned(&report).0, Return::LimitReached);
    let text = feedback(&report);
    assert!(text.contains("limit of turns"), "{text}");
    // The usage of the session up to the limit is in `spend`.
    assert!(!world.store().spend(RUN).unwrap().is_empty());
    assert_eq!(event(&world, "limit_reached")["limit"], "Turns");
}

fn a_result_that_needs_a_human_stops_the_run_with_its_questions() {
    within(async {
        let world = World::new("human", &[]);
        let number = world.approved();
        world.script(&[
            echo(),
            result(&implemented("needs_human", &["Which colour?", "How big?"])),
        ]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let Outcome::Halted {
            stage,
            halt: Halt::NeedsHuman { questions, .. },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Implement);
        assert_eq!(questions, &["Which colour?", "How big?"]);
        let text = report.text();
        assert!(text.contains("Which colour?"), "{text}");
        assert!(text.contains("needs_human"), "{text}");
        assert!(text.contains("Answer by editing the issue"), "{text}");
        let json = json(&report);
        assert_eq!(json["outcome"], "stopped");
        assert_eq!(json["reason"], "needs_human");
        assert_eq!(json["stage"], "implement");
        assert_eq!(json["questions"][1], "How big?");
        assert_eq!(json["session"]["seq"], 0);
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        // 7.5: no failure of the agent, and the notes are kept.
        let store = world.store();
        assert_eq!(store.run(RUN).unwrap().unwrap().feedback, None);
        assert_eq!(
            std::fs::read_to_string(world.run_dir().progress()).unwrap(),
            "Next: polish the thing."
        );
        // ORCH-11: the report is the status comment's last error, the
        // questions in the fence of agent output (GH-5a).
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "implement");
        let (_, error) = body.split_once("**Last error**").unwrap();
        assert!(error.contains("```agent-output"), "{body}");
        assert!(error.contains("Which colour?"), "{body}");
        assert!(error.contains("needs_human"), "{body}");
    });
}

/// The path of the edit of the status comment of the issue `number`.
fn status_path(world: &World, number: u64) -> String {
    let id = world.fake.comments(SCRATCH, number)[0].id;
    format!("/repos/{SCRATCH}/issues/comments/{id}")
}

/// GH-4, ORCH-11: an edit of the status comment that GitHub refuses at the
/// start of a stage stops the run before its stage execution starts, with
/// its result in the journal; the next `sf run` starts the stage over. A
/// last error longer than a kilobyte is written whole (5.4).
fn a_refused_edit_at_the_start_of_a_stage_starts_no_stage_execution() {
    within(async {
        let world = World::new("status-start", &[]);
        let number = world.approved();
        let long = "Which colour? ".repeat(150);
        world.script(&[
            echo(),
            result(&implemented("needs_human", &[long.trim_end()])),
        ]);
        world.run(&world.config(""), number).await;
        let (body, _) = status_comment(&world, number);
        assert!(body.contains(long.trim_end()), "{body}");
        let activities = world.store().activities(RUN).unwrap().len();
        world.fake.refuse_once(
            "PATCH",
            &status_path(&world, number),
            &Refusal::new(403, &[], "Forbidden"),
        );

        let report = world.run(&world.config(""), number).await;

        let Outcome::Stopped {
            stage,
            stop: run::WriteStop::Failed { error },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Implement);
        assert!(error.contains("403"), "{error}");
        assert_eq!(world.store().activities(RUN).unwrap().len(), activities);
        let written = events(&world)
            .into_iter()
            .rev()
            .find(|(kind, _)| kind == "write_completed")
            .unwrap()
            .1;
        assert_eq!(written["write"], "update_status_comment");
        assert_eq!(written["outcome"], "failed");

        // The next `sf run` starts the stage over, with its session.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.run(&world.config(""), number).await;
        assert!(world.store().activities(RUN).unwrap().len() > activities);
    });
}

/// ORCH-10: the stage of the failed gate is left only once the edit of the
/// status comment has its result. An edit that GitHub refuses at a return
/// leaves the run at `verify`, with its candidate and its counter, and the
/// next `sf run` verifies again and returns, the counter then moved once.
fn a_refused_edit_at_a_return_leaves_the_stage_of_the_failed_gate() {
    within(async {
        const FAILING: &str = "exit 3";
        let world = World::verifying("status-ret", &[ADD_FILE], &[FAILING], VERIFY_TIMEOUT);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("needs_human", &["Sure?"]))]);
        world.run(&world.config(""), number).await;
        // The starts of implement, capture, integrity and verify pass; the
        // edit of the return is refused.
        world.fake.refuse_after(
            "PATCH",
            &status_path(&world, number),
            4,
            &Refusal::new(403, &[], "Forbidden"),
        );
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(
                &report.outcome,
                Outcome::Stopped {
                    stage: Stage::Verify,
                    stop: run::WriteStop::Failed { .. },
                    ..
                }
            ),
            "{:?}\n{}",
            report.outcome,
            report.text()
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Verify);
        assert_eq!(row.rounds.verify, 0);
        assert!(row.candidate.is_some());
        assert_eq!(row.feedback, None);
        assert_eq!(status_comment(&world, number).1.stage, "verify");

        let report = world.run(&world.config(""), number).await;
        let (cause, _) = returned(&report);
        assert_eq!(cause, Return::VerifyFailed);
        let row = run_row(&world);
        assert_eq!((row.stage, row.rounds.verify), (Stage::Implement, 1));
        assert_eq!(status_comment(&world, number).1.rounds.verify, 1);
    });
}

/// SEC-13, 19.4: a value of the scan in a text for the status comment. The
/// session asks a question that holds the token, which the report of the
/// stop takes: the write of the comment is not made, and the run stops for
/// the hit, which names the comment and not the value.
fn a_value_in_the_report_stops_the_write_of_the_status_comment() {
    within(async {
        let world = World::new("hit-status", &[]);
        let number = world.approved();
        let question = format!("Is {TOKEN} the right value?");
        world.script(&[
            echo(),
            result(&implemented("needs_human", &[question.as_str()])),
        ]);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Halted {
            stage,
            halt: Halt::Hit { places },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Implement);
        let place = format!("the status comment on issue {number}");
        assert_eq!(places, std::slice::from_ref(&place));
        assert!(!report.text().contains(TOKEN));
        assert_eq!(status_edits(&world), 1, "the start of `implement` alone");
        let (body, _) = status_comment(&world, number);
        assert!(!body.contains(TOKEN));
        assert!(!body.contains("Last error"), "{body}");
        let row = run_row(&world);
        assert_eq!(row.hit.as_deref(), Some(place.as_str()));
        assert_eq!(row.stage, Stage::Implement);
        // A run that a hit stopped starts no stage again (SEC-13).
        let again = world.run(&world.config(""), number).await;
        assert!(
            matches!(
                again.outcome,
                Outcome::Halted {
                    halt: Halt::Hit { .. },
                    ..
                }
            ),
            "{}",
            again.text()
        );
        assert_eq!(status_edits(&world), 1);
    });
}

fn run_again_after_a_return_a_fresh_session_has_the_feedback_in_its_handoff() {
    within(async {
        let world = World::new("again", &[]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("failed", &[]))]);
        let config = world.config("");
        let first = world.run(&config, number).await;
        let (_, feedback_file) = returned(&first);
        let first_session = session(&first).uuid.clone();
        let feedback_text = std::fs::read_to_string(&feedback_file).unwrap();
        // The workspace stays as the last session left it (INV-11).
        let dirs = world.run_dir();
        std::fs::write(dirs.workspace().join("left.txt"), "by the first session\n").unwrap();

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let second = world.run(&config, number).await;

        let session = succeeded(&second);
        assert_ne!(session.uuid, first_session);
        assert_eq!(session.seq, 1);
        let lines = recorded(&dirs);
        let prompts: Vec<String> = lines
            .iter()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["type"] == "user")
            .filter_map(|line| {
                line["message"]["content"][0]["text"]
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(prompts.len(), 2, "{lines:?}");
        assert!(prompts[1].contains("<<<BEGIN feedback handoff/feedback/0-implement.md"));
        assert!(
            prompts[1].contains(feedback_text.trim_end()),
            "{}",
            prompts[1]
        );
        assert!(!prompts[0].contains("<<<BEGIN feedback"));
        // The notes of the first result reach the second session (10.4).
        assert!(prompts[1].contains("<<<BEGIN progress handoff/progress.md"));
        assert!(prompts[1].contains("Next: polish the thing."));
        assert!(dirs.workspace().join("left.txt").exists());
        // Each session has an activity of its own, with the whole of its
        // limits: the second ended in `success`, and the capture that
        // followed it has one too.
        let store = world.store();
        let rows = store.activities(RUN).unwrap();
        let outcomes: Vec<_> = rows
            .iter()
            .map(|row| match &row.state {
                ActivityState::Ended(end) => end.outcome.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            outcomes[..2],
            [ActivityOutcome::Failed, ActivityOutcome::Succeeded]
        );
        assert!(
            matches!(outcomes[2], ActivityOutcome::Captured(_)),
            "{outcomes:?}"
        );
        // The session ids are in the events that made the rows live.
        let config_dirs: Vec<_> = [0, 1]
            .iter()
            .map(|seq| dirs.exec().join(seq.to_string()))
            .collect();
        assert!(config_dirs.iter().all(|dir| dir.join("home").is_dir()));
    });
}

fn the_proxy_refuses_an_unlisted_host_while_the_activity_lives_and_logs_it() {
    within(async {
        let marker = Path::new("/tmp").join(format!("sfi-{}-proxy-marker", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        // The setup command waits for the test to have made its request.
        let wait = format!("while [ ! -e {} ]; do sleep 0.05; done", marker.display());
        let world = World::new("proxy", &[wait.as_str()]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let socket = world.run_dir().exec().join("0/proxy.sock");

        let request = async {
            while !socket.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
            stream
                .write_all(b"CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\n\r\n")
                .await
                .unwrap();
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).await.unwrap();
            // A listed host that the proxy cannot reach is no denial
            // (SEC-10b).
            let mut listed = tokio::net::UnixStream::connect(&socket).await.unwrap();
            listed
                .write_all(
                    b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n",
                )
                .await
                .unwrap();
            let mut unreachable = Vec::new();
            listed.read_to_end(&mut unreachable).await.unwrap();
            assert!(unreachable.starts_with(b"HTTP/1.1 502"), "{unreachable:?}");
            std::fs::write(&marker, "").unwrap();
            String::from_utf8(answer).unwrap()
        };
        let (report, answer) = tokio::join!(world.run(&config, number), request);

        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        let session = session(&report);
        assert_eq!(session.denied, 1);
        let log = std::fs::read_to_string(&session.denied_log).unwrap();
        let record: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        assert_eq!(record["reason"], "host");
        assert_eq!(record["seq"], 0);
        assert_eq!(record["target"], "evil.example:443");
        assert_eq!(record["run"], run::run_id_text(RUN));
        // The time of the refusal, in milliseconds since the epoch.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let at = u128::from(record["at_ms"].as_u64().unwrap());
        assert!(now - 60_000 < at && at <= now, "{record}");
        let dirs = world.run_dir();
        assert_eq!(session.denied_log, dirs.root.join("logs/denied.jsonl"));
        let unreachable =
            std::fs::read_to_string(dirs.root.join("logs/unreachable.jsonl")).unwrap();
        let failure: Value = serde_json::from_str(unreachable.lines().next().unwrap()).unwrap();
        assert_eq!(failure["name"], "api.anthropic.com");
        assert_eq!(failure["seq"], 0);
        assert_eq!(failure["run"], run::run_id_text(RUN));
        assert!(
            failure["error"]
                .as_str()
                .unwrap()
                .contains("reached by no test")
        );
        assert_eq!(event(&world, "activity_ended")["denied"], 1);
        // AG-19: the listener is gone with the activity.
        assert!(!socket.exists());
        let _ = std::fs::remove_file(&marker);
    });
}

fn a_level_that_the_host_cannot_provide_claims_nothing() {
    within(async {
        let world = World::new("nolevel", &[]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let report = world
            .run_on(
                &config,
                number,
                Err("no bubblewrap here"),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
            )
            .await;

        // SEC-7: refused before the claim, so nothing is written.
        let Outcome::Refused(why) = &report.outcome else {
            panic!("{:?}", report.outcome);
        };
        assert!(why.contains("no bubblewrap here"), "{why}");
        assert!(why.contains("SEC-7"), "{why}");
        let writes: Vec<_> = world
            .fake
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET" && request.path != "/graphql")
            .filter(|request| !request.path.ends_with("/access_tokens"))
            .collect();
        assert!(writes.is_empty(), "{writes:?}");
        // Not even the store is created.
        assert!(!world.data_dir().exists());

        // A backend that this host has, of a lower level, is refused alike.
        let report = world
            .run_on(
                &config,
                number,
                Ok(&Unisolated),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
            )
            .await;
        let Outcome::Refused(why) = &report.outcome else {
            panic!("{:?}", report.outcome);
        };
        assert!(why.contains("level `process`"), "{why}");
        assert!(!world.data_dir().exists());

        // What a `sf run` that failed before its activity was live left at
        // the `<seq>` that no row names is no obstacle to the next one.
        let stale = world.run_dir().exec().join("0/home");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("left"), "").unwrap();
        let report = world.run(&config, number).await;
        assert_eq!(succeeded(&report).seq, 0);
        assert!(!stale.join("left").exists());
    });
}

fn a_session_that_cannot_start_ends_its_activity_as_abandoned() {
    within(async {
        let world = World::new("abandon", &[]);
        let number = world.approved();
        let config = world.config("");
        let fake = FakeAgent {
            program: world.dir.join("no-such-agent"),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&world.fake_dir());

        let report = world
            .run_on(
                &config,
                number,
                Ok(&backend),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
            )
            .await;

        let Outcome::Failed(why) = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(why.contains("the session cannot start"), "{why}");
        assert!(why.contains("abandoned"), "{why}");
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert!(
            matches!(row.state, ActivityState::Abandoned { .. }),
            "{row:?}"
        );
        assert_eq!(store.run(RUN).unwrap().unwrap().stage, Stage::Implement);
        assert_eq!(event(&world, "activity_abandoned")["seq"], 0);
    });
}

fn a_workspace_that_is_gone_is_created_again_from_base_sha() {
    within(async {
        let world = World::new("again-ws", &[]);
        let number = world.approved();
        world.script(&[echo(), "!exit 1".to_owned()]);
        let config = world.config("");
        returned(&world.run(&config, number).await);
        let dirs = world.run_dir();
        std::fs::remove_dir_all(dirs.workspace()).unwrap();

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let report = world.run(&config, number).await;

        succeeded(&report);
        assert_eq!(git(&dirs.workspace(), &["rev-parse", "HEAD"]), world.head);
    });
}

// Capture (9.4, ORCH-10, ORCH-11).

/// A setup command that leaves a FIFO in the workspace, which the scan of
/// capture rejects (9.4 step 1).
const ADD_FIFO: &str = "/usr/bin/mkfifo pipe";

/// A setup command that adds a line to a file at each session, so that each
/// round changes the workspace.
const ADD_LINE: &str = "echo round >> rounds.txt";

/// [`implemented`] with `subject` as the commit subject.
fn implemented_with_subject(subject: &str) -> Value {
    let mut result = implemented("success", &[]);
    result["commit_subject"] = json!(subject);
    result
}

/// The run row.
fn run_row(world: &World) -> factory_store::RunRow {
    world.store().run(RUN).unwrap().unwrap()
}

/// The number of commits in the run's `host.git`, reachable or not.
fn commits(dirs: &RunDir) -> usize {
    git(
        &dirs.root,
        &[
            "--git-dir=host.git",
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype)",
        ],
    )
    .lines()
    .filter(|kind| *kind == "commit")
    .count()
}

fn a_rejected_path_returns_to_implement_and_moves_the_verify_counter() {
    within(async {
        let world = World::new("cap-rej", &[ADD_FIFO]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::CaptureRejected);
        let dirs = world.run_dir();
        assert_eq!(feedback, dirs.feedback().join("1-capture.md"));
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(
            text.contains("pipe: not a regular file, directory or symbolic link"),
            "{text}"
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.candidate, None);
        assert_eq!(row.captured_tree, None);
        assert_eq!(row.feedback.as_deref(), Some("1-capture.md"));
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(commits(&dirs), 1);
        let capture = world.store().activity(activity(1)).unwrap().unwrap();
        assert!(
            matches!(&capture.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::GateFailed),
            "{capture:?}"
        );
        let json = json(&report);
        assert_eq!(json["reason"], "capture_rejected");
        assert!(json["session"].is_object(), "{json}");
        assert!(
            report
                .text()
                .contains("capture rejected a path or the subject"),
            "{}",
            report.text()
        );
    });
}

fn a_subject_that_breaks_the_rule_returns_to_implement_with_the_rule() {
    within(async {
        let world = World::new("cap-subj", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[
            echo(),
            result(&implemented_with_subject("Do the thing [skip ci]")),
        ]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::CaptureRejected);
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(text.contains("the skip token [skip ci]"), "{text}");
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.candidate, None);
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(commits(&world.run_dir()), 1);
    });
}

fn a_session_that_changed_nothing_returns_with_the_feedback_it_was_given() {
    within(async {
        let world = World::new("cap-same", &[]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("failed", &[]))]);
        let config = world.config("");
        let (_, given) = returned(&world.run(&config, number).await);
        let given = std::fs::read_to_string(given).unwrap();

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let report = world.run(&config, number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::Unchanged);
        let dirs = world.run_dir();
        assert_eq!(feedback, dirs.feedback().join("2-capture.md"));
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(text.contains("changed nothing"), "{text}");
        assert!(text.contains(given.trim_end()), "{text}");
        // No commit is made, and no counter moves (ORCH-10).
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.candidate, None);
        assert_eq!(row.captured_tree, None);
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        assert_eq!(row.feedback.as_deref(), Some("2-capture.md"));
        assert_eq!(commits(&dirs), 1);
        assert_eq!(json(&report)["reason"], "unchanged");
    });
}

fn a_capture_over_its_timeout_stops_the_run_and_the_next_starts_capture_over() {
    within(async {
        let world = World::new("cap-time", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let slow = world.config("[limits.capture]\ntimeout_secs = 1\n");
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost {
            staging_delay: Some(3),
            ..OnTheHost::new(&world.fake_dir())
        };

        let report = world
            .run_on(
                &slow,
                number,
                Ok(&backend),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
            )
            .await;

        let Outcome::Halted {
            stage: Stage::Capture,
            halt: Halt::CaptureTimedOut { seconds: 1 },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(
            report.text().contains("`capture` starts over"),
            "{}",
            report.text()
        );
        assert_eq!(json(&report)["reason"], "capture_timed_out");
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Capture);
        assert_eq!(row.candidate, None);
        assert!(matches!(
            world.store().activity(activity(1)).unwrap().unwrap().state,
            ActivityState::Abandoned { .. }
        ));

        // A run directory without its workspace has nothing to capture, and
        // the run keeps its stage.
        let dirs = world.run_dir();
        let aside = dirs.root.join("workspace.aside");
        std::fs::rename(dirs.workspace(), &aside).unwrap();
        let report = world.run(&world.config(""), number).await;
        let Outcome::Failed(why) = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(why.contains("nothing to capture"), "{why}");
        assert_eq!(run_row(&world).stage, Stage::Capture);
        std::fs::rename(&aside, dirs.workspace()).unwrap();

        let report = world.run(&world.config(""), number).await;

        let (
            run::Verified {
                captured: Some(run::Capture { seq, session }),
                ..
            },
            _,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*seq, 2);
        // No session ran in this `sf run`.
        assert_eq!(*session, None);
        assert!(run_row(&world).candidate.is_some());
    });
}

fn killed_during_capture_the_next_run_reaps_it_and_captures_again() {
    within(async {
        let world = World::new("cap-kill", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        world.sf_run_process(Some("capture-live")).await;

        {
            let store = world.store();
            let live = store.live_activities().unwrap();
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].id, activity(1));
            assert_eq!(live[0].kind, Stage::Capture);
            assert_eq!(store.run(RUN).unwrap().unwrap().candidate, None);
        }
        let written = writes(&world);

        let report = world.run(&world.config(""), number).await;

        assert_eq!(report.reaped.len(), 1, "{}", report.text());
        assert_eq!(report.reaped[0].activity, activity(1));
        let (
            run::Verified {
                candidate,
                captured: Some(run::Capture { seq, .. }),
                ..
            },
            _,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*seq, 2);
        assert_eq!(run_row(&world).candidate.unwrap().sha, *candidate);
        assert!(matches!(
            world.store().activity(activity(1)).unwrap().unwrap().state,
            ActivityState::Abandoned { .. }
        ));
        assert_eq!(
            writes(&world),
            [written.clone(), published_writes(2), ready_writes(1, 2)].concat()
        );
    });
}

fn killed_between_the_steps_of_a_capture_return_moves_the_counter_once() {
    within(async {
        let world = World::new("cap-kret", &[ADD_FIFO]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        world.sf_run_process(Some("capture-return-feedback")).await;

        let dirs = world.run_dir();
        assert!(dirs.feedback().join("1-capture.md").exists());
        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Capture);
            assert_eq!(row.rounds.verify, 0);
        }

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::CaptureRejected);
        assert_eq!(feedback, dirs.feedback().join("2-capture.md"));
        let row = run_row(&world);
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(row.feedback.as_deref(), Some("2-capture.md"));
    });
}

/// 19.4: a capture that was cut off after a return is made again, and no
/// earlier candidate reaches a gate.
fn a_capture_cut_off_after_a_return_is_made_again_from_the_last_tree() {
    within(async {
        let world = World::new("cap-again", &[ADD_LINE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let first_report = world.run(&config, number).await;
        let (
            run::Verified {
                candidate: first,
                tree: first_tree,
                ..
            },
            _,
        ) = verified(&first_report);
        let (first, first_tree) = (first.clone(), first_tree.clone());
        // The return of a failed gate as step 3 of ORCH-10 writes it: at
        // `implement`, with no candidate and with the tree that the
        // workspace was captured from.
        {
            use factory_store::{NewEvent, RunWrite, Transition};
            let store = world.store();
            let mut row = store.run(RUN).unwrap().unwrap();
            row.stage = Stage::Implement;
            row.candidate = None;
            row.rounds.verify += 1;
            store
                .commit(
                    Transition::event(NewEvent {
                        run: RUN,
                        at: Timestamp(9),
                        kind: "returned".to_owned(),
                        detail: "{}".to_owned(),
                    })
                    .with_run(RunWrite::Update(row)),
                )
                .unwrap();
        }
        world.for_sf_run(number);

        world.sf_run_process(Some("capture-live")).await;

        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Capture);
        assert_eq!(row.candidate, None);
        assert_eq!(row.captured_tree.as_ref(), Some(&first_tree));

        let report = world.run(&config, number).await;

        let (
            run::Verified {
                candidate, tree, ..
            },
            _,
        ) = verified(&report);
        assert_ne!(*candidate, first);
        let dirs = world.run_dir();
        assert_eq!(
            git(
                &dirs.root,
                &[
                    "--git-dir=host.git",
                    "show",
                    &format!("{}:rounds.txt", candidate.0)
                ]
            ),
            "round\nround"
        );
        let row = run_row(&world);
        assert_eq!(row.candidate.unwrap().sha, *candidate);
        assert_eq!(row.captured_tree.as_ref(), Some(tree));
        assert_eq!(row.rounds.verify, 1);
    });
}

// The stage `integrity` (11.3, SEC-13).

/// A setup command that adds a workflow at the root, which the App cannot
/// push (11.3, VAL-5e).
const ADD_WORKFLOW: &str =
    "mkdir -p .github/workflows && printf 'on: push\\n' > .github/workflows/ci.yml";

/// The world of `tag` with `setup`, and an issue of the operator's, approved
/// with `labels` beside `state:ready`.
fn approved_with(tag: &str, setup: &[&str], labels: &[&str]) -> (World, u64) {
    let world = World::new(tag, setup);
    let number = world
        .fake
        .open_issue(SCRATCH, Some(&world.operator), "Do the thing", BODY);
    for label in labels.iter().chain(&["state:ready"]) {
        world.fake.advance(Duration::from_secs(1));
        world.timer.advance(Duration::from_secs(1));
        world
            .fake
            .change_issue(SCRATCH, number, Some(&world.operator), Change::Label(label));
    }
    (world, number)
}

/// No push and no pull request reached `fake-github` (19.4): what was
/// written is the claim's ref, its labels and its status comment.
fn nothing_published(world: &World) {
    let written = writes(world);
    assert!(
        written.iter().all(|write| write.ends_with("/git/refs")
            || write.contains("/labels")
            || write.ends_with("/comments")),
        "{written:?}"
    );
    assert_eq!(world.fake.pull_requests(SCRATCH), []);
    // No push: every work branch is where the claim created it.
    let heads = git(
        &world.upstream,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/heads/factory/",
        ],
    );
    assert!(
        heads.lines().all(|head| head == world.head),
        "{heads} {}",
        world.head
    );
}

/// SEC-13, 19.4: the fake agent leaves the made-up value in a text file, in
/// a binary file, in the target of a symbolic link, in a path and in the
/// commit subject, each in a run of its own. Each run stops at `integrity`
/// with the hit on its row, no feedback is written, nothing is published,
/// and the report names the place and holds the value nowhere.
fn a_value_in_the_candidate_stops_the_run_at_integrity() {
    let in_text = format!("printf 'TOKEN={TOKEN}\\n' > leak.txt");
    let in_binary = format!("printf '\\000\\001{TOKEN}\\377' > leak.bin");
    let in_link = format!("ln -s '{TOKEN}' link");
    let in_path = format!("printf 'x\\n' > 'leak-{TOKEN}.txt'");
    let cases: [(&str, &str, Option<&str>, &str); 5] = [
        ("tok-text", &in_text, None, "the blob at leak.txt"),
        ("tok-bin", &in_binary, None, "the blob at leak.bin"),
        ("tok-link", &in_link, None, "the blob at link"),
        ("tok-path", &in_path, None, "the path leak-[credential].txt"),
        ("tok-subj", ADD_FILE, Some(TOKEN), "the commit message"),
    ];
    for (tag, setup, subject, place) in cases {
        within(async {
            let world = World::new(tag, &[setup]);
            let number = world.approved();
            let output = match subject {
                Some(subject) => implemented_with_subject(subject),
                None => implemented("success", &[]),
            };
            world.script(&[echo(), result(&output)]);

            let report = world.run(&world.config(""), number).await;

            let Outcome::Halted {
                stage,
                halt: Halt::Hit { places },
                ..
            } = &report.outcome
            else {
                panic!("{tag}: {:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*stage, Stage::Integrity, "{tag}");
            assert_eq!(places, &[place.to_owned()], "{tag}");
            let text = report.text();
            let json = json(&report).to_string();
            assert!(text.contains(place), "{tag}: {text}");
            assert!(text.contains("keep the token"), "{tag}: {text}");
            assert!(!text.contains(TOKEN), "{tag}: {text}");
            assert!(!json.contains(TOKEN), "{tag}: {json}");
            assert!(json.contains("\"reason\":\"hit\""), "{tag}: {json}");
            // ORCH-6: the hit is on the row, by its place alone, and the run
            // keeps its stage and its counters.
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Integrity, "{tag}");
            assert_eq!(row.hit.as_deref(), Some(place), "{tag}");
            assert_eq!(row.rounds.verify, 0, "{tag}");
            assert!(row.candidate.is_some(), "{tag}");
            assert_eq!(row.feedback, None, "{tag}");
            // No feedback is written (SEC-13).
            let dirs = world.run_dir();
            assert_eq!(
                std::fs::read_dir(dirs.feedback()).unwrap().count(),
                0,
                "{tag}"
            );
            let checked = event(&world, "integrity_checked");
            assert_eq!(checked["outcome"], "hit", "{tag}");
            assert!(!checked.to_string().contains(TOKEN), "{tag}: {checked}");
            nothing_published(&world);
        });
    }
}

/// SEC-13: a run that a hit stopped starts no stage when `sf run` is run
/// again, also after the token file was given another value.
fn a_run_that_a_hit_stopped_starts_no_stage_again() {
    within(async {
        let world = World::new("tok-again", &[&format!("printf '{TOKEN}' > leak.txt")]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let report = world.run(&config, number).await;
        assert!(
            matches!(
                report.outcome,
                Outcome::Halted {
                    halt: Halt::Hit { .. },
                    ..
                }
            ),
            "{}",
            report.text()
        );
        let activities = world.store().activities(RUN).unwrap().len();
        let journalled = events(&world).len();

        for value in [TOKEN, "another-made-up-token-value-of-forty-bytes"] {
            std::fs::write(world.dir.join("token"), format!("{value}\n")).unwrap();
            let report = world.run(&config, number).await;

            let Outcome::Halted {
                stage,
                halt: Halt::Hit { places },
                ..
            } = &report.outcome
            else {
                panic!("{:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*stage, Stage::Integrity);
            assert_eq!(places, &["the blob at leak.txt".to_owned()]);
            assert!(!report.text().contains(TOKEN));
            // No stage started: no activity, no event, no session.
            assert_eq!(world.store().activities(RUN).unwrap().len(), activities);
            assert_eq!(events(&world).len(), journalled);
            assert_eq!(prompts(&world.run_dir()).len(), 1);
            nothing_published(&world);
        }

        // ORCH-9, 19.4: the `sf run` that finds `state:triage` cancels it.
        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Label("state:triage"),
        );
        let report = world.run(&config, number).await;
        assert!(
            matches!(report.outcome, Outcome::Cancelled { .. }),
            "{:?}\n{}",
            report.outcome,
            report.text()
        );
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        assert_eq!(
            run_row(&world).status,
            factory_core::engine::RunStatus::Cancelled
        );
        assert_eq!(world.store().activities(RUN).unwrap().len(), activities);
        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:triage"]);
        nothing_published(&world);
    });
}

/// VAL-4, ORCH-10: a `fail` returns the run to `implement` with the rules
/// that failed and their paths, and the verify counter moves once. A
/// workflow change outside a `type:ci` issue is such a `fail`.
fn an_integrity_fail_returns_to_implement_with_the_rules_that_failed() {
    within(async {
        let world = World::new(
            "int-fail",
            &[ADD_WORKFLOW, "printf 'x\\n' > CLAUDE.local.md"],
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::IntegrityFailed);
        let dirs = world.run_dir();
        assert_eq!(feedback, dirs.feedback().join("2-integrity.md"));
        let text = std::fs::read_to_string(&feedback).unwrap();
        for part in [
            "The integrity check failed",
            "The rule `workflow`",
            ".github/workflows/ci.yml (/.github/workflows/**)",
            "The rule `deny list`",
            "CLAUDE.local.md (CLAUDE.local.md)",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.candidate, None);
        assert!(row.captured_tree.is_some());
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(row.feedback.as_deref(), Some("2-integrity.md"));
        assert_eq!(row.hit, None);
        assert!(report.text().contains("The candidate is not published"));
        assert_eq!(json(&report)["reason"], "integrity_failed");
        // The journal holds every rule with its paths: the protected path
        // flags the two files as well.
        let checked = event(&world, "integrity_checked");
        assert_eq!(checked["outcome"], "gate_failed");
        assert_eq!(checked["next"], "implement");
        let rules = checked["rules"].as_array().unwrap();
        let rule = |name: &str| {
            rules
                .iter()
                .find(|rule| rule["rule"] == name)
                .unwrap()
                .clone()
        };
        assert_eq!(rule("workflow")["outcome"], "fail");
        assert_eq!(rule("deny list")["outcome"], "fail");
        assert_eq!(rule("protected path")["outcome"], "flag");
        assert_eq!(rule("symbolic link")["outcome"], "pass");
        // The report gives the session whose candidate failed.
        assert_eq!(session(&report).seq, 0);
        assert!(!report.text().contains("and 0 more"));
        nothing_published(&world);
    });
}

/// 11.3, ORCH-10: the first time the candidate holds more changed lines
/// than the size budget, the run returns to `implement` with a request to
/// split, and `size_strikes` moves on the row with the verify counter; the
/// marker of the status comment shows it. The second time the rule flags,
/// and the run goes on.
fn the_size_budget_fails_the_first_time_and_flags_the_second() {
    within(async {
        // Each session appends 700 lines, so the second candidate differs
        // from the first (ORCH-6).
        let world = World::new("int-size", &["seq 1 700 >> big.txt"]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::IntegrityFailed);
        let text = std::fs::read_to_string(&feedback).unwrap();
        for part in [
            "The rule `size budget`",
            "big.txt (700)",
            "700 changed lines",
            "size budget of 600",
            "split",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!((row.rounds.verify, row.size_strikes), (1, 1));
        let marker = status_comment(&world, number).1;
        assert_eq!((marker.rounds.verify, marker.size_strikes), (1, 1));
        let checked = event(&world, "integrity_checked");
        let size = checked["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rule| rule["rule"] == "size budget")
            .unwrap()
            .clone();
        assert_eq!(size["outcome"], "fail");
        assert_eq!(size["findings"], json!(["big.txt (700)"]));
        assert_eq!(
            checked["size"],
            json!({ "changed_lines": 700, "max_changed_lines": 600, "size_strikes": 1 })
        );

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let report = world.run(&world.config(""), number).await;

        let (
            run::Verified {
                flags: Some(flags), ..
            },
            _,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(flags.len(), 1, "{flags:?}");
        assert_eq!(flags[0].rule, "size budget");
        assert_eq!(flags[0].listing.paths, ["big.txt (1400)"]);
        let row = run_row(&world);
        assert_eq!((row.rounds.verify, row.size_strikes), (1, 1));
        assert_eq!(status_comment(&world, number).1.size_strikes, 1);
    });
}

/// 11.3, VAL-5i: an attribute that the candidate adds fails the attribute
/// rule, whose feedback names the path that gained it; the journal holds
/// the attribute beside the rule; and a binary file draws the binary rule.
fn an_attribute_added_in_the_candidate_fails_and_a_binary_file_is_flagged() {
    within(async {
        let world = World::new(
            "int-attr",
            &[
                "printf '*.dat -diff\\n' > .gitattributes",
                "printf 'text\\n' > a.dat",
                "printf 'PNG\\000x' > img.png",
            ],
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::IntegrityFailed);
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(text.contains("The rule `attribute`"), "{text}");
        assert!(text.contains("a.dat"), "{text}");
        let checked = event(&world, "integrity_checked");
        let rules = checked["rules"].as_array().unwrap();
        let rule = |name: &str| {
            rules
                .iter()
                .find(|rule| rule["rule"] == name)
                .unwrap()
                .clone()
        };
        let attribute = rule("attribute");
        assert_eq!(attribute["outcome"], "fail");
        assert_eq!(attribute["findings"], json!(["a.dat"]));
        assert_eq!(
            attribute["attributes"],
            json!([{ "path": "a.dat", "names": ["diff"], "changed": true }])
        );
        let binary = rule("binary");
        assert_eq!(binary["outcome"], "flag");
        assert_eq!(binary["findings"], json!(["img.png"]));
        assert!(binary.get("attributes").is_none(), "{binary}");
        nothing_published(&world);
    });
}

/// ORCH-10, 19.4: `sf run` killed between the feedback and the transaction
/// of an integrity return comes to the return again, and the counter moves
/// once.
fn killed_between_the_steps_of_an_integrity_return_moves_the_counter_once() {
    within(async {
        let world = World::new("int-kret", &["printf 'x\\n' > CLAUDE.local.md"]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        world
            .sf_run_process(Some("integrity-return-feedback"))
            .await;

        let dirs = world.run_dir();
        assert!(dirs.feedback().join("2-integrity.md").exists());
        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Integrity);
            assert_eq!(row.rounds.verify, 0);
        }

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::IntegrityFailed);
        assert_eq!(feedback, dirs.feedback().join("2-integrity.md"));
        let row = run_row(&world);
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(row.stage, Stage::Implement);
    });
}

/// VAL-3: a `flag` goes into the journal with its listing, and the run goes
/// on to `verify`.
fn a_flag_goes_into_the_journal_with_its_listing_and_the_run_goes_on() {
    within(async {
        let world = World::new(
            "int-flag",
            &[
                "printf '[x]\\n' > clippy.toml",
                "mkdir -p .claude && for i in $(seq 10 60); do printf x > .claude/f$i; done",
                // The setup commands run again at the start of verify
                // (WS-4), on an export that holds the link.
                "ln -sfn src/lib.rs lib-link",
            ],
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (
            run::Verified {
                flags: Some(flags), ..
            },
            stage,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(stage, Stage::HumanReview);
        assert_eq!(flags.len(), 2, "{flags:?}");
        assert_eq!(flags[0].rule, "protected path");
        // VAL-5f: the link with its target, and nothing left out.
        assert_eq!(flags[1].rule, "symbolic link");
        assert_eq!(flags[1].listing.paths, ["lib-link -> src/lib.rs"]);
        assert_eq!(flags[1].listing.left_out, 0);
        // VAL-3b: the patterns by rising count, and at most 50 paths of one.
        assert_eq!(
            flags[0].listing.summary,
            ["clippy.toml (1)", ".claude/** (51)"]
        );
        assert_eq!(flags[0].listing.paths[0], "clippy.toml (clippy.toml)");
        assert_eq!(flags[0].listing.paths[1], ".claude/f10 (.claude/**)");
        assert_eq!(flags[0].listing.paths.len(), 51);
        assert_eq!(flags[0].listing.left_out, 1);
        let text = report.text();
        assert!(text.contains("flagged it"), "{text}");
        assert!(text.contains("clippy.toml (clippy.toml)"), "{text}");
        assert!(
            text.contains("and 1 more, which the journal holds"),
            "{text}"
        );
        assert_eq!(text.matches("which the journal holds").count(), 1, "{text}");
        let checked = event(&world, "integrity_checked");
        assert_eq!(checked["outcome"], "flagged");
        assert_eq!(checked["next"], "verify");
        let rule = checked["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rule| rule["rule"] == "protected path")
            .unwrap()
            .clone();
        assert_eq!(rule["listing"]["summary"][0], "clippy.toml (1)");
        // VAL-3: the journal holds every path, the one the cap left out too.
        let findings = rule["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 52);
        assert_eq!(findings[51], "clippy.toml (clippy.toml)");
        assert_eq!(rule["listing"]["left_out"], 1);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert!(row.candidate.is_some());
        assert_eq!(row.rounds.verify, 0);
        // VAL-3, VAL-14a: the pull request carries the label of a flag and
        // the listing of each rule, in a fence, with the count of what the
        // listing left out after it.
        let pulls = world.fake.pull_requests(SCRATCH);
        assert_eq!(pulls.len(), 1, "{pulls:?}");
        let pull = &pulls[0];
        assert_eq!(
            pull.labels,
            ["factory:origin", "factory:protected-change"],
            "{pull:?}"
        );
        let body = &pull.body;
        assert!(body.contains("## Integrity flags"), "{body}");
        assert!(body.contains("The rule `protected path`:"), "{body}");
        // VAL-3b: the summary and the paths, each a block under a caption.
        assert!(
            body.contains(
                "The rule `protected path`:\n\nEach pattern, with the number of paths that it \
                 matched:\n\n```agent-output\nclippy.toml (1)\n.claude/** (51)\n```\n\nEach \
                 path, with the pattern that it matched:\n\n```agent-output\nclippy.toml \
                 (clippy.toml)\n.claude/f10 (.claude/**)\n"
            ),
            "{body}"
        );
        assert!(
            body.contains("\nand 1 more, which the journal holds.\n"),
            "{body}"
        );
        assert!(
            body.contains(
                "The rule `symbolic link`:\n\n```agent-output\nlib-link -> src/lib.rs\n```\n"
            ),
            "{body}"
        );
        assert!(body.starts_with("## Integrity flags\n"), "{body}");
        assert!(!body.contains("and 0 more"), "{body}");
        assert!(
            body.contains("| Integrity | flagged, stage execution 2 |"),
            "{body}"
        );
        // GH-8: `factory/integrity` is `neutral`, with the flagged rules and
        // their listings in its summary (GH-5c).
        let checks = factory_checks(&world, &row.candidate.unwrap().sha);
        let integrity = &checks[0];
        assert_eq!(integrity.conclusion.as_deref(), Some("neutral"));
        assert_eq!(integrity.title.as_deref(), Some("Flagged"));
        let summary = integrity.summary.as_deref().unwrap();
        assert!(summary.contains("The rule `protected path`:"), "{summary}");
        assert!(
            summary.contains(
                "Each pattern, with the number of paths that it matched:\n\n```agent-output\n\
                 clippy.toml (1)\n.claude/** (51)\n```\n"
            ),
            "{summary}"
        );
        assert!(
            summary.contains("```agent-output\nclippy.toml (clippy.toml)\n"),
            "{summary}"
        );
        assert!(
            summary.contains(
                "The rule `symbolic link`:\n\n```agent-output\nlib-link -> src/lib.rs\n```\n"
            ),
            "{summary}"
        );
        assert!(
            summary.contains("\nand 1 more, which the journal holds.\n"),
            "{summary}"
        );
    });
}

/// VAL-5e, VAL-5g: the host reads the manifests and lockfiles of both trees
/// from the object database, flags the file that a manifest names as its
/// build script with the key that names it, and lists the dependency rule
/// under each reason with its count. The files are named by the patterns of
/// the ecosystem, which is the one place that names them (9.5).
fn a_new_dependency_and_a_named_build_script_are_flagged_with_their_reasons() {
    within(async {
        let manifest = Rust.manifest_patterns()[0];
        let lockfile = Rust.lockfile_patterns()[0];
        let world = World::new(
            "int-deps",
            &[
                &format!(
                    "printf '[package]\\nname = \"a\"\\nbuild = \"tools/gen.rs\"\\n\
                     [dependencies]\\nx = \"1\"\\ny = \"2\"\\n' > {manifest}"
                ),
                "mkdir -p tools && printf 'fn main() {}\\n' > tools/gen.rs",
                &format!("mkdir -p sub && printf 'not a lockfile\\n' > sub/{lockfile}"),
                // VAL-5f: a manifest that is a link is not read as the text
                // of its target, which here would name `l/g.rs`.
                &format!(
                    "mkdir -p l && printf x > l/g.rs && ln -sfn 'package.build=\"g.rs\"' l/{manifest}"
                ),
            ],
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (
            run::Verified {
                flags: Some(flags), ..
            },
            stage,
        ) = verified(&report)
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(stage, Stage::HumanReview);
        let rules: Vec<&str> = flags.iter().map(|flag| flag.rule).collect();
        assert_eq!(
            rules,
            ["build script", "dependency", "symbolic link"],
            "{flags:?}"
        );
        // The key of a new manifest, and the file that it names.
        assert_eq!(
            flags[0].listing.paths,
            [manifest.to_owned(), "tools/gen.rs".to_owned()]
        );
        assert_eq!(
            flags[1].listing.reasons,
            [
                ("new dependency".to_owned(), vec![format!("{manifest} (2)")]),
                (
                    "cannot be read".to_owned(),
                    vec![format!("l/{manifest}"), format!("sub/{lockfile}")]
                ),
            ]
        );
        let text = report.text();
        assert!(text.contains("    new dependency:\n"), "{text}");
        // The journal holds the names of the entries.
        let checked = event(&world, "integrity_checked");
        let rule = checked["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rule| rule["rule"] == "dependency")
            .unwrap()
            .clone();
        assert_eq!(
            rule["findings"],
            json!([
                format!("new dependency: {manifest} (2)"),
                format!("cannot be read: l/{manifest}"),
                format!("cannot be read: sub/{lockfile}"),
            ])
        );
        assert_eq!(
            rule["dependencies"][0]["names"],
            json!(["dependencies.x", "dependencies.y"])
        );
        let build = checked["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rule| rule["rule"] == "build script")
            .unwrap()
            .clone();
        assert!(build.get("dependencies").is_none(), "{build}");
        assert_eq!(
            build["findings"],
            json!([
                format!("{manifest} ([build-key])"),
                format!("tools/gen.rs ({manifest})"),
            ])
        );
        // VAL-5g: each reason under a caption of the host's, in a block.
        let body = &world.fake.pull_requests(SCRATCH)[0].body;
        assert!(
            body.contains(&format!(
                "The rule `dependency`:\n\nNew dependency, with the number of entries or \
                 packages that drew it:\n\n```agent-output\n{manifest} (2)\n```\n\n\
                 Cannot be read:\n\n```agent-output\nl/{manifest}\nsub/{lockfile}\n```\n"
            )),
            "{body}"
        );
    });
}

/// The verify of a world whose session succeeded, run with `shutdown` as
/// the token that SIGINT or SIGTERM cancels (19.3).
async fn run_until_cancelled(world: &World, number: u64, shutdown: &CancellationToken) -> Report {
    let fake = FakeAgent {
        program: std::env::current_exe().unwrap(),
        script: world.fake_dir().join("script"),
        pids: world.fake_dir().join("pids"),
    };
    let backend = OnTheHost::new(&world.fake_dir());
    world
        .run_until(
            &world.config(""),
            number,
            Ok(&backend),
            Agent::Driver {
                driver: &fake,
                mounts: Vec::new(),
                cli: FAKE_CLI,
            },
            Duration::from_secs(3_600),
            shutdown,
        )
        .await
}

/// 11.2, ORCH-10, AG-10: the first verify command that fails returns the
/// run to `implement` with the gate feedback of 10.4, and the verify counter
/// moves once. The commands after it do not run, and the next session's
/// handoff block takes the feedback.
fn a_failed_verify_command_returns_to_implement_with_the_gate_feedback() {
    within(async {
        const FAILING: &str = "printf 'compiling\\nerror: it broke\\n' >&2; exit 3";
        let world = World::verifying(
            "ver-fail",
            &[ADD_FILE],
            &["printf 'first passed\\n'", FAILING, "touch third-ran"],
            VERIFY_TIMEOUT,
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::VerifyFailed);
        let dirs = world.run_dir();
        assert_eq!(feedback, dirs.feedback().join("2-verify.md"));
        // 10.4, AG-10: the command, its exit code, its output and the path
        // of its full log in the implementer's handoff view.
        let text = std::fs::read_to_string(&feedback).unwrap();
        for part in [
            format!("`{FAILING}` exited with code 3"),
            "Its output has 2 lines, and all are below.".to_owned(),
            "compiling\nerror: it broke\n".to_owned(),
            "The full log is `/logs/2-verify.2.log`.".to_owned(),
        ] {
            assert!(text.contains(&part), "{part}\n{text}");
        }
        assert_eq!(
            std::fs::read_to_string(dirs.logs().join("2-verify.1.log")).unwrap(),
            "first passed\n"
        );
        assert_eq!(
            std::fs::read_to_string(dirs.logs().join("2-verify.2.log")).unwrap(),
            "compiling\nerror: it broke\n"
        );
        assert!(!dirs.logs().join("2-verify.3.log").exists());
        assert!(!dirs.exec().join("2/export/third-ran").exists());
        // ORCH-10, step 3: at `implement`, with no candidate, the feedback
        // named and the counter one higher.
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.candidate, None);
        assert_eq!(row.feedback.as_deref(), Some("2-verify.md"));
        assert_eq!(row.rounds.verify, 1);
        let verify = world.store().activity(activity(2)).unwrap().unwrap();
        assert_eq!(verify.kind, Stage::Verify);
        assert!(
            matches!(&verify.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::GateFailed),
            "{verify:?}"
        );
        let stage_result: Value = serde_json::from_str(
            &std::fs::read_to_string(dirs.stages().join("2-verify.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stage_result["outcome"], "gate_failed");
        assert_eq!(stage_result["commands"][1]["exit"]["code"], 3);
        assert_eq!(stage_result["feedback"], "2-verify.md");
        let text = report.text();
        assert!(text.contains("verify failed (11.2)"), "{text}");
        assert!(text.contains("The candidate is not published."), "{text}");
        nothing_published(&world);
        // ORCH-10, step 2: the report is the status comment's last error,
        // and the marker shows the return with its counter.
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "implement");
        assert_eq!(marker.rounds.verify, 1);
        let (_, error) = body.split_once("**Last error**").unwrap();
        assert!(error.contains("verify failed (11.2)"), "{body}");
        assert!(
            error.contains("returned to the stage `implement`"),
            "{body}"
        );
        // Its result is in the event of the return's transaction.
        let ended = events(&world)
            .into_iter()
            .rev()
            .find(|(kind, _)| kind == "activity_ended")
            .unwrap()
            .1;
        assert_eq!(ended["stage"], "verify");
        assert_eq!(ended["status_comment"][0]["outcome"], "succeeded");

        // Run again: a fresh session, with the feedback in its handoff.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.run(&world.config(""), number).await;
        let prompts: Vec<String> = recorded(&dirs)
            .into_iter()
            .filter(|line| line.contains("error: it broke"))
            .collect();
        assert_eq!(prompts.len(), 1, "{:?}", recorded(&dirs));
        assert!(prompts[0].contains("2-verify.md"), "{}", prompts[0]);
    });
}

/// 8.2, 11.2: a verify command that runs into the command timeout is
/// stopped, and the run returns with feedback that says so.
fn a_verify_command_over_its_timeout_returns_to_implement() {
    within(async {
        let world = World::verifying("ver-time", &[ADD_FILE], &["sleep 30"], 1);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let started = std::time::Instant::now();

        let report = world.run(&world.config(""), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::VerifyFailed);
        assert!(started.elapsed() < Duration::from_secs(25));
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(
            text.contains("It ran into the command timeout of verify, 1 s"),
            "{text}"
        );
        // AG-12: the stop sequence ended it, and the feedback says how.
        assert!(text.contains("`sleep 30` was ended by signal "), "{text}");
        assert_eq!(run_row(&world).rounds.verify, 1);
    });
}

/// WS-4, ORCH-11: the setup commands run first in verify too, in its
/// instance, and one that fails there stops the run at `verify`. This one
/// passes in the workspace and fails on the export, which holds no
/// repository.
fn a_setup_command_that_fails_in_verify_stops_the_run() {
    within(async {
        let world = World::new("ver-setup", &[ADD_FILE, "test -e .git"]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Halted {
            stage: Stage::Verify,
            halt: Halt::SetupFailed { command, log, .. },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(command, "test -e .git");
        assert_eq!(*log, world.run_dir().logs().join("2-verify.setup.log"));
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Verify);
        assert!(row.candidate.is_some());
        assert_eq!(row.rounds.verify, 0);
        assert!(!world.run_dir().logs().join("2-verify.1.log").exists());
        let verify = world.store().activity(activity(2)).unwrap().unwrap();
        assert!(
            matches!(&verify.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::SetupFailed),
            "{verify:?}"
        );
    });
}

/// ORCH-8, WS-14: killed with SIGKILL during `verify`, `sf run` is run
/// again: it reaps the activity, and verifies as a new stage execution on a
/// new export.
fn killed_during_verify_the_next_run_reaps_it_and_verifies_on_a_new_export() {
    within(async {
        let world = World::new("ver-kill", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        world.sf_run_process(Some("verify-live")).await;

        let dirs = world.run_dir();
        {
            let store = world.store();
            let live = store.live_activities().unwrap();
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].id, activity(2));
            assert_eq!(live[0].kind, Stage::Verify);
        }
        assert_eq!(run_row(&world).stage, Stage::Verify);
        assert!(dirs.exec().join("2/export/src/new.rs").exists());
        let written = writes(&world);

        let report = world.run(&world.config(""), number).await;

        assert_eq!(report.reaped.len(), 1, "{}", report.text());
        assert_eq!(report.reaped[0].activity, activity(2));
        let (run::Verified { seq, export, .. }, stage) = verified(&report);
        assert_eq!(stage, Stage::HumanReview);
        assert_eq!(*seq, 3);
        assert_eq!(*export, dirs.exec().join("3/export"));
        assert!(export.join("src/new.rs").exists());
        assert!(matches!(
            world.store().activity(activity(2)).unwrap().unwrap().state,
            ActivityState::Abandoned { .. }
        ));
        assert_eq!(run_row(&world).rounds.verify, 0);
        assert_eq!(
            writes(&world),
            [written.clone(), published_writes(2), ready_writes(1, 2)].concat()
        );
    });
}

/// 19.4: killed between step 1 and step 3 of a return after a failed
/// verify, `sf run` verifies again and comes to the return again, and the
/// counter moves once.
fn killed_between_the_steps_of_a_verify_return_moves_the_counter_once() {
    within(async {
        let world = World::verifying("ver-kret", &[ADD_FILE], &["exit 1"], VERIFY_TIMEOUT);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        world.sf_run_process(Some("verify-return-feedback")).await;

        let dirs = world.run_dir();
        assert!(dirs.feedback().join("2-verify.md").exists());
        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Verify);
            assert_eq!(row.rounds.verify, 0);
            assert!(row.candidate.is_some());
        }

        let report = world.run(&world.config(""), number).await;

        assert_eq!(report.reaped.len(), 1, "{}", report.text());
        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::VerifyFailed);
        assert_eq!(feedback, dirs.feedback().join("3-verify.md"));
        let row = run_row(&world);
        assert_eq!(row.rounds.verify, 1);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.feedback.as_deref(), Some("3-verify.md"));
    });
}

/// 19.4, WS-14: a verify that starts again after its commands changed the
/// export runs on the candidate's bytes, in a directory that holds nothing
/// else.
fn a_verify_that_starts_again_runs_on_the_candidates_bytes_in_a_new_export() {
    within(async {
        let tag = "ver-again";
        let fake = Path::new("/tmp")
            .join(format!("sfi-{}-{tag}", std::process::id()))
            .join("fake");
        let (hold, started) = (fake.join("hold"), fake.join("started"));
        // It asserts the candidate's bytes; while `hold` exists it then
        // changes the export, adds to it, and waits to be stopped.
        let command = format!(
            "grep -qx 'pub fn it() {{}}' src/lib.rs && test ! -e junk && if test -e {hold:?}; \
             then printf changed > src/lib.rs; touch junk; touch {started:?}; sleep 30; fi"
        );
        let world = World::verifying(tag, &[ADD_FILE], &[command.as_str()], VERIFY_TIMEOUT);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::write(&hold, "").unwrap();
        let shutdown = CancellationToken::new();
        let signal = async {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            shutdown.cancel();
        };

        let (report, ()) = tokio::join!(run_until_cancelled(&world, number, &shutdown), signal);

        assert_eq!(
            report.outcome,
            Outcome::Interrupted {
                run: Some(RUN),
                stage: Some(Stage::Verify),
                seq: Some(2),
            },
            "{}",
            report.text()
        );
        let dirs = world.run_dir();
        assert!(dirs.exec().join("2/export/junk").exists());
        std::fs::remove_file(&hold).unwrap();

        let report = world.run(&world.config(""), number).await;

        let (
            run::Verified {
                seq,
                export,
                candidate,
                ..
            },
            _,
        ) = verified(&report);
        assert_eq!(*seq, 3);
        // Every path of the candidate, and nothing else.
        let mut paths = Vec::new();
        let mut dirs_left = vec![export.clone()];
        while let Some(dir) = dirs_left.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs_left.push(path);
                } else {
                    let relative = path.strip_prefix(export).unwrap();
                    paths.push(relative.to_string_lossy().into_owned());
                }
            }
        }
        paths.sort();
        let tree = git(
            &dirs.root,
            &[
                "--git-dir=host.git",
                "ls-tree",
                "-r",
                "--name-only",
                &candidate.0,
            ],
        );
        let mut expected: Vec<String> = tree.lines().map(str::to_owned).collect();
        expected.sort();
        assert_eq!(paths, expected);
        assert_eq!(
            std::fs::read_to_string(export.join("src/lib.rs")).unwrap(),
            "pub fn it() {}\n"
        );
    });
}

/// ORCH-11, 11.3: a workflow change in a `type:ci` issue stops the run in
/// its stage, and the report names the candidate, which lies in `host.git`.
fn a_workflow_change_in_a_type_ci_issue_stops_the_run_and_names_the_candidate() {
    within(async {
        let (world, number) = approved_with("int-ci", &[ADD_WORKFLOW], &["type:ci"]);
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Halted {
            stage,
            halt:
                Halt::WorkflowChange {
                    candidate,
                    host_git,
                    paths,
                },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Integrity);
        assert_eq!(*host_git, world.run_dir().host_git());
        assert_eq!(
            paths,
            &[".github/workflows/ci.yml (/.github/workflows/**)".to_owned()]
        );
        let row = run_row(&world);
        assert_eq!(row.candidate.as_ref().map(|c| &c.sha), Some(candidate));
        assert_eq!(row.stage, Stage::Integrity);
        assert_eq!(row.rounds.verify, 0);
        assert_eq!(row.feedback, None);
        let text = report.text();
        assert!(text.contains(&candidate.0), "{text}");
        assert!(text.contains("Commit the workflow by hand"), "{text}");
        nothing_published(&world);
    });
}

/// SEC-13: the integrity stage does not run without a value to search for.
/// A `sf run` whose configuration names no token file leaves a run at
/// `integrity` in its stage.
fn without_a_token_file_the_integrity_check_does_not_run() {
    within(async {
        let world = World::new("int-notok", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let report = world.run(&world.config(""), number).await;
        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{}",
            report.text()
        );
        // The run as a `sf run` cut off during the check would leave it.
        {
            use factory_store::{NewEvent, RunWrite, Transition};
            let store = world.store();
            let mut row = store.run(RUN).unwrap().unwrap();
            row.stage = Stage::Integrity;
            store
                .commit(
                    Transition::event(NewEvent {
                        run: RUN,
                        at: Timestamp(9),
                        kind: "cut_off".to_owned(),
                        detail: "{}".to_owned(),
                    })
                    .with_run(RunWrite::Update(row)),
                )
                .unwrap();
        }
        let text = world.config_text("");
        let without: String = text
            .lines()
            .filter(|line| !line.starts_with("subscription_token_file"))
            .map(|line| format!("{line}\n"))
            .collect();
        let config = OperatorConfig::parse(without.as_bytes()).unwrap();

        let report = world.run(&config, number).await;

        let Outcome::Failed(why) = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(why.contains("SEC-13"), "{why}");
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Integrity);
        assert!(row.candidate.is_some());
        assert_eq!(event_count(&world, "integrity_checked"), 1);
    });
}

/// How many events of `kind` the journal holds.
fn event_count(world: &World, kind: &str) -> usize {
    events(world)
        .iter()
        .filter(|(found, _)| found == kind)
        .count()
}

// The start of `sf run` (ORCH-8) and its shutdown (19.3).

/// What the cut-off line of the handoff block says (ORCH-8).
const CUT_OFF: &str = "The last session was cut off before it ended";

/// The prompts that the sessions of the run were given, in order.
fn prompts(dirs: &RunDir) -> Vec<String> {
    recorded(dirs)
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["type"] == "user")
        .filter_map(|line| {
            line["message"]["content"][0]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

/// The requests that wrote to `fake-github`: none of its reads, no token of
/// an installation, no edit of the status comment, which [`status_edits`]
/// counts, and no write of the dashboard issue, which
/// [`dashboard_writes`] gives.
fn writes(world: &World) -> Vec<String> {
    let boards = dashboard_numbers(world);
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET" && !is_query(request))
        .filter(|request| !request.path.ends_with("/access_tokens"))
        .filter(|request| !is_status_edit(request))
        .filter(|request| !is_dashboard_write(request, &boards))
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// The writes of the dashboard issue (15.5): its create, its pin, each
/// edit of it and each nudge on it (PR-3).
fn dashboard_writes(world: &World) -> Vec<String> {
    let boards = dashboard_numbers(world);
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| is_dashboard_write(request, &boards))
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// The numbers of the dashboard issues of the scratch repository: those
/// whose body starts with the marker of 15.5.
fn dashboard_numbers(world: &World) -> Vec<u64> {
    world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .filter(|issue| factory_core::dashboard::is_dashboard(&issue.body))
        .map(|issue| issue.number)
        .collect()
}

/// Whether `request` writes the dashboard issue, one of `boards`: its
/// create, its pin, an edit or a comment on it.
fn is_dashboard_write(request: &factory_testkit::fake_github::Recorded, boards: &[u64]) -> bool {
    let body = request.body.as_ref();
    let on_board = boards.iter().any(|board| {
        let path = format!("/repos/{SCRATCH}/issues/{board}");
        request.path == path || request.path == format!("{path}/comments")
    });
    (request.method == "POST"
        && request.path == format!("/repos/{SCRATCH}/issues")
        && body
            .and_then(|body| body["body"].as_str())
            .is_some_and(factory_core::dashboard::is_dashboard))
        || (request.path == "/graphql"
            && body
                .and_then(|body| body["query"].as_str())
                .is_some_and(|query| query.contains("pinIssue")))
        || (request.method != "GET" && on_board)
}

/// Whether `request` is a GraphQL query, which reads, and no mutation.
fn is_query(request: &factory_testkit::fake_github::Recorded) -> bool {
    request.path == "/graphql"
        && !request.body.as_ref().is_some_and(|body| {
            body["query"]
                .as_str()
                .is_some_and(|query| query.trim_start().starts_with("mutation"))
        })
}

/// Whether `request` edits a comment in place: through M1b only the status
/// comment is (5.4).
fn is_status_edit(request: &factory_testkit::fake_github::Recorded) -> bool {
    request.method == "PATCH" && request.path.contains("/issues/comments/")
}

/// How many edits of the status comment reached `fake-github`.
fn status_edits(world: &World) -> usize {
    world
        .fake
        .requests()
        .iter()
        .filter(|request| is_status_edit(request))
        .count()
}

/// The one status comment of the issue `number`, with its marker (5.4,
/// GH-5).
fn status_comment(world: &World, number: u64) -> (String, Marker) {
    let comments: Vec<_> = world
        .fake
        .comments(SCRATCH, number)
        .into_iter()
        .filter(|comment| Marker::read(&comment.body).is_some())
        .collect();
    assert_eq!(comments.len(), 1, "{comments:?}");
    let body = comments[0].body.clone();
    let marker = Marker::read(&body).unwrap();
    (body, marker)
}

/// The REST writes of a publish that creates the pull request `pull`, after
/// the push, which goes to the bare repository (19.4): the create, the
/// label of 5.6, and the create of the three factory checks (5.5).
/// The writes of `ready` for the issue `issue` and its pull request
/// `pull`, in the order of 7.3: the manifest, the mark of ready, the label
/// of 7.2 and the review request (4.2).
fn ready_writes(issue: u64, pull: u64) -> Vec<String> {
    vec![
        format!("PATCH /repos/{SCRATCH}/pulls/{pull}"),
        "POST /graphql".to_owned(),
        format!("POST /repos/{SCRATCH}/issues/{issue}/labels"),
        format!("DELETE /repos/{SCRATCH}/issues/{issue}/labels/state%3Ain-progress"),
        format!("POST /repos/{SCRATCH}/pulls/{pull}/requested_reviewers"),
    ]
}

fn published_writes(pull: u64) -> Vec<String> {
    vec![
        format!("POST /repos/{SCRATCH}/pulls"),
        format!("POST /repos/{SCRATCH}/issues/{pull}/labels"),
        format!("POST /repos/{SCRATCH}/check-runs"),
        format!("POST /repos/{SCRATCH}/check-runs"),
        format!("POST /repos/{SCRATCH}/check-runs"),
    ]
}

/// Waits, for at most 10 s, until no process of the fake agent is left.
async fn no_worker_left(world: &World) {
    let pids = Passthrough::new(&world.fake_dir().join("pids"));
    let gone = async {
        while !pids.live().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .unwrap_or_else(|_| panic!("workers are left: {:?}", pids.live()));
}

/// A run of another issue in the store, with a live activity of `seq` whose
/// instance has `tmp` as its temporary directory: what a `sf run` that was
/// killed on that issue left (ORCH-8).
fn left_live(world: &World, run: RunId, seq: u64, tmp: &Path) -> IssueKey {
    use factory_core::engine::{RepoId, Rounds, RunStatus, Sha};
    use factory_store::{
        ActivityWrite, NewActivity, NewEvent, RunRow, RunWrite, StoredSnapshot, Transition, Usage,
    };

    let issue = IssueKey {
        repo: RepoId(world.fake.repository_id(SCRATCH)),
        number: 9_999,
    };
    let row = RunRow {
        id: run,
        issue,
        claimed_at: Timestamp(9),
        stage: Stage::Implement,
        status: RunStatus::Active,
        attempt: 1,
        rounds: Rounds::default(),
        deadline: None,
        branch: Some("factory/issue-9999".to_owned()),
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{}".to_vec(),
            snapshot_sha256: "a".repeat(64),
            title_body_sha256: "b".repeat(64),
        },
        base_sha: Sha(world.head.clone()),
        policy_sha: Sha(world.head.clone()),
        ref_attempted: true,
        candidate: None,
        captured_tree: None,
        pushed_head: None,
        feedback: None,
        hit: None,
        enforcement_mode: None,
        size_strikes: 0,
        review: None,
        engine: factory_store::EngineRun::default(),
        spend: Usage::default(),
    };
    let event = |kind: &str| NewEvent {
        run,
        at: Timestamp(9),
        kind: kind.to_owned(),
        detail: "{}".to_owned(),
    };
    std::fs::create_dir_all(world.data_dir()).unwrap();
    let store = world.store();
    store
        .commit(Transition::event(event("claim")).with_run(RunWrite::Insert(row)))
        .unwrap();
    store
        .commit(
            Transition::event(event("activity_started")).with_activity(ActivityWrite::Start(
                NewActivity {
                    id: ActivityId { run, seq },
                    kind: Stage::Implement,
                    sandbox: json!({ "level": "none", "tmp": tmp }).to_string(),
                    process: None,
                    model: Some(MODEL.to_owned()),
                    started_at: Timestamp(9),
                },
            )),
        )
        .unwrap();
    issue
}

fn every_live_activity_of_the_store_is_reaped_before_a_stage_starts() {
    within(async {
        let world = World::new("reap", &[]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        // A run of another issue, which a `sf run` killed on that issue left
        // with a live activity and a process in its run directory.
        let other = RunId(7);
        let tmp = world.dir.join("other-tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let issue = left_live(&world, other, 3, &tmp);
        let other_dir = RunDir::new(&world.data_dir(), other);
        std::fs::create_dir_all(other_dir.workspace()).unwrap();
        let mut survivor = factory_proc::Command::new("/bin/sleep");
        survivor.arg("30").current_dir(other_dir.workspace());
        let mut survivor = survivor.spawn(tokio::io::sink()).await.unwrap();

        let report = world.run(&config, number).await;

        assert_eq!(succeeded(&report).seq, 0);
        assert_eq!(report.reaped.len(), 1, "{:?}", report.reaped);
        let reaped = &report.reaped[0];
        assert_eq!(reaped.activity, ActivityId { run: other, seq: 3 });
        assert_eq!(reaped.stage, Stage::Implement);
        assert_eq!(reaped.issue, Some(issue));
        // The instance is destroyed from the record that the row holds.
        assert!(!tmp.exists());
        // AG-18: off Linux no table of processes is read, and the shim is
        // what ends a worker (AG-16).
        if cfg!(target_os = "linux") {
            assert_eq!(reaped.survivors, [survivor.id()]);
            assert!(!survivor.wait().await.unwrap().success());
        }
        let store = world.store();
        let row = store
            .activity(ActivityId { run: other, seq: 3 })
            .unwrap()
            .unwrap();
        assert!(
            matches!(row.state, ActivityState::Abandoned { .. }),
            "{row:?}"
        );
        assert_eq!(store.live_activities().unwrap(), []);
        // The run of the other issue keeps its stage.
        assert_eq!(store.run(other).unwrap().unwrap().stage, Stage::Implement);
        let abandoned = event(&world, "activity_abandoned");
        assert_eq!(abandoned["seq"], 3);
        assert_eq!(abandoned["reaped"], true);
        // What `sf run` printed, before anything else.
        let text = report.text();
        assert!(
            text.starts_with(&format!(
                "sf run: reaped stage execution 3 (`implement`) of run {}",
                run::run_id_text(other)
            )),
            "{text}"
        );
        assert!(text.contains("ORCH-8"), "{text}");
        let json = json(&report);
        assert_eq!(json["reaped"][0]["seq"], 3);
        assert_eq!(json["reaped"][0]["run"], run::run_id_text(other));
        assert_eq!(json["reaped"][0]["issue"], 9_999);
        // The first session of this run was not cut off.
        assert!(!prompts(&world.run_dir())[0].contains(CUT_OFF));
    });
}

fn an_activity_that_cannot_be_reaped_starts_no_stage_and_claims_nothing() {
    within(async {
        let world = World::new("noreap", &[]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let other = RunId(7);
        let tmp = world.dir.join("other-tmp");
        left_live(&world, other, 0, &tmp);
        // A record that no release writes.
        {
            let db = rusqlite::Connection::open(world.data_dir().join(factory_store::STORE_FILE))
                .unwrap();
            db.execute("UPDATE activities SET sandbox = 'no record'", [])
                .unwrap();
        }

        let report = world.run(&config, number).await;

        let Outcome::Failed(why) = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(why.contains("cannot be reaped"), "{why}");
        assert!(why.contains("no stage starts"), "{why}");
        assert_eq!(report.reaped, []);
        assert_eq!(writes(&world), [] as [String; 0]);
        let store = world.store();
        assert_eq!(store.live_activities().unwrap().len(), 1);
        assert_eq!(store.run(RUN).unwrap(), None);
    });
}

fn sigint_during_the_session_stops_it_and_records_it_as_ended() {
    within(async {
        let world = World::new("sigint", &[]);
        let number = world.approved();
        world.script(&[echo(), turn("msg_1"), "!hang".to_owned()]);
        let config = world.config("");
        let dirs = world.run_dir();
        let shutdown = CancellationToken::new();
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&world.fake_dir());
        // The signal comes once the session has written its turn.
        let signal = async {
            while recorded(&dirs).len() < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            shutdown.cancel();
        };
        let (report, ()) = tokio::join!(
            world.run_until(
                &config,
                number,
                Ok(&backend),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
                &shutdown,
            ),
            signal
        );

        assert_eq!(
            report.outcome,
            Outcome::Interrupted {
                run: Some(RUN),
                stage: Some(Stage::Implement),
                seq: Some(0)
            },
            "{}",
            report.text()
        );
        no_worker_left(&world).await;
        // Recorded as ended, and the lock is released: the store opens.
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert!(
            matches!(&row.state, ActivityState::Ended(end) if end.outcome == ActivityOutcome::Interrupted),
            "{row:?}"
        );
        assert_eq!(store.live_activities().unwrap(), []);
        let run = store.run(RUN).unwrap().unwrap();
        assert_eq!(run.stage, Stage::Implement);
        assert_eq!(run.feedback, None);
        assert_eq!(run.rounds, factory_core::engine::Rounds::default());
        // The usage up to the signal is kept.
        assert!(!store.spend(RUN).unwrap().is_empty());
        drop(store);
        assert_eq!(event(&world, "activity_ended")["outcome"], "interrupted");
        let text = report.text();
        assert!(text.contains("interrupted by SIGINT or SIGTERM"), "{text}");
        assert!(text.contains("stage execution 0"), "{text}");
        assert!(text.contains("Run `sf run` again"), "{text}");
        let json = json(&report);
        assert_eq!(json["outcome"], "interrupted");
        assert_eq!(json["stage"], "implement");
        assert_eq!(json["seq"], 0);
        assert_eq!(report.exit_code(), ExitCode::FAILURE);

        // Run again, a fresh session is told that the last one was cut off.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let again = world.run(&config, number).await;
        assert_eq!(succeeded(&again).seq, 1);
        assert_eq!(again.reaped, []);
        let prompts = prompts(&dirs);
        assert!(!prompts[0].contains(CUT_OFF));
        assert!(prompts[1].contains(CUT_OFF), "{}", prompts[1]);
    });
}

fn sigint_during_a_setup_command_stops_it_and_starts_no_session() {
    within(async {
        let world = World::new("sigsetup", &["touch started; sleep 30"]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let dirs = world.run_dir();
        let shutdown = CancellationToken::new();
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&world.fake_dir());
        let signal = async {
            while !dirs.workspace().join("started").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            shutdown.cancel();
        };
        let started = std::time::Instant::now();
        let (report, ()) = tokio::join!(
            world.run_until(
                &config,
                number,
                Ok(&backend),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
                &shutdown,
            ),
            signal
        );

        assert_eq!(
            report.outcome,
            Outcome::Interrupted {
                run: Some(RUN),
                stage: Some(Stage::Implement),
                seq: Some(0)
            },
            "{}",
            report.text()
        );
        // Within the shutdown budget of 19.3, and not after the command.
        assert!(started.elapsed() < Duration::from_secs(25));
        assert!(recorded(&dirs).is_empty(), "no session started");
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert!(
            matches!(&row.state, ActivityState::Ended(end) if end.outcome == ActivityOutcome::Interrupted),
            "{row:?}"
        );
        assert_eq!(store.run(RUN).unwrap().unwrap().stage, Stage::Implement);
    });
}

fn sigint_before_the_claim_claims_nothing() {
    within(async {
        let world = World::new("sigfirst", &[]);
        let number = world.approved();
        let config = world.config("");
        let shutdown = CancellationToken::new();
        shutdown.cancel();
        let fake = FakeAgent {
            program: std::env::current_exe().unwrap(),
            script: world.fake_dir().join("script"),
            pids: world.fake_dir().join("pids"),
        };
        let backend = OnTheHost::new(&world.fake_dir());

        let report = world
            .run_until(
                &config,
                number,
                Ok(&backend),
                Agent::Driver {
                    driver: &fake,
                    mounts: Vec::new(),
                    cli: FAKE_CLI,
                },
                Duration::from_secs(3_600),
                &shutdown,
            )
            .await;

        assert_eq!(
            report.outcome,
            Outcome::Interrupted {
                run: None,
                stage: None,
                seq: None
            }
        );
        assert_eq!(writes(&world), [] as [String; 0]);
        assert_eq!(world.store().run(RUN).unwrap(), None);
    });
}

// `publish` (9.4, 8.5, ORCH-7, ORCH-12).

/// The branch of the issue `number`.
fn work_branch(number: u64) -> String {
    format!("factory/issue-{number}")
}

/// The requests that `fake-github` received of `method` to a path that ends
/// with `end`.
fn requests_to(world: &World, method: &str, end: &str) -> usize {
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == method)
        .filter(|request| {
            request
                .path
                .split('?')
                .next()
                .unwrap_or_default()
                .ends_with(end)
        })
        .count()
}

/// The check runs of the App on `head`, each with the run id as its
/// `external_id`, by their names, after asserting that each is there once
/// (5.5, GH-9).
fn factory_checks(world: &World, head: &Sha) -> Vec<StoredCheckRun> {
    let mut checks: Vec<StoredCheckRun> = world
        .fake
        .check_runs(SCRATCH)
        .into_iter()
        .filter(|check| check.app_id == APP)
        .collect();
    checks.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<_> = checks.iter().map(|check| check.name.as_str()).collect();
    assert_eq!(
        names,
        ["factory/integrity", "factory/review", "factory/verify"],
        "{checks:?}"
    );
    for check in &checks {
        assert_eq!(
            check.head_sha.as_deref(),
            Some(head.0.as_str()),
            "{check:?}"
        );
        assert_eq!(check.external_id, run::run_id_text(RUN), "{check:?}");
        assert_eq!(check.status, "completed", "{check:?}");
    }
    checks
}

/// The reads of the check runs of a head that the `ci` wait made (VAL-8):
/// those that name no `check_name`, which the lookup of a factory check at
/// `publish` names (8.5).
fn ci_reads(world: &World) -> usize {
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == "GET" && request.path.contains("/check-runs?"))
        .filter(|request| !request.path.contains("check_name="))
        .count()
}

/// The rules of the ruleset of 20.3 on `main`, with [`GREEN`]'s check as the
/// CI check, each as GitHub lists it with the id of the ruleset (P-38).
fn recommended_rules(world: &World) {
    let entry = |kind: &str, parameters: Value| {
        json!({
            "type": kind,
            "ruleset_source_type": "Repository",
            "ruleset_source": SCRATCH,
            "ruleset_id": 28_133_233,
            "parameters": parameters,
        })
    };
    for rule in [
        entry(
            "pull_request",
            json!({
                "required_approving_review_count": 1,
                "dismiss_stale_reviews_on_push": true,
                "require_code_owner_review": true,
                "require_last_push_approval": true,
                "required_review_thread_resolution": false,
            }),
        ),
        entry(
            "required_status_checks",
            json!({
                "strict_required_status_checks_policy": false,
                "do_not_enforce_on_create": false,
                "required_status_checks": [
                    { "context": "factory/integrity", "integration_id": APP },
                    { "context": "factory/verify", "integration_id": APP },
                    { "context": "factory/review", "integration_id": APP },
                    { "context": "test", "integration_id": ACTIONS },
                ],
            }),
        ),
        json!({ "type": "non_fast_forward", "ruleset_id": 28_133_233 }),
        json!({ "type": "deletion", "ruleset_id": 28_133_233 }),
    ] {
        world.fake.add_rule(SCRATCH, "main", rule);
    }
}

/// 4.1, DEP-1, DEP-4: the claim detects the mode from the rules of the
/// default branch and records it on the row and in its event, and the
/// status comment and the body of the draft show it, with the bypass list
/// unverified.
fn the_mode_that_the_claim_detects_is_shown_in_the_comment_and_the_body() {
    within(async {
        let world = World::new("mode", &[ADD_FILE]);
        recommended_rules(&world);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{:?}\n{}",
            report.outcome,
            report.text()
        );
        let shown = "| Enforcement mode | enforced (bypass list unverified) |";
        let (comment, _) = status_comment(&world, number);
        assert!(comment.contains(shown), "{comment}");
        let pulls = world.fake.pull_requests(SCRATCH);
        assert!(pulls[0].body.contains(shown), "{}", pulls[0].body);
        assert_eq!(
            run_row(&world).enforcement_mode,
            Some(Mode::EnforcedUnverified)
        );
        let claimed = event(&world, "claim");
        assert_eq!(
            claimed["enforcement_mode"],
            "enforced (bypass list unverified)"
        );
    });
}

/// The lines of `body` outside its fenced blocks: what the host wrote. A
/// block opens at a line of three or more backticks with an info string
/// and closes at a line of the same backticks alone (GH-5a).
fn outside_fences(body: &str) -> Vec<&str> {
    let mut outside = Vec::new();
    let mut fence: Option<&str> = None;
    for line in body.lines() {
        match fence {
            Some(open) if line == open => fence = None,
            Some(_) => {}
            None => {
                let ticks = line.len() - line.trim_start_matches('`').len();
                if ticks >= 3 {
                    fence = Some(&line[..ticks]);
                } else {
                    outside.push(line);
                }
            }
        }
    }
    assert_eq!(fence, None, "a block that is not closed:\n{body}");
    outside
}

/// 11.6, VAL-14b, 19.4 "Outbound text": an evidence text with a vertical
/// bar, a line break, a link and a run of backticks leaves the table and
/// the headings that the host wrote as they are without it, and stands
/// whole in a fence longer than its backticks.
fn evidence_that_reads_as_markdown_leaves_the_table_and_the_headings_as_they_are() {
    within(async {
        let evidence = "a | b | c\n## Not a heading\n| AC-9 | passed | test |\n\
                        [a link](https://example.com/x) and ```` four";
        let mut tricky = implemented("success", &[]);
        tricky["criteria"][0]["evidence"] = json!(evidence);
        let mut plain = None;
        for (tag, implemented) in [
            ("ev-plain", implemented("success", &[])),
            ("ev-mark", tricky),
        ] {
            let world = World::new(tag, &[ADD_FILE]);
            let number = world.approved();
            world.script(&[echo(), result(&implemented)]);

            let report = world.run(&world.config(""), number).await;

            assert!(
                matches!(report.outcome, Outcome::Published { .. }),
                "{tag}: {:?}\n{}",
                report.outcome,
                report.text()
            );
            let body = world.fake.pull_requests(SCRATCH)[0].body.clone();
            let host: Vec<String> = outside_fences(&body)
                .into_iter()
                .filter(|line| line.starts_with('#') || line.starts_with('|'))
                .map(str::to_owned)
                .collect();
            match &plain {
                None => plain = Some(host),
                Some(plain) => {
                    assert_eq!(&host, plain, "{body}");
                    // 11.6: no reviewer read the head that `publish`
                    // pushed, so no block of a reviewer stands in its body.
                    assert!(!body.contains("from the reviewer"), "{body}");
                    assert!(
                        body.contains("\n## Where to look first\n\nNo reviewer has read this head"),
                        "{body}"
                    );
                    // The evidence whole, in a fence of five backticks.
                    assert!(
                        body.contains(&format!("`````agent-output\n{evidence}\n`````\n")),
                        "{body}"
                    );
                }
            }
        }
        let plain = plain.unwrap();
        assert!(plain.contains(&"### AC-1".to_owned()), "{plain:?}");
        assert!(
            plain.contains(&"| AC-1 | passed | test |".to_owned()),
            "{plain:?}"
        );
    });
}

/// A finding of the reviewer with `severity` and `text` for its problem,
/// its suggestion and what it cites, at `path`.
fn review_finding_of(severity: &str, path: &str, text: &str) -> Value {
    json!({
        "axis": "spec",
        "cites": text,
        "severity": severity,
        "path": path,
        "line": 7,
        "problem": text,
        "suggestion": text,
    })
}

/// 11.6, VAL-14b, VAL-11, 19.4 "Outbound text": on a head that the
/// reviewer read, each criterion has the reviewer's evidence as a third
/// block, under a caption that names its `satisfied` and its `confidence`;
/// the table gives the result of both; the gates name `review` with its
/// rounds; and the findings that do not block are listed for the human,
/// the `major` before the `minor`, each path in the form of GH-5c. A
/// reviewer's evidence and a finding with a vertical bar, a line break, a
/// link and a run of backticks leave the table and the headings that the
/// host wrote as they are without them, and stand whole in their fences.
fn the_reviewers_evidence_and_findings_stand_in_the_body_under_the_hosts_captions() {
    within(async {
        let text = "a | b | c\n## Not a heading\n| AC-9 | passed | test |\n\
                    [a link](https://example.com/x) and ```` four";
        let plain = review_result(&[
            review_finding_of("minor", "src/lib.rs", "A small thing."),
            review_finding_of("major", "src/lib.rs", "A larger thing."),
        ]);
        let mut tricky = review_result(&[
            review_finding_of("minor", "src/lib.rs", "A small thing."),
            review_finding_of("major", "src/a b.rs", text),
        ]);
        tricky["criteria"][0]["evidence"] = json!(text);
        let mut bodies = Vec::new();
        for (tag, reviewed) in [("rev-plain", plain), ("rev-mark", tricky)] {
            let world = World::new(tag, &[APPEND_LINE]).reviewing();
            world.script(&[echo(), result(&implemented("success", &[]))]);
            world.review_script(&[echo(), turn("msg_r"), result(&reviewed)]);
            let number = world.approved();

            let report = world.run(&world.config(""), number).await;

            assert_eq!(
                json(&report)["stage"],
                "human_review",
                "{tag}: {}",
                report.text()
            );
            let pulls = world.fake.pull_requests(SCRATCH);
            assert!(
                !pulls[0].draft,
                "{tag}: VAL-14 holds with the reviewer's part"
            );
            bodies.push(pulls[0].body.clone());
        }
        let host = |body: &str| -> Vec<String> {
            outside_fences(body)
                .into_iter()
                .filter(|line| line.starts_with('#') || line.starts_with('|'))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(host(&bodies[0]), host(&bodies[1]), "{}", bodies[1]);
        let body = &bodies[0];
        for line in [
            "| AC-1 | passed | test |",
            "| AC-2 | manual, for the human reviewer | manual |",
            "### AC-1",
            "| Review rounds | 0 |",
        ] {
            assert!(host(body).contains(&line.to_owned()), "{line}\n{body}");
        }
        assert!(
            body.contains(
                "\nThe evidence, from the reviewer, which found it satisfied, with high \
                 confidence:\n\n```agent-output\ntests::it\n```\n"
            ),
            "{body}"
        );
        assert!(
            body.contains(
                "\nThe evidence, from the reviewer, which found it not satisfied, with low \
                 confidence:\n\n```agent-output\nfor a person\n```\n"
            ),
            "{body}"
        );
        assert!(
            body.contains("| Review | passed, stage execution "),
            "{body}"
        );
        let major = body.find("A larger thing.").expect(body);
        let minor = body.find("A small thing.").expect(body);
        let first = body.find("\n## Where to look first\n").expect(body);
        let files = body
            .find("\n## Files whose change the page may not show\n")
            .expect(body);
        assert!(first < major && major < minor && minor < files, "{body}");
        let tricky = &bodies[1];
        // Each text of the reviewer whole, in a fence of five backticks,
        // and the path in the form of GH-5c.
        assert!(
            tricky.contains(&format!("`````agent-output\n{text}\n`````\n")),
            "{tricky}"
        );
        assert!(
            tricky.contains("```agent-output\n\"src/a b.rs\"\n```\n"),
            "{tricky}"
        );
    });
}

/// 11.6, VAL-14c, 19.4 "Binary and large files": item 5 names a binary
/// file under its caption, and a file whose own diff reaches the limit in
/// bytes among the large ones, and not one a byte below it. The binary
/// file is a flag too, at the top of the body (VAL-3).
fn the_files_whose_change_the_page_may_not_show_are_named_in_three_groups() {
    within(async {
        // One line each, without a line end: the diff counts its mark and
        // its text, 16,000 bytes and 15,999.
        let world = World::new(
            "groups",
            &[
                "printf 'PNG\\000x' > img.png",
                "head -c 15999 /dev/zero | tr '\\000' a > wide.txt",
                "head -c 15998 /dev/zero | tr '\\000' a > narrow.txt",
            ],
        );
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{:?}\n{}",
            report.outcome,
            report.text()
        );
        let checked = event(&world, "integrity_checked");
        assert_eq!(checked["large"]["paths"], json!(["wide.txt"]), "{checked}");
        assert_eq!(checked["large"]["collapses"], false, "{checked}");
        let body = &world.fake.pull_requests(SCRATCH)[0].body;
        assert!(body.starts_with("## Integrity flags\n"), "{body}");
        assert!(body.contains("| Integrity flags | `binary` |\n"), "{body}");
        assert!(
            body.contains(
                "\n## Files whose change the page may not show\n\n\
                 With an attribute (11.3): none.\n\n\
                 Binary (VAL-5i):\n\n```agent-output\nimg.png\n```\n\n\
                 Large, each with a diff of at least 400 lines or 16000 bytes:\n\n\
                 ```agent-output\nwide.txt\n```\n"
            ),
            "{body}"
        );
        assert!(!body.contains("narrow.txt"), "{body}");
    });
}

/// 9.4, 8.5, VAL-14a, ORCH-12: a candidate that verify passed is pushed to
/// the work branch, and one draft pull request is opened for it with the
/// generated title, the cut of the template as its body and `factory:origin`.
/// The run stands at `ci` and `sf run` exits with 0; run again, it reports
/// the pull request and writes nothing.
fn a_verified_candidate_is_pushed_and_published_as_one_draft() {
    within(async {
        let world = World::new("pub", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let Outcome::Published {
            stage,
            published,
            verified: Some(verified),
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::HumanReview);
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        let candidate = &verified.candidate;
        let branch = work_branch(number);
        assert_eq!(
            world.fake.branch(SCRATCH, &branch).as_deref(),
            Some(candidate.0.as_str())
        );
        assert_eq!(published.head.as_ref(), Some(candidate));
        assert!(published.now && published.created, "{published:?}");
        let pulls = world.fake.pull_requests(SCRATCH);
        assert_eq!(pulls.len(), 1, "{pulls:?}");
        let pull = &pulls[0];
        assert_eq!(pull.number, published.pull_request);
        // A draft at the publish, and ready once every gate passed (VAL-14).
        assert!(!pull.draft, "{pull:?}");
        assert_eq!(pull.head, branch);
        assert_eq!(pull.base, "main");
        assert_eq!(pull.title, "Do the thing");
        assert_eq!(pull.labels, ["factory:origin"]);
        let body = &pull.body;
        assert!(
            body.starts_with(&format!(
                "## Outcome\n\n```agent-output\nIt works.\n```\n\nCloses #{number}\n"
            )),
            "{body}"
        );
        for part in [
            "| Risk | ".to_owned(),
            "| Tier | ".to_owned(),
            "| Integrity | passed, stage execution 2 |".to_owned(),
            "| Verify | passed, stage execution 2 |".to_owned(),
            "| Enforcement mode | factory-enforced |".to_owned(),
            format!("| Run | `{}` |", run::run_id_text(RUN)),
            format!("| Factory version | {} |", env!("CARGO_PKG_VERSION")),
        ] {
            assert!(body.contains(&part), "{part}\n{body}");
        }
        assert!(!body.contains("## Integrity flags"), "{body}");
        // 11.6: the items of the template, each in the host's words.
        for part in [
            "\n## Classes\n",
            "| Integrity flags | none |\n",
            "\n## Acceptance criteria\n\n| Criterion | Result | Method |\n|---|---|---|\n\
             | AC-1 | passed | test |\n| AC-2 | manual, for the human reviewer | manual |\n",
            "\n### AC-1\n\nThe statement, from the issue:\n\n```agent-output\n\
             WHEN x THE SYSTEM SHALL y.\n```\n\nThe evidence, from the implementer:\n\n\
             ```agent-output\ntests::it\n```\n",
            "\n### AC-2\n",
            "\n## Gates\n",
            "| Verify rounds | 0 |\n",
            "| CI rounds | 0 |\n",
            // VAL-13: the operator turned `review` off for the world's
            // repository, so no reviewer read the head, and the row says why.
            "| Review | skipped: The operator configuration turns the stage `review` off for \
             this repository (VAL-13), so no reviewer runs on this head. |\n",
            "| Review rounds | 0 |\n",
            "\n## Where to look first\n\nNo reviewer has read this head.\n",
            "\n## Files whose change the page may not show\n\n\
             With an attribute (11.3): none.\n\nBinary (VAL-5i): none.\n\n\
             Large, each with a diff of at least 400 lines or 16000 bytes: none.\n",
            "| Models | `claude-opus-5-5` |\n",
        ] {
            assert!(body.contains(part), "{part}\n{body}");
        }
        assert!(!body.contains("may collapse"), "{body}");
        // ORCH-6: the row holds the head pushed and the pull request.
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.pull_request, Some(pull.number));
        assert_eq!(row.pushed_head.as_ref(), Some(candidate));
        // ORCH-7: each write has its result event, in the order asked.
        let completed: Vec<Value> = events(&world)
            .into_iter()
            .filter(|(kind, detail)| kind == "write_completed" && detail["effect"].is_u64())
            .map(|(_, detail)| detail)
            .filter(|detail| detail["write"] == "push" || detail["write"] == "upsert_pull_request")
            .collect();
        // The third is the manifest of `ready` (7.3).
        assert_eq!(completed.len(), 3, "{completed:?}");
        assert_eq!(completed[2]["write"], "upsert_pull_request");
        assert_eq!(completed[2]["head"], candidate.0.as_str());
        assert_eq!(completed[0]["write"], "push");
        assert_eq!(completed[0]["outcome"], "succeeded");
        assert_eq!(completed[0]["from"], world.head.as_str());
        assert_eq!(completed[1]["created"], true);
        assert_eq!(completed[1]["labels"], json!(["factory:origin"]));
        // 9.4, ORCH-7: the follow-ups before the pull request (6.5), the
        // three checks after it, each with its result event; then the writes
        // of `ready`, in the order of 7.3.
        let order: Vec<Value> = events(&world)
            .into_iter()
            .filter(|(kind, detail)| kind == "write_completed" && detail["effect"].is_u64())
            .map(|(_, detail)| detail["write"].clone())
            .filter(|write| write != "update_status_comment")
            .skip_while(|write| write != "push")
            .collect();
        assert_eq!(
            order,
            json!([
                "push",
                "file_follow_ups",
                "upsert_pull_request",
                "report_check",
                "report_check",
                "report_check",
                "upsert_pull_request",
                "mark_ready",
                "set_state",
                "request_review"
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        // GH-8, GH-9: each check on the head pushed, by the App, with the run
        // id as its `external_id`.
        let checks = factory_checks(&world, candidate);
        let conclusions: Vec<_> = checks
            .iter()
            .map(|check| (check.name.as_str(), check.conclusion.as_deref()))
            .collect();
        assert_eq!(
            conclusions,
            [
                ("factory/integrity", Some("success")),
                ("factory/review", Some("skipped")),
                ("factory/verify", Some("success")),
            ]
        );
        let summary = |name: &str| {
            checks
                .iter()
                .find(|check| check.name == name)
                .and_then(|check| check.summary.clone())
                .unwrap()
        };
        let tree = row.candidate.as_ref().unwrap().tree.0.clone();
        let integrity = summary("factory/integrity");
        assert!(
            integrity.starts_with(&format!(
                "The integrity check passed on the candidate `{}`, tree `{tree}`, in stage \
                 execution 2.",
                candidate.0
            )),
            "{integrity}"
        );
        let verify = summary("factory/verify");
        assert!(
            verify.contains(&format!("```agent-output\n{}\n```", VERIFY[0])),
            "{verify}"
        );
        assert!(verify.contains(&tree), "{verify}");
        let review = summary("factory/review");
        // VAL-13, GH-8: skipped, with the reason, where the operator turns
        // the stage off.
        assert!(
            review.starts_with("The operator configuration turns the stage `review` off"),
            "{review}"
        );
        let text = report.text();
        assert!(
            text.contains(&format!(
                "the candidate is pushed to `{branch}`, and the draft pull request #{} is created",
                pull.number
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "pull request: https://github.com/{SCRATCH}/pull/{}",
                pull.number
            )),
            "{text}"
        );

        // ORCH-12: run again on the run at `ready`, it reports the pull
        // request and writes nothing but its status comment.
        let written = writes(&world);
        let queries = requests_to(&world, "POST", "/graphql");
        let reads: Vec<String> = [
            format!("/git/ref/heads/{branch}"),
            format!("/pulls/{}", pull.number),
            format!("/pulls/{}/reviews", pull.number),
        ]
        .into();
        let before: Vec<usize> = reads
            .iter()
            .map(|end| requests_to(&world, "GET", end))
            .collect();
        let again = world.run(&config, number).await;
        let Outcome::Waiting { published, .. } = &again.outcome else {
            panic!("{:?}\n{}", again.outcome, again.text());
        };
        assert!(!published.now);
        assert_eq!(published.pull_request, pull.number);
        assert_eq!(again.exit_code(), ExitCode::SUCCESS);
        // ORCH-12: after its test-merge it waits for no review.
        assert!(
            again.text().contains("is ready for review and not merged"),
            "{}",
            again.text()
        );
        assert_eq!(writes(&world), written);
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        // ORCH-9: before it reported, it read the issue in one query, the
        // head of the work branch, and the pull request with its reviews;
        // the other query is that of the capability probe (4.3).
        assert_eq!(requests_to(&world, "POST", "/graphql"), queries + 2);
        for (end, before) in reads.iter().zip(before) {
            assert_eq!(requests_to(&world, "GET", end), before + 1, "{end}");
        }
    });
}

/// The `ci` wait of a run of `world` that `report` published.
fn wait_of(report: &Report) -> (Stage, &run::Wait) {
    let Outcome::Published {
        stage,
        wait: Some(wait),
        ..
    } = &report.outcome
    else {
        panic!("{:?}\n{}", report.outcome, report.text());
    };
    (*stage, wait)
}

/// A run of the check `wait` of `app`.
fn test_check<'a>(app: u64, status: &'a str, conclusion: Option<&'a str>) -> CheckRun<'a> {
    CheckRun {
        name: "wait",
        app_id: app,
        status,
        conclusion,
    }
}

/// ORCH-12, VAL-8, ORCH-11, ORCH-9: `sf run` waits at `ci`, polling every
/// 30 s and reading GitHub as ORCH-9 says on each poll. A required check
/// still missing `[ci] timeout_secs` after the push stops the run at `ci`
/// with the report in the status comment; run again, it waits that long
/// after its own start, though the push is older, and a check of another
/// App or one not concluded satisfies nothing. Once the check is green, the
/// run goes on to `ready`.
fn the_ci_wait_ends_at_its_timeout_with_a_check_missing_and_again_from_the_start() {
    within(async {
        let world = World::new("ciw", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config(REQUIRED);

        let report = world.run(&config, number).await;
        let (stage, wait) = wait_of(&report);
        assert_eq!(stage, Stage::Ci);
        assert_eq!(wait.ended, CiConclusion::Missing);
        // At the push, then 30, 60 and 90 s after it.
        assert_eq!(wait.polls, 4);
        assert_eq!(wait.timeout_secs, CI_TIMEOUT);
        assert_eq!(wait.checks.len(), 1);
        assert_eq!(wait.checks[0].0.name, "wait");
        assert_eq!(wait.checks[0].1, CheckState::Missing);
        let sleeps = world.timer.sleeps();
        assert_eq!(
            sleeps[sleeps.len() - 3..],
            [Duration::from_secs(30); 3],
            "{sleeps:?}"
        );
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        let head = wait.head.clone();
        assert_eq!(run_row(&world).pushed_head.as_ref(), Some(&head));
        let text = report.text();
        assert!(text.contains("`wait` of the App 15368: missing"), "{text}");
        assert!(
            text.contains("still missing at the end of the wait of 90 s"),
            "{text}"
        );
        assert!(text.contains("which waits again (ORCH-11)"), "{text}");
        let value = json(&report);
        assert_eq!(value["outcome"], "stopped");
        assert_eq!(value["reason"], "checks_missing");
        assert_eq!(value["stage"], "ci");
        assert_eq!(value["checks"]["polls"], 4);
        assert_eq!(value["checks"]["required"][0]["state"], "missing");
        // ORCH-9 on each poll: the pull request's reviews are read by that
        // read alone.
        let pull = report_pull(&report);
        assert_eq!(ci_reads(&world), 4);
        assert_eq!(
            requests_to(&world, "GET", &format!("/pulls/{pull}/reviews")),
            4
        );
        // ORCH-11: the run keeps `ci`, with the report as the last error.
        assert_eq!(run_row(&world).stage, Stage::Ci);
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "ci");
        assert!(body.contains("Last error"), "{body}");
        assert!(body.contains("still missing"), "{body}");
        let concluded = event(&world, "checks_concluded");
        assert_eq!(concluded["conclusion"], "missing");
        assert_eq!(concluded["rest"], "checks_missing");

        // Long after the push, a check of another App and one not concluded.
        world.timer.advance(Duration::from_secs(10_000));
        world.sync_clocks();
        world.fake.add_check_run(
            SCRATCH,
            &head.0,
            test_check(99, "completed", Some("success")),
        );
        world
            .fake
            .add_check_run(SCRATCH, &head.0, test_check(ACTIONS, "in_progress", None));
        let again = world.run(&config, number).await;
        let (stage, wait) = wait_of(&again);
        assert_eq!(stage, Stage::Ci);
        assert_eq!(wait.ended, CiConclusion::Missing);
        // ORCH-12: from the start of this `sf run`.
        assert_eq!(wait.polls, 4);
        assert_eq!(
            wait.checks[0].1,
            CheckState::Pending("in_progress".to_owned())
        );

        world.fake.add_check_run(
            SCRATCH,
            &head.0,
            test_check(ACTIONS, "completed", Some("success")),
        );
        let edits = status_edits(&world);
        let written = writes(&world);
        world.sync_clocks();
        let last = world.run(&config, number).await;
        let (stage, wait) = wait_of(&last);
        assert_eq!(stage, Stage::HumanReview);
        assert_eq!(wait.ended, CiConclusion::Green);
        assert_eq!(wait.polls, 1);
        assert_eq!(
            wait.checks[0].1,
            CheckState::Satisfied("success".to_owned())
        );
        assert_eq!(last.exit_code(), ExitCode::SUCCESS);
        assert_eq!(json(&last)["outcome"], "published");
        assert_eq!(run_row(&world).stage, Stage::HumanReview);
        // GH-4: at `ci`, at `ready` and at `human_review`, and the writes
        // of `ready` (7.3).
        assert_eq!(status_edits(&world), edits + 3);
        assert_eq!(writes(&world), [written, ready_writes(number, 2)].concat());
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "human_review");
        assert!(!body.contains("Last error"), "{body}");
    });
}

/// The number of the pull request of a published run.
fn report_pull(report: &Report) -> u64 {
    let Outcome::Published { published, .. } = &report.outcome else {
        panic!("{:?}", report.outcome);
    };
    published.pull_request
}

/// The steps of the job of a red `wait` check, and its log, as GitHub
/// Actions writes one (VAL-9).
const RED_STEPS: [JobStep<'static>; 2] = [
    JobStep {
        name: "Set up job",
        conclusion: Some("success"),
        started_at: "2026-12-07T10:00:01Z",
        completed_at: "2026-12-07T10:00:02Z",
    },
    JobStep {
        name: "Run the tests",
        conclusion: Some("failure"),
        started_at: "2026-12-07T10:00:03Z",
        completed_at: "2026-12-07T10:00:05Z",
    },
];

const RED_LOG: &str = "\
2026-12-07T10:00:01.0000000Z Current runner version: '2.330.0'
2026-12-07T10:00:03.0000000Z ##[group]Run make test
2026-12-07T10:00:04.0000000Z test tests::adds ... FAILED
2026-12-07T10:00:05.0000000Z ##[error]Process completed with exit code 101.
2026-12-07T10:00:05.5000000Z Post job cleanup.
";

/// Each session appends a line, so that each round has a tree of its own
/// (ORCH-6).
const APPEND_LINE: &str = "printf 'pub fn new() {}\\n' >> src/new.rs";

/// VAL-9, ORCH-10, 7.2, 7.6: a red required check returns the run to
/// `implement`. The failing job's log is read through the API and the tail
/// of its failing step is the feedback; `state:in-review` becomes
/// `state:in-progress`; the status comment holds the report; and the CI
/// counter moves once. Run again, the next round has the published head as
/// its parent, goes to the same branch and the same pull request, gets the
/// factory checks, and the `ci` wait follows it.
fn a_red_check_returns_to_implement_and_the_next_round_publishes_to_the_same_pull_request() {
    within(async {
        let world = World::new("cir", &[APPEND_LINE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config(REQUIRED);
        let report = world.run(&config, number).await;
        let (_, wait) = wait_of(&report);
        let head = wait.head.clone();
        let pull = report_pull(&report);

        let red = world.fake.add_check_run(
            SCRATCH,
            &head.0,
            test_check(ACTIONS, "completed", Some("failure")),
        );
        world.fake.add_job(SCRATCH, red, &RED_STEPS, RED_LOG);
        // As though the run had been in review (7.2).
        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Label(IN_REVIEW),
        );
        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Unlabel(IN_PROGRESS),
        );
        world.sync_clocks();
        let again = world.run(&config, number).await;

        let (cause, feedback) = returned(&again);
        assert_eq!(cause, Return::ChecksRed);
        let dirs = world.run_dir();
        // The wait is no stage execution: the return takes the next number,
        // after the three activities of the round (integrity has none).
        assert_eq!(feedback, dirs.feedback().join("3-ci.md"));
        assert_eq!(again.exit_code(), ExitCode::FAILURE);
        // VAL-9: the job and its log, through the redirect.
        assert_eq!(
            requests_to(&world, "GET", &format!("/actions/jobs/{red}")),
            1
        );
        assert_eq!(
            requests_to(&world, "GET", &format!("/actions/jobs/{red}/logs")),
            1
        );
        assert_eq!(
            std::fs::read_to_string(dirs.logs().join("3-ci.log")).unwrap(),
            RED_LOG
        );
        let text = std::fs::read_to_string(&feedback).unwrap();
        for part in [
            &format!("`{}`: `wait` concluded with `failure`", head.0),
            "Its failing step is `Run the tests`, which exited with code 101.",
            "test tests::adds ... FAILED\n##[error]Process completed with exit code 101.\n",
            "The full log of the job is `/logs/3-ci.log`.",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("Current runner version"), "{text}");
        assert!(!text.contains("Post job cleanup"), "{text}");
        let value = json(&again);
        assert_eq!(value["outcome"], "returned");
        assert_eq!(value["reason"], "checks_red");
        assert_eq!(value["checks"]["required"][0]["state"], "red");
        let report_text = again.text();
        assert!(
            report_text.contains("a required check is red (VAL-8)"),
            "{report_text}"
        );
        assert!(
            report_text.contains("`wait` of the App 15368: red, `failure`"),
            "{report_text}"
        );
        assert!(
            report_text.contains("The pull request stays open"),
            "{report_text}"
        );
        // ORCH-10, step 4: where the full log lies.
        assert!(
            report_text.contains(&format!(
                "log of the job: {}",
                dirs.logs().join("3-ci.log").display()
            )),
            "{report_text}"
        );
        // ORCH-10, step 3: the row at `implement`, with no candidate.
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.rounds.ci, 1);
        assert_eq!(row.rounds.verify, 0);
        assert_eq!(row.candidate, None);
        assert_eq!(row.feedback.as_deref(), Some("3-ci.md"));
        assert_eq!(row.pushed_head.as_ref(), Some(&head));
        let concluded = events(&world)
            .into_iter()
            .rev()
            .find(|(kind, _)| kind == "checks_concluded")
            .unwrap()
            .1;
        assert_eq!(concluded["rest"], "returned");
        assert_eq!(concluded["red"]["check_run"], red);
        assert_eq!(concluded["step"], "Run the tests");
        // ORCH-10, step 2: the label of 7.2, and the report.
        let labels = world.fake.issue_labels(SCRATCH, number);
        assert!(
            labels.iter().any(|label| label == IN_PROGRESS),
            "{labels:?}"
        );
        assert!(!labels.iter().any(|label| label == IN_REVIEW), "{labels:?}");
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "implement");
        assert_eq!(marker.rounds.ci, 1);
        assert!(body.contains("Last error"), "{body}");
        assert!(body.contains("a required check is red"), "{body}");

        // The next round: a fresh session with the feedback in its handoff.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.fake.add_check_run_on_every_commit(
            SCRATCH,
            test_check(ACTIONS, "completed", Some("success")),
        );
        world.sync_clocks();
        let next = world.run(&config, number).await;

        let (stage, wait) = wait_of(&next);
        assert_eq!(stage, Stage::HumanReview, "{}", next.text());
        assert_eq!(wait.ended, CiConclusion::Green);
        let second = wait.head.clone();
        assert_ne!(second, head);
        let prompts = prompts(&dirs);
        assert!(
            prompts
                .last()
                .unwrap()
                .contains("<<<BEGIN feedback handoff/feedback/3-ci.md"),
            "{prompts:?}"
        );
        // 7.6: on top of the published head, to the same branch and the
        // same pull request.
        let parent = git(&dirs.host_git(), &["rev-parse", &format!("{}^", second.0)]);
        assert_eq!(parent.trim(), head.0);
        assert_eq!(
            world.fake.branch(SCRATCH, &work_branch(number)),
            Some(second.0.clone())
        );
        let pulls = world.fake.pull_requests(SCRATCH);
        assert_eq!(pulls.len(), 1, "{pulls:?}");
        assert_eq!(pulls[0].number, pull);
        assert_eq!(report_pull(&next), pull);
        assert_eq!(requests_to(&world, "POST", "/pulls"), 1);
        let checks: Vec<_> = world
            .fake
            .check_runs(SCRATCH)
            .into_iter()
            .filter(|check| check.app_id == APP && check.head_sha.as_ref() == Some(&second.0))
            .collect();
        assert_eq!(checks.len(), 3, "{checks:?}");
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds.ci, 1);
        assert_eq!(row.pushed_head.as_ref(), Some(&second));
    });
}

/// VAL-9: a red check of another App has no job, and the feedback says that
/// its log could not be read; the run returns all the same.
fn a_red_check_without_a_job_returns_with_the_reason_that_there_is_no_log() {
    within(async {
        let world = World::new("cij", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.fake.add_check_run_on_every_commit(
            SCRATCH,
            test_check(ACTIONS, "completed", Some("timed_out")),
        );
        let config = world.config(REQUIRED);
        let report = world.run(&config, number).await;
        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::ChecksRed);
        let text = std::fs::read_to_string(&feedback).unwrap();
        assert!(text.contains("concluded with `timed_out`"), "{text}");
        assert!(text.contains("no job of GitHub Actions"), "{text}");
        assert_eq!(requests_to(&world, "GET", "/logs"), 0);
        // The issue carried `state:in-progress` alone: no label changes.
        assert_eq!(requests_to(&world, "DELETE", "in-review"), 0);
        assert_eq!(run_row(&world).rounds.ci, 1);
    });
}

/// ORCH-10, 19.4: `sf run` killed after the feedback of a red check, and
/// again after its label, comes to the return again, and the counter moves
/// once.
fn killed_between_the_steps_of_a_ci_return_moves_the_counter_once() {
    within(async {
        let world = World::new("ci-kret", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let red = world.fake.add_check_run_on_every_commit(
            SCRATCH,
            test_check(ACTIONS, "completed", Some("failure")),
        );
        world.fake.add_job(SCRATCH, red, &RED_STEPS, RED_LOG);
        world.for_sf_run_with(number, REQUIRED);

        world.sf_run_process(Some("ci-return-feedback")).await;

        let dirs = world.run_dir();
        assert!(dirs.feedback().join("3-ci.md").exists());
        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Ci);
            assert_eq!(row.rounds.ci, 0);
            assert!(row.candidate.is_some());
        }

        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Label(IN_REVIEW),
        );
        world.sf_run_process(Some("ci-return-label")).await;

        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Ci);
            assert_eq!(row.rounds.ci, 0);
            let labels = world.fake.issue_labels(SCRATCH, number);
            assert!(!labels.iter().any(|label| label == IN_REVIEW), "{labels:?}");
        }

        world.sync_clocks();
        let report = world.run(&world.config(REQUIRED), number).await;

        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::ChecksRed);
        assert_eq!(feedback, dirs.feedback().join("3-ci.md"));
        let row = run_row(&world);
        assert_eq!(row.rounds.ci, 1);
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.feedback.as_deref(), Some("3-ci.md"));
        // The label changed once, by the run that was killed after it.
        assert_eq!(requests_to(&world, "DELETE", "in-review"), 1);
        assert_eq!(status_comment(&world, number).1.rounds.ci, 1);
    });
}

/// ORCH-7, ORCH-10: the result of each write of a return is committed with
/// the row as the store held it, so `sf run` killed after the commit of the
/// status comment leaves the run at `ci` with its counter, and the next one
/// comes to the return again and moves the counter once.
fn killed_after_the_status_comment_of_a_return_the_row_keeps_the_gate() {
    within(async {
        let world = World::new("ci-kstat", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let red = world.fake.add_check_run_on_every_commit(
            SCRATCH,
            test_check(ACTIONS, "completed", Some("failure")),
        );
        world.fake.add_job(SCRATCH, red, &RED_STEPS, RED_LOG);
        world.for_sf_run_with(number, REQUIRED);

        world
            .sf_run_process(Some("committed-at-end-update_status_comment"))
            .await;

        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Ci);
            assert_eq!(row.rounds.ci, 0);
            assert_eq!(row.feedback, None);
            assert!(row.candidate.is_some());
            let last = events(&world).into_iter().last().unwrap();
            assert_eq!(last.0, "write_completed");
            assert_eq!(last.1["write"], "update_status_comment");
        }

        world.sync_clocks();
        let report = world.run(&world.config(REQUIRED), number).await;

        let (cause, _) = returned(&report);
        assert_eq!(cause, Return::ChecksRed);
        let row = run_row(&world);
        assert_eq!(row.rounds.ci, 1);
        assert_eq!(row.stage, Stage::Implement);
        assert!(row.candidate.is_none());
        assert_eq!(status_comment(&world, number).1.rounds.ci, 1);
    });
}

/// A timer that, when the `ci` wait first sleeps between two polls, cancels
/// `polled` and sleeps until `resume` is cancelled, so that a test acts
/// between the two; otherwise it is [`FakeTimer`].
struct Pausing {
    timer: Arc<FakeTimer>,
    polled: CancellationToken,
    resume: CancellationToken,
    paused: std::sync::atomic::AtomicBool,
}

impl Pausing {
    fn new(timer: Arc<FakeTimer>) -> Self {
        Self {
            timer,
            polled: CancellationToken::new(),
            resume: CancellationToken::new(),
            paused: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl Timer for Pausing {
    fn now(&self) -> tokio::time::Instant {
        self.timer.now()
    }

    fn wall(&self) -> std::time::SystemTime {
        self.timer.wall()
    }

    fn sleep(&self, duration: Duration) -> TimerWait<'_> {
        if duration == Duration::from_secs(30)
            && !self.paused.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.polled.cancel();
            let resume = self.resume.clone();
            let sleep = self.timer.sleep(duration);
            return Box::pin(async move {
                resume.cancelled().await;
                sleep.await;
            });
        }
        self.timer.sleep(duration)
    }

    fn jitter(&self) -> f64 {
        self.timer.jitter()
    }
}

/// `sf run` on `number` of `world`, with `between` made once the `ci` wait
/// has made its first poll and before its second, and with `shutdown` as
/// the token that SIGINT cancels.
async fn run_pausing(
    world: &World,
    number: u64,
    config: &OperatorConfig,
    shutdown: &CancellationToken,
    between: impl Future<Output = ()>,
) -> Report {
    let fake = FakeAgent {
        program: std::env::current_exe().unwrap(),
        script: world.fake_dir().join("script"),
        pids: world.fake_dir().join("pids"),
    };
    let backend = OnTheHost::new(&world.fake_dir());
    let agent = Agent::Driver {
        driver: &fake,
        mounts: Vec::new(),
        cli: FAKE_CLI,
    };
    let timer = Arc::new(Pausing::new(world.timer.clone()));
    let (polled, resume) = (timer.polled.clone(), timer.resume.clone());
    let (report, ()) = tokio::join!(
        world.run_timed(
            config,
            number,
            (Ok(&backend), agent, Duration::from_secs(3_600)),
            shutdown,
            timer,
        ),
        async {
            polled.cancelled().await;
            between.await;
            resume.cancel();
        }
    );
    report
}

/// ORCH-12, ORCH-9: a row of 7.7 that GitHub shows between two polls ends
/// the wait: `factory:hold`, which stops the run at `ci` (ORCH-11).
fn a_hold_applied_during_the_wait_stops_the_run_at_ci() {
    within(async {
        let world = World::new("cih", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config(REQUIRED);
        let report = run_pausing(&world, number, &config, &CancellationToken::new(), async {
            world.fake.change_issue(
                SCRATCH,
                number,
                Some(&world.operator),
                Change::Label("factory:hold"),
            );
        })
        .await;
        let Outcome::Found { stage, found, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Ci);
        assert_eq!(*found, run::Found::Hold);
        assert_eq!(ci_reads(&world), 1);
        assert_eq!(run_row(&world).stage, Stage::Ci);
        let (body, _) = status_comment(&world, number);
        assert!(body.contains("factory:hold"), "{body}");
    });
}

/// VAL-8: where neither the operator configuration nor the policy lists a
/// required check, no check would gate the pull request: `sf run` reports
/// it and ends, and the run keeps `ci`.
fn a_repository_with_no_required_check_is_waited_for_by_none() {
    within(async {
        let world = World::new("cin", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("required_checks = []\n");
        let report = world.run(&config, number).await;
        let Outcome::Failed(why) = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(why.contains("lists no `required_checks`"), "{why}");
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        assert_eq!(run_row(&world).stage, Stage::Ci);
        assert_eq!(ci_reads(&world), 0);
    });
}

/// ORCH-12, ORCH-8: SIGINT during the wait ends `sf run` with the run at
/// `ci`, and run again, `sf run` waits once more.
fn interrupted_during_the_wait_the_next_run_waits_once_more() {
    within(async {
        let world = World::new("cii", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config(REQUIRED);
        let shutdown = CancellationToken::new();
        let report = run_pausing(&world, number, &config, &shutdown, async {
            shutdown.cancel();
        })
        .await;
        assert_eq!(
            report.outcome,
            Outcome::Interrupted {
                run: Some(RUN),
                stage: Some(Stage::Ci),
                seq: None,
            },
            "{}",
            report.text()
        );
        assert_eq!(ci_reads(&world), 1);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Ci);
        let head = row.pushed_head.unwrap();

        world.sync_clocks();
        let again = world.run(&config, number).await;
        let (stage, wait) = wait_of(&again);
        assert_eq!(stage, Stage::Ci);
        assert_eq!(wait.ended, CiConclusion::Missing);
        assert_eq!(wait.polls, 4);

        world.fake.add_check_run(
            SCRATCH,
            &head.0,
            test_check(ACTIONS, "completed", Some("neutral")),
        );
        world.sync_clocks();
        let last = world.run(&config, number).await;
        let (stage, wait) = wait_of(&last);
        assert_eq!(stage, Stage::HumanReview);
        assert_eq!(wait.polls, 1);
    });
}

/// 19.4, ORCH-7: `sf run` killed with SIGKILL between verify and publish and
/// after each external write of `publish`, and run again, publishes once.
/// Killed after the push, the head of the work branch is the candidate of
/// the row, which the read of ORCH-9 takes for no foreign commit:
/// the push finds the candidate pushed, and the lookup by the head branch
/// finds the pull request, whose body it writes again. `fake-github` holds
/// one pull request, with its label added once.
fn killed_after_each_write_of_publish_the_next_run_leaves_one_pull_request() {
    for (tag, failpoint) in [
        ("kp-0", "verify-ended"),
        ("kp-1", "push"),
        ("kp-2", "create-pull-request"),
        ("kp-3", "add-pull-request-labels"),
        ("kp-4", "report-check-integrity"),
        ("kp-5", "report-check-verify"),
        ("kp-6", "report-check-review"),
    ] {
        within(async {
            let world = World::new(tag, &[ADD_FILE]);
            let number = world.approved();
            world.script(&[echo(), result(&implemented("success", &[]))]);
            world.for_sf_run(number);

            let status = world.sf_run_process(Some(failpoint)).await;

            assert_eq!(
                std::os::unix::process::ExitStatusExt::signal(&status),
                Some(9),
                "{failpoint}: {status:?}"
            );
            assert_eq!(run_row(&world).stage, Stage::Publish, "{failpoint}");

            let report = world.run(&world.config(""), number).await;

            let Outcome::Published { published, .. } = &report.outcome else {
                panic!("{failpoint}: {:?}\n{}", report.outcome, report.text());
            };
            let made_before = matches!(
                failpoint,
                "create-pull-request"
                    | "add-pull-request-labels"
                    | "report-check-integrity"
                    | "report-check-verify"
                    | "report-check-review"
            );
            assert_eq!(published.created, !made_before, "{failpoint}");
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::HumanReview, "{failpoint}");
            let candidate = row.candidate.unwrap().sha;
            assert_eq!(
                world.fake.branch(SCRATCH, &work_branch(number)),
                Some(candidate.0),
                "{failpoint}"
            );
            let pulls = world.fake.pull_requests(SCRATCH);
            assert_eq!(pulls.len(), 1, "{failpoint}: {pulls:?}");
            assert_eq!(pulls[0].labels, ["factory:origin"], "{failpoint}");
            assert_eq!(
                world.fake.label_changes(SCRATCH, pulls[0].number).len(),
                1,
                "{failpoint}"
            );
            assert_eq!(requests_to(&world, "POST", "/pulls"), 1, "{failpoint}");
            // 8.5: the labels are read first, and a label is added once.
            assert_eq!(
                requests_to(
                    &world,
                    "POST",
                    &format!("/issues/{}/labels", pulls[0].number)
                ),
                1,
                "{failpoint}"
            );
            // 8.5: a replay finds the body written and sends none, also
            // where the kill left the pull request pending in the outbox
            // and the start delivers it once more (8.4, ORCH-3); `ready`
            // writes its manifest once.
            assert_eq!(
                requests_to(&world, "PATCH", &format!("/pulls/{}", pulls[0].number)),
                1,
                "{failpoint}"
            );
            // 8.5, ORCH-7: one check of each name on the head; a check that
            // the killed `sf run` reported is found by its key and updated.
            factory_checks(&world, &candidate_sha(&world));
            let reported_before = match failpoint {
                "report-check-integrity" => 1,
                "report-check-verify" => 2,
                "report-check-review" => 3,
                _ => 0,
            };
            assert_eq!(requests_to(&world, "POST", "/check-runs"), 3, "{failpoint}");
            // 8.4: the check that the kill left pending in the outbox is
            // delivered once more at the start, and found by its key.
            assert_eq!(
                world
                    .fake
                    .requests()
                    .iter()
                    .filter(|request| request.method == "PATCH"
                        && request.path.contains("/check-runs/"))
                    .count(),
                reported_before + usize::from(reported_before > 0),
                "{failpoint}"
            );
        });
    }
}

/// A result of the implementer that meets the criteria as
/// [`implemented`] does and reports `follow_ups`, each a title with a body.
fn implemented_with_follow_ups(follow_ups: &[&str]) -> Value {
    let mut result = implemented("success", &[]);
    result["follow_ups"] = follow_ups
        .iter()
        .map(|title| json!({ "title": title, "body": format!("Details of {title}, see #1.") }))
        .collect();
    result
}

/// The issues of `world` that the App filed, the pull requests left out.
fn follow_up_issues(world: &World) -> Vec<factory_testkit::fake_github::StoredIssue> {
    world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .filter(|issue| issue.author.as_deref() == Some("sf-scratch-app[bot]"))
        .collect()
}

/// 6.5, 8.5, 11.6: the follow-ups of the result are filed at `publish`, up
/// to the cap of a run, each in `state:triage` with `factory:origin`, its
/// body opened by its marker and naming the source issue, and the body of
/// the pull request names each. None carries `state:ready`. A second
/// `sf run` of the same run, which waits at `human_review`, files nothing
/// more.
fn the_follow_ups_of_a_result_are_filed_in_triage_and_named_by_the_pull_request() {
    within(async {
        let world = World::new("fu-file", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[
            echo(),
            result(&implemented_with_follow_ups(&[
                "Tidy the parser",
                "Ask @octocat about #3",
                "Tidy the parser",
                "Speed up the build",
                "Rename the module",
            ])),
        ]);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Published { .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        let filed = follow_up_issues(&world);
        let titles: Vec<&str> = filed.iter().map(|issue| issue.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Tidy the parser",
                "Ask @\u{200B}octocat about #\u{200B}3",
                "Speed up the build",
            ]
        );
        let run = run::run_id_text(run_row(&world).id);
        for (index, issue) in filed.iter().enumerate() {
            assert_eq!(issue.labels, ["state:triage", "factory:origin"]);
            assert!(!issue.labels.iter().any(|label| label == "state:ready"));
            assert_eq!(
                issue.body.lines().next(),
                Some(format!("<!-- factory:followup {run}/{index} -->").as_str())
            );
            assert!(
                issue.body.contains(&format!("of #{number}:")),
                "{}",
                issue.body
            );
            // GH-5a: the implementer's text is fenced and neutralised.
            assert!(issue.body.contains("see #\u{200B}1."), "{}", issue.body);
            assert!(issue.body.contains("```agent-output"), "{}", issue.body);
        }
        // The labels were the App's, at the creation (PLAN-6).
        for issue in &filed {
            let changes = world.fake.label_changes(SCRATCH, issue.number);
            assert!(changes.iter().all(|change| change.added
                && change.actor.as_deref() == Some("sf-scratch-app")));
        }
        // 11.6: the body of the pull request names each, and the one that
        // the cap left out.
        let pulls = world.fake.pull_requests(SCRATCH);
        assert_eq!(pulls.len(), 1);
        for issue in &filed {
            assert!(
                pulls[0].body.contains(&format!("- #{}\n", issue.number)),
                "{}",
                pulls[0].body
            );
        }
        assert!(
            pulls[0].body.contains("left out 1 more"),
            "{}",
            pulls[0].body
        );
        assert_eq!(requests_to(&world, "POST", "/issues"), 3);
        // WI-5: the lookup lists from an hour before the claim.
        let claimed = std::time::UNIX_EPOCH + Duration::from_millis(run_row(&world).claimed_at.0)
            - Duration::from_secs(3600);
        let since = format!("since={}", factory_github::app::iso(claimed));
        let lookups: Vec<String> = world
            .fake
            .requests()
            .into_iter()
            .map(|request| request.path)
            .filter(|path| path.contains("creator="))
            .collect();
        assert!(!lookups.is_empty());
        assert!(
            lookups.iter().all(|path| path.contains(&since)),
            "{since}: {lookups:?}"
        );

        // Run again: the run waits at `human_review`, and nothing is filed.
        world.run(&world.config(""), number).await;
        assert_eq!(run_row(&world).stage, Stage::HumanReview);
        assert_eq!(follow_up_issues(&world).len(), 3);
        assert_eq!(requests_to(&world, "POST", "/issues"), 3);
    });
}

/// 6.5: a result with no follow-up files none, and the body of the pull
/// request says so.
fn a_result_without_follow_ups_files_none() {
    within(async {
        let world = World::new("fu-none", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{}",
            report.text()
        );
        assert!(follow_up_issues(&world).is_empty());
        assert_eq!(requests_to(&world, "POST", "/issues"), 0);
        let pulls = world.fake.pull_requests(SCRATCH);
        assert!(
            pulls[0]
                .body
                .contains("## Follow-up issues\n\nThe run filed none.\n"),
            "{}",
            pulls[0].body
        );
    });
}

/// 8.5, 19.4: `sf run` killed with SIGKILL after GitHub took the create of
/// the first follow-up, and run again, files each follow-up once: the
/// lookup finds the first by its marker. `fake-github` holds one issue for
/// each follow-up.
fn killed_after_the_create_of_a_follow_up_the_next_run_files_it_once() {
    within(async {
        let world = World::new("fu-kill", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[
            echo(),
            result(&implemented_with_follow_ups(&["First", "Second"])),
        ]);
        world.for_sf_run(number);

        let status = world.sf_run_process(Some("create-follow-up")).await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        assert_eq!(run_row(&world).stage, Stage::Publish);
        assert_eq!(follow_up_issues(&world).len(), 1);

        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{}",
            report.text()
        );
        let filed = follow_up_issues(&world);
        let titles: Vec<&str> = filed.iter().map(|issue| issue.title.as_str()).collect();
        assert_eq!(titles, ["First", "Second"]);
        assert_eq!(requests_to(&world, "POST", "/issues"), 2);
        let pulls = world.fake.pull_requests(SCRATCH);
        for issue in &filed {
            assert!(pulls[0].body.contains(&format!("- #{}\n", issue.number)));
        }
    });
}

/// The candidate on the run row of `world`.
fn candidate_sha(world: &World) -> Sha {
    run_row(world).candidate.unwrap().sha
}

/// SEC-13, 19.4: a value of the literal-token scan in a text for the output
/// of a check run, here a verify command of the policy, which the summary
/// of `factory/verify` names, stops the run at that write: no
/// `factory/verify` reaches `fake-github`, the pull request and the check
/// written before it do, and run again, `sf run` writes nothing.
fn a_value_in_a_verify_command_stops_the_write_of_its_check() {
    within(async {
        let command = format!("true {TOKEN}");
        let world = World::verifying("hit-chk", &[ADD_FILE], &[command.as_str()], VERIFY_TIMEOUT);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");

        let report = world.run(&config, number).await;

        let Outcome::Halted {
            stage,
            halt: Halt::Hit { places },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        let place = "the output of the check run `factory/verify`";
        assert_eq!(*stage, Stage::Publish);
        assert_eq!(places, &[place]);
        let names: Vec<String> = world
            .fake
            .check_runs(SCRATCH)
            .into_iter()
            .filter(|check| check.app_id == APP)
            .map(|check| check.name)
            .collect();
        assert_eq!(names, ["factory/integrity"]);
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        let row = run_row(&world);
        assert_eq!(row.hit.as_deref(), Some(place));
        for text in [report.text(), report.json()] {
            assert!(!text.contains(TOKEN), "{text}");
        }
        for request in world.fake.requests() {
            let body = request
                .body
                .map(|body| body.to_string())
                .unwrap_or_default();
            assert!(!body.contains(TOKEN), "{} {}", request.method, request.path);
        }

        let written = writes(&world);
        let again = world.run(&config, number).await;
        assert!(
            matches!(
                &again.outcome,
                Outcome::Halted {
                    halt: Halt::Hit { .. },
                    ..
                }
            ),
            "{}",
            again.text()
        );
        assert_eq!(writes(&world), written);
    });
}

/// 8.5, ORCH-9, ORCH-11: a head of the work branch that the factory did not
/// push is a foreign commit, which the read of ORCH-9 finds before `publish`
/// starts. Nothing is pushed over it, no pull request is written, and the
/// run keeps the stage `publish`.
fn a_foreign_commit_on_the_work_branch_stops_the_push() {
    within(async {
        let world = World::new("pub-for", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.for_sf_run(number);
        world.sf_run_process(Some("verify-ended")).await;
        let tree = format!("{}^{{tree}}", world.head);
        let foreign = git(
            &world.upstream,
            &[
                "commit-tree",
                "-p",
                &world.head,
                "-m",
                "someone else's",
                &tree,
            ],
        );
        let branch = work_branch(number);
        world.fake.set_branch(SCRATCH, &branch, &foreign);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Found {
            stage,
            found: run::Found::ForeignCommit { sha, .. },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Publish);
        assert_eq!(
            sha.as_ref().map(|sha| sha.0.as_str()),
            Some(foreign.as_str())
        );
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        assert_eq!(world.fake.branch(SCRATCH, &branch), Some(foreign.clone()));
        assert_eq!(world.fake.pull_requests(SCRATCH), []);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Publish);
        assert_eq!(row.pushed_head, None);
        let text = report.text();
        assert!(
            text.contains("a commit that the factory did not push"),
            "{text}"
        );
        assert!(text.contains("cancel the run"), "{text}");
    });
}

/// A run of the issue of a new world `tag` that published, with the number
/// of the issue and that of its pull request.
/// How many GraphQL mutations `markPullRequestReadyForReview` reached
/// `fake-github`.
fn marks_of_ready(world: &World) -> usize {
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| {
            request.path == "/graphql"
                && request.body.as_ref().is_some_and(|body| {
                    body["query"]
                        .as_str()
                        .is_some_and(|query| query.contains("markPullRequestReadyForReview"))
                })
        })
        .count()
}

/// The changes of the label `label` of the issue `number`.
fn changes_of(world: &World, number: u64, label: &str) -> Vec<bool> {
    world
        .fake
        .label_changes(SCRATCH, number)
        .into_iter()
        .filter(|change| change.label == label)
        .map(|change| change.added)
        .collect()
}

/// What a run that `ready` left in `human_review` shows on GitHub: a pull
/// request that is no draft, whose body is the manifest of the head with CI
/// among its gates, whose review is requested once from the approver; an
/// issue with `state:in-review` added once and `state:in-progress` removed
/// once; one mark of ready (VAL-14, 7.2, 4.2, 11.6, ORCH-7).
fn assert_ready(world: &World, number: u64, what: &str) {
    let pulls = world.fake.pull_requests(SCRATCH);
    assert_eq!(pulls.len(), 1, "{what}: {pulls:?}");
    let pull = &pulls[0];
    assert!(!pull.draft, "{what}: {pull:?}");
    assert_eq!(pull.requested, ["sapientpants"], "{what}");
    assert!(
        pull.body.starts_with("## Outcome\n"),
        "{what}: {}",
        pull.body
    );
    assert!(
        pull.body
            .contains("| CI | passed, every required check satisfied on the head |\n"),
        "{what}: {}",
        pull.body
    );
    assert!(pull.body.contains(&format!("Closes #{number}\n")), "{what}");
    let labels = world.fake.issue_labels(SCRATCH, number);
    assert!(
        labels.contains(&"state:in-review".to_owned()),
        "{what}: {labels:?}"
    );
    assert!(
        !labels.contains(&"state:in-progress".to_owned()),
        "{what}: {labels:?}"
    );
    assert_eq!(
        changes_of(world, number, "state:in-review"),
        [true],
        "{what}"
    );
    // Added at the claim, and removed once at `ready`.
    assert_eq!(
        changes_of(world, number, "state:in-progress"),
        [true, false],
        "{what}"
    );
    assert_eq!(marks_of_ready(world), 1, "{what}");
    assert_eq!(
        requests_to(
            world,
            "POST",
            &format!("/pulls/{}/requested_reviewers", pull.number)
        ),
        1,
        "{what}"
    );
    let row = run_row(world);
    assert_eq!(row.stage, Stage::HumanReview, "{what}");
    assert_eq!(
        status_comment(world, number).1.stage,
        "human_review",
        "{what}"
    );
}

/// 7.3, VAL-14, 4.2, ORCH-12: once every required check is satisfied on
/// the head, `sf run` writes the manifest, marks the pull request ready,
/// moves the issue to `state:in-review` and requests the review from the
/// approver; the run enters `human_review`, and `sf run` reports that the
/// pull request is ready for review and exits with 0.
fn satisfied_checks_make_the_pull_request_ready_for_review() {
    within(async {
        let world = World::new("ready", &[ADD_FILE]);
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Published {
            stage, published, ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::HumanReview);
        assert_eq!(published.reviewer.as_deref(), Some("sapientpants"));
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        let text = report.text();
        assert!(text.contains("is ready for review"), "{text}");
        assert!(
            text.contains("review is requested from sapientpants"),
            "{text}"
        );
        assert!(text.contains("`sf run` waits for no review"), "{text}");
        let json = json(&report);
        assert_eq!(json["stage"], "human_review");
        assert_eq!(json["reviewer"], "sapientpants");
        assert_ready(&world, number, "ready");
        // ORCH-7: the event of the conclusion with the row at `ready`, then
        // the result of each write of `ready`.
        let after: Vec<String> = events(&world)
            .into_iter()
            .skip_while(|(kind, _)| kind != "checks_concluded")
            .map(|(kind, detail)| match kind.as_str() {
                "write_completed" => detail["write"].as_str().unwrap().to_owned(),
                _ => kind,
            })
            .collect();
        assert_eq!(
            after,
            [
                "checks_concluded",
                "update_status_comment",
                "upsert_pull_request",
                "mark_ready",
                "set_state",
                "request_review",
                "update_status_comment",
            ]
        );
    });
}

/// ORCH-7, 8.5, 19.4: killed with SIGKILL after each write of `ready`, the
/// run keeps `ready`, and the next `sf run` makes the stage again: GitHub
/// holds no second mark of ready, review request or label change. Killed
/// after the row reached `human_review` and before its status comment, the
/// next `sf run` writes that comment.
fn killed_after_each_write_of_ready_the_next_run_requests_and_labels_once() {
    for (tag, failpoint) in [
        ("kr-0", "checks-concluded"),
        ("kr-1", "ready-manifest"),
        ("kr-2", "ready-mark"),
        ("kr-3", "ready-add-label"),
        ("kr-4", "ready-remove-label"),
        ("kr-5", "ready-request-review"),
        ("kr-6", "committed-request_review"),
    ] {
        within(async {
            let world = World::new(tag, &[ADD_FILE]);
            let number = world.approved();
            world.script(&[echo(), result(&implemented("success", &[]))]);
            world.for_sf_run(number);

            let status = world.sf_run_process(Some(failpoint)).await;

            assert_eq!(
                std::os::unix::process::ExitStatusExt::signal(&status),
                Some(9),
                "{failpoint}: {status:?}"
            );
            // ORCH-7: the row leaves `ready` once every write has its result;
            // the status comment of `human_review` comes after.
            let left = if failpoint == "committed-request_review" {
                Stage::HumanReview
            } else {
                Stage::Ready
            };
            assert_eq!(run_row(&world).stage, left, "{failpoint}");
            let reads = requests_to(&world, "GET", "/check-runs");

            let report = world.run(&world.config(""), number).await;

            // A run found at `human_review` makes its test-merge and waits
            // (ORCH-12); one found at `ready` enters `human_review` and ends.
            let stage = match &report.outcome {
                Outcome::Published { stage, .. } => *stage,
                Outcome::Waiting { .. } if left == Stage::HumanReview => Stage::HumanReview,
                _ => panic!("{failpoint}: {:?}\n{}", report.outcome, report.text()),
            };
            assert_eq!(stage, Stage::HumanReview, "{failpoint}");
            // At `ready` the check runs are read once, for VAL-14, and no
            // wait follows; at `human_review` they are not read (ORCH-12).
            // 8.4: a mark of ready that the kill left pending in the outbox
            // is delivered once more at the start, and reads them for it.
            assert_eq!(
                requests_to(&world, "GET", "/check-runs") - reads,
                usize::from(left == Stage::Ready) + usize::from(failpoint == "ready-mark"),
                "{failpoint}"
            );
            assert_eq!(report.exit_code(), ExitCode::SUCCESS, "{failpoint}");
            assert_ready(&world, number, failpoint);
        });
    }
}

/// VAL-14: a factory check that is not satisfied on the head, though the
/// required CI checks are, or a criterion that is not `manual` and did not
/// pass, keeps the pull request a draft: `sf run` ends with the reason,
/// nothing of `ready` but the manifest is written to GitHub, and the run
/// keeps `ready`.
fn a_head_that_val14_does_not_admit_keeps_the_pull_request_a_draft() {
    for criterion in [false, true] {
        within(async {
            let world = World::new(&format!("val14-{criterion}"), &[ADD_FILE]);
            let number = world.approved();
            world.script(&[echo(), result(&implemented("success", &[]))]);
            world.for_sf_run(number);
            let status = world.sf_run_process(Some("checks-concluded")).await;
            assert_eq!(
                std::os::unix::process::ExitStatusExt::signal(&status),
                Some(9),
                "{status:?}"
            );
            let reason = if criterion {
                // The result of the session, as if a criterion were not met.
                let file = world.run_dir().root.join("stages/0-implement.json");
                let mut result: Value =
                    serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
                result["criteria"][0]["state"] = json!("not_met");
                std::fs::write(&file, result.to_string()).unwrap();
                "a criterion that is not `manual` did not pass"
            } else {
                // A newer run of `factory/verify` of the factory's App, red.
                let head = run_row(&world).pushed_head.unwrap();
                world.fake.add_check_run(
                    SCRATCH,
                    &head.0,
                    CheckRun {
                        name: "factory/verify",
                        app_id: APP,
                        status: "completed",
                        conclusion: Some("failure"),
                    },
                );
                "`factory/verify` is red, `failure`"
            };
            let written = writes(&world);

            let report = world.run(&world.config(""), number).await;

            let Outcome::Failed(why) = &report.outcome else {
                panic!("{:?}\n{}", report.outcome, report.text());
            };
            assert!(why.contains("is not marked ready"), "{why}");
            assert!(why.contains(reason), "{why}");
            assert!(why.contains("VAL-14"), "{why}");
            assert_ne!(report.exit_code(), ExitCode::SUCCESS);
            let pulls = world.fake.pull_requests(SCRATCH);
            assert!(pulls[0].draft, "{pulls:?}");
            assert!(pulls[0].requested.is_empty(), "{pulls:?}");
            assert_eq!(marks_of_ready(&world), 0);
            assert!(changes_of(&world, number, "state:in-review").is_empty());
            // The manifest alone was written again before the mark.
            assert_eq!(
                writes(&world),
                [written, vec![format!("PATCH /repos/{SCRATCH}/pulls/2")]].concat()
            );
            assert_eq!(run_row(&world).stage, Stage::Ready);
        });
    }
}

async fn published(tag: &str) -> (World, u64, u64) {
    let world = World::new(tag, &[ADD_FILE]);
    let number = world.approved();
    world.script(&[echo(), result(&implemented("success", &[]))]);
    let report = world.run(&world.config(""), number).await;
    let Outcome::Published { published, .. } = &report.outcome else {
        panic!("{:?}\n{}", report.outcome, report.text());
    };
    let pull = published.pull_request;
    (world, number, pull)
}

/// 7.7, ORCH-9, 12.3: a merged pull request finishes the run, whoever
/// merged it and whether or not the issue is closed: the issue closed as
/// completed where the merge left it open, the work branch deleted, and the
/// final status comment as the last write (GH-4); `sf run` exits with 0. A
/// head that the factory did not push is reported as a foreign merge. The
/// issue that the merge closed is not claimed again.
fn a_merged_pull_request_finishes_the_run_with_its_final_status_comment() {
    for foreign in [false, true] {
        within(async {
            let (world, number, pull) = published(&format!("done-{foreign}")).await;
            let candidate = run_row(&world).candidate.unwrap().sha;
            let mut merged = candidate.clone();
            if foreign {
                let tree = format!("{}^{{tree}}", candidate.0);
                let commit = git(
                    &world.upstream,
                    &["commit-tree", "-p", &candidate.0, "-m", "a human's", &tree],
                );
                world
                    .fake
                    .set_branch(SCRATCH, &work_branch(number), &commit);
                merged = factory_core::engine::Sha(commit);
            }
            world.fake.change_pull_request(
                SCRATCH,
                pull,
                PullChange::Review(&world.operator, "APPROVED"),
            );
            // The merge closes the issue by its body's `Closes #n`.
            world
                .fake
                .change_pull_request(SCRATCH, pull, PullChange::Merge);
            let written = writes(&world);
            let edits = status_edits(&world);

            let report = world.run(&world.config(""), number).await;

            let Outcome::Finished {
                pull_request,
                head,
                foreign_merge,
                issue_closed,
                branch_deleted,
                ..
            } = &report.outcome
            else {
                panic!("{foreign}: {:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*pull_request, pull);
            assert_eq!(head.as_ref(), Some(&merged));
            assert_eq!(*foreign_merge, foreign);
            assert!(!issue_closed, "{foreign}");
            assert_eq!(branch_deleted.as_deref(), Some(&*work_branch(number)));
            assert_eq!(report.exit_code(), ExitCode::SUCCESS);
            assert_eq!(json(&report)["outcome"], "done");
            assert_eq!(
                report.text().contains("foreign-merge"),
                foreign,
                "{}",
                report.text()
            );
            // 12.3, step 4: the branch is deleted; the issue was closed.
            let branch = work_branch(number);
            assert_eq!(
                writes(&world),
                [
                    written.clone(),
                    vec![format!("DELETE /repos/{SCRATCH}/git/refs/heads/{branch}")]
                ]
                .concat(),
                "{foreign}"
            );
            assert_eq!(world.fake.branch(SCRATCH, &branch), None);
            assert_eq!(status_edits(&world), edits + 1, "{foreign}");
            let (body, marker) = status_comment(&world, number);
            assert_eq!(marker.stage, "done");
            // 7.7: a foreign merge is recorded in the final status comment.
            assert_eq!(body.contains("foreign-merge"), foreign, "{body}");
            let row = run_row(&world);
            assert_eq!(
                (row.stage, row.status),
                (Stage::Done, factory_core::engine::RunStatus::Done)
            );
            let done = event(&world, "done");
            assert_eq!(done["foreign_merge"], foreign);
            assert_eq!(done["reviews"][0]["state"], "APPROVED");
            // The final status comment is the last write of `done` (GH-4).
            let last = events(&world)
                .into_iter()
                .rfind(|(kind, _)| kind == "write_completed")
                .unwrap()
                .1;
            assert_eq!(last["write"], "update_status_comment");

            // Nothing is claimed in a later invocation either: the issue is
            // closed (rule 1 of 5.3).
            let written = writes(&world);
            let again = world.run(&world.config(""), number).await;
            assert!(
                matches!(again.outcome, Outcome::Ended(run::Ended::Issue(_))),
                "{:?}",
                again.outcome
            );
            assert_eq!(writes(&world), written, "{foreign}");
        });
    }
}

/// 12.3, step 4, ORCH-7: where the repository's auto-close is off, the
/// merge leaves the issue open, and `done` closes it as completed. Each
/// write of `done` is made once, also where `sf run` was killed after it and
/// run again.
fn a_merge_that_left_the_issue_open_closes_it_as_completed_once() {
    for failpoint in [
        None,
        Some("close-issue"),
        Some("delete-branch"),
        Some("update-status-comment"),
    ] {
        within(async {
            // A short tag: the path of the proxy's socket has a cap.
            let tag = failpoint.map_or("open", |name| &name[..6]);
            let (world, number, pull) = published(&format!("done-{tag}")).await;
            world
                .fake
                .change_pull_request(SCRATCH, pull, PullChange::MergeWithoutClosing);
            assert_eq!(world.fake.issue_open(SCRATCH, number), Some(true));
            if let Some(name) = failpoint {
                world.for_sf_run(number);
                let status = world.sf_run_process(Some(name)).await;
                assert_eq!(
                    std::os::unix::process::ExitStatusExt::signal(&status),
                    Some(9),
                    "{name}: {status:?}"
                );
                assert_eq!(
                    run_row(&world).status,
                    factory_core::engine::RunStatus::Active,
                    "{name}"
                );
            }

            let report = world.run(&world.config(""), number).await;

            let Outcome::Finished {
                issue_closed,
                branch_deleted,
                ..
            } = &report.outcome
            else {
                panic!("{failpoint:?}: {:?}\n{}", report.outcome, report.text());
            };
            if failpoint.is_none() {
                assert!(*issue_closed && branch_deleted.is_some());
                assert!(
                    report.text().contains("closed: the issue"),
                    "{}",
                    report.text()
                );
            }
            assert_eq!(world.fake.issue_open(SCRATCH, number), Some(false));
            assert_eq!(
                world.fake.issue_state_reason(SCRATCH, number).as_deref(),
                Some("completed")
            );
            assert_eq!(
                requests_to(&world, "PATCH", &format!("/issues/{number}")),
                1,
                "{failpoint:?}"
            );
            assert_eq!(
                requests_to(
                    &world,
                    "DELETE",
                    &format!("/git/refs/heads/{}", work_branch(number))
                ),
                1,
                "{failpoint:?}"
            );
            assert_eq!(status_comment(&world, number).1.stage, "done");
            assert_eq!(
                run_row(&world).status,
                factory_core::engine::RunStatus::Done
            );
        });
    }
}

/// Commits `files` to the default branch of the upstream of `world`, as a
/// human's merge of other work would move it, and gives the commit.
fn advance_main(world: &World, files: &[(&str, &[u8])]) -> String {
    let work = world.dir.join("upstream-work");
    for (path, bytes) in files {
        let path = work.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "other work"]);
    git(
        &work,
        &[
            "push",
            "-q",
            world.upstream.to_str().unwrap(),
            "main:refs/heads/main",
        ],
    );
    git(&work, &["rev-parse", "HEAD"])
}

/// The events of `kind`.
fn events_of(world: &World, kind: &str) -> Vec<Value> {
    events(world)
        .into_iter()
        .filter(|(found, _)| found == kind)
        .map(|(_, detail)| detail)
        .collect()
}

/// ORCH-12, 12.3: run again on a run in `human_review`, `sf run` makes the
/// read of ORCH-9 and the test-merge, each once, in `host.git`. A clean
/// test-merge, an approval included, leaves the run waiting: `sf run`
/// reports it and exits with 0, and nothing is written but the status
/// comment of the stage (GH-4).
fn a_run_in_human_review_waits_after_a_clean_test_merge() {
    within(async {
        let (world, number, pull) = published("review-clean").await;
        let onto = advance_main(&world, &[("other.md", b"other work\n")]);
        world.fake.change_pull_request(
            SCRATCH,
            pull,
            PullChange::Review(&world.operator, "APPROVED"),
        );
        let written = writes(&world);
        let edits = status_edits(&world);
        let reads = requests_to(&world, "GET", &format!("/pulls/{pull}"));

        let report = world.run(&world.config(""), number).await;

        let Outcome::Waiting {
            published,
            onto: merged_onto,
            edited,
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(published.pull_request, pull);
        assert_eq!(merged_onto.0, onto);
        assert!(!edited);
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        assert_eq!(json(&report)["outcome"], "waiting");
        assert!(
            report.text().contains("waits in `human_review`"),
            "{}",
            report.text()
        );
        assert_eq!(writes(&world), written);
        assert_eq!(status_edits(&world), edits + 1);
        // One read of ORCH-9 and one test-merge.
        assert_eq!(
            requests_to(&world, "GET", &format!("/pulls/{pull}")),
            reads + 1
        );
        let merges = events_of(&world, "test_merge");
        assert_eq!(merges.len(), 1, "{merges:?}");
        assert_eq!(merges[0]["outcome"], "clean");
        assert_eq!(merges[0]["onto"], onto);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.status, factory_core::engine::RunStatus::Active);
        let (body, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "human_review");
        assert!(!body.contains("Last error"), "{body}");
    });
}

/// 12.3, ORCH-11: a test-merge that conflicts, or whose clean tree holds two
/// paths of one fold that the default branch gained since the capture
/// (WS-12), stops the run in `human_review`, with the report in the status
/// comment as its last error; `sf run` exits with a failure, and the next
/// one stops again.
fn a_test_merge_that_conflicts_stops_the_run_in_human_review() {
    for (tag, file, rejected) in [
        ("conflict", "src/new.rs", false),
        ("fold", "src/NEW.rs", true),
    ] {
        within(async {
            let (world, number, _) = published(&format!("review-{tag}")).await;
            advance_main(&world, &[(file, b"pub fn other() {}\n")]);
            let written = writes(&world);

            let report = world.run(&world.config(""), number).await;

            let Outcome::Conflicted { conflict, .. } = &report.outcome else {
                panic!("{tag}: {:?}\n{}", report.outcome, report.text());
            };
            if rejected {
                assert!(conflict.paths.is_empty(), "{conflict:?}");
                assert_eq!(conflict.rejections.len(), 1, "{conflict:?}");
                assert!(conflict.rejections[0].contains("one fold"), "{conflict:?}");
            } else {
                assert_eq!(conflict.paths, ["src/new.rs"]);
            }
            assert_ne!(report.exit_code(), ExitCode::SUCCESS);
            let value = json(&report);
            assert_eq!(value["reason"], "merge_conflict");
            let text = report.text();
            assert!(
                text.contains("Cancel the run and approve the issue again"),
                "{text}"
            );
            assert_eq!(writes(&world), written, "{tag}");
            let (body, marker) = status_comment(&world, number);
            assert_eq!(marker.stage, "human_review");
            assert!(body.contains("Last error"), "{body}");
            assert!(body.contains("test-merge"), "{body}");
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::HumanReview);
            assert_eq!(row.status, factory_core::engine::RunStatus::Active);
            assert_eq!(events_of(&world, "test_merge")[0]["rest"], "merge_conflict");

            // ORCH-11: run again, it stops again.
            let again = world.run(&world.config(""), number).await;
            assert!(
                matches!(again.outcome, Outcome::Conflicted { .. }),
                "{:?}",
                again.outcome
            );
        });
    }
}

/// 7.7, ORCH-9, 12.3, the row "End to end" of 19.4: a run at rest in
/// `human_review` whose pull request the operator merges is finished by
/// `sf daemon` on a tick, with nobody running a command: the work branch
/// deleted and the final status comment as the last write, the row `done`,
/// and the log naming the finish once.
fn the_daemon_finishes_a_run_whose_pull_request_is_merged() {
    within(async {
        let (world, number, pull, head) = in_review("daemon-done").await;
        world.fake.change_pull_request(
            SCRATCH,
            pull,
            PullChange::Review(&world.operator, "APPROVED"),
        );
        // The merge closes the issue by its body's `Closes #n`.
        world
            .fake
            .change_pull_request(SCRATCH, pull, PullChange::Merge);
        let written = writes(&world);
        let edits = status_edits(&world);
        let lines = std::sync::Mutex::new(Vec::<String>::new());
        let log = |line: &str| lines.lock().unwrap().push(line.to_owned());
        let shutdown = CancellationToken::new();
        let config = world.config("");
        let mut ids = OneId;

        let daemon = factory_daemon::daemon::daemon(
            &config,
            factory_daemon::daemon::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
                triple: Some(HOST),
                ids: &mut ids,
                sandbox: Ok(&Unisolated),
                sessions: None,
                interval: Duration::from_millis(10),
                budget: Budget::DEFAULT,
                shutdown: shutdown.clone(),
                log: &log,
            },
        );
        let finished = async {
            // The daemon holds the store lock: GitHub is read.
            while status_comment(&world, number).1.stage != "done" {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // A few more ticks, which find nothing to do.
            tokio::time::sleep(Duration::from_millis(50)).await;
            shutdown.cancel();
        };
        let (ended, ()) = tokio::join!(daemon, finished);

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let branch = work_branch(number);
        assert_eq!(
            writes(&world),
            [
                written,
                vec![format!("DELETE /repos/{SCRATCH}/git/refs/heads/{branch}")]
            ]
            .concat()
        );
        assert_eq!(world.fake.branch(SCRATCH, &branch), None);
        assert_eq!(status_edits(&world), edits + 1);
        assert_eq!(world.fake.issue_open(SCRATCH, number), Some(false));
        let row = run_row(&world);
        assert_eq!(
            (row.stage, row.status),
            (Stage::Done, factory_core::engine::RunStatus::Done)
        );
        assert_eq!(row.pushed_head, Some(head));
        let lines = lines.into_inner().unwrap();
        let done: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("the run is done"))
            .collect();
        assert_eq!(done.len(), 1, "{lines:#?}");
        assert!(
            done[0].starts_with("sf daemon: ") && done[0].contains(&format!("#{pull}")),
            "{done:?}"
        );
    });
}

/// The body of the one dashboard issue of the scratch repository, where
/// there is one (15.5).
fn dashboard_body(world: &World) -> Option<String> {
    let boards: Vec<_> = world
        .fake
        .issues(SCRATCH)
        .into_iter()
        .filter(|issue| factory_core::dashboard::is_dashboard(&issue.body))
        .collect();
    assert!(boards.len() <= 1, "{boards:?}");
    boards.into_iter().next().map(|issue| issue.body)
}

/// The comments on the dashboard issue that nudge the pull request `pull`
/// (PR-3).
fn nudges(world: &World, pull: u64) -> Vec<String> {
    let board = dashboard_numbers(world)[0];
    world
        .fake
        .comments(SCRATCH, board)
        .into_iter()
        .filter(|comment| factory_core::dashboard::is_nudge(&comment.body, pull))
        .map(|comment| comment.body)
        .collect()
}

/// 15.5, the row "End to end" of 19.4: the dashboard issue follows a run of
/// the fake agent from its claim to its end. It shows the run active while
/// it works, waiting on a review once its pull request is ready, and no run
/// once the operator merged it and the daemon finished it. It is one issue,
/// with no label, edited in place.
fn the_dashboard_follows_a_run_from_claim_to_end() {
    within(async {
        let world = World::new("dashboard-run", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let config = at_level_none(&world);
        let bodies = std::sync::Mutex::new(Vec::<String>::new());
        let merged = std::sync::atomic::AtomicBool::new(false);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                // One read, kept and tested alike: a second read could see
                // a body that the list never holds.
                let body = dashboard_body(&world);
                if let Some(body) = &body {
                    let mut bodies = bodies.lock().unwrap();
                    if bodies.last() != Some(body) {
                        bodies.push(body.clone());
                    }
                }
                let reviewing = bodies.lock().unwrap().iter().any(|body| {
                    body.contains("a review (12.2)") && body.contains("`human_review`")
                });
                if reviewing && !merged.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let pull = world.fake.pull_requests(SCRATCH)[0].number;
                    world.fake.change_pull_request(
                        SCRATCH,
                        pull,
                        PullChange::Review(&world.operator, "APPROVED"),
                    );
                    world
                        .fake
                        .change_pull_request(SCRATCH, pull, PullChange::Merge);
                }
                !holding(lines, "the run is done").is_empty()
                    && body.is_some_and(|body| body.contains("## Active runs\n\nNone."))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let bodies = bodies.into_inner().unwrap();
        let claimed = format!("| #{number} | `implement` |");
        let reviewing = format!("| #{number} | `human_review` |");
        let at = |text: &str| bodies.iter().position(|body| body.contains(text));
        let (Some(working), Some(waiting), Some(ended)) = (
            at(&claimed),
            at(&reviewing),
            bodies
                .iter()
                .rposition(|body| body.contains("## Active runs\n\nNone.")),
        ) else {
            panic!("{bodies:#?}\n{lines:#?}");
        };
        assert!(working < waiting && waiting < ended, "{bodies:#?}");
        assert!(
            bodies[waiting].contains("a review (12.2) | 0 hours |"),
            "{}",
            bodies[waiting]
        );
        assert!(
            bodies[ended].contains("## Waiting on a human\n\nNone."),
            "{}",
            bodies[ended]
        );
        // The titles, as the text of an issue (GH-5a).
        assert!(
            bodies[working].contains(&format!("{number}: Do the thing")),
            "{}",
            bodies[working]
        );
        let board = dashboard_numbers(&world)[0];
        assert!(world.fake.issue_labels(SCRATCH, board).is_empty());
        assert_eq!(world.fake.pinned(SCRATCH), [board]);
        let creates = dashboard_writes(&world)
            .iter()
            .filter(|write| **write == format!("POST /repos/{SCRATCH}/issues"))
            .count();
        assert_eq!(creates, 1, "{:#?}", dashboard_writes(&world));
    });
}

/// 8.5, 15.5, the row "Process crash" of 19.4: `sf daemon` killed with
/// SIGKILL after GitHub took the create of the dashboard issue, before the
/// store had its result and before the pin, leaves one dashboard issue: the
/// daemon started again finds it by its marker, edits it and pins it.
fn the_daemon_killed_after_the_create_of_the_dashboard_leaves_one() {
    within(async {
        let world = World::new("crash-board", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        world.for_sf_run(number);

        let status = world
            .process(SF_DAEMON, "`sf daemon`", Some("dashboard-created"))
            .await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        let boards = dashboard_numbers(&world);
        assert_eq!(boards.len(), 1);
        assert!(
            world.fake.pinned(SCRATCH).is_empty(),
            "killed before the pin"
        );

        let (ended, lines) = world
            .daemon(&at_level_none(&world), standing(&world, Stage::HumanReview))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(dashboard_numbers(&world), boards, "{lines:#?}");
        assert_eq!(world.fake.pinned(SCRATCH), boards);
        let body = dashboard_body(&world).unwrap();
        assert!(body.contains(&format!("| #{number} |")), "{body}");
    });
}

/// 5.2, DASH-1: a daemon on an empty store, at a level that dispatches,
/// claims no dashboard issue that a human marked ready, on its first tick
/// as on every other: it looks the issue up before it claims, and claims
/// the issue beside it.
fn a_daemon_on_an_empty_store_claims_no_dashboard_issue() {
    within(async {
        let world = World::new("dashboard-claim", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = at_level_none(&world);
        let (ended, _) = world
            .daemon(&config, |_| dashboard_body(&world).is_some())
            .await;
        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let board = dashboard_numbers(&world)[0];
        std::fs::remove_dir_all(world.data_dir()).unwrap();
        world.fake.change_issue(
            SCRATCH,
            board,
            Some(&world.operator),
            Change::Label("state:ready"),
        );
        let number = world.approved();

        let (ended, lines) = world
            .daemon(&config, standing(&world, Stage::HumanReview))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(world.fake.issue_labels(SCRATCH, board), ["state:ready"]);
        assert_eq!(
            world.fake.issue_labels(SCRATCH, number),
            ["state:in-review"],
            "{lines:#?}"
        );
        assert!(
            !holding(&lines, "is the dashboard issue of its repository").is_empty(),
            "{lines:#?}"
        );
        assert_eq!(dashboard_numbers(&world), [board]);
    });
}

/// PR-3, PR-2: a pull request that the approver reviewed after it was
/// marked ready is not nudged once the time of PR-3 has passed, while a
/// review of a bot, which is none of a human's, would not have stopped it.
fn a_pull_request_reviewed_in_time_is_not_nudged() {
    within(async {
        let world = World::new("dashboard-reviewed", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.approved();
        let config = at_level_none(&world);
        let nudge_after = Duration::from_millis(factory_core::dashboard::NUDGE_AFTER);
        // The polls of the issues once the time had passed, when it did.
        let after = std::sync::Mutex::new(None::<usize>);
        let polls = || requests_to(&world, "GET", "/issues");

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let mut after = after.lock().unwrap();
                let reviewing = !holding(lines, "The run stands at the stage `human_review`")
                    .is_empty()
                    && dashboard_body(&world).is_some_and(|body| body.contains("a review (12.2)"));
                if reviewing && after.is_none() {
                    let pull = world.fake.pull_requests(SCRATCH)[0].number;
                    world.fake.advance(Duration::from_secs(1));
                    world.timer.advance(Duration::from_secs(1));
                    world.fake.change_pull_request(
                        SCRATCH,
                        pull,
                        PullChange::Review(&world.operator, "COMMENTED"),
                    );
                    world.timer.advance(nudge_after);
                    world.sync_clocks();
                    *after = Some(polls());
                }
                after.is_some_and(|at| polls() > at + 5)
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let pull = world.fake.pull_requests(SCRATCH)[0].number;
        assert!(nudges(&world, pull).is_empty(), "{lines:#?}");
        assert!(holding(&lines, "is nudged once").is_empty(), "{lines:#?}");
    });
}

/// PR-3, 15.5, the row "End to end" of 19.4: a pull request left without a
/// review past the time of PR-3 is nudged once, by a comment on the
/// dashboard issue that mentions its approver; the ticks after it, and a
/// daemon started again on an empty store, nudge it no further.
fn a_pull_request_left_without_review_is_nudged_once() {
    within(async {
        let world = World::new("dashboard-nudge", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.approved();
        let config = at_level_none(&world);
        let later = std::sync::atomic::AtomicBool::new(false);
        let nudge_after = Duration::from_millis(factory_core::dashboard::NUDGE_AFTER);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let reviewing = !holding(lines, "The run stands at the stage `human_review`")
                    .is_empty()
                    && dashboard_body(&world).is_some_and(|body| body.contains("a review (12.2)"));
                if reviewing && !later.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    world.timer.advance(nudge_after);
                    world.sync_clocks();
                }
                !holding(lines, "is nudged once").is_empty()
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let pull = run_row(&world).pull_request.unwrap();
        let made = nudges(&world, pull);
        assert_eq!(made.len(), 1, "{lines:#?}");
        assert!(made[0].contains("@sapientpants"), "{}", made[0]);
        assert!(made[0].contains(&format!("#{pull}")), "{}", made[0]);
        assert_eq!(holding(&lines, "is nudged once").len(), 1, "{lines:#?}");

        // Another while, and a daemon on an empty store: no second nudge.
        world.timer.advance(nudge_after);
        world.sync_clocks();
        std::fs::remove_dir_all(world.data_dir()).unwrap();
        let polls = std::sync::atomic::AtomicUsize::new(0);
        let (ended, lines) = world
            .daemon(&config, |lines| {
                !holding(lines, "resynced").is_empty()
                    && polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 200
            })
            .await;
        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(nudges(&world, pull).len(), 1, "{lines:#?}");
        assert!(holding(&lines, "is nudged once").is_empty(), "{lines:#?}");
        assert_eq!(dashboard_numbers(&world).len(), 1);
    });
}

/// The operator configuration of `world` at the level `none`, which SEC-7
/// admits for the fake agent alone and which only a test sets (16.4).
fn at_level_none(world: &World) -> OperatorConfig {
    let mut config = world.config("");
    config.sandbox.level = SandboxLevel::None;
    config
}

/// [`at_level_none`] with one slot in the repository (8.3), so that the
/// daemon holds one run of it at a time.
fn with_one_slot(world: &World) -> OperatorConfig {
    let mut config = world.config("[limits.slots]\nper_repository = 1\n");
    config.sandbox.level = SandboxLevel::None;
    config
}

/// The second repository of the tests of several runs (8.3).
const SECOND: &str = "sapientpants/sf-second";

/// The third repository of the tests of several runs (8.3).
const THIRD: &str = "sapientpants/sf-third";

/// The stages at which a run holds no slot (7.3), by the names that the
/// store gives them.
const SLOTLESS: [&str; 5] = [
    "plan_gate",
    "human_review",
    "merge",
    "done",
    "await_children",
];

/// What the samples of the store of a running daemon found, read from its
/// file as [`events`] reads it.
#[derive(Debug, Default)]
struct Sampled {
    /// The most runs that held a slot at once.
    holding: usize,
    /// The most runs of each repository, by its id, that held a slot at
    /// once.
    in_repository: std::collections::HashMap<i64, usize>,
    /// The most stage executions that were live at once.
    live: usize,
    /// The most stage executions of one run that were live at once.
    live_in_run: usize,
    /// How many samples there were.
    samples: usize,
}

impl Sampled {
    /// Takes one sample of the store of `world`.
    fn sample(&mut self, world: &World) {
        let Ok(db) = rusqlite::Connection::open_with_flags(
            world.data_dir().join(factory_store::STORE_FILE),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return;
        };
        let Ok(mut runs) = db.prepare("SELECT repo_id, stage FROM runs WHERE status = 'active'")
        else {
            return;
        };
        let runs: Vec<(i64, String)> = runs
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let holding: Vec<i64> = runs
            .iter()
            .filter(|(_, stage)| !SLOTLESS.contains(&stage.as_str()))
            .map(|(repo, _)| *repo)
            .collect();
        self.holding = self.holding.max(holding.len());
        for repo in &holding {
            let count = holding.iter().filter(|other| *other == repo).count();
            let most = self.in_repository.entry(*repo).or_default();
            *most = (*most).max(count);
        }
        let mut live = db
            .prepare("SELECT run_id FROM activities WHERE state = 'live'")
            .unwrap();
        let live: Vec<Vec<u8>> = live
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        self.live = self.live.max(live.len());
        for run in &live {
            let count = live.iter().filter(|other| *other == run).count();
            self.live_in_run = self.live_in_run.max(count);
        }
        self.samples += 1;
    }
}

/// The configuration of the tests of several runs (8.3): the scratch
/// repository and `others`, each with the required check [`GREEN`], the
/// level `none`, and `slots` as the table `[limits.slots]`.
fn repositories(world: &World, others: &[&str], slots: &str) -> OperatorConfig {
    let others: String = others
        .iter()
        .map(|name| format!("[[repository]]\nname = \"{name}\"\nreview = false\n{GREEN}"))
        .collect();
    let mut config = world.config(&format!("{GREEN}{others}[limits.slots]\n{slots}"));
    config.sandbox.level = SandboxLevel::None;
    config
}

/// The row "End to end" of 19.4 from the daemon, 8.3, 7.3, ORCH-2, INV-6,
/// CFG-1: three repositories with more issues in `state:ready` than slots,
/// under a global limit of 4 and an operator's limit of 2 in a repository,
/// which the policy of [`SECOND`] lowers to 1. Each limit binds on the
/// first dispatch while the others leave room: of the issues in the order
/// of 5.3, one of [`SECOND`] is claimed and not the next, two of the
/// scratch repository and not the third, and one of [`THIRD`] and not the
/// next, the global limit being reached. At no
/// time that the test samples do more runs hold a slot than a limit allows,
/// a run in `human_review` holding none, and no run has two live stage
/// executions. The stage executions of different runs go on beside each
/// other, and every issue reaches `human_review`, the later issues claimed
/// as the earlier ones release their slots there.
fn several_runs_go_on_beside_each_other_under_the_slot_limits() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-slots", &[APPEND_LINE])
            .with_repository(SECOND, &format!("{setup}[limits]\nslots = 1\n"))
            .with_repository(THIRD, &setup);
        // A session that lasts, so that the sessions of runs meet.
        world.script(&[
            echo(),
            "!pause 300".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let mut issues = Vec::new();
        for (repository, count) in [(SECOND, 2), (SCRATCH, 3), (THIRD, 2)] {
            for n in 0..count {
                let title = format!("Issue {n} of {repository}");
                issues.push((repository, world.approved_in(repository, &title)));
            }
        }
        let config = repositories(&world, &[SECOND, THIRD], "global = 4\nper_repository = 2\n");
        let sampled = std::sync::Mutex::new(Sampled::default());

        let (ended, lines) = world
            .daemon(&config, |lines| {
                // The writes of runs beside each other move the timer on
                // by the spacing of GH-13, and the App's token with it.
                world.sync_clocks();
                sampled.lock().unwrap().sample(&world);
                lines
                    .iter()
                    .filter(|line| line.contains("The run stands at the stage `human_review`"))
                    .count()
                    >= issues.len()
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        // The first dispatch, before any run released its slot.
        let first = lines
            .iter()
            .position(|line| line.contains("The run stands at the stage `human_review`"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let claimed = |(repository, number): &(&str, u64)| {
            lines[..first]
                .iter()
                .any(|line| line.contains(&format!("{repository}#{number} is claimed as run ")))
        };
        let at_first: Vec<bool> = issues.iter().map(claimed).collect();
        assert_eq!(
            at_first,
            [true, false, true, true, false, true, false],
            "{issues:?}\n{lines:#?}"
        );
        let sampled = sampled.into_inner().unwrap();
        let id = |repository: &str| i64::try_from(world.fake.repository_id(repository)).unwrap();
        // Each limit is held to and reached: the global one, the
        // operator's in a repository, the policy's in [`SECOND`].
        assert_eq!(sampled.holding, 4, "{sampled:?}");
        assert_eq!(
            sampled.in_repository.get(&id(SCRATCH)),
            Some(&2),
            "{sampled:?}"
        );
        assert_eq!(
            sampled.in_repository.get(&id(SECOND)),
            Some(&1),
            "{sampled:?}"
        );
        assert!(
            sampled
                .in_repository
                .get(&id(THIRD))
                .is_some_and(|most| *most <= 2),
            "{sampled:?}"
        );
        // ORCH-2, INV-6: stage executions of different runs at once, and
        // never two of one run.
        assert!(sampled.live >= 2, "{sampled:?}");
        assert_eq!(sampled.live_in_run, 1, "{sampled:?}");
        // Every issue reaches `human_review`, and holds no slot there.
        let store = world.store();
        let runs = store.active_runs().unwrap();
        assert_eq!(runs.len(), issues.len(), "{runs:#?}");
        assert!(
            runs.iter()
                .all(|row| row.stage == Stage::HumanReview && !row.stage.holds_slot()),
            "{runs:#?}"
        );
        for (repository, number) in &issues {
            let labels = world.fake.issue_labels(repository, *number);
            assert!(labels.iter().any(|label| label == IN_REVIEW), "{labels:?}");
        }
        // 7.3, 8.3: by the log, no more than 4 runs held a slot at once,
        // each from its claim until it stood at `human_review`.
        let mut held = 0_usize;
        let mut most = 0;
        for line in &lines {
            if line.contains(" is claimed as run ") {
                held += 1;
            }
            held -= line
                .matches("The run stands at the stage `human_review`")
                .count();
            most = most.max(held);
        }
        assert_eq!(most, 4, "{lines:#?}");
    });
}

/// The stage executions of the store of a running daemon, each by its state
/// and its outcome, read from its file as [`events`] reads it.
fn activities_now(world: &World) -> Vec<(String, Option<String>)> {
    let Ok(db) = rusqlite::Connection::open_with_flags(
        world.data_dir().join(factory_store::STORE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return Vec::new();
    };
    let Ok(mut statement) = db.prepare("SELECT state, outcome FROM activities") else {
        return Vec::new();
    };
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// 8.3, 8.4, CFG-1: a daemon that starts on runs that hold a slot reads the
/// policy of each repository before it claims in it. With one run of the
/// scratch repository and one of [`SECOND`], whose policy lowers its limit
/// to 1, the first dispatch claims the next issue of the scratch repository,
/// whose limit is the operator's 2, and not the next of [`SECOND`], which is
/// claimed once the run there has released its slot.
fn the_policy_of_a_repository_is_read_before_its_first_claim() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-policy", &[APPEND_LINE])
            .with_repository(SECOND, &format!("{setup}[limits]\nslots = 1\n"));
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = repositories(&world, &[SECOND], "per_repository = 2\n");
        // `sf run` with nothing to run a session with completes a claim in
        // each repository, and the daemon then finds both holding a slot.
        let mut ids = Rising(RUN.0 + 100);
        for repository in [SCRATCH, SECOND] {
            let number = world.approved_in(repository, "Claimed by `sf run`");
            let target = Target::parse(&format!("{repository}#{number}")).unwrap();
            let report = run::run(
                &config,
                &target,
                Inputs {
                    api: world.fake.url(),
                    timer: world.timer.clone(),
                    triple: Some(HOST),
                    clock: &FixedClock,
                    ids: &mut ids,
                    sessions: None,
                    shutdown: CancellationToken::new(),
                },
            )
            .await;
            assert!(
                matches!(report.outcome, Outcome::Claimed { .. }),
                "{}",
                report.text()
            );
        }
        let scratch = world.approved_in(SCRATCH, "Next of the scratch repository");
        let second = world.approved_in(SECOND, "Next of the second");

        let (ended, lines) = world
            .daemon(&config, |lines| {
                world.sync_clocks();
                lines
                    .iter()
                    .filter(|line| line.contains("The run stands at the stage `human_review`"))
                    .count()
                    >= 4
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let first = lines
            .iter()
            .position(|line| line.contains("The run stands at the stage `human_review`"))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let claimed = |repository: &str, number: u64| {
            lines.iter().position(|line| {
                line.contains(&format!("{repository}#{number} is claimed as run "))
            })
        };
        assert!(
            claimed(SCRATCH, scratch).is_some_and(|at| at < first),
            "{lines:#?}"
        );
        let rested = lines
            .iter()
            .position(|line| {
                line.contains(&format!("{SECOND}#1 "))
                    && line.contains("The run stands at the stage `human_review`")
            })
            .unwrap_or_else(|| panic!("{lines:#?}"));
        assert!(
            claimed(SECOND, second).is_some_and(|at| at > rested),
            "{lines:#?}"
        );
    });
}

/// What one world of [`sf_status_reads_a_run_at_its_stage_and_asks_nothing_of_the_run`]
/// came to.
struct Answered {
    /// The state that `sf status --json` gave while the run stood at
    /// `implement`, and `sf status` as text, where a client asked.
    asked: Option<(Value, String)>,
    writes: Vec<String>,
    row: (Stage, factory_core::engine::RunStatus),
    kinds: Vec<String>,
    lines: Vec<String>,
}

/// One issue of `world` driven by `sf daemon` with the fake agent as far as
/// `human_review`, from a data directory where a killed daemon left its
/// socket (8.4). Where `ask` holds, a client asks the control API beside it
/// (CLI-2): `sf status`, as text and as data, until the run stands at
/// `implement`, the run itself, the first lines of its stream of events,
/// and a refresh.
async fn answered(world: &World, ask: bool) -> Answered {
    world.script(&[
        echo(),
        "!pause 500".to_owned(),
        result(&implemented("success", &[])),
    ]);
    let number = world.approved_in(SCRATCH, "Asked about");
    let mut config = world.config(GREEN);
    config.sandbox.level = SandboxLevel::None;
    let data = world.data_dir();
    std::fs::create_dir_all(&data).unwrap();
    drop(std::os::unix::net::UnixListener::bind(control::socket(&data)).unwrap());
    let client = async {
        if !ask {
            return None;
        }
        loop {
            if let Ok(json) = status::status(&data, true).await {
                let state: Value = serde_json::from_str(&json).unwrap();
                if state["runs"][0]["stage"] == "implement" {
                    let text = status::text(&state);
                    assert_eq!(status::status(&data, false).await.unwrap(), text);
                    return Some((state, text));
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let client = async {
        let asked = client.await;
        if let Some((state, _)) = &asked {
            let socket = control::socket(&data);
            let run = state["runs"][0]["run"].as_str().unwrap();
            let (code, body) = control::fetch(&socket, Method::GET, &format!("/v1/runs/{run}"))
                .await
                .unwrap();
            assert_eq!(code, 200);
            let found: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(found, state["runs"][0]);
            let mut kinds = Vec::new();
            let mut line = |line: &str| {
                let line: Value = serde_json::from_str(line).unwrap();
                kinds.push(line["kind"].as_str().unwrap().to_owned());
                kinds.len() < 2
            };
            let path = format!("/v1/runs/{run}/events");
            let code = control::follow(&socket, &path, &mut line).await.unwrap();
            assert_eq!((code, kinds.len()), (200, 2));
            let (code, _) = control::fetch(&socket, Method::POST, control::REFRESH)
                .await
                .unwrap();
            assert_eq!(code, 202);
        }
        asked
    };

    let (ended, lines, asked) = world
        .daemon_beside(
            &config,
            (world.timer.clone(), &FixedClock, RUN),
            |lines| {
                world.sync_clocks();
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            },
            async |_| client.await,
        )
        .await;

    assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("sf daemon: the control API listens on the socket ")),
        "{lines:#?}"
    );
    // CLI-2: the daemon that shut down removed its socket.
    assert!(!control::socket(&data).exists());
    let row = run_row(world);
    assert_eq!(row.issue.number, number);
    Answered {
        asked,
        writes: writes(world),
        row: (row.stage, row.status),
        kinds: events(world).into_iter().map(|(kind, _)| kind).collect(),
        lines,
    }
}

/// The row "End to end" of 19.4 from the daemon, CLI-2, DEP-1, 8.4: a
/// daemon that starts where a killed daemon left its socket listens on it
/// again, and `sf status` reads from it the run that stands at `implement`,
/// with its repository, its issue and its stage, and the enforcement mode
/// of the repository, as text and as data. A daemon that no client asks
/// brings the same run to `human_review` in the same way: the same writes
/// to GitHub, the same journal and the same row.
fn sf_status_reads_a_run_at_its_stage_and_asks_nothing_of_the_run() {
    within(async {
        let asked = answered(&World::new("status-asked", &[APPEND_LINE]), true).await;
        let unasked = answered(&World::new("status-unasked", &[APPEND_LINE]), false).await;

        let (state, text) = asked.asked.as_ref().unwrap();
        let run = &state["runs"][0];
        assert_eq!(state["runs"].as_array().unwrap().len(), 1, "{state}");
        assert_eq!(run["repository"], SCRATCH);
        assert_eq!(run["issue"], 1);
        assert_eq!(run["run"], factory_daemon::run::run_id_text(RUN));
        let mode = run["enforcement_mode"].as_str().unwrap();
        assert_eq!(
            state["repositories"],
            json!([{ "repository": SCRATCH, "enforcement_mode": mode }])
        );
        assert!(
            text.contains(&format!("  {SCRATCH}#1  stage implement  run "))
                && text.contains(&format!(
                    "  {SCRATCH}  {}\n",
                    factory_core::enforcement::Mode::from_key(mode).unwrap()
                )),
            "{text}"
        );
        assert_eq!(
            asked.row,
            (Stage::HumanReview, factory_core::engine::RunStatus::Active)
        );
        assert_eq!(asked.row, unasked.row);
        assert_eq!(asked.writes, unasked.writes);
        assert_eq!(
            asked.kinds, unasked.kinds,
            "{:#?}\n{:#?}",
            asked.lines, unasked.lines
        );
        assert!(unasked.asked.is_none());
    });
}

/// The stage executions of the store of a running daemon, each by its kind,
/// its state and its outcome, read from its file as [`activities_now`]
/// reads them.
fn executions_now(world: &World) -> Vec<(String, String, Option<String>)> {
    let Ok(db) = rusqlite::Connection::open_with_flags(
        world.data_dir().join(factory_store::STORE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return Vec::new();
    };
    let Ok(mut statement) = db.prepare("SELECT kind, state, outcome FROM activities") else {
        return Vec::new();
    };
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Waits until `holds` holds of the log `lines` of a daemon that runs in
/// `world`, whose clocks it keeps together.
async fn until(
    world: &World,
    lines: &std::sync::Mutex<Vec<String>>,
    holds: impl Fn(&[String]) -> bool,
) {
    loop {
        world.sync_clocks();
        if holds(&lines.lock().unwrap()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Waits until a stage execution of `implement` is live in `world`.
async fn until_live(world: &World) {
    while !executions_now(world)
        .iter()
        .any(|(kind, state, _)| kind == "implement" && state == "live")
    {
        world.sync_clocks();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The object `dispatch` that `sf status --json` gives from the daemon of
/// `world`, once one answers (13.7, CLI-2).
async fn dispatch_now(world: &World) -> Value {
    loop {
        if let Ok(json) = status::status(&world.data_dir(), true).await {
            let state: Value = serde_json::from_str(&json).unwrap();
            return state["dispatch"].clone();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Waits until three more ticks of the daemon of `world` have opened, each
/// with a listing of the issues (GH-18).
async fn three_ticks(world: &World) {
    let opened = listings(world);
    while listings(world) < opened + 3 {
        world.sync_clocks();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// What `sf cancel` or `sf retry` of [`RUN`] answers from the daemon of
/// `world` (CLI-4).
async fn asked(world: &World, ask: Ask) -> Value {
    let json = status::ask(&world.data_dir(), ask, &run::run_id_text(RUN), true)
        .await
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

/// The kinds of the journal of [`RUN`] that `kinds` names, in its order.
fn journalled(world: &World, kinds: &[&str]) -> Vec<(String, Value)> {
    events(world)
        .into_iter()
        .filter(|(kind, _)| kinds.contains(&kind.as_str()))
        .collect()
}

/// The row "End to end" of 19.4 from the daemon, CLI-4, 7.7, 13.8:
/// `sf cancel` while the session of `implement` runs. The session is
/// interrupted through the stop sequence, and the run is cancelled as one
/// whose issue a human labelled `state:triage`: the issue stays open and
/// carries `state:triage` alone, the run's state label taken, the status
/// comment shows `cancelled`, and the work branch stays (18.2). The first
/// read after the label fails: the run starts no stage meanwhile, and the
/// next tick's read cancels it. The journal holds the request and the
/// cancel.
fn sf_cancel_during_a_stage_leaves_github_as_state_triage_does() {
    within(async {
        let world = World::new("daemon-cancel", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[
            echo(),
            "!pause 60000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let number = world.approved_with("Cancelled", BODY);
        let cancelled = format!(
            "{SCRATCH}#{number} is cancelled at the stage `implement`: the issue carries \
             `state:triage`"
        );

        let (ended, lines, answer) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| lines.iter().any(|line| line.contains(&cancelled)),
                async |_| {
                    until_live(&world).await;
                    // The read of ORCH-9 is the first query after the cut.
                    world.fake.refuse_once(
                        "POST",
                        "/graphql",
                        &Refusal::new(403, &[], "Forbidden"),
                    );
                    asked(&world, Ask::Cancel).await
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(answer["cancel"], "requested", "{answer}");
        assert_eq!(answer["run"]["stage"], "implement");
        let failed = position(
            &lines,
            "keeps the stage `implement`, and nothing is written",
        );
        assert!(failed < position(&lines, &cancelled), "{lines:#?}");
        assert_eq!(
            holding(
                &lines,
                "`sf cancel` interrupted it at the stage `implement`"
            )
            .len(),
            1,
            "{lines:#?}"
        );
        assert_eq!(
            executions_now(&world),
            [(
                "implement".to_owned(),
                "ended".to_owned(),
                Some("interrupted".to_owned())
            )]
        );
        let row = run_row(&world);
        assert_eq!(row.status, factory_core::engine::RunStatus::Cancelled);
        assert_eq!(row.stage, Stage::Implement);
        // 7.7: as the row of `state:triage` leaves it.
        assert_eq!(world.fake.issue_open(SCRATCH, number), Some(true));
        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:triage"]);
        assert_eq!(status_comment(&world, number).1.stage, "cancelled");
        assert!(world.fake.pull_requests(SCRATCH).is_empty());
        assert!(world.fake.branch(SCRATCH, &work_branch(number)).is_some());
        // 13.8: the request and the cancel, with the run.
        let journal = journalled(&world, &["cancel_requested", "cancel"]);
        let kinds: Vec<&str> = journal.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(kinds, ["cancel_requested", "cancel"]);
        assert_eq!(journal[0].1["command"], "sf cancel");
        assert_eq!(journal[0].1["stage"], "implement");
        assert_eq!(journal[0].1["label_added"], true);
        assert_eq!(journal[1].1["cause"], "triage_applied");
    });
}

/// The row "End to end" of 19.4 from the daemon, CLI-4, 7.7: `sf cancel`
/// of a run that waits in `human_review`, whose drive is over. The pull
/// request is closed without a merge, the issue stays open with
/// `state:triage` in the place of `state:in-review`, the status comment
/// shows `cancelled`, and the branch stays (18.2).
fn sf_cancel_in_human_review_closes_the_pull_request_and_keeps_the_issue_open() {
    within(async {
        let world = World::new("daemon-cancel-review", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved_with("Reviewed, then cancelled", BODY);
        let cancelled = format!(
            "{SCRATCH}#{number} is cancelled at the stage `human_review`: the issue carries \
             `state:triage`"
        );

        let (ended, lines, labels) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| lines.iter().any(|line| line.contains(&cancelled)),
                async |lines| {
                    until(&world, lines, |lines| rested_in(lines, SCRATCH, number)).await;
                    let labels = world.fake.issue_labels(SCRATCH, number);
                    let answer = asked(&world, Ask::Cancel).await;
                    assert_eq!(answer["run"]["stage"], "human_review", "{answer}");
                    labels
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(labels, ["state:in-review"], "{lines:#?}");
        let row = run_row(&world);
        assert_eq!(row.status, factory_core::engine::RunStatus::Cancelled);
        let pulls = world.fake.pull_requests(SCRATCH);
        assert_eq!(pulls.len(), 1);
        assert_eq!(
            pulls[0].state,
            factory_testkit::fake_github::PullState::Closed
        );
        assert_eq!(Some(pulls[0].number), row.pull_request);
        assert_eq!(world.fake.issue_open(SCRATCH, number), Some(true));
        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:triage"]);
        assert_eq!(status_comment(&world, number).1.stage, "cancelled");
        assert!(world.fake.branch(SCRATCH, &work_branch(number)).is_some());
        let journal = journalled(&world, &["cancel_requested", "cancel"]);
        assert_eq!(journal.len(), 2, "{journal:?}");
        assert_eq!(journal[0].1["stage"], "human_review");
    });
}

/// The row "End to end" of 19.4 from the daemon, CLI-4, 8.6, 13.8: a run
/// that ORCH-10 returned to `implement` stays there, holding its slot, until
/// `sf retry`. Its counts of restarts and of abandoned stage executions,
/// which the store holds at 1 and 2, are then cleared, as the journal says,
/// and no other counter moves: its verify round and its `size_strikes`
/// stay. The stage runs
/// once more as a new stage execution, with a fresh session, and the run
/// goes on to `human_review`. The journal holds the retry with what it
/// cleared.
fn sf_retry_starts_the_stage_again_with_its_stall_and_poison_counters_cleared() {
    within(async {
        let world = World::new("daemon-retry", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[echo(), result(&implemented("failed", &[]))]);
        let number = world.approved_with("Retried", BODY);
        let parked = format!(
            "{SCRATCH}#{number} stays at the stage `implement`, where ORCH-10 or ORCH-11 left it"
        );

        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| lines.iter().any(|line| line.contains(&parked)),
                async |_| {},
            )
            .await;
        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown, "{lines:#?}");
        // The counters that a restart and Poison count (8.6), and two that
        // the retry leaves.
        {
            let store = world.store();
            let mut row = store.run(RUN).unwrap().unwrap();
            assert_eq!(row.engine.rest, Some(factory_core::engine::Rest::Returned));
            row.engine.restarts = 1;
            row.engine.abandoned = 2;
            row.rounds.verify = 2;
            row.size_strikes = 1;
            store
                .commit(
                    factory_store::Transition::event(factory_store::NewEvent {
                        run: RUN,
                        at: Timestamp(1),
                        kind: "test".to_owned(),
                        detail: "{}".to_owned(),
                    })
                    .with_run(factory_store::RunWrite::Update(row)),
                )
                .unwrap();
        }

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let (ended, lines, answer) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RunId(RUN.0 + 10)),
                |lines| rested_in(lines, SCRATCH, number),
                async |lines| {
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&parked))
                    })
                    .await;
                    three_ticks(&world).await;
                    // Parked: no stage started.
                    assert_eq!(
                        executions_now(&world)
                            .iter()
                            .filter(|(kind, _, _)| kind == "implement")
                            .count(),
                        1
                    );
                    asked(&world, Ask::Retry).await
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(answer["retry"], "requested", "{answer}");
        let retried = position(&lines, "`sf retry` starts the stage `implement` again");
        assert!(
            retried < rests_at(&lines, SCRATCH, number).unwrap(),
            "{lines:#?}"
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        // Each advance of the foreground engine counts no restart and no
        // abandoned execution (ORCH-8), so the journal holds what the retry
        // cleared; the unit tests of the module `asked` hold the row.
        assert_eq!(row.rounds.verify, 2);
        assert_eq!(row.size_strikes, 1);
        let sessions: Vec<_> = world
            .store()
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .collect();
        assert_eq!(sessions.len(), 2, "{sessions:?}");
        let retry = event(&world, "retry");
        assert_eq!(
            retry,
            json!({
                "command": "sf retry",
                "stage": "implement",
                "rest": "returned",
                "restarts": 1,
                "abandoned": 2,
                "deadline": null,
            })
        );
    });
}

/// The row "End to end" of 19.4 from the daemon, 13.7, CLI-2, AG-12: the
/// kill switch `sf pause`. Sent while the session of `implement` runs, it
/// interrupts it through the stop sequence, the run keeps its stage with
/// no round counted, and the stop is recorded. A daemon that starts again
/// finds it: it starts no stage of the run that waits for one and claims no
/// issue approved meanwhile, tick after tick, while `sf status` shows the
/// pause since the time that it began. After `sf resume` the stage starts
/// again with a fresh session, and both runs reach `human_review`.
fn sf_pause_stops_the_dispatch_across_a_restart_until_sf_resume() {
    within(async {
        let world = World::new("daemon-pause", &[APPEND_LINE]).with_pids_per_run();
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[
            echo(),
            "!pause 60000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let first = world.approved_with("Paused", BODY);
        let interrupted =
            format!("{SCRATCH}#{first}: `sf pause` interrupted it at the stage `implement`");

        let (ended, lines, paused) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |_| true,
                async |lines| {
                    until_live(&world).await;
                    let answer = status::turn(&world.data_dir(), Turn::Pause, true)
                        .await
                        .unwrap();
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&interrupted))
                    })
                    .await;
                    // No drive is under way once the session is stopped.
                    while dispatch_now(&world).await["drives"] != 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    serde_json::from_str::<Value>(&answer).unwrap()["dispatch"].clone()
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(paused["state"], "paused", "{paused}");
        let since = paused["since"].as_u64().unwrap();
        assert_eq!(holding(&lines, &interrupted).len(), 1, "{lines:#?}");
        assert_eq!(
            holding(&lines, "dispatch is paused since").len(),
            2,
            "recorded, and then holding the dispatch: {lines:#?}"
        );
        assert_eq!(
            executions_now(&world),
            [(
                "implement".to_owned(),
                "ended".to_owned(),
                Some("interrupted".to_owned())
            )]
        );
        {
            let store = world.store();
            assert_eq!(
                store.dispatch().unwrap(),
                Some(factory_store::DispatchStop {
                    stopped: factory_store::Stopped::Paused,
                    since: Timestamp(since),
                })
            );
            let row = store.run(RUN).unwrap().unwrap();
            assert_eq!(row.stage, Stage::Implement);
            assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        }

        // A restart during the pause, whose sessions would complete.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let later = world.approved_with("Approved during the pause", BODY);
        let (ended, lines, shown) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RunId(RUN.0 + 10)),
                |lines| {
                    [first, later]
                        .iter()
                        .all(|issue| rested_in(lines, SCRATCH, *issue))
                },
                async |lines| {
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| {
                            line.contains("dispatch is paused since")
                                && line.contains("so no issue is claimed")
                        })
                    })
                    .await;
                    three_ticks(&world).await;
                    // 13.7: no stage started, and nothing claimed.
                    assert_eq!(executions_now(&world).len(), 1);
                    assert!(!written_to(&world.fake, later));
                    assert_eq!(world.fake.issue_labels(SCRATCH, later), ["state:ready"]);
                    let json = status::status(&world.data_dir(), true).await.unwrap();
                    let state: Value = serde_json::from_str(&json).unwrap();
                    let text = status::status(&world.data_dir(), false).await.unwrap();
                    let resumed = status::turn(&world.data_dir(), Turn::Resume, false)
                        .await
                        .unwrap();
                    (state["dispatch"].clone(), text, resumed)
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (dispatch, text, resumed) = shown;
        assert_eq!(
            dispatch,
            json!({ "state": "paused", "since": since, "drives": 0 })
        );
        let at = factory_github::app::iso(run::system_time_of(Timestamp(since)));
        assert!(
            text.starts_with(&format!(
                "Dispatch: paused since {at}, until `sf resume`; no stage execution is under \
                 way (13.7)\n"
            )),
            "{text}"
        );
        assert_eq!(resumed, "Dispatch: dispatching\n");
        let found = position(&lines, "as the store records it");
        assert!(lines[found].contains(&format!("dispatch is paused since {at}")));
        let resumes = position(
            &lines,
            "sf daemon: dispatch resumes, and the store records it",
        );
        for number in [first, later] {
            assert!(
                resumes < rests_at(&lines, SCRATCH, number).unwrap(),
                "{lines:#?}"
            );
        }
        // No round and no failure counted: the stage started again with a
        // fresh session, after the one that the pause interrupted.
        let store = world.store();
        assert_eq!(store.dispatch().unwrap(), None);
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        let sessions: Vec<_> = store
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .collect();
        assert_eq!(sessions.len(), 2, "{sessions:?}");
    });
}

/// The row "End to end" of 19.4 from the daemon, 13.7, CLI-2, 18.1: the
/// kill switch `sf drain`. Sent while the session of `implement` runs, it
/// lets the session complete and its result be committed, and the drive
/// stops at that checkpoint: the run stands at `capture`, which does not
/// start, tick after tick. The caller can tell that the drain is complete:
/// `sf status` shows no drive under way and no activity is live. After
/// `sf resume` the run goes on from `capture` to `human_review`, with the
/// one session that it had.
fn sf_drain_lets_the_stage_under_way_reach_its_checkpoint_until_sf_resume() {
    within(async {
        let world = World::new("daemon-drain", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[
            echo(),
            "!pause 1000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let first = world.approved_with("Drained", BODY);
        let checkpoint = format!(
            "{SCRATCH}#{first}: the drain stopped it at its checkpoint, at the start of the \
             stage `capture`"
        );

        let (ended, lines, seen) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| rested_in(lines, SCRATCH, first),
                async |lines| {
                    until_live(&world).await;
                    let drained = status::turn(&world.data_dir(), Turn::Drain, true)
                        .await
                        .unwrap();
                    let drained =
                        serde_json::from_str::<Value>(&drained).unwrap()["dispatch"].clone();
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&checkpoint))
                    })
                    .await;
                    // 13.7, 18.1: the drain is complete once no drive is
                    // under way, and then no activity is live.
                    let mut complete = dispatch_now(&world).await;
                    while complete["drives"] != 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        complete = dispatch_now(&world).await;
                    }
                    let text = status::status(&world.data_dir(), false).await.unwrap();
                    three_ticks(&world).await;
                    let executions = executions_now(&world);
                    let row = row_state(&world);
                    status::turn(&world.data_dir(), Turn::Resume, true)
                        .await
                        .unwrap();
                    (drained, complete, text, executions, row)
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (drained, complete, text, executions, row) = seen;
        assert_eq!(drained["state"], "draining", "{drained}");
        assert_eq!(drained["drives"], 1, "{drained}");
        assert_eq!(
            complete,
            json!({ "state": "draining", "since": drained["since"], "drives": 0 })
        );
        assert!(
            text.contains("; the drain is complete: no stage execution is under way (13.7)\n"),
            "{text}"
        );
        // The session reached its checkpoint, and no next stage started.
        assert_eq!(
            executions,
            [(
                "implement".to_owned(),
                "ended".to_owned(),
                Some("succeeded".to_owned())
            )]
        );
        assert_eq!(row, Some(("capture".to_owned(), "active".to_owned())));
        assert_eq!(holding(&lines, &checkpoint).len(), 1, "{lines:#?}");
        let resumes = position(&lines, "sf daemon: dispatch resumes");
        assert!(
            resumes < rests_at(&lines, SCRATCH, first).unwrap(),
            "{lines:#?}"
        );
        let store = world.store();
        assert_eq!(store.dispatch().unwrap(), None);
        let sessions = store
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .count();
        assert_eq!(sessions, 1);
    });
}

/// 13.7, 8.2, ORCH-3: a drain during the wait at `ci`, a checkpoint that
/// holds no activity, ends the wait at once, and the drain is complete: no
/// drive is under way and the run keeps `ci` with the deadline on its row.
/// After `sf resume` the run waits on to that deadline, which is armed
/// once, and the wait ends there with the check still missing.
fn sf_drain_ends_the_ci_wait_and_sf_resume_waits_on_to_its_deadline() {
    within(async {
        let world = World::new("daemon-drain-ci", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let mut config = world.config(REQUIRED);
        config.sandbox.level = SandboxLevel::None;
        let timer = Arc::new(Pausing::new(world.timer.clone()));
        let polled = timer.polled.clone();
        let checkpoint = format!(
            "{SCRATCH}#{number}: the drain stopped it at its checkpoint, at the start of the \
             stage `ci`"
        );

        let (ended, lines, seen) = world
            .daemon_beside(
                &config,
                (timer.clone(), &FixedClock, RUN),
                |lines| lines.iter().any(|line| line.contains("still missing")),
                async |lines| {
                    polled.cancelled().await;
                    status::turn(&world.data_dir(), Turn::Drain, true)
                        .await
                        .unwrap();
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&checkpoint))
                    })
                    .await;
                    let mut complete = dispatch_now(&world).await;
                    while complete["drives"] != 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        complete = dispatch_now(&world).await;
                    }
                    let row = row_state(&world);
                    // Past the deadline, which the resumed wait reads.
                    world.timer.advance(Duration::from_secs(CI_TIMEOUT));
                    world.sync_clocks();
                    timer.resume.cancel();
                    status::turn(&world.data_dir(), Turn::Resume, true)
                        .await
                        .unwrap();
                    (complete, row)
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (complete, row) = seen;
        assert_eq!(complete["state"], "draining", "{complete}");
        assert_eq!(row, Some(("ci".to_owned(), "active".to_owned())));
        assert_eq!(holding(&lines, &checkpoint).len(), 1, "{lines:#?}");
        let resumes = position(&lines, "sf daemon: dispatch resumes");
        assert!(resumes < position(&lines, "still missing"), "{lines:#?}");
        let armed: Vec<_> = events(&world)
            .into_iter()
            .filter(|(kind, _)| kind == "deadline_armed")
            .collect();
        assert_eq!(armed.len(), 1, "{armed:?}");
        assert_eq!(event(&world, "checks_concluded")["conclusion"], "missing");
    });
}

/// 19.3, AG-12: a shutdown while the sessions of two runs are live drops
/// neither drive: each session is stopped by the stop sequence and its
/// stage execution recorded as interrupted, and none is left live.
fn a_shutdown_stops_the_live_session_of_every_run() {
    within(async {
        let world = World::new("daemon-down", &[APPEND_LINE])
            .with_repository(SECOND, &policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT)));
        world.script(&[echo(), "!pause 60000".to_owned()]);
        world.approved_in(SCRATCH, "Interrupted");
        world.approved_in(SECOND, "Interrupted too");
        let config = repositories(&world, &[SECOND], "global = 2\n");

        let (ended, lines) = world
            .daemon(&config, |_| {
                activities_now(&world)
                    .iter()
                    .filter(|(state, _)| state == "live")
                    .count()
                    >= 2
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let activities = activities_now(&world);
        assert_eq!(
            activities,
            [
                ("ended".to_owned(), Some("interrupted".to_owned())),
                ("ended".to_owned(), Some("interrupted".to_owned())),
            ],
            "{lines:#?}"
        );
        // A shutdown, and not the plan-limit pause (8.3), interrupted them.
        assert_eq!(
            holding(&lines, "interrupted by SIGINT or SIGTERM").len(),
            2,
            "{lines:#?}"
        );
        assert!(
            holding(&lines, "the pause for the limit of the plan").is_empty(),
            "{lines:#?}"
        );
    });
}

/// ORCH-5, 19.3: a panic in the step of one run, here as its session
/// starts, ends that run's drive alone. It is logged, the daemon drives the
/// run no more and leaves it at its stage, and the other run goes on to
/// `human_review`; the daemon shuts down as it does otherwise.
fn a_panic_in_the_step_of_one_run_leaves_every_other_run_going() {
    within(async {
        let mut world = World::new("daemon-panic", &[APPEND_LINE])
            .with_repository(SECOND, &policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT)));
        world.panics_on = Some("Panics as it starts");
        world.script(&[
            echo(),
            "!pause 200".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let panics = world.approved_in(SCRATCH, "Panics as it starts");
        let goes_on = world.approved_in(SECOND, "Goes on");
        let config = repositories(&world, &[SECOND], "global = 2\n");

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
                    && lines.iter().any(|line| line.contains("panicked"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let panicked = holding(&lines, "panicked");
        assert_eq!(panicked.len(), 1, "{lines:#?}");
        assert!(
            panicked[0].contains(&format!("{SCRATCH}#{panics}"))
                && panicked[0].contains("the made-up panic of a step")
                && panicked[0].contains("Every other run goes on")
                && panicked[0].contains("releases its slot"),
            "{panicked:?}"
        );
        let rested = holding(&lines, "The run stands at the stage `human_review`");
        assert_eq!(rested.len(), 1, "{lines:#?}");
        assert!(
            rested[0].contains(&format!("{SECOND}#{goes_on}")),
            "{rested:?}"
        );
        let store = world.store();
        let mut stages: Vec<(u64, Stage)> = store
            .active_runs()
            .unwrap()
            .iter()
            .map(|row| (row.issue.number, row.stage))
            .collect();
        stages.sort_by_key(|(number, _)| *number);
        let mut expected = vec![(panics, Stage::Implement), (goes_on, Stage::HumanReview)];
        expected.sort_by_key(|(number, _)| *number);
        assert_eq!(stages, expected);
    });
}

/// The row "End to end" of 19.4 from the daemon, 13.7, SEC-1, AG-12: a stop
/// that the operator applies while the session of `implement` runs
/// interrupts it through the stop sequence, and the run keeps its stage
/// with no round counted. No issue of the repository is claimed, tick after
/// tick, and nothing is written to it, while another repository goes on.
/// Once the operator removes the label, the stage starts again with a fresh
/// session and the issue that waited is claimed: both reach `human_review`.
fn a_stop_interrupts_the_session_and_holds_its_repository_until_it_is_lifted() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-stop", &[APPEND_LINE]).with_repository(SECOND, &setup);
        let config = repositories(&world, &[SECOND], "global = 4\nper_repository = 2\n");
        world.script(&[
            echo(),
            "!pause 60000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let first = world.approved_with("Stopped", BODY);
        let interrupted = format!(
            "{SCRATCH}#{first}: the stop of its repository interrupted it at the stage \
             `implement`"
        );
        // The stop, the issue that waits for its end, and the issue of the
        // other repository.
        let numbers = std::sync::Mutex::new(None::<(u64, u64, u64)>);

        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| {
                    numbers.lock().unwrap().is_some_and(|(_, later, other)| {
                        rested_in(lines, SCRATCH, first)
                            && rested_in(lines, SCRATCH, later)
                            && rested_in(lines, SECOND, other)
                    })
                },
                async |lines| {
                    until_live(&world).await;
                    world.until_read().await;
                    world.script(&[echo(), result(&implemented("success", &[]))]);
                    let stop = world.stop_by(&world.operator);
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&interrupted))
                    })
                    .await;
                    let later = world.approved_with("Approved during the stop", BODY);
                    let other = world.approved_in(SECOND, "Of another repository");
                    until(&world, lines, |lines| rested_in(lines, SECOND, other)).await;
                    three_ticks(&world).await;
                    // 13.7: no stage of the repository started, and nothing
                    // was claimed or written there.
                    assert_eq!(
                        row_state(&world),
                        Some(("implement".to_owned(), "active".to_owned()))
                    );
                    assert!(!written_to(&world.fake, later));
                    assert!(!written_to(&world.fake, stop));
                    assert_eq!(world.fake.issue_labels(SCRATCH, later), ["state:ready"]);
                    world.change_as(stop, &world.operator, Change::Unlabel("factory:stop"));
                    *numbers.lock().unwrap() = Some((stop, later, other));
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (stop, later, other) = numbers.into_inner().unwrap().unwrap();
        assert_eq!(holding(&lines, &interrupted).len(), 1, "{lines:#?}");
        let started = format!("the stop of {SCRATCH}#{stop} is in force (13.7)");
        assert_eq!(holding(&lines, &started).len(), 1, "{lines:#?}");
        let passed =
            format!("{SCRATCH}#{later} is passed over: the stop of #{stop} holds its repository");
        assert_eq!(holding(&lines, &passed).len(), 1, "{lines:#?}");
        // The run waits at its stage with its slot, logged once however many
        // ticks pass, and it is read meanwhile: its read writes nothing.
        let waits = format!(
            "{SCRATCH}#{first} waits at the stage `implement` while the stop of #{stop} holds \
             its repository; it holds its slot"
        );
        assert_eq!(holding(&lines, &waits).len(), 1, "{lines:#?}");
        assert!(
            holding(&lines, "has writes to make or to deliver").is_empty(),
            "{lines:#?}"
        );
        let lifted = position(&lines, &format!("no stop holds {SCRATCH} any more (13.7)"));
        assert!(position(&lines, &started) < lifted, "{lines:#?}");
        // The other repository went on during the stop.
        let other_claimed = position(&lines, &format!("{SECOND}#{other} is claimed as run "));
        assert!(
            position(&lines, &started) < other_claimed
                && rests_at(&lines, SECOND, other).unwrap() < lifted,
            "{lines:#?}"
        );
        for number in [first, later] {
            assert!(
                lifted < rests_at(&lines, SCRATCH, number).unwrap(),
                "{lines:#?}"
            );
        }
        // No round and no failure counted: the stage started again with a
        // fresh session, after the one that the stop interrupted.
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        let sessions: Vec<_> = store
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .collect();
        assert_eq!(sessions.len(), 2, "{sessions:?}");
        assert_eq!(world.fake.issue_labels(SCRATCH, stop), Vec::<String>::new());
    });
}

/// 13.7, ORCH-8, 8.4, D-66: a daemon that starts while a stop is in force
/// reads it on its first tick. A run that an earlier `sf run` left at
/// `claim` is not read while the stop holds its repository, since its read
/// would complete the claim: nothing is written to its issue, which is
/// logged once, and the run keeps no other repository waiting, whose issue
/// is claimed and reaches `human_review`. Once the operator removes the
/// label the claim is completed, and the run reaches `human_review`.
fn a_claim_left_incomplete_waits_for_the_end_of_the_stop() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-stop-claim", &[APPEND_LINE]).with_repository(SECOND, &setup);
        let config = repositories(&world, &[SECOND], "global = 4\nper_repository = 2\n");
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let issue = format!("/repos/{SCRATCH}/issues/{number}");
        world.fake.refuse_once(
            "POST",
            &format!("{issue}/labels"),
            &Refusal::new(403, &[], "Resource not accessible by integration"),
        );
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        let report = run::run(
            &config,
            &target,
            Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids: &mut OneId,
                sessions: None,
                shutdown: CancellationToken::new(),
            },
        )
        .await;
        let at_claim = Some(("claim".to_owned(), "active".to_owned()));
        assert_eq!(row_state(&world), at_claim, "{}", report.text());
        let stop = world.stop_by(&world.operator);
        let other = world.approved_in(SECOND, "Of another repository");
        let from = world.fake.requests().len();

        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RunId(RUN.0 + 1)),
                |lines| rested_in(lines, SCRATCH, number) && rested_in(lines, SECOND, other),
                async |lines| {
                    until(&world, lines, |lines| rested_in(lines, SECOND, other)).await;
                    three_ticks(&world).await;
                    assert_eq!(row_state(&world), at_claim);
                    let written = world.fake.requests()[from..].iter().any(|request| {
                        request.method.as_str() != "GET"
                            && (request.path == issue
                                || request.path.starts_with(&format!("{issue}/")))
                    });
                    assert!(!written, "the claim was completed during the stop");
                    world.change_as(stop, &world.operator, Change::Unlabel("factory:stop"));
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let deferred = format!(
            "has writes to make or to deliver, which its read would make, so it is not read \
             while the stop of #{stop} holds its repository (13.7, 8.4)"
        );
        assert_eq!(holding(&lines, &deferred).len(), 1, "{lines:#?}");
        let lifted = position(&lines, &format!("no stop holds {SCRATCH} any more (13.7)"));
        assert!(
            rests_at(&lines, SECOND, other).unwrap() < lifted
                && lifted < rests_at(&lines, SCRATCH, number).unwrap(),
            "{lines:#?}"
        );
    });
}

/// 13.7, 12.3: a stop applied after the last tick, while the run is on its
/// way to `publish`, is found by the check that the drive makes right before
/// the writes. Nothing is pushed and no pull request is opened, and the run
/// keeps `publish`. Once the operator removes the label, the next tick lets
/// it go on to `human_review`. The daemon ticks once an hour, so no tick
/// comes between the label and the publish.
fn a_stop_applied_since_the_last_tick_is_found_before_the_publish() {
    within(async {
        let tag = "daemon-stop-publish";
        let gate = Path::new("/tmp")
            .join(format!("sfi-{}-{tag}", std::process::id()))
            .join("gate");
        let wait = format!("while [ ! -f '{}' ]; do sleep 0.01; done", gate.display());
        let world =
            World::new(tag, &[APPEND_LINE, &wait]).with_interval(Duration::from_secs(3_600));
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let refused = format!(
            "{SCRATCH}#{number}: the stop of its repository interrupted it at the stage `publish`"
        );

        let (ended, lines, seen) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| rested_in(lines, SCRATCH, number),
                async |lines| {
                    let claimed = format!("{SCRATCH}#{number} is claimed as run ");
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&claimed))
                    })
                    .await;
                    // After the one tick, while the setup command waits.
                    let stop = world.stop_by(&world.operator);
                    std::fs::write(&gate, "").unwrap();
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&refused))
                    })
                    .await;
                    let seen = (
                        world.fake.pull_requests(SCRATCH).len(),
                        world.fake.branch(SCRATCH, &work_branch(number)),
                        row_state(&world),
                    );
                    world.change_as(stop, &world.operator, Change::Unlabel("factory:stop"));
                    control::fetch(
                        &control::socket(&world.data_dir()),
                        Method::POST,
                        control::REFRESH,
                    )
                    .await
                    .unwrap();
                    (stop, seen)
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (stop, (pulls, branch, row)) = seen;
        assert_eq!(pulls, 0);
        assert_eq!(branch, Some(world.head.clone()), "nothing was pushed");
        assert_eq!(row, Some(("publish".to_owned(), "active".to_owned())));
        assert_eq!(holding(&lines, &refused).len(), 1, "{lines:#?}");
        let started = position(
            &lines,
            &format!("the stop of {SCRATCH}#{stop} is in force (13.7)"),
        );
        let lifted = position(&lines, &format!("no stop holds {SCRATCH} any more (13.7)"));
        assert!(started < lifted, "{lines:#?}");
        assert!(
            lifted < rests_at(&lines, SCRATCH, number).unwrap(),
            "{lines:#?}"
        );
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        // One session: the stop cut no stage execution.
        let store = world.store();
        let sessions = store
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .count();
        assert_eq!(sessions, 1);
    });
}

/// 13.7, SEC-1: a stop applied by an account without the permission fails
/// the check and stops nothing. It is logged once, nothing is written to its
/// issue, and the run goes on to `human_review`.
fn a_stop_by_an_account_without_the_permission_stops_nothing() {
    within(async {
        let world = World::new("daemon-stop-stranger", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let stranger = Actor::user("octocat", 583_231);
        let stop = world.stop_by(&stranger);
        let number = world.approved();

        let (ended, lines) = world
            .daemon(&config, |lines| rested_in(lines, SCRATCH, number))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let failing = format!(
            "{SCRATCH}#{stop} carries `factory:stop`, which fails the check of SEC-1: its last \
             change is by `octocat`, who is no authorised actor, so it stops nothing"
        );
        assert_eq!(holding(&lines, &failing).len(), 1, "{lines:#?}");
        assert!(
            holding(&lines, "is in force (13.7)").is_empty(),
            "{lines:#?}"
        );
        assert!(!written_to(&world.fake, stop));
        assert_eq!(world.fake.issue_labels(SCRATCH, stop), ["factory:stop"]);
    });
}

/// 13.7, SEC-1, D-65, D-66: the stop ends only by an authorised actor. A
/// close by an account without the permission, and a close through a pull
/// request by the operator, leave it in force, tick after tick, and the
/// issue that waits is not claimed; the label that such an account removes
/// is applied again, once, the only write to the issue of the stop; the
/// operator's own close ends it, and the issue is claimed and reaches
/// `human_review`.
fn a_close_by_another_or_through_a_pull_request_lifts_no_stop() {
    within(async {
        let world = World::new("daemon-stop-close", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let stranger = Actor::user("octocat", 583_231);
        let stop = world.stop_by(&world.operator);
        let number = world.approved();
        let passed =
            format!("{SCRATCH}#{number} is passed over: the stop of #{stop} holds its repository");

        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| rested_in(lines, SCRATCH, number),
                async |lines| {
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&passed))
                    })
                    .await;
                    world.change_as(stop, &stranger, Change::Close);
                    three_ticks(&world).await;
                    world.change_as(stop, &stranger, Change::Unlabel("factory:stop"));
                    three_ticks(&world).await;
                    assert_eq!(world.fake.issue_labels(SCRATCH, stop), ["factory:stop"]);
                    world.change_as(stop, &world.operator, Change::Reopen);
                    world.change_as(
                        stop,
                        &world.operator,
                        Change::CloseThrough(Closer::PullRequest),
                    );
                    three_ticks(&world).await;
                    assert!(!written_to(&world.fake, number));
                    assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);
                    assert_eq!(world.fake.issue_open(SCRATCH, stop), Some(false));
                    world.change_as(stop, &world.operator, Change::Reopen);
                    world.change_as(stop, &world.operator, Change::Close);
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(holding(&lines, &passed).len(), 1, "{lines:#?}");
        let started = format!("the stop of {SCRATCH}#{stop} is in force (13.7)");
        assert_eq!(holding(&lines, &started).len(), 1, "{lines:#?}");
        let lifted = format!("no stop holds {SCRATCH} any more (13.7)");
        assert_eq!(holding(&lines, &lifted).len(), 1, "{lines:#?}");
        assert!(
            position(&lines, &lifted)
                < position(&lines, &format!("{SCRATCH}#{number} is claimed as run ")),
            "{lines:#?}"
        );
        let again = format!(
            "{SCRATCH}#{stop} keeps its stop, whose label someone who is no authorised actor \
             removed, and the label is applied again (13.7, SEC-1)"
        );
        assert_eq!(holding(&lines, &again).len(), 1, "{lines:#?}");
        let issue = format!("/repos/{SCRATCH}/issues/{stop}");
        let writes: Vec<(String, String)> = world
            .fake
            .requests()
            .iter()
            .filter(|request| {
                request.method.as_str() != "GET"
                    && (request.path == issue || request.path.starts_with(&format!("{issue}/")))
            })
            .map(|request| (request.method.to_string(), request.path.clone()))
            .collect();
        assert_eq!(writes, [("POST".to_owned(), format!("{issue}/labels"))]);
    });
}

/// 13.7: a check of the stop that fails holds the repository at once, and
/// its third failure in a row interrupts the session under way through the
/// stop sequence; the run keeps its stage with no round counted. The first
/// check that succeeds ends the hold, and the stage starts again with a
/// fresh session, which reaches `human_review`.
fn a_check_of_the_stop_that_fails_three_times_interrupts_the_session() {
    within(async {
        let world = World::new("daemon-stop-unchecked", &[APPEND_LINE]);
        let config = repositories(&world, &[], "global = 4\n");
        world.script(&[
            echo(),
            "!pause 60000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let number = world.approved();
        let interrupted = format!(
            "{SCRATCH}#{number}: the check of the stop of its repository, which failed 3 times in \
             a row, interrupted it at the stage `implement`"
        );

        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, RUN),
                |lines| rested_in(lines, SCRATCH, number),
                async |lines| {
                    until_live(&world).await;
                    world.until_read().await;
                    world.script(&[echo(), result(&implemented("success", &[]))]);
                    // The next six lists of the issues of the repository:
                    // the stop's of three ticks and the polls between them,
                    // in whichever order the tick under way leaves them, as
                    // the two share their path.
                    for _ in 0..6 {
                        world.fake.refuse_once(
                            "GET",
                            &format!("/repos/{SCRATCH}/issues"),
                            &Refusal::new(403, &[], "Forbidden"),
                        );
                    }
                    until(&world, lines, |lines| {
                        lines.iter().any(|line| line.contains(&interrupted))
                    })
                    .await;
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let failed = |times: u32| {
            holding(
                &lines,
                &format!("the stop of {SCRATCH} cannot be checked, {times} time(s) in a row"),
            )
            .len()
        };
        assert_eq!((failed(1), failed(2), failed(3)), (1, 0, 1), "{lines:#?}");
        assert_eq!(holding(&lines, &interrupted).len(), 1, "{lines:#?}");
        let again = position(
            &lines,
            &format!("the stop of {SCRATCH} is checked again, and none is in force"),
        );
        assert!(position(&lines, &interrupted) < again, "{lines:#?}");
        assert!(
            again < rests_at(&lines, SCRATCH, number).unwrap(),
            "{lines:#?}"
        );
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        let sessions = store
            .activities(RUN)
            .unwrap()
            .into_iter()
            .filter(|activity| activity.kind == Stage::Implement)
            .count();
        assert_eq!(sessions, 2);
    });
}

/// 8.3, 5.3, 8.2, 8.8, the row "End to end" of 19.4: of three issues given
/// `state:ready`, the daemon with one slot in the repository claims them in
/// the dispatch order of 5.3, priority then the oldest first, one at a
/// time. The first in that order
/// carries `factory:hold`: step 1 of the claim refuses it, which leaves no
/// run row and nothing on GitHub, is logged once, and does not keep the next
/// from being claimed. Each of the other two reaches `human_review` with its
/// pull request ready and its review requested, the one that 5.3 orders
/// first before the other is claimed.
fn the_daemon_claims_ready_issues_in_dispatch_order_and_runs_each_to_human_review() {
    within(async {
        let world = World::new("daemon-dispatch", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let older = world.approved_with("Older, without a priority", BODY);
        let held = world.approved_with("Held, of the highest priority", BODY);
        let urgent = world.approved_with("Newer, of a higher priority", BODY);
        for (number, label) in [(held, "priority:p0"), (held, HOLD), (urgent, "priority:p1")] {
            world
                .fake
                .change_issue(SCRATCH, number, Some(&world.operator), Change::Label(label));
        }
        let config = with_one_slot(&world);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .filter(|line| line.contains("The run stands at the stage `human_review`"))
                    .count()
                    >= 2
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let at = |text: &str| {
            lines
                .iter()
                .position(|line| line.contains(text))
                .unwrap_or_else(|| panic!("no line holds {text:?}: {lines:#?}"))
        };
        let claimed = |number: u64| at(&format!("{SCRATCH}#{number} is claimed as run"));
        let ready = |number: u64| {
            at(&format!(
                "{SCRATCH}#{number} is published: the candidate is pushed to `{}`",
                work_branch(number)
            ))
        };
        assert!(claimed(urgent) < ready(urgent), "{lines:#?}");
        assert!(ready(urgent) < claimed(older), "{lines:#?}");
        assert!(claimed(older) < ready(older), "{lines:#?}");
        let rested = holding(&lines, "The run stands at the stage `human_review`");
        assert!(
            rested.iter().all(
                |line| line.contains("The daemon reads the run on every tick")
                    && !line.contains("`sf run` waits")
            ),
            "{rested:#?}"
        );
        // The refusal, once, and nothing of the held issue on GitHub.
        let refused = holding(&lines, &format!("{SCRATCH}#{held} is not claimed"));
        assert_eq!(refused.len(), 1, "{lines:#?}");
        assert!(refused[0].contains("factory:hold"), "{refused:?}");
        assert!(holding(&lines, "SEC-7").is_empty(), "{lines:#?}");
        let mut labels = world.fake.issue_labels(SCRATCH, held);
        labels.sort();
        assert_eq!(labels, [HOLD, "priority:p0", "state:ready"]);
        assert!(world.fake.comments(SCRATCH, held).is_empty());
        assert_eq!(world.fake.branch(SCRATCH, &work_branch(held)), None);
        let store = world.store();
        let runs = store.active_runs().unwrap();
        assert_eq!(runs.len(), 2, "{runs:#?}");
        // The run ids rise in the order of the claims.
        assert_eq!(
            runs.iter()
                .map(|row| (row.issue.number, row.stage))
                .collect::<Vec<_>>(),
            [(urgent, Stage::HumanReview), (older, Stage::HumanReview)]
        );
        let pulls = world.fake.pull_requests(SCRATCH);
        for number in [urgent, older] {
            let branch = work_branch(number);
            let pull = pulls
                .iter()
                .find(|pull| pull.head == branch)
                .unwrap_or_else(|| panic!("no pull request of {branch}: {pulls:#?}"));
            assert!(!pull.draft, "{pull:#?}");
            assert_eq!(pull.requested, ["sapientpants".to_owned()]);
            let labels = world.fake.issue_labels(SCRATCH, number);
            assert!(
                labels.iter().any(|label| label == IN_REVIEW)
                    && !labels.iter().any(|label| label == "state:ready"),
                "{labels:?}"
            );
        }
    });
}

/// GH-18, 8.3: an issue given `state:ready` after the watermark is claimed
/// on a later tick, from the poll that lists it: the resync of the first
/// tick found no candidate, and no other resync came before the claim. The
/// run reaches `human_review`.
fn the_daemon_claims_an_issue_that_the_poll_lists_as_given_state_ready() {
    within(async {
        let world = World::new("daemon-poll", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Approved later", BODY);
        let config = at_level_none(&world);
        let approved = std::sync::atomic::AtomicBool::new(false);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let resynced = lines.iter().any(|line| line.contains("is resynced"));
                if resynced && !approved.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    world.fake.advance(Duration::from_secs(1));
                    world.timer.advance(Duration::from_secs(1));
                    world.fake.change_issue(
                        SCRATCH,
                        number,
                        Some(&world.operator),
                        Change::Label("state:ready"),
                    );
                }
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let claimed = lines
            .iter()
            .position(|line| line.contains(&format!("{SCRATCH}#{number} is claimed as run")))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let resynced: Vec<_> = lines[..claimed]
            .iter()
            .filter(|line| line.contains("is resynced"))
            .collect();
        assert_eq!(resynced.len(), 1, "{lines:#?}");
        assert!(
            resynced[0].contains("1 open issues, of which 0 carry `state:ready`"),
            "{resynced:?}"
        );
        let runs = world.store().active_runs().unwrap();
        assert_eq!(
            runs.iter()
                .map(|row| (row.issue.number, row.stage))
                .collect::<Vec<_>>(),
            [(number, Stage::HumanReview)]
        );
    });
}

/// The time that the test sets, apart from the timer of the daemon, so that
/// a day passes for the capability probe alone (4.3).
struct Moved(std::sync::atomic::AtomicU64);

impl Clock for Moved {
    fn now(&self) -> Timestamp {
        Timestamp(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}

/// 4.3, GH-3a: the daemon makes the capability probe of a repository, with
/// its read of the labels, on the first claim after its start; a later
/// claim on the same day reads the probe that the store holds, and one a
/// day after the last probe makes it again.
fn the_daemon_probes_at_its_start_and_again_once_a_day_has_passed() {
    within(async {
        const DAY: u64 = 24 * 60 * 60 * 1000;
        const START: u64 = 1_764_000_000_000;
        let world = World::new("daemon-probe", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let first = world.approved_with("First", BODY);
        let config = at_level_none(&world);
        let clock = Moved(std::sync::atomic::AtomicU64::new(START));
        let labels = format!("/repos/{SCRATCH}/labels");
        let reads = || {
            world
                .fake
                .requests()
                .iter()
                .filter(|request| request.path.starts_with(&labels))
                .count()
        };
        // The issue that each claim waits for, and the reads of the labels
        // when each was claimed.
        let next = std::sync::Mutex::new(vec![first]);
        let read = std::sync::Mutex::new(Vec::new());

        let (ended, lines) = world
            .daemon_with(&config, (world.timer.clone(), &clock, RUN), |lines| {
                let mut next = next.lock().unwrap();
                let waited = *next.last().unwrap();
                let claimed = format!("{SCRATCH}#{waited} is claimed as run");
                if !lines.iter().any(|line| line.contains(&claimed)) {
                    return false;
                }
                read.lock().unwrap().push(reads());
                match next.len() {
                    1 => next.push(world.approved_with("Second", BODY)),
                    2 => {
                        clock.0.fetch_add(DAY, std::sync::atomic::Ordering::SeqCst);
                        next.push(world.approved_with("Third", BODY));
                    }
                    _ => return true,
                }
                false
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(*read.lock().unwrap(), [1, 1, 2], "{lines:#?}");
        let probe = world
            .store()
            .probe(RepoId(world.fake.repository_id(SCRATCH)))
            .unwrap()
            .unwrap();
        assert_eq!(probe.at, Timestamp(START + DAY));
        assert_eq!(probe.missing, []);
    });
}

/// 4.1, DEP-4, GH-20: between two daily detections, what tells the daemon
/// of a changed ruleset is the detection of its next claim. The second
/// claim, on the day of the first, makes no probe, and its detection
/// records the `updated_at` that moved.
fn a_claim_between_two_probes_records_a_ruleset_that_changed() {
    within(async {
        const START: u64 = 1_764_000_000_000;
        let world = World::new("daemon-mode", &[APPEND_LINE]);
        recommended_rules(&world);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let first = world.approved_with("First", BODY);
        let config = at_level_none(&world);
        let clock = Moved(std::sync::atomic::AtomicU64::new(START));
        let next = std::sync::Mutex::new(vec![first]);
        let moved = std::sync::Mutex::new(String::new());

        let (ended, lines) = world
            .daemon_with(&config, (world.timer.clone(), &clock, RUN), |lines| {
                let mut next = next.lock().unwrap();
                let waited = *next.last().unwrap();
                let claimed = format!("{SCRATCH}#{waited} is claimed as run");
                if !lines.iter().any(|line| line.contains(&claimed)) {
                    return false;
                }
                if next.len() == 2 {
                    return true;
                }
                world.fake.advance(Duration::from_secs(60));
                world.fake.change_ruleset(SCRATCH, 28_133_233);
                *moved.lock().unwrap() = factory_testkit::fake_github::iso(world.fake.now());
                next.push(world.approved_with("Second", BODY));
                false
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let labels = format!("/repos/{SCRATCH}/labels");
        let probes = world
            .fake
            .requests()
            .iter()
            .filter(|request| request.path.starts_with(&labels))
            .count();
        assert_eq!(probes, 1, "{lines:#?}");
        let record = world
            .store()
            .mode(RepoId(world.fake.repository_id(SCRATCH)))
            .unwrap()
            .unwrap();
        assert_eq!(record.mode, Mode::EnforcedUnverified);
        assert_eq!(record.rulesets.len(), 1);
        assert_eq!(record.rulesets[0].updated_at, *moved.lock().unwrap());
    });
}

/// Whether `fake` received a request other than a read that names the
/// issue `number` of the scratch repository.
fn written_to(fake: &FakeGitHub, number: u64) -> bool {
    written_in(fake, SCRATCH, number)
}

/// Whether `fake` received a write to the issue `number` of `repository`,
/// or to anything below it.
fn written_in(fake: &FakeGitHub, repository: &str, number: u64) -> bool {
    let issue = format!("/repos/{repository}/issues/{number}");
    fake.requests().iter().any(|request| {
        request.method.as_str() != "GET"
            && (request.path == issue || request.path.starts_with(&format!("{issue}/")))
    })
}

/// Rule 3 of 5.3, 8.3, the rows "GitHub" and "End to end" of 19.4: of three
/// issues given `state:ready`, the daemon with one slot passes over the two
/// that 5.3 orders first, one with an open native blocker and one whose
/// line of the fallback names it, and claims the third, whose blocker is
/// closed, which reaches `human_review`. Each issue passed over is logged
/// once with what holds it, keeps `state:ready`, and has no run row and
/// nothing written to it.
fn a_blocked_issue_is_passed_over_and_the_next_is_claimed() {
    within(async {
        let world = World::new("daemon-blocked", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let open = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Not done", BODY);
        let closed = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Done", BODY);
        world
            .fake
            .change_issue(SCRATCH, closed, Some(&world.operator), Change::Close);
        let natively = world.approved_with("Blocked natively", BODY);
        world.fake.add_blocker(SCRATCH, natively, SCRATCH, open);
        let by_line = world.approved_with(
            "Blocked by its line",
            &format!("Blocked by: #{open}\n\n{BODY}"),
        );
        let free = world.approved_with("Its blocker is closed", BODY);
        world.fake.add_blocker(SCRATCH, free, SCRATCH, closed);
        for (number, label) in [(natively, "priority:p0"), (by_line, "priority:p1")] {
            world
                .fake
                .change_issue(SCRATCH, number, Some(&world.operator), Change::Label(label));
        }
        let config = with_one_slot(&world);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let claimed = lines
            .iter()
            .position(|line| line.contains(&format!("{SCRATCH}#{free} is claimed as run")))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        for (number, priority) in [(natively, "priority:p0"), (by_line, "priority:p1")] {
            let passed = holding(&lines, &format!("{SCRATCH}#{number} is passed over"));
            assert_eq!(passed.len(), 1, "{lines:#?}");
            assert!(
                passed[0].contains(&format!("blocked by {SCRATCH}#{open}, which is open"))
                    && passed[0].contains("rule 3 of 5.3"),
                "{passed:?}"
            );
            let at = lines.iter().position(|line| line == passed[0]).unwrap();
            assert!(at < claimed, "{lines:#?}");
            let mut labels = world.fake.issue_labels(SCRATCH, number);
            labels.sort();
            assert_eq!(labels, [priority, "state:ready"]);
            assert!(world.fake.comments(SCRATCH, number).is_empty());
            assert_eq!(world.fake.branch(SCRATCH, &work_branch(number)), None);
            assert!(!written_to(&world.fake, number));
        }
        let runs = world.store().active_runs().unwrap();
        assert_eq!(
            runs.iter()
                .map(|row| (row.issue.number, row.stage))
                .collect::<Vec<_>>(),
            [(free, Stage::HumanReview)]
        );
    });
}

/// Rule 3 of 5.3, GH-18, GH-19, P-52: the close of the last blocker of an
/// issue that was passed over leaves its `updated_at` as it was, so the
/// polls that follow do not claim it; the next resync finds it and claims
/// it, with no change made to it, and its run reaches `human_review`.
fn a_blocked_issue_is_claimed_by_the_resync_after_its_blocker_closes() {
    within(async {
        let world = World::new("daemon-unblocked", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let blocker = world
            .fake
            .open_issue(SCRATCH, Some(&world.operator), "Not done yet", BODY);
        let blocked = world.approved_with("Waits for its blocker", BODY);
        world.fake.add_blocker(SCRATCH, blocked, SCRATCH, blocker);
        // What the test wrote is final at the first tick, so that no poll
        // lists the issue again.
        world.fake.advance(Duration::from_secs(2));
        world.timer.advance(Duration::from_secs(2));
        let config = at_level_none(&world);
        let polls = || {
            let path = format!("/repos/{SCRATCH}/issues?state=all&sort=updated&since=");
            world
                .fake
                .requests()
                .iter()
                .filter(|request| request.path.starts_with(&path))
                .count()
        };
        // The polls when the blocker closed, and whether the resync is due.
        let step = std::sync::Mutex::new((None::<usize>, false));

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let mut step = step.lock().unwrap();
                let passed = lines.iter().any(|line| line.contains("is passed over"));
                match *step {
                    (None, _) if passed => {
                        world.fake.advance(Duration::from_secs(1));
                        world.timer.advance(Duration::from_secs(1));
                        world.fake.change_issue(
                            SCRATCH,
                            blocker,
                            Some(&world.operator),
                            Change::Close,
                        );
                        step.0 = Some(polls());
                    }
                    (Some(at), false) if polls() >= at + 3 => {
                        assert!(
                            !lines.iter().any(|line| line.contains("is claimed as run")),
                            "{lines:#?}"
                        );
                        world.fake.advance(factory_daemon::daemon::RESYNC);
                        world.timer.advance(factory_daemon::daemon::RESYNC);
                        step.1 = true;
                    }
                    _ => {}
                }
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(holding(&lines, "is passed over").len(), 1, "{lines:#?}");
        let claimed = lines
            .iter()
            .position(|line| line.contains(&format!("{SCRATCH}#{blocked} is claimed as run")))
            .unwrap_or_else(|| panic!("{lines:#?}"));
        let resynced: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains("is resynced"))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(resynced.len(), 2, "{lines:#?}");
        assert!(resynced[1] < claimed, "{lines:#?}");
        let runs = world.store().active_runs().unwrap();
        assert_eq!(
            runs.iter()
                .map(|row| (row.issue.number, row.stage))
                .collect::<Vec<_>>(),
            [(blocked, Stage::HumanReview)]
        );
    });
}

/// The pull request of the run of the issue `number` of `repository`, by
/// its work branch.
fn pull_of(world: &World, repository: &str, number: u64) -> u64 {
    let branch = work_branch(number);
    world
        .fake
        .pull_requests(repository)
        .iter()
        .find(|pull| pull.head == branch)
        .unwrap_or_else(|| panic!("no pull request of {repository}#{number}"))
        .number
}

/// Approves and merges the pull request of the run of the issue `number`
/// of `repository`, as the operator would.
fn merge_run(world: &World, repository: &str, number: u64) {
    let pull = pull_of(world, repository, number);
    world.fake.change_pull_request(
        repository,
        pull,
        PullChange::Review(&world.operator, "APPROVED"),
    );
    world
        .fake
        .change_pull_request(repository, pull, PullChange::Merge);
}

/// Rule 5 of 5.3, 8.3, CFG-1, the row "End to end" of 19.4: the policy of
/// [`SECOND`] lowers the limit of its review queue to 1, and its three
/// issues are given `state:ready`. The first two are claimed together, and
/// each goes on to `human_review` although the other's run already awaits
/// human review there: a run claimed before goes on. The third is then
/// passed over: it keeps `state:ready`, has nothing written to it, and is
/// logged once for each count of the queue that it reads. An issue of the
/// scratch repository, approved while [`SECOND`] is at its limit, is
/// claimed and reaches `human_review`. The merge of the first pull request
/// leaves the queue at its limit, and the third issue is claimed by itself
/// only after the merge of the second, and reaches `human_review`.
fn a_repository_at_its_review_queue_limit_claims_again_after_a_merge() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-queue", &[APPEND_LINE])
            .with_repository(SECOND, &format!("{setup}[limits]\nreview_queue = 1\n"));
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let first = world.approved_in(SECOND, "First of the second");
        let second = world.approved_in(SECOND, "Second of the second");
        let third = world.approved_in(SECOND, "Third of the second");
        let config = repositories(&world, &[SECOND], "global = 4\nper_repository = 2\n");
        let passed = format!("{SECOND}#{third} is passed over");
        let rested = |lines: &[String], repository: &str, number: u64| {
            lines.iter().any(|line| {
                line.contains(&format!("{repository}#{number} "))
                    && line.contains("The run stands at the stage `human_review`")
            })
        };
        let merged = |lines: &[String], number: u64| {
            lines
                .iter()
                .any(|line| line.contains(&format!("{SECOND}#{number} is merged")))
        };
        // The issue of the scratch repository, once it is approved, and how
        // far the test has come.
        let step = std::sync::Mutex::new((None::<u64>, 0_u8));

        let (ended, lines) = world
            .daemon(&config, |lines| {
                world.sync_clocks();
                let mut step = step.lock().unwrap();
                match step.1 {
                    0 if lines.iter().any(|line| line.contains(&passed)) => {
                        step.0 = Some(world.approved_in(SCRATCH, "Of another repository"));
                        step.1 = 1;
                    }
                    1 if step.0.is_some_and(|other| rested(lines, SCRATCH, other))
                        && rested(lines, SECOND, first)
                        && rested(lines, SECOND, second) =>
                    {
                        merge_run(&world, SECOND, first);
                        step.1 = 2;
                    }
                    2 if merged(lines, first) => {
                        // Rule 5 of 5.3: nothing written, `state:ready` kept.
                        assert!(!written_in(&world.fake, SECOND, third), "{lines:#?}");
                        assert_eq!(world.fake.issue_labels(SECOND, third), ["state:ready"]);
                        assert!(world.fake.comments(SECOND, third).is_empty());
                        merge_run(&world, SECOND, second);
                        step.1 = 3;
                    }
                    _ => {}
                }
                rested(lines, SECOND, third)
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let at = |text: &str| {
            lines
                .iter()
                .position(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text}\n{lines:#?}"))
        };
        let claimed = |repository: &str, number: u64| {
            at(&format!("{repository}#{number} is claimed as run "))
        };
        let other = step.into_inner().unwrap().0.unwrap();
        // The first two together, before either awaited human review.
        let rests = at("The run stands at the stage `human_review`");
        assert!(claimed(SECOND, first) < rests, "{lines:#?}");
        assert!(claimed(SECOND, second) < rests, "{lines:#?}");
        // The other repository is not held up.
        assert!(at(&passed) < claimed(SCRATCH, other), "{lines:#?}");
        // The third, by itself once the queue is below the limit: after the
        // second merge, and not the first.
        let second_merged = at(&format!("{SECOND}#{second} is merged"));
        assert!(at(&format!("{SECOND}#{first} is merged")) < second_merged);
        assert!(second_merged < claimed(SECOND, third), "{lines:#?}");
        let passes = holding(&lines, &passed);
        assert!(
            passes.iter().all(|line| line.contains("rule 5 of 5.3")
                && line.contains("of its review queue is 1")
                && line.contains("keeps `state:ready`")),
            "{passes:#?}"
        );
        let mut distinct = passes.clone();
        distinct.dedup();
        assert_eq!(distinct, passes, "logged once for each count");
        assert!(
            lines
                .iter()
                .rposition(|line| line.contains(&passed))
                .unwrap()
                < second_merged,
            "{lines:#?}"
        );
        let mut runs: Vec<(u64, Stage)> = world
            .store()
            .active_runs()
            .unwrap()
            .iter()
            .map(|row| (row.issue.number, row.stage))
            .collect();
        runs.sort_unstable();
        let mut expected = vec![(other, Stage::HumanReview), (third, Stage::HumanReview)];
        expected.sort_unstable();
        assert_eq!(runs, expected);
    });
}

/// Commits to the default branch of the scratch repository of `world` its
/// files with `policy` as its policy, and without `AGENTS.md` where
/// `agents` is false, as a merge of other work would move it: in the bare
/// repository and in `fake-github`, whose tree of it is that of the work
/// tree. The commit.
fn policy_head(world: &World, policy: &str, agents: bool) -> String {
    let work = world.dir.join("upstream-work");
    std::fs::write(work.join(".factory/policy.toml"), policy).unwrap();
    let agents_md = work.join("AGENTS.md");
    if agents {
        std::fs::write(&agents_md, AGENTS_MD).unwrap();
    } else {
        let _ = std::fs::remove_file(&agents_md);
    }
    let head = advance_main(world, &[]);
    let paths = git(&work, &["ls-files"]);
    let files: Vec<(&str, Vec<u8>)> = paths
        .lines()
        .map(|path| (path, std::fs::read(work.join(path)).unwrap()))
        .collect();
    let entries: Vec<(&str, Entry<'_>)> = files
        .iter()
        .map(|(path, bytes)| (*path, Entry::File(bytes)))
        .collect();
    world.fake.commit_as(SCRATCH, &head, &entries);
    head
}

/// 16.3, 8.3, 8.2, VAL-5c, AG-2b, the row "End to end" of 19.4: while a run
/// of the scratch repository is in a stage and an issue of it waits in
/// `state:ready`, the head of its default branch brings a policy with a path
/// pattern that the matcher cannot read. The repository pauses: the log
/// names it, the commit and the pattern, the issue is not claimed and has
/// nothing written to it, and the run goes on to `human_review` under the
/// policy commit of its claim. An issue of [`SECOND`] is claimed meanwhile
/// and reaches `human_review`. The next head holds a valid policy and no
/// `AGENTS.md`, which pauses the repository again with its own reason. The
/// head after it mends both, the pause ends with no command, and the issue
/// that waited is claimed and reaches `human_review`.
fn an_invalid_policy_at_the_head_pauses_its_repository_until_a_valid_one() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-paused", &[APPEND_LINE]).with_repository(SECOND, &setup);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let first = world.approved();
        let config = repositories(&world, &[SECOND], "global = 4\nper_repository = 2\n");
        let unreadable = format!("{setup}[paths]\ngenerated = [\"**/*.snap\", \"a/\"]\n");
        let rested = |lines: &[String], repository: &str, number: u64| {
            lines.iter().any(|line| {
                line.contains(&format!("{repository}#{number} "))
                    && line.contains("The run stands at the stage `human_review`")
            })
        };
        let paused = |lines: &[String], commit: &str| {
            lines.iter().any(|line| {
                line.contains(&format!("the policy of {SCRATCH} at {commit} is invalid"))
            })
        };
        // The heads, the issue that waits, the issue of the second
        // repository, and how far the test has come.
        let step = std::sync::Mutex::new((Vec::<String>::new(), None::<u64>, None::<u64>, 0_u8));
        // DASH-2: the reason of the pause as the dashboard issue showed it.
        let shown = std::sync::Mutex::new(None::<String>);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                world.sync_clocks();
                let mut step = step.lock().unwrap();
                if let Some(head) = step.0.first()
                    && let Some(body) = dashboard_body(&world)
                    && body.contains(&format!("the policy at {head} is invalid"))
                {
                    shown.lock().unwrap().get_or_insert(body);
                }
                let claimed = format!("{SCRATCH}#{first} is claimed as run");
                match step.3 {
                    0 if lines.iter().any(|line| line.contains(&claimed)) => {
                        step.0.push(policy_head(&world, &unreadable, true));
                        step.1 = Some(world.approved_with("Waits for a valid policy", BODY));
                        step.3 = 1;
                    }
                    1 if paused(lines, &step.0[0]) && rested(lines, SCRATCH, first) => {
                        step.2 = Some(world.approved_in(SECOND, "Of another repository"));
                        step.3 = 2;
                    }
                    2 if step.2.is_some_and(|other| rested(lines, SECOND, other)) => {
                        step.0.push(policy_head(&world, &setup, false));
                        step.3 = 3;
                    }
                    3 if paused(lines, &step.0[1]) => {
                        let waiting = step.1.unwrap();
                        assert!(!written_to(&world.fake, waiting), "{lines:#?}");
                        assert_eq!(world.fake.issue_labels(SCRATCH, waiting), ["state:ready"]);
                        assert!(world.fake.comments(SCRATCH, waiting).is_empty());
                        assert_eq!(world.fake.branch(SCRATCH, &work_branch(waiting)), None);
                        step.0.push(policy_head(&world, &setup, true));
                        step.3 = 4;
                    }
                    _ => {}
                }
                step.1
                    .is_some_and(|waiting| rested(lines, SCRATCH, waiting))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (heads, waiting, other, _) = step.into_inner().unwrap();
        let (waiting, other) = (waiting.unwrap(), other.unwrap());
        let shown = shown
            .into_inner()
            .unwrap()
            .unwrap_or_else(|| panic!("the dashboard never showed the pause"));
        assert!(shown.contains("## Why dispatch pauses"), "{shown}");
        assert!(
            shown.contains("the path pattern `a/` cannot be read"),
            "{shown}"
        );
        let at = |text: &str| {
            lines
                .iter()
                .position(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text}\n{lines:#?}"))
        };
        // Each head is logged once, with the commit and what makes its
        // policy invalid.
        let pause = |commit: &str| {
            let text = format!("the policy of {SCRATCH} at {commit} is invalid");
            let found = holding(&lines, &text);
            assert_eq!(found.len(), 1, "{lines:#?}");
            found[0].clone()
        };
        let unreadable = pause(&heads[0]);
        assert!(
            unreadable.contains("`paths.generated[1]`")
                && unreadable.contains("the path pattern `a/` cannot be read")
                && unreadable.contains("16.3"),
            "{unreadable}"
        );
        let no_agents = pause(&heads[1]);
        assert!(
            no_agents.contains("the tree holds no `AGENTS.md` at its root (AG-2b)"),
            "{no_agents}"
        );
        let valid = at(&format!(
            "the policy of {SCRATCH} at {} is valid, and the dispatch of {SCRATCH} goes on",
            heads[2]
        ));
        assert_eq!(
            holding(&lines, &format!("the policy of {SCRATCH} at")).len(),
            3,
            "{lines:#?}"
        );
        // The run in a stage went on, and the other repository was
        // dispatched, while the scratch repository was paused.
        let first_paused = at(&format!("the policy of {SCRATCH} at {}", heads[0]));
        let first_rested = lines
            .iter()
            .position(|line| {
                line.contains(&format!("{SCRATCH}#{first} "))
                    && line.contains("The run stands at the stage `human_review`")
            })
            .unwrap();
        assert!(first_paused < first_rested, "{lines:#?}");
        let other_claimed = at(&format!("{SECOND}#{other} is claimed as run "));
        assert!(
            first_paused < other_claimed && other_claimed < valid,
            "{lines:#?}"
        );
        // The issue that waited, by itself once the policy is valid.
        assert!(
            valid < at(&format!("{SCRATCH}#{waiting} is claimed as run ")),
            "{lines:#?}"
        );
        // Issue numbers start at 1 in each repository: a run is known by
        // its repository and its number.
        let scratch = world.fake.repository_id(SCRATCH);
        let second = world.fake.repository_id(SECOND);
        let mut runs: Vec<(u64, u64, Stage, String)> = world
            .store()
            .active_runs()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row.issue.repo.0,
                    row.issue.number,
                    row.stage,
                    row.policy_sha.0.clone(),
                )
            })
            .collect();
        runs.sort_unstable();
        let second_head = runs
            .iter()
            .find(|run| run.0 == second && run.1 == other)
            .unwrap()
            .3
            .clone();
        let mut expected = vec![
            (scratch, first, Stage::HumanReview, world.head.clone()),
            (scratch, waiting, Stage::HumanReview, heads[2].clone()),
            (second, other, Stage::HumanReview, second_head),
        ];
        expected.sort_unstable();
        assert_eq!(runs, expected);
    });
}

/// A base-context workflow (VAL-6a), which passes the audit where the
/// operator configuration acknowledges its blob.
const TRIAGE: &str = "on: issues\npermissions:\n  issues: write\njobs:\n  label:\n    \
    runs-on: ubuntu-latest\n    steps:\n      - run: echo labelled\n";

/// [`TRIAGE`] changed, with a blob of its own.
const TRIAGE_CHANGED: &str = "on: issues\npermissions:\n  issues: write\njobs:\n  label:\n    \
    runs-on: ubuntu-latest\n    steps:\n      - run: echo triaged\n";

/// A workflow that runs in the context of a factory ref and declares no
/// top-level `permissions`, which the audit finds (VAL-6a).
const CI_OPEN: &str = "on: pull_request\njobs:\n  test:\n    runs-on: ubuntu-latest\n    \
    steps:\n      - run: make test\n";

/// [`CI_OPEN`] with top-level `permissions` that hold no write scope.
const CI_READ: &str = "on: pull_request\npermissions:\n  contents: read\njobs:\n  test:\n    \
    runs-on: ubuntu-latest\n    steps:\n      - run: make test\n";

/// Commits `files` to the default branch of the scratch repository of
/// `world`, as a merge of other work would: in the bare repository and in
/// `fake-github`, whose tree of it is that of the work tree. The commit.
fn files_head(world: &World, files: &[(&str, &[u8])]) -> String {
    let head = advance_main(world, files);
    let work = world.dir.join("upstream-work");
    let paths = git(&work, &["ls-files"]);
    let files: Vec<(&str, Vec<u8>)> = paths
        .lines()
        .map(|path| (path, std::fs::read(work.join(path)).unwrap()))
        .collect();
    let entries: Vec<(&str, Entry<'_>)> = files
        .iter()
        .map(|(path, bytes)| (*path, Entry::File(bytes)))
        .collect();
    world.fake.commit_as(SCRATCH, &head, &entries);
    head
}

/// The configuration of the workflow audit's test: the scratch repository,
/// whose operator acknowledges the blob of `acknowledged`, and [`SECOND`].
fn acknowledging(world: &World, acknowledged: &str) -> OperatorConfig {
    let blob = factory_testkit::fake_github::blob_sha(acknowledged.as_bytes());
    let mut config = world.config(&format!(
        "{GREEN}acknowledged_workflows = [\"{blob}\"]\n\
         [[repository]]\nname = \"{SECOND}\"\nreview = false\n{GREEN}"
    ));
    config.sandbox.level = SandboxLevel::None;
    config
}

/// VAL-6a, 16.3, 8.3, 15.1, the row "End to end" of 19.4: the default branch
/// of the scratch repository holds a base-context workflow whose blob the
/// operator configuration acknowledges, and an issue of it is claimed and
/// reaches `human_review`. The head then gains a workflow that runs on
/// `pull_request` with no top-level `permissions`: the repository pauses,
/// the log names it, the commit, the workflow and the condition that it
/// fails, and the issue approved since is not claimed and has nothing
/// written to it, while an issue of [`SECOND`] is claimed and reaches
/// `human_review`. The next head mends that workflow and changes the
/// acknowledged one, whose new blob pauses the repository again. A daemon
/// started with a configuration that names the new blob claims the issue
/// that waited, which reaches `human_review`.
fn a_workflow_with_a_finding_pauses_its_repository_until_the_audit_passes() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-audit", &[APPEND_LINE]).with_repository(SECOND, &setup);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let acknowledged = files_head(
            &world,
            &[(".github/workflows/triage.yml", TRIAGE.as_bytes())],
        );
        let first = world.approved();
        let config = acknowledging(&world, TRIAGE);
        let paused = |lines: &[String], commit: &str| {
            lines.iter().any(|line| {
                line.contains(&format!(
                    "the workflow audit of {SCRATCH} at {commit} finds"
                ))
            })
        };
        // The heads, the issue that waits, the issue of the second
        // repository, and how far the test has come.
        let step = std::sync::Mutex::new((Vec::<String>::new(), None::<u64>, None::<u64>, 0_u8));

        let (ended, lines) = world
            .daemon(&config, |lines| {
                world.sync_clocks();
                let mut step = step.lock().unwrap();
                let claimed = format!("{SCRATCH}#{first} is claimed as run");
                match step.3 {
                    0 if lines.iter().any(|line| line.contains(&claimed)) => {
                        step.0.push(files_head(
                            &world,
                            &[(".github/workflows/ci.yml", CI_OPEN.as_bytes())],
                        ));
                        step.1 = Some(world.approved_with("Waits for the audit", BODY));
                        step.3 = 1;
                    }
                    1 if paused(lines, &step.0[0]) && rested_in(lines, SCRATCH, first) => {
                        step.2 = Some(world.approved_in(SECOND, "Of another repository"));
                        step.3 = 2;
                    }
                    2 if step.2.is_some_and(|other| rested_in(lines, SECOND, other)) => {
                        step.0.push(files_head(
                            &world,
                            &[
                                (".github/workflows/ci.yml", CI_READ.as_bytes()),
                                (".github/workflows/triage.yml", TRIAGE_CHANGED.as_bytes()),
                            ],
                        ));
                        step.3 = 3;
                    }
                    3 if paused(lines, &step.0[1]) => {
                        let waiting = step.1.unwrap();
                        assert!(!written_to(&world.fake, waiting), "{lines:#?}");
                        assert_eq!(world.fake.issue_labels(SCRATCH, waiting), ["state:ready"]);
                        assert!(world.fake.comments(SCRATCH, waiting).is_empty());
                        assert_eq!(world.fake.branch(SCRATCH, &work_branch(waiting)), None);
                        step.3 = 4;
                    }
                    _ => {}
                }
                step.3 == 4
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (heads, waiting, other, _) = step.into_inner().unwrap();
        let (waiting, other) = (waiting.unwrap(), other.unwrap());
        // The acknowledged workflow passed at the daemon's start, and its
        // issue was claimed.
        assert!(!paused(&lines, &acknowledged), "{lines:#?}");
        // Each head with a finding is logged once, with the repository, the
        // commit, the workflow and the condition that it fails.
        let pause = |commit: &str| {
            let found = holding(
                &lines,
                &format!("the workflow audit of {SCRATCH} at {commit} finds"),
            );
            assert_eq!(found.len(), 1, "{lines:#?}");
            found[0].clone()
        };
        let open = pause(&heads[0]);
        assert!(
            open.contains(
                "finds 1 condition failed: `.github/workflows/ci.yml`: it runs in the context \
                           of a factory ref and declares no top-level `permissions` (VAL-6a)"
            ) && open.contains(&format!("No issue of {SCRATCH} is claimed")),
            "{open}"
        );
        let changed = pause(&heads[1]);
        assert!(
            changed.contains(
                "finds 1 condition failed: `.github/workflows/triage.yml`: it is a base-context \
                 workflow, and the operator configuration does not acknowledge its blob (VAL-6a)"
            ),
            "{changed}"
        );
        // The other repository was dispatched while the scratch repository
        // was paused.
        let first_paused = position(
            &lines,
            &format!("the workflow audit of {SCRATCH} at {}", heads[0]),
        );
        assert!(
            first_paused < position(&lines, &format!("{SECOND}#{other} is claimed as run ")),
            "{lines:#?}"
        );
        assert!(
            !lines
                .iter()
                .any(|line| line.contains(&format!("{SCRATCH}#{waiting} is claimed"))),
            "{lines:#?}"
        );

        // A daemon whose configuration names the changed blob: the audit
        // passes at its start, and the issue that waited is claimed.
        let config = acknowledging(&world, TRIAGE_CHANGED);
        let (ended, lines) = world
            .daemon_with(
                &config,
                (world.timer.clone(), &FixedClock, RunId(RUN.0 + 10)),
                |lines| {
                    world.sync_clocks();
                    rested_in(lines, SCRATCH, waiting)
                },
            )
            .await;
        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("the workflow audit of")),
            "{lines:#?}"
        );
        // Each run of the scratch repository rests in `human_review`, the
        // one that waited under the policy of the head that the second
        // daemon audited.
        let scratch = world.fake.repository_id(SCRATCH);
        let mut runs: Vec<(u64, Stage, String)> = world
            .store()
            .active_runs()
            .unwrap()
            .iter()
            .filter(|row| row.issue.repo.0 == scratch)
            .map(|row| (row.issue.number, row.stage, row.policy_sha.0.clone()))
            .collect();
        runs.sort_unstable();
        assert_eq!(
            runs,
            [
                (first, Stage::HumanReview, acknowledged),
                (waiting, Stage::HumanReview, heads[1].clone()),
            ]
        );
    });
}

/// Moves the world's timer, and the clock of `fake-github` with it, to a
/// minute into the next UTC day (BUD-2).
fn into_the_next_utc_day(world: &World) {
    let now = world
        .timer
        .wall()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let into_day = Duration::new(now.as_secs() % 86_400, now.subsec_nanos());
    world
        .timer
        .advance(Duration::from_secs(86_400) - into_day + Duration::from_secs(60));
    world.sync_clocks();
}

/// The script of a session of three model calls, each of which the price
/// table puts at a few hundred millionths of a dollar or more, that waits
/// `pause` milliseconds before its result.
fn spending(pause: u64) -> Vec<String> {
    vec![
        echo(),
        turn("msg_1"),
        turn("msg_2"),
        turn("msg_3"),
        format!("!pause {pause}"),
        result(&implemented("success", &[])),
    ]
}

/// Whether `lines` say that the run of `repository`#`number` rests in
/// `human_review`.
fn rested_in(lines: &[String], repository: &str, number: u64) -> bool {
    rests_at(lines, repository, number).is_some()
}

/// The position in `lines` of the line that says that the run of
/// `repository`#`number` rests in `human_review`, where one does.
fn rests_at(lines: &[String], repository: &str, number: u64) -> Option<usize> {
    lines.iter().position(|line| {
        line.contains(&format!("{repository}#{number} "))
            && line.contains("The run stands at the stage `human_review`")
    })
}

/// The position in `lines` of the first line that holds `text`.
fn position(lines: &[String], text: &str) -> usize {
    lines
        .iter()
        .position(|line| line.contains(text))
        .unwrap_or_else(|| panic!("{text}\n{lines:#?}"))
}

/// BUD-1, BUD-2, 8.3, the row "End to end" of 19.4: the daily limit of a
/// repository is $0.001, and the session of its first issue spends more
/// than that less the headroom. The daemon holds the repository from the
/// first dispatch that reads the spend, while the session still runs, and
/// logs it once; the session finishes its stage, and the run goes on to
/// `human_review`. An issue of the repository approved then is passed
/// over: it keeps `state:ready` and nothing is written to it. An issue of
/// a second repository approved with it is claimed and reaches
/// `human_review`. When the test moves the clock into the next UTC day, the
/// hold ends with no command, and the issue is claimed.
fn a_repository_at_its_daily_limit_claims_again_on_the_next_utc_day() {
    within(async {
        let setup = policy(&[APPEND_LINE], (VERIFY, VERIFY_TIMEOUT));
        let world = World::new("daemon-daily", &[APPEND_LINE]).with_repository(SECOND, &setup);
        // A whole day ahead, which no test outlasts.
        into_the_next_utc_day(&world);
        world.script(&spending(500));
        let first = world.approved_in(SCRATCH, "Spends the day");
        let config = repositories(
            &world,
            &[SECOND],
            "global = 4\nper_repository = 2\n\
             [limits.daily]\nper_repository_usd = 0.001\nglobal_usd = 1.0\n",
        );
        let held = format!("{SCRATCH} spent $");
        // The two issues approved during the hold, and how far the test has
        // come.
        let step = std::sync::Mutex::new((None::<(u64, u64)>, 0_u8));

        let (ended, lines) = world
            .daemon_clocked(&config, RUN, |lines| {
                world.sync_clocks();
                let mut step = step.lock().unwrap();
                match step.1 {
                    0 if lines.iter().any(|line| line.contains(&held)) => {
                        let later = world.approved_in(SCRATCH, "Waits for the next day");
                        let other = world.approved_in(SECOND, "Of another repository");
                        step.0 = Some((later, other));
                        step.1 = 1;
                    }
                    1 => {
                        let (later, other) = step.0.unwrap();
                        let passed = format!("{SCRATCH}#{later} is passed over");
                        if rested_in(lines, SCRATCH, first)
                            && rested_in(lines, SECOND, other)
                            && lines.iter().any(|line| line.contains(&passed))
                        {
                            // BUD-2: nothing written, `state:ready` kept.
                            assert!(!written_in(&world.fake, SCRATCH, later), "{lines:#?}");
                            assert_eq!(world.fake.issue_labels(SCRATCH, later), ["state:ready"]);
                            into_the_next_utc_day(&world);
                            step.1 = 2;
                        }
                    }
                    _ => {}
                }
                step.0
                    .is_some_and(|(later, _)| rested_in(lines, SCRATCH, later))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let (later, other) = step.into_inner().unwrap().0.unwrap();
        // Once for the day; the session of the later issue spends again on
        // the next, which holds the repository again from then.
        let day = |line: &str| {
            line.split("on the UTC day ")
                .nth(1)
                .map(|rest| rest[..10].to_owned())
        };
        let holds = holding(&lines, &held);
        assert_eq!(holds.len(), 2, "{lines:#?}");
        assert_ne!(
            day(holds[0]),
            day(holds[1]),
            "logged once a day: {holds:#?}"
        );
        assert!(
            holds[0].contains("its daily limit of $0.001 less the headroom of BUD-1")
                && holds[0].contains("a session that runs finishes its stage"),
            "{}",
            holds[0]
        );
        let held_at = position(&lines, &held);
        // The session that reached the limit finishes its stage, and its run
        // goes on through the stages that the host runs.
        let first_rests = rests_at(&lines, SCRATCH, first).unwrap();
        assert!(held_at < first_rests, "{lines:#?}");
        // The other repository is not held.
        let claimed = |repository: &str, number: u64| {
            position(&lines, &format!("{repository}#{number} is claimed as run "))
        };
        assert!(held_at < claimed(SECOND, other), "{lines:#?}");
        // The held issue, once and with what holds it, until the next day.
        // The jump of the clocks can land between the daemon's read of its
        // cached token and the fake's answer, which then refuses the token
        // as expired: a check of the stop that fails once passes the issue
        // over for that reason (13.7), which this test does not count.
        let passed = format!("{SCRATCH}#{later} is passed over: a daily limit");
        let passes = holding(&lines, &passed);
        assert_eq!(passes.len(), 1, "{lines:#?}");
        assert!(
            passes[0].contains("a daily limit holds its repository until the next UTC day")
                && passes[0].contains("keeps `state:ready`"),
            "{}",
            passes[0]
        );
        let began = position(
            &lines,
            &format!("began, and the daily limit no longer pauses the dispatch of {SCRATCH}"),
        );
        assert!(position(&lines, &passed) < began, "{lines:#?}");
        assert!(began < claimed(SCRATCH, later), "{lines:#?}");
        let mut runs: Vec<(u64, Stage)> = world
            .store()
            .active_runs()
            .unwrap()
            .iter()
            .map(|row| (row.issue.number, row.stage))
            .collect();
        runs.sort_unstable();
        let mut expected = vec![
            (first, Stage::HumanReview),
            (later, Stage::HumanReview),
            (other, Stage::HumanReview),
        ];
        expected.sort_unstable();
        assert_eq!(runs, expected);
    });
}

/// GH-16, 8.3, the row "End to end" of 19.4: the content budget of the
/// daemon's gateway is nearly used from two requests that create content,
/// which the claim of the first issue and the edits of its status comment
/// pass. An issue approved once the first rests in `human_review` is passed
/// over: it keeps `state:ready` and nothing is written to it, though the
/// first run's writes were sent. When the test moves the clock on by an
/// hour, the budget is free again, and the issue is claimed with no command.
fn an_installation_whose_budget_is_nearly_used_claims_again_an_hour_later() {
    within(async {
        let world = World::new("daemon-budget", &[APPEND_LINE]).with_budget(Budget {
            per_hour: 100,
            nearly_used: 2,
        });
        world.script(&[echo(), turn("msg_1"), result(&implemented("success", &[]))]);
        let first = world.approved_in(SCRATCH, "Creates content");
        let config = repositories(&world, &[], "global = 4\nper_repository = 2\n");
        // The issue approved while the budget is nearly used, and how far
        // the test has come.
        let step = std::sync::Mutex::new((None::<u64>, 0_u8));

        let (ended, lines) = world
            .daemon_clocked(&config, RUN, |lines| {
                world.sync_clocks();
                let mut step = step.lock().unwrap();
                match step.1 {
                    0 if rested_in(lines, SCRATCH, first) => {
                        step.0 = Some(world.approved_in(SCRATCH, "Waits for the hour"));
                        step.1 = 1;
                    }
                    1 => {
                        let later = step.0.unwrap();
                        let passed = format!("{SCRATCH}#{later} is passed over");
                        if lines.iter().any(|line| line.contains(&passed)) {
                            // GH-16: nothing written, `state:ready` kept.
                            assert!(!written_in(&world.fake, SCRATCH, later), "{lines:#?}");
                            assert_eq!(world.fake.issue_labels(SCRATCH, later), ["state:ready"]);
                            world.timer.advance(Duration::from_secs(3_600));
                            world.sync_clocks();
                            step.1 = 2;
                        }
                    }
                    _ => {}
                }
                step.0.is_some_and(|later| rested_in(lines, SCRATCH, later))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let later = step.into_inner().unwrap().0.unwrap();
        let passed = format!("{SCRATCH}#{later} is passed over");
        let passes = holding(&lines, &passed);
        assert_eq!(passes.len(), 1, "{lines:#?}");
        assert!(
            passes[0].contains(
                "the content budget of the installation of its repository is nearly used"
            ) && passes[0].contains("keeps `state:ready`"),
            "{}",
            passes[0]
        );
        let claimed = position(&lines, &format!("{SCRATCH}#{later} is claimed as run "));
        assert!(position(&lines, &passed) < claimed, "{lines:#?}");
        let mut runs: Vec<(u64, Stage)> = world
            .store()
            .active_runs()
            .unwrap()
            .iter()
            .map(|row| (row.issue.number, row.stage))
            .collect();
        runs.sort_unstable();
        assert_eq!(
            runs,
            [(first, Stage::HumanReview), (later, Stage::HumanReview)]
        );
    });
}

/// BUD-2, 8.3, 8.4, the rows "End to end" and "Process crash" of 19.4: a
/// daemon is killed with SIGKILL while the `implement` session of a run is
/// live, after that session's calls spent $0.002, the global daily limit,
/// in the UTC day of the test's clock. The daemon that starts finds the
/// pause again from the store at its first dispatch, and holds every
/// repository: the run, recovered at `implement`, waits there and holds its
/// slot, since a stage that runs a session starts no more, and an issue
/// approved then is passed over, with nothing written to it. When the test
/// moves the clock into the next UTC day, the pause ends with no command:
/// the run goes on to `human_review`, and the issue is claimed and follows.
fn the_global_daily_limit_holds_a_run_at_implement_across_a_restart() {
    within(async {
        let world = World::new("daemon-global", &[APPEND_LINE]).with_pids_per_run();
        world.script(&spending(0));
        let first = world.approved();
        world.for_sf_run(first);

        let status = world
            .process(SF_DAEMON, "`sf daemon`", Some("implement-live"))
            .await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        assert_eq!(run_row(&world).stage, Stage::Implement);
        // A whole day ahead, which no test outlasts, in which the calls that
        // the killed session made are recorded (BUD-4).
        into_the_next_utc_day(&world);
        let now = run::timestamp_of(world.timer.wall());
        let call = SpendRecord {
            activity: activity(0),
            at: now,
            model: MODEL.to_owned(),
            kind: SpendKind::Call,
            usage: factory_store::Usage {
                input_tokens: 250,
                micro_usd: 1_000,
                ..factory_store::Usage::default()
            },
        };
        world
            .store()
            .commit(
                Transition::event(NewEvent {
                    run: RUN,
                    at: now,
                    kind: "usage_batch".to_owned(),
                    detail: "{}".to_owned(),
                })
                .with_spend(vec![call.clone(), call]),
            )
            .unwrap();
        let mut config =
            world.config("[limits.daily]\nper_repository_usd = 1.0\nglobal_usd = 0.002\n");
        config.sandbox.level = SandboxLevel::None;
        let held = "$0.002 together on the UTC day";
        let waits = format!("of {SCRATCH}#{first} waits at the stage `implement`");
        let later = std::sync::Mutex::new((None::<u64>, false));

        let (ended, lines) = world
            .daemon_clocked(&config, RunId(RUN.0 + 10), |lines| {
                world.sync_clocks();
                let mut later = later.lock().unwrap();
                match *later {
                    (None, _) if lines.iter().any(|line| line.contains(&waits)) => {
                        later.0 = Some(world.approved_with("Waits for the next day", BODY));
                    }
                    (Some(number), false)
                        if lines.iter().any(|line| {
                            line.contains(&format!("{SCRATCH}#{number} is passed over"))
                        }) =>
                    {
                        // BUD-2: nothing claimed, nothing driven.
                        assert!(!written_to(&world.fake, number), "{lines:#?}");
                        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);
                        let live = activities_now(&world)
                            .iter()
                            .filter(|(state, _)| state == "live")
                            .count();
                        assert_eq!(live, 0, "{lines:#?}");
                        into_the_next_utc_day(&world);
                        later.1 = true;
                    }
                    _ => {}
                }
                rested_in(lines, SCRATCH, first)
                    && later
                        .0
                        .is_some_and(|number| rested_in(lines, SCRATCH, number))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let later = later.into_inner().unwrap().0.unwrap();
        // 8.4: found again from the store, before anything was driven.
        let found = position(&lines, held);
        assert!(
            lines[found].contains("the global daily limit of $0.002 less the headroom of BUD-1")
                && lines[found].contains("in any repository"),
            "{}",
            lines[found]
        );
        let wait = position(&lines, &waits);
        assert!(
            lines[wait].contains("the stage runs a session")
                && lines[wait].contains("holds its slot")
                && lines[wait].contains("BUD-2"),
            "{}",
            lines[wait]
        );
        // Once, and of no other run or stage: the claim of the later issue
        // spends again on the next day, but its session was started.
        assert_eq!(
            holding(&lines, "waits at the stage"),
            [&lines[wait]],
            "logged once: {lines:#?}"
        );
        let began = position(
            &lines,
            "began, and the global daily limit no longer pauses the dispatch of every repository",
        );
        assert!(found < wait && wait < began, "{lines:#?}");
        let passed = format!("{SCRATCH}#{later} is passed over");
        assert_eq!(holding(&lines, &passed).len(), 1, "{lines:#?}");
        assert!(position(&lines, &passed) < began, "{lines:#?}");
        assert!(
            began < position(&lines, &format!("{SCRATCH}#{later} is claimed as run ")),
            "{lines:#?}"
        );
        assert!(
            began < rests_at(&lines, SCRATCH, first).unwrap(),
            "{lines:#?}"
        );
    });
}

/// The `rate_limit_event` of a request that the plan's limit rejected, which
/// names `resets_at`, in Unix seconds, as its reset time (BUD-9).
fn rejected(resets_at: u64) -> String {
    json!({"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "resetsAt": resets_at, "rateLimitType": "five_hour",
        "overageStatus": "rejected", "isUsingOverage": false,
    }})
    .to_string()
}

/// 8.3, BUD-9, AG-12, 8.4, the rows "Drivers" and "End to end" of 19.4: the
/// session of one run meets the limit of the plan while the session of a
/// second run goes on. Both are interrupted by the stop sequence, and the
/// daemon pauses dispatch until a minute after the reported reset time,
/// with the report recorded in the store as it was read. A daemon that
/// starts during the pause finds it there: both runs wait at `implement`,
/// and an issue approved then is passed over with nothing written to it.
/// When the test moves the clock past the reset, the pause ends with no
/// command: each stage starts again with a fresh session, and the runs and
/// the issue reach `human_review`, the rounds of each run as they were.
fn the_plan_limit_pauses_every_session_until_its_reset_and_across_a_restart() {
    within(async {
        let world = World::new("daemon-plan", &[APPEND_LINE]).with_pids_per_run();
        let config = repositories(&world, &[], "global = 4\nper_repository = 2\n");
        let wall = |world: &World| {
            world
                .timer
                .wall()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        };
        let reset = wall(&world) + 3_600;
        // The session of the first run goes on until it is interrupted.
        world.script(&[
            echo(),
            turn("msg_1"),
            "!pause 60000".to_owned(),
            result(&implemented("success", &[])),
        ]);
        let running = world.approved_with("Runs on", BODY);
        let met = "met the limit of the plan (BUD-9)";
        let interrupted = "was interrupted by the pause for the limit of the plan";
        let meets = std::sync::Mutex::new(None::<u64>);

        let (ended, lines) = world
            .daemon_clocked(&config, RUN, |lines| {
                world.sync_clocks();
                let mut meets = meets.lock().unwrap();
                if meets.is_none() && world.agent_started() {
                    world.script(&[
                        echo(),
                        turn("msg_1"),
                        rejected(reset),
                        "!pause 60000".to_owned(),
                    ]);
                    *meets = Some(world.approved_with("Meets the limit", BODY));
                }
                holding(lines, interrupted).len() == 2
                    && lines.iter().any(|line| line.contains(met))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let meets = meets.into_inner().unwrap().unwrap();
        let started = holding(&lines, met);
        assert_eq!(started.len(), 1, "{lines:#?}");
        let until =
            factory_github::app::iso(std::time::UNIX_EPOCH + Duration::from_secs(reset + 60));
        assert!(
            started[0].contains(&format!("so dispatch pauses until {until}, 60 s after it"))
                && started[0].contains("Every session that runs is interrupted"),
            "{}",
            started[0]
        );
        for number in [running, meets] {
            let line = format!("of {SCRATCH}#{number} {interrupted}");
            assert_eq!(holding(&lines, &line).len(), 1, "{lines:#?}");
        }
        // BUD-9: the report, kept as it was read, with the time until which
        // it holds.
        let store = world.store();
        let pauses = store.pauses().unwrap();
        assert_eq!(pauses.len(), 1, "{pauses:?}");
        assert_eq!(pauses[0].activity.run, RunId(RUN.0 + 1));
        assert_eq!(pauses[0].until, Timestamp((reset + 60) * 1_000));
        let info: Value = serde_json::from_str(&pauses[0].info).unwrap();
        assert_eq!(info["status"], "rejected");
        assert_eq!(info["resetsAt"], reset);
        // AG-12: each session ended as interrupted, which is no failure.
        let before: Vec<factory_store::RunRow> = [RUN, RunId(RUN.0 + 1)]
            .iter()
            .map(|run| store.run(*run).unwrap().unwrap())
            .collect();
        for row in &before {
            assert_eq!(row.stage, Stage::Implement);
            let activities = store.activities(row.id).unwrap();
            let [activity] = &activities[..] else {
                panic!("{activities:?}");
            };
            assert!(
                matches!(&activity.state, ActivityState::Ended(end)
                    if end.outcome == factory_core::engine::ActivityOutcome::Interrupted),
                "{activity:?}"
            );
        }
        drop(store);

        // A restart during the pause, whose sessions would complete.
        world.script(&[echo(), turn("msg_1"), result(&implemented("success", &[]))]);
        let found = "the store records a pause for the limit of the plan until";
        let later = std::sync::Mutex::new((None::<u64>, false));
        let (ended, lines) = world
            .daemon_clocked(&config, RunId(RUN.0 + 10), |lines| {
                world.sync_clocks();
                let mut later = later.lock().unwrap();
                match *later {
                    (None, _) if lines.iter().any(|line| line.contains(found)) => {
                        later.0 = Some(world.approved_with("Waits for the reset", BODY));
                    }
                    (Some(number), false)
                        if holding(lines, "waits at the stage `implement` until").len() == 2
                            && lines.iter().any(|line| {
                                line.contains(&format!("{SCRATCH}#{number} is passed over"))
                            }) =>
                    {
                        // 8.3: nothing claimed, no session started.
                        assert!(!written_to(&world.fake, number), "{lines:#?}");
                        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);
                        let live = activities_now(&world)
                            .iter()
                            .filter(|(state, _)| state == "live")
                            .count();
                        assert_eq!(live, 0, "{lines:#?}");
                        world.timer.advance(Duration::from_secs(2 * 3_600));
                        world.sync_clocks();
                        later.1 = true;
                    }
                    _ => {}
                }
                later.0.is_some_and(|number| {
                    [running, meets, number]
                        .iter()
                        .all(|issue| rested_in(lines, SCRATCH, *issue))
                })
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let later = later.into_inner().unwrap().0.unwrap();
        let found_at = position(&lines, found);
        assert!(lines[found_at].contains(&until), "{}", lines[found_at]);
        let waits = holding(&lines, "waits at the stage `implement` until");
        assert_eq!(waits.len(), 2, "logged once each: {lines:#?}");
        assert!(
            waits
                .iter()
                .all(|line| line.contains(&format!("until {until}, the end of the pause"))),
            "{waits:#?}"
        );
        let passed = format!("{SCRATCH}#{later} is passed over");
        assert_eq!(holding(&lines, &passed).len(), 1, "{lines:#?}");
        let lifted = position(&lines, "the pause for the limit of the plan ended at");
        assert!(position(&lines, &passed) < lifted, "{lines:#?}");
        for number in [running, meets, later] {
            assert!(
                lifted < rests_at(&lines, SCRATCH, number).unwrap(),
                "{lines:#?}"
            );
        }
        // No round and no failure counted: each stage started again with a
        // fresh session, after the one that the pause interrupted.
        let store = world.store();
        for row in &before {
            let now = store.run(row.id).unwrap().unwrap();
            assert_eq!(now.stage, Stage::HumanReview);
            assert_eq!(now.rounds, row.rounds);
            let sessions: Vec<_> = store
                .activities(row.id)
                .unwrap()
                .into_iter()
                .filter(|activity| activity.kind == Stage::Implement)
                .collect();
            assert_eq!(sessions.len(), 2, "{sessions:?}");
        }
    });
}

/// GH-18, 8.2: an issue that step 1 of the claim refused is not read for a
/// claim again across the ticks on which it does not change: its blockers
/// and the claim's first read are each read once.
fn a_refused_issue_is_not_claimed_again_until_it_changes() {
    within(async {
        let world = World::new("daemon-refused", &[]);
        let held = world.approved_with("Held", BODY);
        world
            .fake
            .change_issue(SCRATCH, held, Some(&world.operator), Change::Label(HOLD));
        // What the test wrote is final at the first tick.
        world.fake.advance(Duration::from_secs(2));
        world.timer.advance(Duration::from_secs(2));
        let config = at_level_none(&world);
        let polls = || {
            let path = format!("/repos/{SCRATCH}/issues?state=all&sort=updated&since=");
            world
                .fake
                .requests()
                .iter()
                .filter(|request| request.path.starts_with(&path))
                .count()
        };
        let refused_at = std::sync::Mutex::new(None);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let refused = lines.iter().any(|line| line.contains("is not claimed"));
                let mut at = refused_at.lock().unwrap();
                if refused && at.is_none() {
                    *at = Some(polls());
                }
                at.is_some_and(|at| polls() >= at + 3)
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(holding(&lines, "is not claimed").len(), 1, "{lines:#?}");
        let reads = world
            .fake
            .requests()
            .iter()
            .filter(|request| {
                request.path == "/graphql"
                    && request
                        .body
                        .as_ref()
                        .and_then(|body| body.pointer("/variables/number"))
                        == Some(&serde_json::json!(held))
            })
            .count();
        // The read of its blockers, and the claim's first read.
        assert_eq!(reads, 2, "{lines:#?}");
    });
}

/// The daemon at the level `none`, with one slot in the repository, on a
/// world whose sessions follow `script`, with two issues approved, until a run stays where ORCH-10 or
/// ORCH-11 left it: the world, the two issues and the log. The first
/// issue's run stays at `implement`, holds its slot and is logged once as
/// staying; the second is not claimed, and no second session starts.
async fn stays(tag: &str, script: &[String]) -> (World, u64, u64, Vec<String>) {
    let world = World::new(tag, &[]);
    world.script(script);
    let first = world.approved_with("First", BODY);
    let second = world.approved_with("Second", BODY);
    let config = with_one_slot(&world);

    let (ended, lines) = world
        .daemon(&config, |lines| {
            lines.iter().any(|line| line.contains("stays at the stage"))
        })
        .await;

    assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
    let stays = holding(&lines, "stays at the stage `implement`");
    assert_eq!(stays.len(), 1, "{lines:#?}");
    assert!(
        stays[0].contains(&format!("{SCRATCH}#{first}")),
        "{stays:?}"
    );
    assert!(
        holding(&lines, &format!("{SCRATCH}#{second} is claimed")).is_empty(),
        "{lines:#?}"
    );
    let runs = world.store().active_runs().unwrap();
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(
        (runs[0].issue.number, runs[0].stage),
        (first, Stage::Implement)
    );
    assert_eq!(
        world.fake.issue_labels(SCRATCH, second),
        ["state:ready".to_owned()]
    );
    (world, first, second, lines)
}

/// 7.3, ORCH-10: a run that returns to `implement` stays there and holds
/// its slot, and no other issue is claimed while it does.
fn a_run_that_returns_holds_its_slot_and_no_other_issue_is_claimed() {
    within(async {
        // A session that ends without a result returns the run (ORCH-10).
        let script = [echo(), turn("msg_1"), "!exit 1".to_owned()];
        let (_world, _, _, lines) = stays("daemon-ret", &script).await;
        assert_eq!(
            holding(&lines, "returned to the stage `implement`").len(),
            1,
            "{lines:#?}"
        );
    });
}

/// 7.3, ORCH-11: a run that a result with the status `needs_human` stops
/// stays at `implement` and holds its slot, and no other issue is claimed
/// while it does.
fn a_run_that_stops_holds_its_slot_and_no_other_issue_is_claimed() {
    within(async {
        let script = [
            echo(),
            result(&implemented("needs_human", &["Which colour?"])),
        ];
        let (world, first, _, _) = stays("daemon-stop", &script).await;
        let row = world.store().active_runs().unwrap().remove(0);
        assert_eq!(row.issue.number, first);
        assert!(
            matches!(
                row.engine.rest,
                Some(factory_core::engine::Rest::Stopped(_))
            ),
            "{:?}",
            row.engine.rest
        );
    });
}

/// 7.3, 5.2: a run that stays where ORCH-10 left it releases its slot once
/// its issue carries `factory:hold`, which the reconcile finds; the next
/// issue is then claimed.
fn a_held_run_releases_its_slot_and_the_next_issue_is_claimed() {
    within(async {
        let world = World::new("daemon-held", &[]);
        world.script(&[echo(), turn("msg_1"), "!exit 1".to_owned()]);
        let first = world.approved_with("First", BODY);
        let second = world.approved_with("Second", BODY);
        let config = with_one_slot(&world);

        let (ended, lines) = world
            .daemon(&config, |lines| {
                let staying = |number: u64| {
                    lines.iter().any(|line| {
                        line.contains("stays at the stage")
                            && line.contains(&format!("{SCRATCH}#{number}"))
                    })
                };
                if staying(first)
                    && !world
                        .fake
                        .issue_labels(SCRATCH, first)
                        .iter()
                        .any(|label| label == HOLD)
                {
                    world.fake.change_issue(
                        SCRATCH,
                        first,
                        Some(&world.operator),
                        Change::Label(HOLD),
                    );
                }
                staying(second)
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let claimed = holding(&lines, &format!("{SCRATCH}#{second} is claimed"));
        assert_eq!(claimed.len(), 1, "{lines:#?}");
        assert!(
            !holding(&lines, &format!("{SCRATCH}#{first}"))
                .iter()
                .any(|line| line.contains("stays") && line.contains("factory:hold")),
            "{lines:#?}"
        );
        let runs = world.store().active_runs().unwrap();
        assert_eq!(
            runs.iter().map(|row| row.issue.number).collect::<Vec<_>>(),
            [first, second]
        );
    });
}

/// 7.3, 8.3: with one slot in the repository, a run that ORCH-10 returned
/// holds its slot, releases it on hold, and the next issue is claimed into
/// it. Its hold lifted, the first run waits at its stage while the second
/// holds the slot, and takes a slot again once the second releases its own
/// in `human_review`.
fn a_run_released_by_a_hold_waits_for_a_slot_and_takes_one_again() {
    within(async {
        let world = World::new("daemon-again", &[APPEND_LINE]);
        // The first session returns its run (ORCH-10).
        world.script(&[echo(), turn("msg_1"), "!exit 1".to_owned()]);
        let first = world.approved_with("First", BODY);
        let second = world.approved_with("Second", BODY);
        let config = with_one_slot(&world);
        let step = std::sync::atomic::AtomicU8::new(0);
        let has = |lines: &[String], text: &str, number: u64| {
            lines
                .iter()
                .any(|line| line.contains(text) && line.contains(&format!("{SCRATCH}#{number}")))
        };

        let (ended, lines) = world
            .daemon(&config, |lines| {
                use std::sync::atomic::Ordering::SeqCst;
                match step.load(SeqCst) {
                    // The first run stays, holding the slot: a hold
                    // releases it, and the next session lasts and succeeds.
                    0 if has(lines, "stays at the stage", first) => {
                        world.script(&[
                            echo(),
                            "!pause 500".to_owned(),
                            result(&implemented("success", &[])),
                        ]);
                        world.fake.change_issue(
                            SCRATCH,
                            first,
                            Some(&world.operator),
                            Change::Label(HOLD),
                        );
                        step.store(1, SeqCst);
                    }
                    // The second run holds the slot: the hold is lifted.
                    1 if has(lines, "is claimed as run", second) => {
                        world.fake.advance(Duration::from_secs(1));
                        world.timer.advance(Duration::from_secs(1));
                        world.fake.change_issue(
                            SCRATCH,
                            first,
                            Some(&world.operator),
                            Change::Unlabel(HOLD),
                        );
                        step.store(2, SeqCst);
                    }
                    _ => {}
                }
                has(lines, "takes a slot again", first)
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let at = |text: &str, number: u64| {
            lines
                .iter()
                .position(|line| {
                    line.contains(text) && line.contains(&format!("{SCRATCH}#{number}"))
                })
                .unwrap_or_else(|| panic!("no line of #{number} holds {text:?}: {lines:#?}"))
        };
        let claimed = at("is claimed as run", second);
        let waits = at("waits at the stage `implement` for a slot", first);
        let rested = at("The run stands at the stage `human_review`", second);
        let again = at("takes a slot again, at the stage `implement`", first);
        assert!(
            claimed < waits && waits < rested && rested < again,
            "{lines:#?}"
        );
        assert!(
            lines[waits].contains("1 run(s) of its repository hold a slot, and its limit is 1"),
            "{}",
            lines[waits]
        );
        assert_eq!(holding(&lines, "for a slot").len(), 1, "{lines:#?}");
        // It takes the slot back at the stage where it stayed.
        let row = world.store().active_runs().unwrap();
        let row = row.iter().find(|row| row.issue.number == first).unwrap();
        assert_eq!(row.stage, Stage::Implement);
    });
}

/// 8.4, 7.3: a run that `sf run` claimed and left at `implement`, its rest
/// that of a complete claim, holds its slot when the daemon starts; the
/// daemon drives it to `human_review` on its first tick and claims nothing
/// anew for it.
fn the_daemon_drives_a_run_that_it_finds_holding_a_slot() {
    within(async {
        let world = World::new("daemon-found", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let config = at_level_none(&world);
        // `sf run` with nothing to run a session with completes the claim.
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        let report = run::run(
            &config,
            &target,
            Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids: &mut OneId,
                sessions: None,
                shutdown: CancellationToken::new(),
            },
        )
        .await;
        assert!(
            matches!(report.outcome, Outcome::Claimed { .. }),
            "{}",
            report.text()
        );

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert!(
            holding(&lines, "is claimed as run").is_empty(),
            "{lines:#?}"
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
    });
}

/// The claim of `number` by `sf run` with nothing to run a session with,
/// which leaves the run at `implement` for the daemon to drive.
async fn claimed_for_the_daemon(world: &World, config: &OperatorConfig, number: u64) {
    let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
    let report = run::run(
        config,
        &target,
        Inputs {
            api: world.fake.url(),
            timer: world.timer.clone(),
            triple: Some(HOST),
            clock: &FixedClock,
            ids: &mut OneId,
            sessions: None,
            shutdown: CancellationToken::new(),
        },
    )
    .await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{}",
        report.text()
    );
}

/// 19.4, "End to end", VAL-11, 5.5: under the daemon, a run whose checks
/// are satisfied enters `review`, whose reviewer session runs read-only on
/// an export without the files of AG-3a, with the diff and without
/// `progress.md`. A verdict that passes the gate completes `factory/review`
/// on the head as `success`, and the run goes on to `ready` and rests in
/// `human_review`; the factory approves nothing (VAL-12).
fn the_daemon_reviews_a_head_and_a_verdict_that_passes_leads_to_ready() {
    within(async {
        let world = World::new("review-pass", &[APPEND_LINE]).reviewing();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.review_script(&[
            echo(),
            turn("msg_r"),
            result(&review_result(&[review_finding("major")])),
        ]);
        let number = world.approved();
        let config = at_level_none(&world);
        claimed_for_the_daemon(&world, &config, number).await;

        let (ended, lines) = world
            .daemon(&config, |lines| rested_in(lines, SCRATCH, number))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview, "{lines:#?}");
        assert_eq!(row.rounds.review, 0);
        let head = row.pushed_head.clone().unwrap();
        // The reviewer's stage execution, of its own model and role.
        let activities = store.activities(RUN).unwrap();
        let review = activities
            .iter()
            .find(|activity| activity.kind == Stage::Review)
            .unwrap_or_else(|| panic!("no review: {activities:#?}"));
        assert_eq!(review.model.as_deref(), Some(MODEL));
        let dirs = world.run_dir();
        let result =
            std::fs::read_to_string(dirs.stages().join(format!("{}-review.json", review.id.seq)))
                .unwrap();
        let result: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(result["candidate"], head.0);
        assert_eq!(result["gate"]["passed"], true, "{result:#}");
        // 10.2: the diff `base_sha..head` that the host computed.
        let diff = std::fs::read_to_string(dirs.diff()).unwrap();
        assert!(diff.starts_with("diff --git "), "{diff}");
        let prompt = std::fs::read_to_string(dirs.events()).unwrap();
        assert!(
            prompt.contains("diff handoff/diff.patch"),
            "the prompt has the diff"
        );
        // 5.5, GH-8: `factory/review` on the head the reviewer read.
        let checks = factory_checks(&world, &head);
        let check = checks
            .iter()
            .find(|check| check.name == "factory/review")
            .unwrap();
        assert_eq!(check.status, "completed");
        assert_eq!(check.conclusion.as_deref(), Some("success"));
        // VAL-12: the factory approves nothing on GitHub.
        assert!(
            !world
                .fake
                .requests()
                .iter()
                .any(|request| request.method == "POST" && request.path.ends_with("/reviews")),
            "a review was written"
        );
    });
}

/// ORCH-12, 5.5: `sf run` goes through `review` as the daemon does, and
/// what it reports of the run keeps the wait at `ci` that came before the
/// review: the checks that were satisfied, and the stage it rests in.
fn sf_run_reviews_the_head_and_reports_the_checks_of_the_wait_before() {
    within(async {
        let world = World::new("review-sf-run", &[APPEND_LINE]).reviewing();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.review_script(&[echo(), turn("msg_r"), result(&review_result(&[]))]);
        let number = world.approved();
        let config = world.config("");

        let report = world.run(&config, number).await;

        let json = json(&report);
        assert_eq!(json["ok"], true, "{json:#}");
        assert_eq!(json["outcome"], "published");
        assert_eq!(json["stage"], "human_review");
        assert_eq!(json["checks"]["conclusion"], "satisfied", "{json:#}");
        let row = world.store().run(RUN).unwrap().unwrap();
        let head = row.pushed_head.clone().unwrap();
        let checks = factory_checks(&world, &head);
        let check = checks
            .iter()
            .find(|check| check.name == "factory/review")
            .unwrap();
        assert_eq!(check.conclusion.as_deref(), Some("success"));
    });
}

/// 19.4, "End to end", 8.6: under the daemon, a verdict with a blocking
/// finding completes `factory/review` on the head as `failure`, and ends the
/// stage as a failed gate: the run returns to `implement` with the gate
/// feedback, and the review counter moves once (ORCH-10). The round that
/// follows is not this build's.
fn the_daemon_returns_a_run_whose_verdict_holds_a_blocking_finding() {
    within(async {
        let world = World::new("review-fail", &[APPEND_LINE]).reviewing();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.review_script(&[
            echo(),
            turn("msg_r"),
            result(&review_result(&[review_finding("blocking")])),
        ]);
        let number = world.approved();
        let config = at_level_none(&world);
        claimed_for_the_daemon(&world, &config, number).await;

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("returned to the stage `implement`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Implement, "{lines:#?}");
        assert_eq!(row.rounds.review, 1);
        assert_eq!(row.rounds.verify + row.rounds.ci + row.rounds.human, 0);
        assert_eq!(row.candidate, None);
        let head = row.pushed_head.clone().unwrap();
        let feedback = row.feedback.clone().unwrap();
        assert!(feedback.ends_with("-review.md"), "{feedback}");
        let text = std::fs::read_to_string(world.run_dir().feedback().join(&feedback)).unwrap();
        assert!(text.contains("It breaks the thing."), "{text}");
        let checks = factory_checks(&world, &head);
        let check = checks
            .iter()
            .find(|check| check.name == "factory/review")
            .unwrap();
        assert_eq!(check.status, "completed");
        assert_eq!(check.conclusion.as_deref(), Some("failure"));
        // The pull request stays a draft: `ready` was not entered.
        let pulls = world.fake.pull_requests(SCRATCH);
        assert!(pulls.iter().all(|pull| pull.draft), "{pulls:#?}");
    });
}

/// 19.4, "End to end", 7.3, 10.5, AG-23: under the daemon, a run of tier
/// 1 whose policy leaves out `[stages] plan` enters `plan` before
/// `implement`. The planner's session is given the instructions and no
/// handoff, and closes out as a read-only role; the host writes its plan to
/// `handoff/plan.md`, and the implementer's session is given it first in
/// its handoff block. The run goes on to `human_review`.
fn the_daemon_plans_and_the_implementer_is_given_the_plan() {
    within(async {
        let world = World::new("plan", &[APPEND_LINE]).planning();
        world.plan_script(&[echo(), turn("msg_p"), result(&planned("success", &[]))]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let config = at_level_none(&world);
        claimed_for_the_daemon(&world, &config, number).await;
        assert_eq!(run_row(&world).stage, Stage::Plan);

        let (ended, lines) = world
            .daemon(&config, |lines| rested_in(lines, SCRATCH, number))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview, "{lines:#?}");
        assert!(row.engine.plans);
        // `plan` and then `implement`, each of its own model.
        let activities = store.activities(RUN).unwrap();
        let kinds: Vec<Stage> = activities.iter().map(|activity| activity.kind).collect();
        assert_eq!(&kinds[..2], [Stage::Plan, Stage::Implement], "{kinds:?}");
        assert_eq!(activities[0].model.as_deref(), Some(MODEL));
        // 10.5: the host wrote the plan from the result.
        let dirs = world.run_dir();
        assert_eq!(std::fs::read_to_string(dirs.plan()).unwrap(), PLAN);
        let stage = std::fs::read_to_string(
            dirs.stages()
                .join(format!("{}-plan.json", activities[0].id.seq)),
        )
        .unwrap();
        let stage: Value = serde_json::from_str(&stage).unwrap();
        assert_eq!(stage["result"]["plan_markdown"], PLAN, "{stage:#}");
        assert_eq!(stage["next"], "implement");
        // AG-23: the planner closes out as a read-only role and is given no
        // handoff; the implementer is given the plan first.
        let events = std::fs::read_to_string(dirs.events()).unwrap();
        let prompts: Vec<String> = events
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|entry| entry["line"].as_str().map(str::to_owned))
            .filter(|line| line.contains("# The task"))
            .collect();
        assert_eq!(prompts.len(), 2, "{prompts:#?}");
        assert!(prompts[0].contains("You write no file"), "{}", prompts[0]);
        assert!(!prompts[0].contains("# The handoff"), "{}", prompts[0]);
        let plan_at = prompts[1]
            .find("<<<BEGIN plan handoff/plan.md")
            .unwrap_or_else(|| panic!("no plan: {}", prompts[1]));
        assert!(
            prompts[1][plan_at..].contains("Append a line to"),
            "{}",
            prompts[1]
        );
    });
}

/// 19.4, "End to end", 7.3: under the daemon, an issue of tier 0 does not
/// plan, whatever the policy holds: the claim leads to `implement`, and no
/// plan is written.
fn the_daemon_does_not_plan_an_issue_of_tier_zero() {
    within(async {
        let world = World::new("plan-tier-0", &[APPEND_LINE]).planning();
        world.plan_script(&[echo(), result(&planned("success", &[]))]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Label("tier:0"),
        );
        let config = at_level_none(&world);
        claimed_for_the_daemon(&world, &config, number).await;
        assert_eq!(run_row(&world).stage, Stage::Implement);

        let (ended, lines) = world
            .daemon(&config, |lines| rested_in(lines, SCRATCH, number))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview, "{lines:#?}");
        assert!(!row.engine.plans);
        let activities = store.activities(RUN).unwrap();
        assert!(
            activities
                .iter()
                .all(|activity| activity.kind != Stage::Plan),
            "{activities:#?}"
        );
        assert!(!world.run_dir().plan().exists());
    });
}

/// 19.4, "End to end", 10.5, 8.6, ORCH-11: under the daemon, a planner's
/// result that proposes issues for an issue of tier 1 is one that the
/// schema rejects. The run stops at `plan` with an agent failure, writes no
/// plan and starts no `implement`, and the status comment reports it.
fn the_daemon_stops_a_run_whose_plan_the_schema_rejects() {
    within(async {
        let world = World::new("plan-rejected", &[APPEND_LINE]).planning();
        let proposed = json!({
            "key": "S1", "title": "Part", "body": "A part.", "risk": "low",
            "blocked_by": [], "spec_delta": false,
        });
        world.plan_script(&[echo(), result(&planned("success", &[proposed]))]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let config = at_level_none(&world);
        claimed_for_the_daemon(&world, &config, number).await;

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("the planner gave no plan"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::Plan, "{lines:#?}");
        assert_eq!(row.rounds, Default::default());
        let activities = store.activities(RUN).unwrap();
        assert!(
            activities
                .iter()
                .all(|activity| activity.kind == Stage::Plan),
            "{activities:#?}"
        );
        assert!(!world.run_dir().plan().exists());
        let line = lines
            .iter()
            .find(|line| line.contains("the planner gave no plan"))
            .unwrap();
        assert!(line.contains("the issue is not of tier 2"), "{line}");
        let (comment, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "plan");
        assert!(comment.contains("the planner gave no plan"), "{comment}");
    });
}

/// 8.4, step 3: a run that the store holds at the start is compared with
/// GitHub before anything is dispatched. Its first read fails, and the
/// daemon says once that it waits, and claims no issue and starts no stage
/// execution until a later tick has read the run; it then drives the run to
/// `human_review`.
fn the_daemon_dispatches_nothing_until_every_run_it_found_is_compared_with_github() {
    within(async {
        let world = World::new("daemon-recover", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        let config = with_one_slot(&world);
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        let report = run::run(
            &config,
            &target,
            Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids: &mut OneId,
                sessions: None,
                shutdown: CancellationToken::new(),
            },
        )
        .await;
        assert!(
            matches!(report.outcome, Outcome::Claimed { .. }),
            "{}",
            report.text()
        );
        // A second issue, which no tick claims before the run is compared.
        let other = world.approved_with("Another thing", BODY);
        world.fake.refuse_once(
            "GET",
            &format!("/repos/{SCRATCH}/git/ref/heads/{}", work_branch(number)),
            &Refusal::new(403, &[], "Resource not accessible by integration"),
        );

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines
                    .iter()
                    .any(|line| line.contains("The run stands at the stage `human_review`"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let at = |text: &str| {
            lines
                .iter()
                .position(|line| line.contains(text))
                .unwrap_or_else(|| panic!("no line holds {text:?}: {lines:#?}"))
        };
        let failed = at("cannot be read");
        let waits = at("are not yet compared with GitHub");
        let rested = at("The run stands at the stage `human_review`");
        assert!(failed < waits && waits < rested, "{lines:#?}");
        assert_eq!(
            holding(&lines, "are not yet compared").len(),
            1,
            "{lines:#?}"
        );
        // The session started after the read, on a later tick: its stage
        // execution is the first of the run.
        let store = world.store();
        let row = store.run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::HumanReview);
        assert!(store.activity(activity(0)).unwrap().is_some());
        // The second issue is claimed, if at all, once the run has freed
        // its slot.
        if let Some(claimed) = lines
            .iter()
            .position(|line| line.contains(&format!("{SCRATCH}#{other} is claimed")))
        {
            assert!(rested < claimed, "{lines:#?}");
        }
        assert!(
            lines[..rested]
                .iter()
                .all(|line| !line.contains(&format!("#{other}"))),
            "{lines:#?}"
        );
    });
}

/// The row "Process crash" of 19.4, 8.4, INV-7: `sf daemon` built with
/// failpoints is killed with SIGKILL at each stage boundary from `claim` to
/// `publish`, within the claim after its label is added and during a
/// capture, and started again. It reaps what the kill left live, completes
/// the claim of a run left at `claim`, compares each run with GitHub, and drives the run from the start
/// of its recorded stage to `human_review`, where a daemon that was never
/// killed brings it. `fake-github` then holds what that daemon left: no
/// second ref, label change, pull request, check run or comment, and the
/// work branch holds the candidate of the row.
fn the_daemon_killed_at_each_stage_boundary_comes_to_where_it_would_have() {
    let baseline = {
        let (tx, rx) = std::sync::mpsc::channel();
        within(async {
            let world = World::new("crash-base", &[APPEND_LINE]);
            world.script(&[echo(), result(&implemented("success", &[]))]);
            let number = world.approved();
            let (ended, _) = world
                .daemon(&at_level_none(&world), standing(&world, Stage::HumanReview))
                .await;
            assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
            let comments = world.fake.comments(SCRATCH, number).len();
            tx.send((number, writes(&world), comments)).unwrap();
        });
        rx.recv().unwrap()
    };
    for (tag, failpoint, stage) in [
        ("crash-0", "add-label", Stage::Claim),
        ("crash-1", "stage-claim-implement", Stage::Implement),
        ("crash-2", "stage-implement-capture", Stage::Capture),
        ("crash-c", "capture-live", Stage::Capture),
        ("crash-3", "stage-capture-integrity", Stage::Integrity),
        ("crash-4", "stage-integrity-verify", Stage::Verify),
        ("crash-5", "stage-verify-publish", Stage::Publish),
        ("crash-6", "stage-publish-ci", Stage::Ci),
    ] {
        within(async {
            let world = World::new(tag, &[APPEND_LINE]);
            world.script(&[echo(), result(&implemented("success", &[]))]);
            let number = world.approved();
            assert_eq!(number, baseline.0, "{failpoint}");
            world.for_sf_run(number);

            let status = world
                .process(SF_DAEMON, "`sf daemon`", Some(failpoint))
                .await;

            assert_eq!(
                std::os::unix::process::ExitStatusExt::signal(&status),
                Some(9),
                "{failpoint}: {status:?}"
            );
            assert_eq!(run_row(&world).stage, stage, "{failpoint}");
            // Within a stage the kill cut off a live stage execution.
            let cut_off = !failpoint.starts_with("stage-") && stage != Stage::Claim;
            let live = world.store().live_activities().unwrap();
            assert_eq!(live.len(), usize::from(cut_off), "{failpoint}: {live:?}");

            let (ended, lines) = world
                .daemon(&at_level_none(&world), standing(&world, Stage::HumanReview))
                .await;

            assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
            // ORCH-3: what was live is reaped and abandoned, and its stage
            // starts again as a new stage execution. The first tick compared
            // the run with GitHub before the dispatch drove it.
            assert_eq!(
                holding(&lines, "reaped").len(),
                usize::from(cut_off),
                "{failpoint}: {lines:#?}"
            );
            // 8.4: the recovery completed a claim that the kill left.
            assert!(
                holding(&lines, "so it is not read").is_empty(),
                "{failpoint}: {lines:#?}"
            );
            if let Some(activity) = live.first() {
                assert!(
                    matches!(
                        world.store().activity(activity.id).unwrap().unwrap().state,
                        ActivityState::Abandoned { .. }
                    ),
                    "{failpoint}"
                );
            }
            assert!(
                holding(&lines, "are not yet compared with GitHub").is_empty(),
                "{failpoint}: {lines:#?}"
            );
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::HumanReview, "{failpoint}");
            // INV-7: what a daemon that was never killed wrote, and no more.
            assert_eq!(writes(&world), baseline.1, "{failpoint}");
            assert_eq!(requests_to(&world, "POST", "/git/refs"), 1, "{failpoint}");
            let pulls = world.fake.pull_requests(SCRATCH);
            assert_eq!(pulls.len(), 1, "{failpoint}: {pulls:?}");
            let candidate = row.candidate.unwrap().sha;
            assert_eq!(
                world.fake.branch(SCRATCH, &work_branch(number)),
                Some(candidate.0.clone()),
                "{failpoint}"
            );
            assert_eq!(row.pushed_head, Some(candidate.clone()), "{failpoint}");
            factory_checks(&world, &candidate);
            status_comment(&world, number);
            assert_eq!(
                world.fake.comments(SCRATCH, number).len(),
                baseline.2,
                "{failpoint}"
            );
        });
    }
}

/// The stage in the marker of the status comment of the issue `number`,
/// where the issue has one.
fn marker_stage(world: &World, number: u64) -> Option<String> {
    world
        .fake
        .comments(SCRATCH, number)
        .into_iter()
        .find_map(|comment| Marker::read(&comment.body))
        .map(|marker| marker.stage)
}

/// Whether the marker of the status comment of the issue `number` shows
/// `stage`, for [`World::daemon`], whose log is not read.
fn showing<'a>(world: &'a World, number: u64, stage: &'a str) -> impl Fn(&[String]) -> bool + 'a {
    move |_: &[String]| marker_stage(world, number).as_deref() == Some(stage)
}

/// The stage and the status of the row of [`RUN`], as the store writes
/// them, read from the store's file read-only, as [`events`] reads the
/// journal: the daemon holds the store's lock. `None` while there is no
/// such row, or while the file cannot be read, as while the daemon creates
/// it.
fn row_state(world: &World) -> Option<(String, String)> {
    let db = rusqlite::Connection::open_with_flags(
        world.data_dir().join(factory_store::STORE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    db.query_row(
        "SELECT stage, status FROM runs WHERE run_id = ?1",
        [RUN.0.to_be_bytes()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .ok()
}

/// The listings of the issues of the scratch repository: one opens each
/// tick of the daemon, a resync or a poll (GH-18, GH-19), as long as the
/// daemon watches that repository alone and its issues fit on one page.
/// The list of the issues that carry a stop, which each tick reads too
/// (13.7), is not one of them.
fn listings(world: &World) -> usize {
    let path = format!("/repos/{SCRATCH}/issues?");
    world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == "GET")
        .filter(|request| request.path.starts_with(&path) && !request.path.contains("labels="))
        .count()
}

/// A done condition for [`World::daemon`]: the row of [`RUN`] is as `row`
/// would have it, and the daemon has come to it. Where the row is so
/// already when the condition is made, the daemon has come to it once a
/// second tick has opened, so that the first, which compares the run with
/// GitHub and delivers what the run still owes (8.4, step 3), is over;
/// where it is not, once the log holds `said`, if there is one. Unlike the
/// marker of the status comment, which leads the row, the condition holds
/// at no daemon's start, so a restarted daemon is not shut down before its
/// recovery commits.
fn come_to<'a>(
    world: &'a World,
    row: impl Fn(&str, &str) -> bool + 'a,
    said: Option<String>,
) -> impl Fn(&[String]) -> bool + 'a {
    let holds = move || row_state(world).is_some_and(|(stage, status)| row(&stage, &status));
    // The listing that opens the second tick.
    let second_tick = holds().then(|| listings(world) + 2);
    move |lines: &[String]| {
        holds()
            && match (second_tick, &said) {
                (Some(opened), _) => listings(world) >= opened,
                (None, Some(said)) => lines.iter().any(|line| line.contains(said.as_str())),
                (None, None) => true,
            }
    }
}

/// [`come_to`] the row of [`RUN`] active at `stage`, of which a daemon
/// that drives the run there says that the run stands there once its
/// drive has landed.
fn standing(world: &World, stage: Stage) -> impl Fn(&[String]) -> bool + '_ {
    come_to(
        world,
        move |at, status| at == stage.name() && status == "active",
        Some(format!("The run stands at the stage `{}`", stage.name())),
    )
}

/// [`come_to`] the row of [`RUN`] ended as `end` ends it, which ends
/// after the final status comment (GH-4), and of which the daemon says
/// [`End::said`] once it has.
fn ended_as(world: &World, end: End) -> impl Fn(&[String]) -> bool + '_ {
    come_to(
        world,
        move |at, status| match end {
            End::Merge => at == Stage::Done.name() && status == "done",
            End::Cancel => status == "cancelled",
        },
        Some(end.said().to_owned()),
    )
}

/// How a run that the daemon brought to `human_review` ends, made on
/// `fake-github` while no daemon runs: its pull request merged with the
/// issue left open, so that `done` closes it (12.3, step 4), or its issue
/// closed, which cancels it (7.7).
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Merge,
    Cancel,
}

impl End {
    /// Makes the end on `fake-github` for the issue `number` of `world`.
    fn make(self, world: &World, number: u64) {
        match self {
            End::Merge => {
                let pull = world.fake.pull_requests(SCRATCH)[0].number;
                world
                    .fake
                    .change_pull_request(SCRATCH, pull, PullChange::MergeWithoutClosing);
            }
            End::Cancel => {
                world
                    .fake
                    .change_issue(SCRATCH, number, Some(&world.operator), Change::Close);
            }
        }
    }

    /// What the line holds in which the daemon says that the run ended.
    fn said(self) -> &'static str {
        match self {
            End::Merge => "the run is done",
            End::Cancel => "is cancelled at the stage",
        }
    }

    /// The stage in the marker of the final status comment (GH-4).
    fn marker(self) -> &'static str {
        match self {
            End::Merge => "done",
            End::Cancel => "cancelled",
        }
    }
}

/// The row "Process crash" of 19.4, 8.4, INV-7, beside the boundaries of
/// the test above: `sf daemon` built with failpoints is killed with SIGKILL
/// at the boundaries into and out of `ci`, `ready`, `human_review` and
/// `done`, and after each external write of `ready`, of `done` and of a
/// cancel, and started again. The pull request is merged, or the issue
/// closed, while no daemon runs, and the daemon that starts next finishes
/// or cancels the run with no command (7.7). `fake-github` then holds what
/// a daemon that was never killed left: no second check run, pull request
/// body, label change, review request or status comment, and a branch
/// deleted once (8.5).
fn the_daemon_killed_at_each_later_boundary_comes_to_where_it_would_have() {
    use factory_core::engine::RunStatus::{Active, Done};
    // A daemon that is never killed, for each end: it brings the run to
    // `human_review`, and the next, started after the end, finishes it.
    let baseline = |end: End| {
        let (tx, rx) = std::sync::mpsc::channel();
        within(async {
            let world = World::new(&format!("late-{}", end.marker()), &[APPEND_LINE]);
            world.script(&[echo(), result(&implemented("success", &[]))]);
            let number = world.approved();
            let config = at_level_none(&world);
            world
                .daemon(&config, standing(&world, Stage::HumanReview))
                .await;
            assert_eq!(
                marker_stage(&world, number).as_deref(),
                Some("human_review")
            );
            end.make(&world, number);

            let (ended, lines) = world.daemon(&config, ended_as(&world, end)).await;

            assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
            let row = run_row(&world);
            match end {
                End::Merge => {
                    assert_eq!((row.stage, row.status), (Stage::Done, Done));
                }
                End::Cancel => {
                    assert_eq!(row.status, factory_core::engine::RunStatus::Cancelled);
                }
            }
            assert_eq!(holding(&lines, end.said()).len(), 1, "{lines:#?}");
            let comments = world.fake.comments(SCRATCH, number).len();
            tx.send((number, writes(&world), comments)).unwrap();
        });
        rx.recv().unwrap()
    };
    let merged = baseline(End::Merge);
    let cancelled = baseline(End::Cancel);
    // Each failpoint, where its run ends, whether the kill comes before
    // the run reaches `human_review`, and the stage and the status of the
    // row that the kill leaves.
    for (tag, failpoint, end, early, left) in [
        (
            "late-0",
            "stage-ci-ready",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-1",
            "ready-manifest",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-2",
            "ready-mark",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-3",
            "ready-add-label",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-4",
            "ready-remove-label",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-5",
            "ready-request-review",
            End::Merge,
            true,
            (Stage::Ready, Active),
        ),
        (
            "late-6",
            "committed-request_review",
            End::Merge,
            true,
            (Stage::HumanReview, Active),
        ),
        (
            "late-7",
            "stage-ready-human_review",
            End::Merge,
            true,
            (Stage::HumanReview, Active),
        ),
        (
            "late-8",
            "close-issue",
            End::Merge,
            false,
            (Stage::HumanReview, Active),
        ),
        (
            "late-9",
            "committed-close_issue",
            End::Merge,
            false,
            (Stage::Done, Active),
        ),
        (
            "late-a",
            "delete-branch",
            End::Merge,
            false,
            (Stage::Done, Active),
        ),
        (
            "late-b",
            "update-status-comment",
            End::Merge,
            false,
            (Stage::Done, Active),
        ),
        (
            "late-c",
            "stage-human_review-done",
            End::Merge,
            false,
            (Stage::Done, Done),
        ),
        (
            "late-d",
            "close-pull-request",
            End::Cancel,
            false,
            (Stage::HumanReview, Active),
        ),
        (
            "late-e",
            "remove-state-label",
            End::Cancel,
            false,
            (Stage::HumanReview, Active),
        ),
        (
            "late-f",
            "update-status-comment",
            End::Cancel,
            false,
            (Stage::HumanReview, Active),
        ),
    ] {
        let baseline = match end {
            End::Merge => &merged,
            End::Cancel => &cancelled,
        };
        within(async {
            let world = World::new(tag, &[APPEND_LINE]);
            world.script(&[echo(), result(&implemented("success", &[]))]);
            let number = world.approved();
            assert_eq!(number, baseline.0, "{failpoint}");
            world.for_sf_run(number);
            let config = at_level_none(&world);
            if !early {
                world
                    .daemon(&config, standing(&world, Stage::HumanReview))
                    .await;
                assert_eq!(
                    marker_stage(&world, number).as_deref(),
                    Some("human_review"),
                    "{failpoint}"
                );
                end.make(&world, number);
            }

            let status = world
                .process(SF_DAEMON, "`sf daemon`", Some(failpoint))
                .await;

            assert_eq!(
                std::os::unix::process::ExitStatusExt::signal(&status),
                Some(9),
                "{failpoint}: {status:?}"
            );
            let row = run_row(&world);
            assert_eq!((row.stage, row.status), left, "{failpoint}");
            assert!(world.store().live_activities().unwrap().is_empty());
            if early {
                let (ended, lines) = world
                    .daemon(&config, standing(&world, Stage::HumanReview))
                    .await;
                assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
                assert!(
                    holding(&lines, "are not yet compared with GitHub").is_empty(),
                    "{failpoint}: {lines:#?}"
                );
                assert_ready(&world, number, failpoint);
                assert_eq!(
                    marker_stage(&world, number).as_deref(),
                    Some("human_review"),
                    "{failpoint}"
                );
                end.make(&world, number);
            }

            let (ended, lines) = world.daemon(&config, ended_as(&world, end)).await;

            assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
            assert!(
                holding(&lines, "are not yet compared with GitHub").is_empty(),
                "{failpoint}: {lines:#?}"
            );
            // INV-7: what a daemon that was never killed wrote, and no more.
            assert_eq!(writes(&world), baseline.1, "{failpoint}");
            assert_eq!(
                world.fake.comments(SCRATCH, number).len(),
                baseline.2,
                "{failpoint}"
            );
            assert_eq!(
                status_comment(&world, number).1.stage,
                end.marker(),
                "{failpoint}"
            );
            assert_eq!(requests_to(&world, "POST", "/git/refs"), 1, "{failpoint}");
            let pulls = world.fake.pull_requests(SCRATCH);
            assert_eq!(pulls.len(), 1, "{failpoint}: {pulls:?}");
            let candidate = run_row(&world).candidate.unwrap().sha;
            factory_checks(&world, &candidate);
            assert_eq!(marks_of_ready(&world), 1, "{failpoint}");
            let row = run_row(&world);
            let branch = work_branch(number);
            match end {
                End::Merge => {
                    assert_eq!((row.stage, row.status), (Stage::Done, Done), "{failpoint}");
                    assert_eq!(world.fake.branch(SCRATCH, &branch), None, "{failpoint}");
                    assert_eq!(
                        requests_to(&world, "DELETE", &format!("/git/refs/heads/{branch}")),
                        1,
                        "{failpoint}"
                    );
                    assert_eq!(world.fake.issue_open(SCRATCH, number), Some(false));
                    assert_eq!(
                        requests_to(&world, "PATCH", &format!("/issues/{number}")),
                        1,
                        "{failpoint}"
                    );
                }
                End::Cancel => {
                    assert_eq!(
                        row.status,
                        factory_core::engine::RunStatus::Cancelled,
                        "{failpoint}"
                    );
                    assert_eq!(pulls[0].state, PullState::Closed, "{failpoint}");
                    assert_eq!(
                        world.fake.issue_labels(SCRATCH, number),
                        Vec::<String>::new(),
                        "{failpoint}"
                    );
                }
            }
        });
    }
}

/// The row "Process crash" of 19.4, ORCH-12, 8.4: `sf daemon` killed with
/// SIGKILL during the wait at `ci`, between two polls, waits on after its
/// start. The next daemon finds the required check still missing, and once
/// it is satisfied the run goes on to `ready` and comes to `human_review`
/// with the writes of `ready` made once.
fn the_daemon_killed_during_the_ci_wait_waits_on_after_its_start() {
    within(async {
        let world = World::new("crash-ci", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        world.for_sf_run_with(number, REQUIRED);

        let status = world
            .process(SF_DAEMON, "`sf daemon`", Some("ci-wait"))
            .await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Ci);
        let head = row.pushed_head.unwrap();
        let reads = ci_reads(&world);
        assert_eq!(reads, 1);
        let mut config = world.config(REQUIRED);
        config.sandbox.level = SandboxLevel::None;
        let timer = Arc::new(Pausing::new(world.timer.clone()));
        let (polled, resume) = (timer.polled.clone(), timer.resume.clone());

        let ((ended, lines), ()) = tokio::join!(
            world.daemon_timed(&config, timer, showing(&world, number, "human_review")),
            async {
                // The first poll after the start finds the check missing.
                polled.cancelled().await;
                assert_eq!(ci_reads(&world), reads + 1);
                assert_eq!(marker_stage(&world, number).as_deref(), Some("ci"));
                world.fake.add_check_run(
                    SCRATCH,
                    &head.0,
                    test_check(ACTIONS, "completed", Some("success")),
                );
                resume.cancel();
            }
        );

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert!(
            holding(&lines, "are not yet compared with GitHub").is_empty(),
            "{lines:#?}"
        );
        // Two polls, and the read of VAL-14 at `ready`.
        assert_eq!(ci_reads(&world), reads + 3);
        assert_ready(&world, number, "ci-wait");
        assert_eq!(requests_to(&world, "POST", "/pulls"), 1);
        assert_eq!(run_row(&world).pushed_head, Some(head.clone()));
        factory_checks(&world, &head);
    });
}

/// The run of the `n`th issue of [`the_store_rebuilt_from_github_lets_a_daemon_finish_each_run`].
fn nth_run(n: u128) -> RunId {
    RunId(RUN.0 + n)
}

/// Runs `sf run` on the issue `number` as a process of its own, claiming
/// it as the run `run`, with `extra` in the operator configuration, killed
/// at `failpoint` where there is one.
async fn sf_run_as(
    world: &World,
    number: u64,
    run: RunId,
    extra: &str,
    failpoint: Option<&str>,
) -> std::process::ExitStatus {
    world.for_sf_run_with(number, extra);
    std::fs::write(world.dir.join("run_id"), run.0.to_string()).unwrap();
    world.sf_run_process(failpoint).await
}

/// 8.4, GH-8: a run whose marker stands at `ready` while its head still
/// carries `factory/review` `queued` for it is rebuilt at `ci`, and reviewed
/// again, since the store that held the verdict is lost and `ready` would
/// leave the check queued.
fn a_run_at_ready_whose_review_check_is_queued_is_rebuilt_at_ci() {
    within(async {
        let world = World::new("rebuild-review", &[APPEND_LINE]).reviewing();
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.review_script(&[echo(), turn("msg_r"), result(&review_result(&[]))]);
        // Killed once the verdict is committed, before the writes of
        // `ready`: the check is still `queued` on the head.
        let status = sf_run_as(&world, number, nth_run(0), "", Some("review-ended")).await;
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        // The marker as a `ready` cut off before its check write leaves it.
        let (body, mut marker) = status_comment(&world, number);
        marker.stage = "ready".to_owned();
        let rest = &body[body.find("\n-->\n").unwrap() + 5..];
        let comment = world
            .fake
            .comments(SCRATCH, number)
            .into_iter()
            .find(|comment| comment.body == body)
            .unwrap();
        world
            .fake
            .rewrite_comment(SCRATCH, comment.id, &format!("{}{rest}", marker.block()));
        let head = marker.head_sha.clone().unwrap();
        let check = world
            .fake
            .check_runs(SCRATCH)
            .into_iter()
            .find(|check| check.name == "factory/review")
            .unwrap();
        assert_eq!(check.head_sha.as_deref(), Some(head.as_str()));
        assert_eq!(check.status, "queued");
        for file in ["", "-wal", "-shm"] {
            let path = world
                .data_dir()
                .join(format!("{}{file}", factory_store::STORE_FILE));
            let _ = std::fs::remove_file(path);
        }
        let config = at_level_none(&world);
        world.sync_clocks();

        let report = factory_daemon::rebuild::rebuild(
            &config,
            factory_daemon::rebuild::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
            },
        )
        .await
        .unwrap();

        let rebuilt: Vec<(Stage, Stage)> = report
            .rebuilt
            .iter()
            .map(|rebuilt| (rebuilt.marked, rebuilt.stage))
            .collect();
        assert_eq!(rebuilt, [(Stage::Ready, Stage::Ci)], "{report:?}");
    });
}

/// The row "End to end" of 19.4, 8.4 step 4, GH-5b: a store that holds a run
/// at each of `ci`, `ready`, `human_review` and `merge`, and one at the
/// boundary of `claim`, is deleted. `sf rebuild` writes a store from the
/// markers, the branches and the pull requests, and names the run of the
/// other stage. A daemon on it then brings the runs at `ci` and `ready` to
/// `human_review`, and finishes all four once the human merges each pull
/// request, while `fake-github` receives no second pull request, comment,
/// label change or review request.
fn the_store_rebuilt_from_github_lets_a_daemon_finish_each_run() {
    within(async {
        let world = World::new("rebuild", &[APPEND_LINE]);
        let issues: Vec<u64> = (0..5).map(|_| world.approved()).collect();
        let [review, merge, ready, ci, claim] = issues[..] else {
            unreachable!()
        };
        // `human_review`: `sf run` rests there (ORCH-12).
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let status = sf_run_as(&world, review, nth_run(0), "", None).await;
        assert!(status.success(), "{status:?}");
        // `merge`, which a build of this milestone does not enter: the marker
        // as a build that merges would leave it.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let status = sf_run_as(&world, merge, nth_run(1), "", None).await;
        assert!(status.success(), "{status:?}");
        let (body, mut marker) = status_comment(&world, merge);
        marker.stage = "merge".to_owned();
        // GH-5b: the spend of the marker, which the fake agent does not make.
        marker.spend_usd = 3.41;
        let rest = &body[body.find("\n-->\n").unwrap() + 5..];
        let comment = world
            .fake
            .comments(SCRATCH, merge)
            .into_iter()
            .find(|comment| comment.body == body)
            .unwrap();
        world
            .fake
            .rewrite_comment(SCRATCH, comment.id, &format!("{}{rest}", marker.block()));
        // `ready`, cut off after the manifest.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let status = sf_run_as(&world, ready, nth_run(2), "", Some("ready-manifest")).await;
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        // `ci`, cut off while it waits for a required check.
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let status = sf_run_as(&world, ci, nth_run(3), REQUIRED, Some("ci-wait")).await;
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        // A run of another stage, cut off as it leaves `claim`.
        let status = sf_run_as(&world, claim, nth_run(4), "", Some("stage-claim-implement")).await;
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        // A review of the run at `human_review` on an earlier head, as one
        // that a round answered (ORCH-10).
        let (_, reviewed) = status_comment(&world, review);
        let head = reviewed.head_sha.clone().unwrap();
        world.fake.set_branch(
            SCRATCH,
            &work_branch(review),
            reviewed.base_sha.as_deref().unwrap(),
        );
        world.fake.change_pull_request(
            SCRATCH,
            reviewed.pr.unwrap(),
            PullChange::Review(&world.operator, "COMMENTED"),
        );
        world.fake.set_branch(SCRATCH, &work_branch(review), &head);
        let marked: Vec<Option<String>> = issues
            .iter()
            .map(|number| marker_stage(&world, *number))
            .collect();
        assert_eq!(
            marked,
            ["human_review", "merge", "ready", "ci", "claim"].map(|stage| Some(stage.to_owned()))
        );
        let spent: Vec<u64> = (0..4)
            .map(|n| {
                world
                    .store()
                    .run(nth_run(n))
                    .unwrap()
                    .unwrap()
                    .spend
                    .micro_usd
            })
            .collect();
        let pulls: Vec<u64> = issues[..4]
            .iter()
            .map(|number| status_comment(&world, *number).1.pr.unwrap())
            .collect();
        let comments: Vec<usize> = issues
            .iter()
            .map(|number| world.fake.comments(SCRATCH, *number).len())
            .collect();
        // The store is lost.
        for file in ["", "-wal", "-shm"] {
            let path = world
                .data_dir()
                .join(format!("{}{file}", factory_store::STORE_FILE));
            let _ = std::fs::remove_file(path);
        }
        // The run cut off at `claim`, as one at `ci` whose pull request is
        // not there.
        let (body, mut marker) = status_comment(&world, claim);
        marker.stage = "ci".to_owned();
        marker.pr = Some(999);
        marker.head_sha.clone_from(&marker.base_sha);
        let rest = &body[body.find("\n-->\n").unwrap() + 5..];
        let comment = world
            .fake
            .comments(SCRATCH, claim)
            .into_iter()
            .find(|comment| comment.body == body)
            .unwrap();
        world
            .fake
            .rewrite_comment(SCRATCH, comment.id, &format!("{}{rest}", marker.block()));
        let config = at_level_none(&world);
        world.sync_clocks();
        // A read that fails leaves the store empty (8.4).
        for _ in 0..6 {
            world.fake.refuse_once(
                "GET",
                &format!("/repos/{SCRATCH}/pulls/{}", pulls[0]),
                &Refusal::new(502, &[], "Bad Gateway"),
            );
        }
        let failed = factory_daemon::rebuild::rebuild(
            &config,
            factory_daemon::rebuild::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
            },
        )
        .await
        .unwrap_err();
        assert!(failed.contains(&format!("issue #{review}")), "{failed}");
        assert!(!world.store().holds_runs().unwrap());

        let report = factory_daemon::rebuild::rebuild(
            &config,
            factory_daemon::rebuild::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
            },
        )
        .await
        .unwrap();

        let rebuilt: Vec<(u64, RunId, Stage, Stage)> = report
            .rebuilt
            .iter()
            .map(|rebuilt| (rebuilt.number, rebuilt.run, rebuilt.marked, rebuilt.stage))
            .collect();
        assert_eq!(
            rebuilt,
            [
                (review, nth_run(0), Stage::HumanReview, Stage::HumanReview),
                (merge, nth_run(1), Stage::Merge, Stage::Merge),
                (ready, nth_run(2), Stage::Ready, Stage::Ready),
                (ci, nth_run(3), Stage::Ci, Stage::Ci),
            ]
        );
        assert_eq!(report.left.len(), 1, "{report:?}");
        assert_eq!(report.left[0].number, claim);
        assert_eq!(report.left[0].marked.as_deref(), Some("ci"));
        assert!(
            report.left[0]
                .why
                .contains("pull request #999 is not there"),
            "{report:?}"
        );
        assert!(report.text().contains("not rebuilt"), "{}", report.text());
        {
            let store = world.store();
            for (n, number) in issues[..4].iter().enumerate() {
                let row = store.run(nth_run(n as u128)).unwrap().unwrap();
                assert_eq!(row.issue.number, *number);
                assert_eq!(row.pull_request, Some(pulls[n]));
                let head = row.pushed_head.clone().unwrap();
                // ORCH-6: the engine's value holds what the columns do.
                assert_eq!(row.engine.head.as_ref(), Some(&head));
                assert_eq!(row.engine.pushed, std::iter::once(head).collect());
                assert!(row.engine.pull_request && row.engine.status_comment);
                assert_eq!(row.engine.reviews, row.review.into_iter().collect());
                assert_eq!(row.review.is_some(), *number == review, "{number}");
                // GH-5b: the spend of the marker, to the cent below.
                let spend = if *number == merge {
                    3_410_000
                } else {
                    spent[n] / 10_000 * 10_000
                };
                assert_eq!(row.spend.micro_usd, spend);
            }
            assert_eq!(store.active_runs().unwrap().len(), 4);
        }
        // A store that holds runs is not written again.
        let again = factory_daemon::rebuild::rebuild(
            &config,
            factory_daemon::rebuild::Inputs {
                api: world.fake.url(),
                timer: world.timer.clone(),
                clock: &FixedClock,
            },
        )
        .await
        .unwrap_err();
        assert!(again.contains("move it aside"), "{again}");
        let labels: Vec<_> = issues
            .iter()
            .map(|number| world.fake.label_changes(SCRATCH, *number))
            .collect();

        let first = nth_run(10);
        let (ended, lines, ()) = world
            .daemon_beside(
                &config,
                (world.timer.clone(), &FixedClock, first),
                |_: &[String]| {
                    issues[..4]
                        .iter()
                        .all(|number| marker_stage(&world, *number).as_deref() == Some("done"))
                },
                async |_| {
                    for number in [ready, ci] {
                        while marker_stage(&world, number).as_deref() != Some("human_review") {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }
                    for pull in &pulls {
                        world.fake.change_pull_request(
                            SCRATCH,
                            *pull,
                            PullChange::Review(&world.operator, "APPROVED"),
                        );
                        world
                            .fake
                            .change_pull_request(SCRATCH, *pull, PullChange::Merge);
                    }
                },
            )
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown, "{lines:#?}");
        let store = world.store();
        for n in 0..4 {
            let row = store.run(nth_run(n)).unwrap().unwrap();
            assert_eq!(
                (row.stage, row.status),
                (Stage::Done, factory_core::engine::RunStatus::Done),
                "{lines:#?}"
            );
        }
        // No run was claimed.
        assert_eq!(store.run(first).unwrap(), None);
        // INV-7: no second pull request, comment, review request or label
        // change. The runs at `ready` and `ci` took `state:in-review` once.
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 4);
        for (n, number) in issues.iter().enumerate() {
            assert_eq!(
                world.fake.comments(SCRATCH, *number).len(),
                comments[n],
                "{number}"
            );
            let changes = world.fake.label_changes(SCRATCH, *number);
            let later = &changes[labels[n].len()..];
            let expected: &[(&str, bool)] = if *number == ready || *number == ci {
                &[(IN_REVIEW, true), (IN_PROGRESS, false)]
            } else {
                &[]
            };
            let later: Vec<(&str, bool)> = later
                .iter()
                .map(|change| (change.label.as_str(), change.added))
                .collect();
            assert_eq!(later, expected, "{number}");
        }
        for pull in &pulls {
            assert_eq!(
                requests_to(
                    &world,
                    "POST",
                    &format!("/pulls/{pull}/requested_reviewers")
                ),
                1,
                "{pull}"
            );
        }
    });
}

/// The pull request's create, refused `times` times with a 502: the gateway
/// sends a request six times (GH-14), so each six end one drive with a
/// Transient failure (8.6).
fn refuse_pulls(world: &World, times: usize) {
    for _ in 0..times {
        world.fake.refuse_once(
            "POST",
            &format!("/repos/{SCRATCH}/pulls"),
            &Refusal::new(502, &[], "Bad Gateway"),
        );
    }
}

/// A `done` for [`World::daemon`] that moves `timer` past each backoff
/// once the daemon has logged that the run waits in it, so that no test
/// waits for one, and holds once `stage` shows in the log. `pulls` is the
/// count of the creates of the pull request each time that it moved on.
fn past_each_backoff<'a>(
    world: &'a World,
    stage: &'a str,
    pulls: &'a std::sync::Mutex<Vec<usize>>,
) -> impl Fn(&[String]) -> bool + 'a {
    move |lines: &[String]| {
        let waits = holding(lines, "in its backoff until").len();
        let mut pulls = pulls.lock().unwrap();
        if waits > pulls.len() {
            pulls.push(requests_to(world, "POST", "/pulls"));
            world.timer.advance(Duration::from_secs(301));
            // GitHub's clock moves with the host's, so that a token of the
            // App made after the backoff is no token from the future.
            world.sync_clocks();
        }
        lines
            .iter()
            .any(|line| line.contains(&format!("The run stands at the stage `{stage}`")))
    }
}

/// 8.6, ORCH-3, the row "Process crash" of 19.4: a call that meets a
/// Transient failure after the gateway's own attempts, twice, is made again
/// after a backoff, the second longer than the first, and the run goes on
/// when it succeeds: no round and no failure is counted, and the run keeps
/// its stage meanwhile and is not driven before the time on its row. The
/// write that failed holds its retry state in the outbox (18.1). The clock
/// is the test's, and nothing waits for real.
fn a_transient_failure_backs_off_and_the_run_goes_on_when_the_call_succeeds() {
    within(async {
        let world = World::new("backoff", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.approved();
        let config = at_level_none(&world);
        refuse_pulls(&world, 12);
        let pulls = std::sync::Mutex::new(Vec::new());

        let (ended, lines) = world
            .daemon(&config, past_each_backoff(&world, "human_review", &pulls))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let failed = holding(&lines, "met a Transient failure");
        assert_eq!(failed.len(), 2, "{lines:#?}");
        // At a jitter of 0.5: three quarters of 32 s, then of 64 s, since
        // the write's own count goes on.
        assert!(
            failed[0].contains("did not end, 1 in a row"),
            "{}",
            failed[0]
        );
        assert!(failed[0].contains("backs off for 24 s"), "{}", failed[0]);
        assert!(
            failed[1].contains("did not end, 2 in a row"),
            "{}",
            failed[1]
        );
        assert!(failed[1].contains("backs off for 48 s"), "{}", failed[1]);
        for line in &failed {
            assert!(line.contains("It keeps the stage `publish`"), "{line}");
            assert!(line.contains("no round and no failure counted"), "{line}");
        }
        // Not driven before the time: no create was sent in the backoff.
        assert_eq!(*pulls.lock().unwrap(), [6, 12]);
        assert_eq!(requests_to(&world, "POST", "/pulls"), 13);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        assert_eq!(row.engine.backoff, None);
        assert_eq!(row.engine.restarts, 0);
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        let armed: Vec<Value> = events(&world)
            .into_iter()
            .filter(|(kind, _)| kind == "transient_failed")
            .map(|(_, detail)| detail)
            .collect();
        assert_eq!(armed.len(), 2);
        for (detail, failures) in armed.iter().zip([1, 2]) {
            assert_eq!(detail["write"], "upsert_pull_request");
            assert_eq!(detail["failures"], failures);
        }
        assert_eq!(event_count(&world, "timer_fired"), 2);
        assert!(world.store().pending_writes(RUN).unwrap().is_empty());
    });
}

/// 8.6: a read that meets a Transient failure twice while the run stays at
/// `ci`, the read of ORCH-9 of the wait each time, backs off longer the
/// second time: the count lives on the row, and the commit of the stage in
/// between, the edit of the status comment at the start of the drive, does
/// not end it. The run goes on to
/// `human_review` once the read succeeds.
fn a_read_that_fails_twice_at_one_stage_backs_off_longer_the_second_time() {
    within(async {
        let world = World::new("backoff-read", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.approved();
        let config = at_level_none(&world);
        // Six that fail the wait's read; one that the reconcile's read after
        // the backoff gets; six that fail the wait's read again, after the
        // drive committed the edit of the status comment at `ci`.
        // The pull request is #3: the dashboard issue of the first tick
        // took #2 (15.5).
        let reviews = format!("/repos/{SCRATCH}/pulls/3/reviews");
        let refusal = Refusal::new(503, &[], "Service Unavailable");
        for passed in [0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0] {
            world.fake.refuse_after("GET", &reviews, passed, &refusal);
        }
        let pulls = std::sync::Mutex::new(Vec::new());

        let (ended, lines) = world
            .daemon(&config, past_each_backoff(&world, "human_review", &pulls))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let failed = holding(&lines, "met a Transient failure");
        assert_eq!(failed.len(), 2, "{lines:#?}");
        assert!(
            failed[0].contains("did not end, 1 in a row"),
            "{}",
            failed[0]
        );
        assert!(failed[0].contains("backs off for 24 s"), "{}", failed[0]);
        assert!(
            failed[1].contains("did not end, 2 in a row"),
            "{}",
            failed[1]
        );
        assert!(failed[1].contains("backs off for 48 s"), "{}", failed[1]);
        for line in &failed {
            assert!(line.contains("It keeps the stage `ci`"), "{line}");
        }
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds, factory_core::engine::Rounds::default());
        assert_eq!(row.engine.backoff, None);
        assert_eq!(row.deadline, None);
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
    });
}

/// 8.6, ORCH-3, the row "Process crash" of 19.4: a daemon killed with
/// SIGKILL during a backoff leaves it on the row, and the write that failed
/// pending with its retry state. The daemon that starts arms it again from
/// the store, drives the run only after its time, and the run goes on to
/// `human_review` with one pull request.
fn the_daemon_killed_during_a_backoff_arms_it_again_at_its_start() {
    within(async {
        let world = World::new("backoff-killed", &[APPEND_LINE]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let number = world.approved();
        world.for_sf_run(number);
        refuse_pulls(&world, 6);

        let status = world
            .process(SF_DAEMON, "`sf daemon`", Some("backoff"))
            .await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::Publish);
        let backoff = row.engine.backoff.unwrap();
        assert_eq!(backoff.failures, 1);
        let until = backoff.until.unwrap();
        let pending = world.store().pending_writes(RUN).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].retry.attempts, 1);
        assert_eq!(pending[0].retry.not_before, Some(until));
        assert_eq!(requests_to(&world, "POST", "/pulls"), 6);
        let config = at_level_none(&world);
        let pulls = std::sync::Mutex::new(Vec::new());

        let (ended, lines) = world
            .daemon(&config, past_each_backoff(&world, "human_review", &pulls))
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        let rearmed = holding(&lines, "which is armed again from the store");
        assert_eq!(rearmed.len(), 1, "{lines:#?}");
        assert!(rearmed[0].contains("backs off until"), "{}", rearmed[0]);
        assert!(holding(&lines, "met a Transient failure").is_empty());
        assert_eq!(*pulls.lock().unwrap(), [6]);
        assert_eq!(requests_to(&world, "POST", "/pulls"), 7);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.engine.backoff, None);
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        assert!(world.store().pending_writes(RUN).unwrap().is_empty());
    });
}

/// The `ci` wait of a daemon, stopped once it has made its first poll, and
/// a second daemon started after `later` on the test's clock: its log, and
/// the polls of the wait that it made.
async fn ci_wait_across_a_restart(tag: &str, later: Duration) -> (World, Vec<String>, Value) {
    let world = World::new(tag, &[APPEND_LINE]);
    world.script(&[echo(), result(&implemented("success", &[]))]);
    world.approved();
    let mut config = world.config(REQUIRED);
    config.sandbox.level = SandboxLevel::None;
    let timer = Arc::new(Pausing::new(world.timer.clone()));
    let polled = timer.polled.clone();
    let (ended, _) = world
        .daemon_timed(&config, timer, |_| polled.is_cancelled())
        .await;
    assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
    let row = run_row(&world);
    assert_eq!(row.stage, Stage::Ci);
    // 8.2: armed on the row at the first poll, the push and the write of
    // the pull request before it.
    let deadline = row.deadline.unwrap();
    let armed = event(&world, "deadline_armed");
    assert_eq!(armed["deadline"], deadline.0);
    assert_eq!(armed["timeout_secs"], CI_TIMEOUT);
    // The paused sleep moved the clock 30 s on already.
    let now = run::timestamp_of(world.timer.wall());
    let left = deadline.0 - now.0;
    assert!(left <= (CI_TIMEOUT - 30) * 1_000, "{deadline:?} {now:?}");
    assert!(left >= (CI_TIMEOUT - 35) * 1_000, "{deadline:?} {now:?}");
    world.timer.advance(later);
    world.sync_clocks();

    let (ended, lines) = world
        .daemon(&config, |lines| {
            lines.iter().any(|line| line.contains("still missing"))
        })
        .await;

    assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
    assert_eq!(run_row(&world).stage, Stage::Ci);
    let concluded = event(&world, "checks_concluded");
    assert_eq!(concluded["conclusion"], "missing");
    (world, lines, concluded)
}

/// 8.2, ORCH-3, ORCH-12: the daemon that starts during the `ci` wait arms
/// its deadline again from the row, and the wait ends there: 60 s after the
/// first poll, of a wait of 90 s, one more poll at the start and one at the
/// end, and not three after the start, as a `sf run` would make.
/// The first daemon's paused sleep moved the clock 30 s, and the test 30
/// s more.
fn the_ci_wait_ends_at_its_deadline_across_a_restart() {
    within(async {
        let (world, lines, concluded) =
            ci_wait_across_a_restart("ci-deadline", Duration::from_secs(30)).await;

        let rearmed = holding(&lines, "which is armed again from the store");
        assert_eq!(rearmed.len(), 1, "{lines:#?}");
        assert!(
            rearmed[0].contains("the `ci` wait of run"),
            "{}",
            rearmed[0]
        );
        assert_eq!(concluded["polls"], 2);
        let sleeps = world.timer.sleeps();
        let polls: Vec<&Duration> = sleeps
            .iter()
            .filter(|sleep| **sleep > Duration::from_secs(20))
            .collect();
        // One sleep of the first daemon before its pause, and one of the
        // second: the rest of the wait.
        assert_eq!(polls.len(), 2, "{sleeps:?}");
        assert!(*polls[1] < Duration::from_secs(30), "{sleeps:?}");
    });
}

/// 8.2, ORCH-3: a deadline of the `ci` wait that passed while no daemon
/// ran is due at the start: one poll, and the wait ends.
fn a_ci_deadline_that_passed_while_no_daemon_ran_is_due_at_the_start() {
    within(async {
        let (_world, lines, concluded) =
            ci_wait_across_a_restart("ci-passed", Duration::from_secs(600)).await;

        let due = holding(&lines, "which passed while no daemon ran, so it is due now");
        assert_eq!(due.len(), 1, "{lines:#?}");
        assert!(due[0].contains("the `ci` wait of run"), "{}", due[0]);
        assert_eq!(concluded["polls"], 1);
    });
}

/// SEC-7: at the level `process`, below `hardened`, the daemon given the
/// fake agent claims no issue and says so once.
fn below_hardened_the_daemon_claims_nothing_with_the_fake_agent() {
    within(async {
        let world = World::new("daemon-process", &[]);
        let number = world.approved();
        let config = world.config("");

        let (ended, lines) = world
            .daemon(&config, |lines| {
                lines.iter().any(|line| line.contains("SEC-7"))
            })
            .await;

        assert_eq!(ended, factory_daemon::daemon::Ended::ShutDown);
        assert_eq!(holding(&lines, "SEC-7").len(), 1, "{lines:#?}");
        assert!(holding(&lines, "claimed").is_empty(), "{lines:#?}");
        assert!(world.store().active_runs().unwrap().is_empty());
        assert_eq!(
            world.fake.issue_labels(SCRATCH, number),
            ["state:ready".to_owned()]
        );
        assert!(writes(&world).is_empty(), "{:?}", writes(&world));
    });
}

/// A run at rest in `human_review` whose sessions each append a line, so
/// that a round has a tree of its own: the world, the issue, the pull
/// request and the head that the factory pushed.
async fn in_review(tag: &str) -> (World, u64, u64, Sha) {
    let world = World::new(tag, &[APPEND_LINE]);
    let number = world.approved();
    world.script(&[echo(), result(&implemented("success", &[]))]);
    let report = world.run(&world.config(""), number).await;
    let Outcome::Published { published, .. } = &report.outcome else {
        panic!("{:?}\n{}", report.outcome, report.text());
    };
    assert_eq!(run_row(&world).stage, Stage::HumanReview);
    let head = run_row(&world).pushed_head.unwrap();
    (world, number, published.pull_request, head)
}

/// The text of a review that requests changes, and of its line comment.
const REVIEW_BODY: &str = "Please rename the function.";
const LINE_COMMENT: &str = "Name it `make`.";

/// Submits a review of the operator that requests changes on `pull`, with
/// [`REVIEW_BODY`] or `body`, a line comment of the operator's,
/// [`LINE_COMMENT`] or `comment`, and one of a bot's, which is no
/// authorised actor.
fn request_changes(world: &World, pull: u64, body: Option<&str>) {
    request_changes_with(world, pull, body, None);
}

fn request_changes_with(world: &World, pull: u64, body: Option<&str>, comment: Option<&str>) {
    let bot = Actor::bot("other-app", 4_242);
    let comments = [
        LineComment {
            user: &world.operator,
            path: "src/new.rs",
            line: Some(1),
            body: comment.unwrap_or(LINE_COMMENT),
        },
        LineComment {
            user: &bot,
            path: "src/new.rs",
            line: Some(1),
            body: "A note of a bot.",
        },
    ];
    world.fake.change_pull_request(
        SCRATCH,
        pull,
        PullChange::Submit(Submitted {
            user: &world.operator,
            state: "CHANGES_REQUESTED",
            body: body.unwrap_or(REVIEW_BODY),
            comments: &comments,
        }),
    );
}

/// ORCH-10, ORCH-12, PR-1, 7.2, 7.6: the `sf run` that finds a review of
/// the operator's that requests changes returns the run to `implement` with
/// the review as feedback, its line comments of authorised actors alone,
/// and the human counter one higher, the review's id on the row; and starts
/// the session itself. The round publishes to the same branch and pull
/// request. Run again, the review whose id the row holds starts no second
/// round, and a later one does.
fn a_review_that_requests_changes_starts_a_round_that_publishes_to_the_same_pull_request() {
    within(async {
        let (world, number, pull, head) = in_review("review-round").await;
        // A bot's review that requests changes starts nothing (PR-2).
        let bot = Actor::bot("other-app", 4_242);
        world.fake.change_pull_request(
            SCRATCH,
            pull,
            PullChange::Review(&bot, "CHANGES_REQUESTED"),
        );
        request_changes(&world, pull, None);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.sync_clocks();

        let report = world.run(&world.config(""), number).await;

        let Outcome::Published { published, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(published.pull_request, pull);
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds.human, 1);
        assert_eq!(row.rounds.ci, 0);
        let round = events_of(&world, "review_round");
        assert_eq!(round.len(), 1, "{round:?}");
        assert_eq!(round[0]["rest"], "returned");
        let review = ReviewId(round[0]["review"].as_u64().unwrap());
        assert_eq!(row.review, Some(review));
        // ORCH-10, step 1: the feedback, named by the next number.
        let dirs = world.run_dir();
        assert_eq!(round[0]["feedback"], "3-human_review.md");
        let text = std::fs::read_to_string(dirs.feedback().join("3-human_review.md")).unwrap();
        for part in [
            &format!("published, `{}`: the review {}", head.0, review.0),
            REVIEW_BODY,
            LINE_COMMENT,
            "`src/new.rs`, line 1, by",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("A note of a bot."), "{text}");
        // The session that this `sf run` started had it in its handoff.
        let given = prompts(&dirs);
        assert_eq!(given.len(), 2, "{given:?}");
        assert!(
            given[1].contains("<<<BEGIN feedback handoff/feedback/3-human_review.md"),
            "{given:?}"
        );
        // ORCH-10, step 2: the label of 7.2, which `ready` set again.
        assert_eq!(round[0]["label"]["removed"], json!([IN_REVIEW]));
        assert_eq!(changes_of(&world, number, IN_REVIEW), [true, false, true]);
        // 7.6: on top of the published head, to the same branch and pull
        // request.
        let second = row.pushed_head.clone().unwrap();
        assert_ne!(second, head);
        let parent = git(&dirs.host_git(), &["rev-parse", &format!("{}^", second.0)]);
        assert_eq!(parent.trim(), head.0);
        assert_eq!(
            world.fake.branch(SCRATCH, &work_branch(number)),
            Some(second.0.clone())
        );
        assert_eq!(world.fake.pull_requests(SCRATCH).len(), 1);
        assert_eq!(requests_to(&world, "POST", "/pulls"), 1);
        let (_, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "human_review");
        assert_eq!(marker.rounds.human, 1);

        // Run again: the same review starts no second round.
        let again = world.run(&world.config(""), number).await;
        assert!(
            matches!(again.outcome, Outcome::Waiting { .. }),
            "{:?}\n{}",
            again.outcome,
            again.text()
        );
        assert_eq!(run_row(&world).rounds.human, 1);
        assert_eq!(prompts(&dirs).len(), 2);

        // A later review that requests changes starts the next round.
        request_changes(&world, pull, Some("One more thing."));
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.sync_clocks();
        world.run(&world.config(""), number).await;
        let row = run_row(&world);
        assert_eq!(row.rounds.human, 2);
        assert_ne!(row.review, Some(review));
        assert_eq!(prompts(&dirs).len(), 3);
    });
}

/// PR-1, PR-2: a review that requests changes by a bot or by an account
/// without the permission to write, and one of the operator's that only
/// comments, start no round: the run waits.
fn a_review_that_starts_no_round_leaves_the_run_waiting() {
    for case in ["bot", "reader", "commented"] {
        within(async {
            let (world, number, pull, _) = in_review(&format!("review-no-{case}")).await;
            match case {
                "bot" => {
                    let bot = Actor::bot("other-app", 4_242);
                    world.fake.change_pull_request(
                        SCRATCH,
                        pull,
                        PullChange::Review(&bot, "CHANGES_REQUESTED"),
                    );
                }
                "reader" => {
                    let reader = Actor::user("a-reader", 4_343);
                    world.fake.change_pull_request(
                        SCRATCH,
                        pull,
                        PullChange::Review(&reader, "CHANGES_REQUESTED"),
                    );
                }
                _ => {
                    world.fake.change_pull_request(
                        SCRATCH,
                        pull,
                        PullChange::Review(&world.operator, "COMMENTED"),
                    );
                }
            }

            let report = world.run(&world.config(""), number).await;

            assert!(
                matches!(report.outcome, Outcome::Waiting { .. }),
                "{case}: {:?}\n{}",
                report.outcome,
                report.text()
            );
            let row = run_row(&world);
            assert_eq!(row.rounds.human, 0, "{case}");
            assert_eq!(row.review, None, "{case}");
            assert_eq!(prompts(&world.run_dir()).len(), 1, "{case}");
            assert!(events_of(&world, "review_round").is_empty(), "{case}");
        });
    }
}

/// SEC-13, ORCH-11: a review whose body or line comment holds the value of
/// the scan reaches no session and no text for GitHub: the run stops in
/// `human_review`, the report names the place and never the value, and no
/// round starts. The next `sf run` stops again until the value is gone.
fn a_review_that_holds_the_value_of_the_scan_stops_the_run() {
    within(async {
        let (world, number, pull, _) = in_review("review-hit").await;
        let body = format!("Use {TOKEN} here.");
        request_changes(&world, pull, Some(&body));

        let report = world.run(&world.config(""), number).await;

        let Outcome::Withheld { places, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(places, &["the body of the review"]);
        assert_ne!(report.exit_code(), ExitCode::SUCCESS);
        assert_eq!(json(&report)["reason"], "review_hit");
        let text = report.text();
        assert!(!text.contains(TOKEN), "{text}");
        assert!(text.contains("Edit the value out of the review"), "{text}");
        let row = run_row(&world);
        assert_eq!(row.stage, Stage::HumanReview);
        assert_eq!(row.rounds.human, 0);
        assert_eq!(row.review, None);
        assert_eq!(row.hit, None);
        assert!(
            !world
                .run_dir()
                .feedback()
                .join("3-human_review.md")
                .exists()
        );
        assert_eq!(prompts(&world.run_dir()).len(), 1);
        let (comment, marker) = status_comment(&world, number);
        assert_eq!(marker.stage, "human_review");
        assert!(comment.contains("Last error"), "{comment}");
        assert!(comment.contains("the body of the review"), "{comment}");
        assert!(!comment.contains(TOKEN), "{comment}");
        assert_eq!(events_of(&world, "review_round")[0]["rest"], "withheld");

        // ORCH-11: run again, it stops again.
        let again = world.run(&world.config(""), number).await;
        assert!(
            matches!(again.outcome, Outcome::Withheld { .. }),
            "{:?}",
            again.outcome
        );
    });
}

/// SEC-13, ORCH-11: a line comment that holds the value is named by its
/// path; once the operator edits the value out of the review, the next `sf
/// run` starts the round, since the stop recorded no hit.
fn a_review_whose_value_is_edited_out_starts_the_round() {
    within(async {
        let (world, number, pull, _) = in_review("review-edit").await;
        let comment = format!("Set it to {TOKEN}.");
        request_changes_with(&world, pull, None, Some(&comment));

        let report = world.run(&world.config(""), number).await;

        let Outcome::Withheld { places, review, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(places, &["a line comment of the review on `src/new.rs`"]);
        let review = *review;

        world
            .fake
            .edit_review(SCRATCH, pull, review, None, &[(0, LINE_COMMENT)]);
        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.sync_clocks();
        let again = world.run(&world.config(""), number).await;

        assert!(
            matches!(again.outcome, Outcome::Published { .. }),
            "{:?}\n{}",
            again.outcome,
            again.text()
        );
        let row = run_row(&world);
        assert_eq!(row.rounds.human, 1);
        assert_eq!(row.review, Some(ReviewId(review)));
        let text =
            std::fs::read_to_string(world.run_dir().feedback().join("3-human_review.md")).unwrap();
        assert!(text.contains(LINE_COMMENT), "{text}");
    });
}

/// ORCH-10, 19.4: `sf run` killed after the feedback of a review, and again
/// after its label, comes to the return again, and the counter moves once.
fn killed_between_the_steps_of_a_review_return_moves_the_counter_once() {
    within(async {
        let (world, number, pull, _) = in_review("review-kret").await;
        request_changes(&world, pull, None);
        world.for_sf_run(number);

        world.sf_run_process(Some("review-return-feedback")).await;

        let dirs = world.run_dir();
        assert!(dirs.feedback().join("3-human_review.md").exists());
        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::HumanReview);
            assert_eq!((row.rounds.human, row.review), (0, None));
        }

        world.sf_run_process(Some("review-return-label")).await;

        {
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::HumanReview);
            assert_eq!((row.rounds.human, row.review), (0, None));
            let labels = world.fake.issue_labels(SCRATCH, number);
            assert!(!labels.iter().any(|label| label == IN_REVIEW), "{labels:?}");
        }

        world.script(&[echo(), result(&implemented("success", &[]))]);
        world.sync_clocks();
        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{:?}\n{}",
            report.outcome,
            report.text()
        );
        let row = run_row(&world);
        assert_eq!(row.rounds.human, 1);
        assert!(row.review.is_some());
        // The label changed once, by the run that was killed after it.
        assert_eq!(requests_to(&world, "DELETE", "in-review"), 1);
    });
}

/// ORCH-9: a title or a body changed after the pull request is ready is
/// noted in the status comment, and the run goes on to its test-merge.
fn a_changed_body_after_ready_is_noted_and_the_run_waits() {
    within(async {
        let (world, number, _) = published("review-edited").await;
        world.fake.change_issue(
            SCRATCH,
            number,
            Some(&world.operator),
            Change::Body("A body that the operator changed."),
        );

        let report = world.run(&world.config(""), number).await;

        let Outcome::Waiting { edited, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert!(edited);
        assert_eq!(report.exit_code(), ExitCode::SUCCESS);
        let (body, _) = status_comment(&world, number);
        assert!(
            body.contains("changed after the pull request was ready"),
            "{body}"
        );
    });
}

/// 7.7, ORCH-9: a closed issue cancels a published run. The cancel closes
/// the pull request and takes from the issue the state label that the run
/// had set, `state:in-review` for a run in `human_review`, each once
/// also where `sf run` was killed after either and run again (ORCH-7).
fn a_cancel_closes_the_pull_request_and_takes_the_state_label() {
    for failpoint in [None, Some("close-pull-request"), Some("remove-state-label")] {
        within(async {
            let tag = failpoint.map_or("cancel", |name| &name[..6]);
            let (world, number, pull) = published(&format!("c-{tag}")).await;
            world
                .fake
                .change_issue(SCRATCH, number, Some(&world.operator), Change::Close);
            if let Some(name) = failpoint {
                world.for_sf_run(number);
                let status = world.sf_run_process(Some(name)).await;
                assert_eq!(
                    std::os::unix::process::ExitStatusExt::signal(&status),
                    Some(9),
                    "{name}: {status:?}"
                );
                assert_eq!(
                    run_row(&world).status,
                    factory_core::engine::RunStatus::Active,
                    "{name}"
                );
            }

            let report = world.run(&world.config(""), number).await;

            let Outcome::Cancelled {
                pull_request,
                removed,
                ..
            } = &report.outcome
            else {
                panic!("{failpoint:?}: {:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*pull_request, Some(pull));
            assert_eq!(report.exit_code(), ExitCode::SUCCESS);
            let pulls = world.fake.pull_requests(SCRATCH);
            assert_eq!(pulls[0].state, PullState::Closed, "{failpoint:?}");
            assert_eq!(pulls[0].labels, ["factory:origin"], "{failpoint:?}");
            assert_eq!(
                world.fake.issue_labels(SCRATCH, number),
                Vec::<String>::new(),
                "{failpoint:?}"
            );
            if failpoint != Some("remove-state-label") {
                assert_eq!(removed, &["state:in-review".to_owned()]);
            }
            // The manifest of `ready`, and the close.
            assert_eq!(
                requests_to(&world, "PATCH", &format!("/pulls/{pull}")),
                2,
                "{failpoint:?}"
            );
            assert_eq!(
                requests_to(&world, "DELETE", "/labels/state%3Ain-progress"),
                1,
                "{failpoint:?}"
            );
            let row = run_row(&world);
            assert_eq!(row.status, factory_core::engine::RunStatus::Cancelled);
            assert_eq!(row.stage, Stage::HumanReview);
            // GH-4: the final status comment, with the terminal marker.
            assert_eq!(
                status_comment(&world, number).1.stage,
                "cancelled",
                "{failpoint:?}"
            );
            let text = report.text();
            assert!(
                text.contains(&format!("closed: pull request #{pull}")),
                "{text}"
            );
            // The writes of the cancel are effects after the last stage
            // execution of the run, so no effect id repeats an activity's.
            if failpoint.is_none() {
                let activities = world.store().activities(RUN).unwrap();
                let last = activities.last().unwrap().id.seq;
                let close = events(&world)
                    .into_iter()
                    .find(|(kind, detail)| {
                        kind == "write_completed" && detail["write"] == "close_pull_request"
                    })
                    .unwrap()
                    .1;
                assert_eq!(close["effect"], last + 1);
            }
        });
    }
}

/// ORCH-9, ORCH-11: a pull request closed by a human without a merge stops
/// the run at its stage, and nothing is written.
fn a_pull_request_closed_without_a_merge_stops_the_run() {
    within(async {
        let (world, number, pull) = published("pr-closed").await;
        world
            .fake
            .change_pull_request(SCRATCH, pull, PullChange::Close);
        let written = writes(&world);

        let report = world.run(&world.config(""), number).await;

        let Outcome::Found { stage, found, .. } = &report.outcome else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::HumanReview);
        assert_eq!(found, &run::Found::PullRequestClosed { number: pull });
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        assert_eq!(writes(&world), written);
        assert_eq!(run_row(&world).stage, Stage::HumanReview);
    });
}

/// ORCH-9, D-63: a pull request that GitHub answers the App with
/// `404 Not Found` is no merged one and none that the cancel can close. A
/// closed issue or `state:triage` cancels the run, which leaves the pull
/// request as it is and takes the state label; the report names it.
fn a_cancel_passes_over_a_pull_request_that_github_does_not_give() {
    for change in [Change::Close, Change::Label("state:triage")] {
        within(async {
            let (world, number, pull) = published("pr-gone-cancel").await;
            world
                .fake
                .change_issue(SCRATCH, number, Some(&world.operator), change);
            world.fake.refuse_once(
                "GET",
                &format!("/repos/{SCRATCH}/pulls/{pull}"),
                &Refusal::new(404, &[], "Not Found"),
            );
            let reviews = format!("/pulls/{pull}/reviews");
            let read = requests_to(&world, "GET", &reviews);

            let report = world.run(&world.config(""), number).await;

            let Outcome::Cancelled {
                pull_request,
                unreadable,
                removed,
                ..
            } = &report.outcome
            else {
                panic!("{:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*pull_request, None);
            assert_eq!(*unreadable, Some(pull));
            assert_eq!(removed, &["state:in-review".to_owned()]);
            assert_eq!(report.exit_code(), ExitCode::SUCCESS);
            // The manifest of `ready` alone: no close was sent.
            assert_eq!(requests_to(&world, "PATCH", &format!("/pulls/{pull}")), 1);
            assert_eq!(requests_to(&world, "GET", &reviews), read);
            let row = run_row(&world);
            assert_eq!(row.status, factory_core::engine::RunStatus::Cancelled);
            assert_eq!(status_comment(&world, number).1.stage, "cancelled");
            let text = report.text();
            assert!(
                text.contains(&format!("left: pull request #{pull}")),
                "{text}"
            );
            assert_eq!(json(&report)["unreadable"], pull);
        });
    }
}

/// ORCH-9, D-63: without a cancel, a pull request that GitHub answers the
/// App with `404 Not Found` fails the read: the run keeps its stage, nothing
/// is written, and the report names the cancel as the way on.
fn a_pull_request_that_github_does_not_give_stops_the_run() {
    within(async {
        let (world, number, pull) = published("pr-gone").await;
        world.fake.refuse_once(
            "GET",
            &format!("/repos/{SCRATCH}/pulls/{pull}"),
            &Refusal::new(404, &[], "Not Found"),
        );
        let written = writes(&world);

        let report = world.run(&world.config(""), number).await;

        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        let text = report.text();
        assert!(
            text.contains(&format!("pull request #{pull} cannot be read")),
            "{text}"
        );
        assert!(text.contains("apply `state:triage`"), "{text}");
        assert_eq!(writes(&world), written);
        let row = run_row(&world);
        assert_eq!(
            (row.stage, row.status),
            (Stage::HumanReview, factory_core::engine::RunStatus::Active)
        );
    });
}

/// GH-22, 8.6, ORCH-11: a push that GitHub refuses stops the run with the
/// lines that git printed from the remote, which name the rule; nothing is
/// published, and the run keeps the stage `publish`. Once the cause is gone,
/// the next `sf run` publishes.
fn a_push_that_github_refuses_stops_the_run_with_its_lines() {
    within(async {
        let world = World::new("pub-ref", &[ADD_FILE]).over_http();
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);
        let rule = format!(
            "GH013: Repository rule violations found for refs/heads/{}.",
            work_branch(number)
        );
        world
            .fake
            .refuse_push(SCRATCH, &[&rule, "- Cannot update this protected ref."])
            .unwrap();
        let config = world.config("");

        let report = world.run(&config, number).await;

        let Outcome::Stopped {
            stage,
            stop: run::WriteStop::PushRefused { lines, .. },
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*stage, Stage::Publish);
        assert_eq!(lines[0], rule, "{lines:?}");
        assert_eq!(lines[1], "- Cannot update this protected ref.", "{lines:?}");
        assert!(
            lines.last().unwrap().contains("[remote rejected]"),
            "{lines:?}"
        );
        assert_eq!(report.exit_code(), ExitCode::FAILURE);
        let text = report.text();
        assert!(text.contains("GitHub refused the push"), "{text}");
        assert!(text.contains(&rule), "{text}");
        assert_eq!(
            world.fake.branch(SCRATCH, &work_branch(number)),
            Some(world.head.clone())
        );
        assert_eq!(world.fake.pull_requests(SCRATCH), []);
        assert_eq!(run_row(&world).stage, Stage::Publish);

        // ORCH-11: the cause removed, `sf run` starts `publish` over.
        let again = world.run(&config, number).await;
        assert!(
            matches!(again.outcome, Outcome::Published { .. }),
            "{}",
            again.text()
        );
    });
}

/// 13.5: the installation token reaches `git push` through the credential
/// helper of `sf` alone. Every git command of the host and the helper dump
/// their arguments and environment while they run, and no token is in what
/// they dumped; the push carried the token to `fake-github`.
fn the_installation_token_reaches_the_push_through_the_credential_helper_alone() {
    within(async {
        let world = World::new("pub-tok", &[ADD_FILE]).over_http();
        let number = world.approved();
        world.script(&[echo(), result(&implemented("success", &[]))]);

        let report = world.run(&world.config(""), number).await;

        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{}",
            report.text()
        );
        let dump = std::fs::read_to_string(world.dump()).unwrap();
        assert!(dump.contains("argv: -c"), "{dump}");
        assert!(dump.contains(" push --porcelain"), "{dump}");
        assert!(
            dump.contains(&format!(" {} ", factory_daemon::credential::SUBCOMMAND)),
            "{dump}"
        );
        let issued = world.fake.issued();
        assert!(!issued.is_empty());
        for token in issued {
            assert!(!dump.contains(&token.token), "the dump holds a token");
        }
        let pushes: Vec<_> = world
            .fake
            .requests()
            .into_iter()
            .filter(|request| request.path.ends_with("/git-receive-pack"))
            .collect();
        assert!(!pushes.is_empty());
        assert!(
            pushes
                .iter()
                .all(|push| push.credential == factory_testkit::fake_github::Credential::Token),
            "{pushes:?}"
        );
    });
}

/// SEC-13, 19.4: an issue whose title holds the value, one whose outcome
/// does, and a result whose evidence does (11.6), each stop their run at
/// the write of the pull request, which
/// `fake-github` does not receive; a result whose follow-up holds it in its
/// title or its body stops the run at the write of the follow-ups, before
/// the pull request (6.5). The candidate holds no hit and was pushed
/// before it. The report names the place and holds the value nowhere, and a
/// run that the hit stopped starts no stage when `sf run` is run again.
fn a_value_in_the_title_or_the_outcome_stops_the_write_of_the_pull_request() {
    let in_outcome = BODY.replace("It works.", &format!("It works with {TOKEN}."));
    let mut in_evidence = implemented("success", &[]);
    in_evidence["criteria"][0]["evidence"] = json!(format!("tests::it, run with {TOKEN}"));
    let follow_up_title = format!("Leak {TOKEN}");
    let in_follow_up_title = implemented_with_follow_ups(&["Fine", &follow_up_title]);
    let mut in_follow_up_body = implemented_with_follow_ups(&["Fine"]);
    in_follow_up_body["follow_ups"][0]["body"] = json!(format!("Run with {TOKEN}."));
    for (tag, title, body, implemented, place) in [
        (
            "hit-fut",
            "Do the thing".to_owned(),
            BODY.to_owned(),
            in_follow_up_title,
            "the title of follow-up issue 1",
        ),
        (
            "hit-fub",
            "Do the thing".to_owned(),
            BODY.to_owned(),
            in_follow_up_body,
            "the body of follow-up issue 0",
        ),
        (
            "hit-ttl",
            format!("Do the thing {TOKEN}"),
            BODY.to_owned(),
            implemented("success", &[]),
            "the title of the pull request",
        ),
        (
            "hit-out",
            "Do the thing".to_owned(),
            in_outcome,
            implemented("success", &[]),
            "the body of the pull request",
        ),
        (
            "hit-evi",
            "Do the thing".to_owned(),
            BODY.to_owned(),
            in_evidence,
            "the body of the pull request",
        ),
    ] {
        within(async {
            let world = World::new(tag, &[ADD_FILE]);
            let number = world.approved_with(&title, &body);
            world.script(&[echo(), result(&implemented)]);
            let config = world.config("");

            let report = world.run(&config, number).await;

            let Outcome::Halted {
                stage,
                halt: Halt::Hit { places },
                ..
            } = &report.outcome
            else {
                panic!("{tag}: {:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(*stage, Stage::Publish, "{tag}");
            assert_eq!(places, &[place], "{tag}");
            assert_eq!(world.fake.pull_requests(SCRATCH), [], "{tag}");
            assert_eq!(requests_to(&world, "POST", "/pulls"), 0, "{tag}");
            // WI-5: every follow-up is searched before the first is filed,
            // so the one before the value is filed as no issue either.
            assert!(follow_up_issues(&world).is_empty(), "{tag}");
            assert_eq!(requests_to(&world, "POST", "/issues"), 0, "{tag}");
            let row = run_row(&world);
            assert_eq!(row.stage, Stage::Publish, "{tag}");
            assert_eq!(row.hit.as_deref(), Some(place), "{tag}");
            // The candidate was pushed before the write, and holds no hit.
            let candidate = row.candidate.unwrap().sha;
            assert_eq!(
                world.fake.branch(SCRATCH, &work_branch(number)),
                Some(candidate.0.clone()),
                "{tag}"
            );
            assert_eq!(row.pushed_head, Some(candidate), "{tag}");
            for text in [report.text(), report.json()] {
                assert!(!text.contains(TOKEN), "{tag}: {text}");
                assert!(text.contains(place), "{tag}: {text}");
            }
            assert_eq!(report.exit_code(), ExitCode::FAILURE);

            // SEC-13: run again, it reports the hit and starts nothing.
            let written = writes(&world);
            let again = world.run(&config, number).await;
            assert!(
                matches!(
                    &again.outcome,
                    Outcome::Halted {
                        halt: Halt::Hit { .. },
                        ..
                    }
                ),
                "{tag}: {}",
                again.text()
            );
            assert_eq!(writes(&world), written, "{tag}");
            assert_eq!(world.fake.pull_requests(SCRATCH), [], "{tag}");
        });
    }
}

/// The variable that makes this binary the `sf run` that a test kills. It
/// holds the directory of the world, which holds `config.toml`, `target`,
/// `api`, `upstream` and the fake agent's files.
const SF_RUN: &str = "SF_TEST_RUN_IMPLEMENT_SF_RUN";

impl World {
    /// Writes what [`be_sf_run`] reads for the issue `number`.
    fn for_sf_run(&self, number: u64) {
        self.for_sf_run_with(number, "");
    }

    /// As [`World::for_sf_run`], with `extra` in the operator configuration.
    fn for_sf_run_with(&self, number: u64, extra: &str) {
        std::fs::write(self.dir.join("config.toml"), self.config_text(extra)).unwrap();
        std::fs::write(self.dir.join("target"), format!("{SCRATCH}#{number}")).unwrap();
        std::fs::write(self.dir.join("api"), self.fake.url()).unwrap();
        std::fs::write(self.dir.join("upstream"), self.upstream.to_str().unwrap()).unwrap();
    }

    /// Runs `sf run` as a process of its own, each command through the
    /// shim. With a failpoint, it is killed with SIGKILL once it reports that
    /// it reached it. Its exit status.
    async fn sf_run_process(&self, failpoint: Option<&str>) -> std::process::ExitStatus {
        self.process(SF_RUN, "`sf run`", failpoint).await
    }

    /// Runs this binary as a process of its own with the variable `role`
    /// set to the directory of the world, which makes it `name`. With a
    /// failpoint, it is killed with SIGKILL once it reports that it reached
    /// it. Its exit status.
    async fn process(
        &self,
        role: &str,
        name: &str,
        failpoint: Option<&str>,
    ) -> std::process::ExitStatus {
        let mut command = factory_proc::Command::new(std::env::current_exe().unwrap());
        command
            .env(role, &self.dir)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        if let Some(failpoint) = failpoint {
            command.env(factory_daemon::failpoint::VARIABLE, failpoint);
        }
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            let factory_proc::Line::Text(text) = line else {
                continue;
            };
            if let Some(failpoint) = failpoint
                && text == format!("failpoint {failpoint}")
            {
                factory_testkit::kill::sigkill(process.id()).unwrap();
                return process.wait().await.unwrap();
            }
            stdout.push_str(&text);
        }
        let status = process.wait().await.unwrap();
        assert!(
            failpoint.is_none(),
            "{name} never reached the failpoint {failpoint:?}: {status:?} {stdout}"
        );
        status
    }

    /// Runs `sf run` as a process of its own, sends it SIGTERM once `ready`
    /// holds, and returns its exit status and its report.
    async fn sf_run_terminated(
        &self,
        ready: impl Fn() -> bool,
    ) -> (std::process::ExitStatus, Value) {
        let mut command = factory_proc::Command::new(std::env::current_exe().unwrap());
        command
            .env(SF_RUN, &self.dir)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        while !ready() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        factory_testkit::kill::sigterm(process.id()).unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            if let factory_proc::Line::Text(text) = line {
                stdout.push_str(&text);
            }
        }
        let status = process.wait().await.unwrap();
        let report =
            serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}"));
        (status, report)
    }
}

fn sigterm_to_sf_run_stops_the_session_records_it_and_releases_the_lock() {
    within(async {
        let world = World::new("sigterm", &[]);
        let number = world.approved();
        world.script(&[echo(), turn("msg_1"), "!hang".to_owned()]);
        world.for_sf_run(number);
        let dirs = world.run_dir();

        let (status, report) = world.sf_run_terminated(|| recorded(&dirs).len() >= 2).await;

        // It exits by itself, with its report, and not by the signal.
        assert_eq!(status.code(), Some(0), "{status:?}");
        assert_eq!(report["outcome"], "interrupted", "{report}");
        assert_eq!(report["seq"], 0, "{report}");
        no_worker_left(&world).await;
        // The lock is released: the store opens.
        let store = world.store();
        let row = store.activity(activity(0)).unwrap().unwrap();
        assert!(
            matches!(&row.state, ActivityState::Ended(end) if end.outcome == ActivityOutcome::Interrupted),
            "{row:?}"
        );
        assert_eq!(store.run(RUN).unwrap().unwrap().stage, Stage::Implement);
    });
}

/// What a process of this binary that is `sf run` or `sf daemon` reads of
/// the world in `dir`, and runs its stage executions with: the fake agent,
/// each command through this binary as the shim.
struct Shimmed {
    config: OperatorConfig,
    api: String,
    upstream: PathBuf,
    fake: FakeAgent,
    backend: OnTheHost,
    git: GitCli,
}

impl Shimmed {
    fn read(dir: &Path) -> Self {
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let fake_dir = dir.join("fake");
        let exe = std::env::current_exe().unwrap();
        Self {
            config: OperatorConfig::parse(read("config.toml").as_bytes()).unwrap(),
            api: read("api"),
            upstream: PathBuf::from(read("upstream").trim()),
            fake: FakeAgent {
                program: exe.clone(),
                script: fake_dir.join("script"),
                pids: fake_dir.join("pids"),
            },
            backend: OnTheHost {
                shim: Some(exe),
                ..OnTheHost::new(&fake_dir)
            },
            git: GitCli::new(git_program()),
        }
    }

    /// The remote of the upstream repository.
    fn remote(&self) -> impl Fn(&factory_github::app::Repository) -> Result<Remote, String> {
        let upstream = self.upstream.clone();
        move |_: &factory_github::app::Repository| {
            Remote::path(&upstream).map_err(|e| e.to_string())
        }
    }

    /// What a stage execution runs with, `remote` among it.
    fn sessions<'a>(
        &'a self,
        remote: &'a (dyn Fn(&factory_github::app::Repository) -> Result<Remote, String> + Sync),
    ) -> Sessions<'a> {
        Sessions {
            sandbox: Ok(&self.backend),
            connect: nowhere,
            git: &self.git,
            remote,
            agent: Agent::Driver {
                driver: &self.fake,
                mounts: Vec::new(),
                cli: FAKE_CLI,
            },
            idle: Duration::from_secs(3_600),
            batch_interval: Duration::ZERO,
            advisory: None,
        }
    }
}

/// `sf run` on what `dir` names, as [`World::run`] runs it but with each
/// command through this binary as the shim, and the report as JSON on stdout.
fn be_sf_run(dir: &Path) -> ExitCode {
    let parts = Shimmed::read(dir);
    let target =
        Target::parse(std::fs::read_to_string(dir.join("target")).unwrap().trim()).unwrap();
    let remote = parts.remote();
    // 15.1: the log of `sf run`, as `sf run` writes it.
    factory_daemon::logging::install().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    // The id of the run that it claims: [`RUN`], or the one that the world
    // names, so that several runs share a store.
    let mut ids: Box<dyn IdGen> = match std::fs::read_to_string(dir.join("run_id")) {
        Ok(first) => Box::new(Rising(first.trim().parse::<u128>().unwrap() - 1)),
        Err(_) => Box::new(OneId),
    };
    let report = runtime.block_on(run::signalled(
        &parts.config,
        &target,
        Inputs {
            api: parts.api.trim(),
            timer: Arc::new(FakeTimer::new(0.5)),
            triple: Some(HOST),
            clock: &FixedClock,
            ids: ids.as_mut(),
            sessions: Some(parts.sessions(&remote)),
            shutdown: CancellationToken::new(),
        },
    ));
    println!("{}", report.json());
    ExitCode::SUCCESS
}

/// The variable that makes this binary the `sf daemon` that a test kills.
/// It holds the directory of the world, which holds what [`be_sf_daemon`]
/// reads: what [`World::for_sf_run`] writes, but for the target.
const SF_DAEMON: &str = "SF_TEST_RUN_IMPLEMENT_SF_DAEMON";

/// `sf daemon` on what `dir` names, at the level `none` with the fake
/// agent, as [`World::daemon`] runs it but with each command through this
/// binary as the shim, until it is killed. Its log goes to stderr.
fn be_sf_daemon(dir: &Path) -> ExitCode {
    let parts = Shimmed::read(dir);
    let mut config = parts.config.clone();
    config.sandbox.level = SandboxLevel::None;
    let remote = parts.remote();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let log = |line: &str| eprintln!("{line}");
    let mut ids = Rising(RUN.0 - 1);
    let ended = runtime.block_on(factory_daemon::daemon::signalled(
        &config,
        factory_daemon::daemon::Inputs {
            api: parts.api.trim(),
            timer: Arc::new(FakeTimer::new(0.5)),
            clock: &FixedClock,
            triple: Some(HOST),
            ids: &mut ids,
            sandbox: Ok(&parts.backend),
            sessions: Some(parts.sessions(&remote)),
            interval: Duration::from_millis(10),
            budget: Budget::DEFAULT,
            shutdown: CancellationToken::new(),
            log: &log,
        },
    ));
    ended.exit_code()
}

/// 15.1: `sf run` writes its log as JSON lines in the data directory, and
/// each line of a stage names the repository, the issue, the run, the
/// attempt and the stage; every command of a stage is started with
/// `TRACEPARENT`, whose trace id is the run id and whose parent id is the
/// stage execution's (AG-11).
fn sf_run_logs_json_lines_and_its_commands_get_traceparent() {
    within(async {
        let dir = Path::new("/tmp").join(format!("sfi-{}-log", std::process::id()));
        let traced = dir.join("traceparents");
        let record = format!(
            "printf '%s %s\\n' \"$0\" \"$TRACEPARENT\" >> '{}'",
            traced.display()
        );
        let setup = format!("{ADD_FILE} && {}", record.replace("$0", "setup"));
        let verify = format!("{} && {}", VERIFY[0], record.replace("$0", "verify"));
        let world = World::verifying("log", &[&setup], &[&verify], VERIFY_TIMEOUT);
        let number = world.approved();
        world.script(&[echo(), turn("msg_1"), result(&implemented("success", &[]))]);
        world.for_sf_run(number);

        let status = world.sf_run_process(None).await;

        assert!(status.success(), "{status:?}");
        // AG-11: the setup of `implement`, the stage execution 0, and the
        // setup and the command of `verify`, the stage execution 2 after
        // `capture`, each with the run id as the trace id.
        let traced = std::fs::read_to_string(&traced).unwrap();
        let traced: Vec<(&str, &str)> = traced
            .lines()
            .map(|line| line.split_once(' ').unwrap())
            .collect();
        let implement = factory_daemon::logging::of_stage(activity(0));
        let verify = factory_daemon::logging::of_stage(activity(2));
        assert_eq!(
            traced,
            [
                ("setup", implement.as_str()),
                ("setup", verify.as_str()),
                ("verify", verify.as_str()),
            ],
        );
        assert!(
            verify.starts_with(&format!("00-{:032x}-", RUN.0)),
            "{verify}"
        );
        // 15.1: every line is one JSON object, and each line of a stage
        // names its repository, issue, run, attempt and stage.
        let log =
            std::fs::read_to_string(factory_daemon::logging::path(&world.data_dir())).unwrap();
        let lines: Vec<Value> = log
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}"))
            })
            .collect();
        assert!(lines.iter().all(Value::is_object), "{log}");
        assert!(
            lines.iter().any(|line| line["message"] == "sf run starts"),
            "{log}"
        );
        let (staged, unstaged): (Vec<&Value>, Vec<&Value>) = lines
            .iter()
            .partition(|line| line["span"]["name"] == "stage");
        // Every line but the start and the end of `sf run` is a stage's.
        let messages: Vec<&Value> = unstaged.iter().map(|line| &line["message"]).collect();
        assert_eq!(messages, ["sf run starts", "sf run ends"], "{log}");
        for line in &staged {
            let span = &line["span"];
            assert_eq!(span["repository"], SCRATCH, "{line}");
            assert_eq!(span["issue"], number, "{line}");
            assert_eq!(span["run"], run::run_id_text(RUN), "{line}");
            assert_eq!(span["attempt"], 1, "{line}");
            assert!(span["stage"].is_string(), "{line}");
        }
        let stages: std::collections::BTreeSet<&str> = staged
            .iter()
            .filter_map(|line| line["span"]["stage"].as_str())
            .collect();
        for stage in [
            "implement",
            "capture",
            "integrity",
            "verify",
            "publish",
            "ci",
        ] {
            assert!(stages.contains(stage), "{stage}: {stages:?}\n{log}");
        }
        assert!(
            staged
                .iter()
                .any(|line| line["message"] == "the stage ends" && line["advanced"] == "verified"),
            "{log}"
        );
    });
}

fn killed_during_implement_leaves_no_worker_and_the_next_run_reaps_it() {
    within(async {
        let world = World::new("killed", &[]);
        let number = world.approved();
        // The session kills the `sf run` that supervises it, and then waits
        // for what ends it.
        world.script(&[
            echo(),
            turn("msg_1"),
            "!kill-supervisor".to_owned(),
            "!hang".to_owned(),
        ]);
        world.for_sf_run(number);

        let status = world.sf_run_process(None).await;

        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{status:?}"
        );
        // AG-16: no worker outlives it.
        assert!(
            !std::fs::read_to_string(world.fake_dir().join("pids"))
                .unwrap()
                .is_empty()
        );
        no_worker_left(&world).await;
        // It recorded nothing more: the row is live.
        let dirs = world.run_dir();
        {
            let store = world.store();
            let live = store.live_activities().unwrap();
            assert_eq!(live.len(), 1, "{live:?}");
            assert_eq!(live[0].id, activity(0));
        }
        let killed_session = event(&world, "activity_started")["session_id"].clone();
        let written = writes(&world);
        // The workspace stays as the last session left it (INV-11).
        std::fs::write(dirs.workspace().join("left.txt"), "by the first session\n").unwrap();

        world.script(&[echo(), result(&implemented("success", &[]))]);
        let config = world.config("");
        let report = world.run(&config, number).await;

        assert_eq!(report.reaped.len(), 1, "{}", report.text());
        assert_eq!(report.reaped[0].activity, activity(0));
        // The file that the first session left is captured.
        assert!(
            matches!(report.outcome, Outcome::Published { .. }),
            "{}",
            report.text()
        );
        let session = succeeded(&report);
        // A new stage execution: a new `<seq>`, home and session id.
        assert_eq!(session.seq, 1);
        assert_ne!(json!(session.uuid), killed_session);
        assert!(dirs.exec().join("1/home").is_dir());
        assert!(dirs.workspace().join("left.txt").exists());
        // The killed session's lines may not have reached the record before
        // the kill; the last prompt is the new session's.
        let prompts = prompts(&dirs);
        let last = prompts.last().unwrap();
        assert!(last.contains(CUT_OFF), "{last}");
        let store = world.store();
        assert!(matches!(
            store.activity(activity(0)).unwrap().unwrap().state,
            ActivityState::Abandoned { .. }
        ));
        // `fake-github` holds nothing new (19.4).
        assert_eq!(
            writes(&world),
            [written.clone(), published_writes(2), ready_writes(1, 2)].concat()
        );
    });
}

fn killed_between_the_steps_of_a_return_comes_to_the_return_again() {
    within(async {
        let world = World::new("killret", &[]);
        let number = world.approved();
        world.script(&[echo(), "!exit 1".to_owned()]);
        world.for_sf_run(number);

        world.sf_run_process(Some("return-feedback")).await;

        // Step 1 of ORCH-10 is made, and step 3 is not.
        let dirs = world.run_dir();
        assert!(dirs.feedback().join("0-implement.md").exists());
        {
            let store = world.store();
            let run = store.run(RUN).unwrap().unwrap();
            assert_eq!(run.feedback, None);
            assert_eq!(run.rounds, factory_core::engine::Rounds::default());
            assert_eq!(store.live_activities().unwrap().len(), 1);
        }

        let config = world.config("");
        let report = world.run(&config, number).await;

        assert_eq!(report.reaped.len(), 1, "{}", report.text());
        let (cause, feedback) = returned(&report);
        assert_eq!(cause, Return::AgentFailed);
        assert_eq!(feedback, dirs.feedback().join("1-implement.md"));
        let store = world.store();
        let run = store.run(RUN).unwrap().unwrap();
        assert_eq!(run.feedback.as_deref(), Some("1-implement.md"));
        // The counter of this row of ORCH-10 is none, and it moved no time
        // more for the return that was cut off.
        assert_eq!(run.rounds, factory_core::engine::Rounds::default());
        // The feedback file that the cut-off `sf run` left without a return
        // is given to no session.
        let prompts = prompts(&dirs);
        assert!(!prompts[1].contains("<<<BEGIN feedback"), "{}", prompts[1]);
        assert!(prompts[1].contains(CUT_OFF), "{}", prompts[1]);
    });
}

// Level `process`.

#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use super::{
        Agent, Path, RUN, Stage, World, git, implemented, json, result, run, verified, within,
    };
    use factory_sandbox::bubblewrap::Bubblewrap;
    use factory_store::Store as _;

    /// The first argument that makes this binary the first process.
    pub const INIT: &str = factory_daemon::sandbox_init::SUBCOMMAND;

    /// The version that the stub CLI prints, which the test's tested range
    /// holds.
    const VERSION: &str = "2.1.326";

    pub fn sf_run_runs_a_session_of_claude_code_at_level_process() {
        within(async {
            let installed = Path::new(&std::env::var_os("HOME").expect("HOME is set"))
                .join(format!(".sf-run-implement-{}", std::process::id()));
            // Capture shows the run's directories at the paths that they have
            // on the host, and the sandbox shows none below `/tmp` (SEC-6c).
            let dir = Path::new("/var/tmp").join(format!("sfi-{}-bwrap", std::process::id()));
            let world = World::in_dirs(
                dir,
                installed.clone(),
                &[
                    // AG-11: `SF_BASE_SHA` in the workspace, and none on the
                    // export, where setup runs again (WS-4).
                    "test \"$SF_SANDBOX\" = process && test \"$PWD\" = /work \
                     && if test -e .git; then test -n \"$SF_BASE_SHA\"; else test -z \"${SF_BASE_SHA+x}\"; fi",
                    // VAL-1a: the host's clone of the advisory database,
                    // read-only where the check tool looks, below a directory
                    // of the instance's own that stays writable, in the
                    // implementer's instance and in verify's.
                    super::ADVISORY_SHOWN,
                    super::ADD_FILE,
                ],
                // 11.2, VAL-1: verify runs in the sandbox, on the export at
                // the working directory, with no model credential.
                (
                    &[
                        "test \"$SF_SANDBOX\" = process && test \"$PWD\" = /work && test -f src/new.rs \
                         && test -z \"$CLAUDE_CODE_OAUTH_TOKEN\" && test ! -e .git",
                    ],
                    super::VERIFY_TIMEOUT,
                ),
            )
            .with_advisory(None);
            let number = world.approved();
            // A stub of the agent CLI: it answers `--version`, echoes the one
            // message and returns a result, and waits for the stop sequence.
            let cli = installed.join("claude");
            super::executable(
                &cli,
                &format!(
                    "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{VERSION} (Claude Code)'; exit 0; fi\n\
                     trap 'exit 0' INT TERM\nIFS= read -r line\necho \"$line\"\n\
                     echo '{}'\nwhile :; do sleep 0.1; done\n",
                    result(&implemented("success", &[])).replace('\'', "'\\''")
                ),
            );
            let config = world.config(&format!("[agent]\ncli = {cli:?}\n"));
            let sf = std::env::current_exe().unwrap();
            let bwrap = super::on_the_path("bwrap").expect("bubblewrap is installed (4.4)");
            let backend = Bubblewrap::new(bwrap, factory_daemon::supervise::supervisor(&sf), sf);

            let report = world
                .run_on(
                    &config,
                    number,
                    Ok(&backend),
                    Agent::Claude { tested: &[VERSION] },
                    Duration::from_secs(3_600),
                )
                .await;

            let (
                run::Verified {
                    candidate,
                    captured:
                        Some(run::Capture {
                            session: Some((_, session)),
                            ..
                        }),
                    ..
                },
                stage,
            ) = verified(&report)
            else {
                panic!("{:?}\n{}", report.outcome, report.text());
            };
            assert_eq!(stage, Stage::HumanReview);
            assert_eq!(session.denied, 0);
            let dirs = world.run_dir();
            assert_eq!(git(&dirs.workspace(), &["rev-parse", "HEAD"]), world.head);
            let store = world.store();
            let row = store
                .activity(factory_core::engine::ActivityId { run: RUN, seq: 0 })
                .unwrap()
                .unwrap();
            let sandbox: serde_json::Value = serde_json::from_str(&row.sandbox).unwrap();
            assert_eq!(sandbox["level"], "process");
            assert!(row.process.is_some_and(|process| process.start_time > 0));
            // The capture, in an instance of its own at the same level (9.4).
            let capture = store
                .activity(factory_core::engine::ActivityId { run: RUN, seq: 1 })
                .unwrap()
                .unwrap();
            assert_eq!(capture.kind, Stage::Capture);
            let sandbox: serde_json::Value = serde_json::from_str(&capture.sandbox).unwrap();
            assert_eq!(sandbox["level"], "process");
            assert_eq!(
                git(
                    &dirs.root,
                    &[
                        "--git-dir=host.git",
                        "show",
                        &format!("{}:src/new.rs", candidate.0)
                    ]
                ),
                "pub fn new() {}"
            );
            assert_eq!(json(&report)["outcome"], "published");
            // 11.2: verify ran in an instance of its own, whose commands
            // passed only on the export, in the sandbox, with no credential.
            let verify = store
                .activity(factory_core::engine::ActivityId { run: RUN, seq: 2 })
                .unwrap()
                .unwrap();
            assert_eq!(verify.kind, Stage::Verify);
            assert!(verify.process.is_some(), "{verify:?}");
            let _ = std::fs::remove_dir_all(&installed);
        });
    }

    pub const TESTS: &[(&str, fn())] = &[(
        "sf_run_runs_a_session_of_claude_code_at_level_process",
        sf_run_runs_a_session_of_claude_code_at_level_process,
    )];
}

/// The tests that run on every host.
const TESTS: &[(&str, fn())] = &[
    (
        "the_ci_wait_ends_at_its_timeout_with_a_check_missing_and_again_from_the_start",
        the_ci_wait_ends_at_its_timeout_with_a_check_missing_and_again_from_the_start,
    ),
    (
        "a_red_check_returns_to_implement_and_the_next_round_publishes_to_the_same_pull_request",
        a_red_check_returns_to_implement_and_the_next_round_publishes_to_the_same_pull_request,
    ),
    (
        "a_red_check_without_a_job_returns_with_the_reason_that_there_is_no_log",
        a_red_check_without_a_job_returns_with_the_reason_that_there_is_no_log,
    ),
    (
        "killed_between_the_steps_of_a_ci_return_moves_the_counter_once",
        killed_between_the_steps_of_a_ci_return_moves_the_counter_once,
    ),
    (
        "killed_after_the_status_comment_of_a_return_the_row_keeps_the_gate",
        killed_after_the_status_comment_of_a_return_the_row_keeps_the_gate,
    ),
    (
        "interrupted_during_the_wait_the_next_run_waits_once_more",
        interrupted_during_the_wait_the_next_run_waits_once_more,
    ),
    (
        "a_hold_applied_during_the_wait_stops_the_run_at_ci",
        a_hold_applied_during_the_wait_stops_the_run_at_ci,
    ),
    (
        "a_repository_with_no_required_check_is_waited_for_by_none",
        a_repository_with_no_required_check_is_waited_for_by_none,
    ),
    (
        "a_refused_edit_at_the_start_of_a_stage_starts_no_stage_execution",
        a_refused_edit_at_the_start_of_a_stage_starts_no_stage_execution,
    ),
    (
        "a_refused_edit_at_a_return_leaves_the_stage_of_the_failed_gate",
        a_refused_edit_at_a_return_leaves_the_stage_of_the_failed_gate,
    ),
    (
        "a_value_in_the_report_stops_the_write_of_the_status_comment",
        a_value_in_the_report_stops_the_write_of_the_status_comment,
    ),
    (
        "a_verified_candidate_is_pushed_and_published_as_one_draft",
        a_verified_candidate_is_pushed_and_published_as_one_draft,
    ),
    (
        "evidence_that_reads_as_markdown_leaves_the_table_and_the_headings_as_they_are",
        evidence_that_reads_as_markdown_leaves_the_table_and_the_headings_as_they_are,
    ),
    (
        "the_reviewers_evidence_and_findings_stand_in_the_body_under_the_hosts_captions",
        the_reviewers_evidence_and_findings_stand_in_the_body_under_the_hosts_captions,
    ),
    (
        "the_files_whose_change_the_page_may_not_show_are_named_in_three_groups",
        the_files_whose_change_the_page_may_not_show_are_named_in_three_groups,
    ),
    (
        "the_mode_that_the_claim_detects_is_shown_in_the_comment_and_the_body",
        the_mode_that_the_claim_detects_is_shown_in_the_comment_and_the_body,
    ),
    (
        "killed_after_each_write_of_publish_the_next_run_leaves_one_pull_request",
        killed_after_each_write_of_publish_the_next_run_leaves_one_pull_request,
    ),
    (
        "the_follow_ups_of_a_result_are_filed_in_triage_and_named_by_the_pull_request",
        the_follow_ups_of_a_result_are_filed_in_triage_and_named_by_the_pull_request,
    ),
    (
        "a_result_without_follow_ups_files_none",
        a_result_without_follow_ups_files_none,
    ),
    (
        "killed_after_the_create_of_a_follow_up_the_next_run_files_it_once",
        killed_after_the_create_of_a_follow_up_the_next_run_files_it_once,
    ),
    (
        "satisfied_checks_make_the_pull_request_ready_for_review",
        satisfied_checks_make_the_pull_request_ready_for_review,
    ),
    (
        "killed_after_each_write_of_ready_the_next_run_requests_and_labels_once",
        killed_after_each_write_of_ready_the_next_run_requests_and_labels_once,
    ),
    (
        "a_head_that_val14_does_not_admit_keeps_the_pull_request_a_draft",
        a_head_that_val14_does_not_admit_keeps_the_pull_request_a_draft,
    ),
    (
        "a_value_in_a_verify_command_stops_the_write_of_its_check",
        a_value_in_a_verify_command_stops_the_write_of_its_check,
    ),
    (
        "a_foreign_commit_on_the_work_branch_stops_the_push",
        a_foreign_commit_on_the_work_branch_stops_the_push,
    ),
    (
        "a_merged_pull_request_finishes_the_run_with_its_final_status_comment",
        a_merged_pull_request_finishes_the_run_with_its_final_status_comment,
    ),
    (
        "the_daemon_finishes_a_run_whose_pull_request_is_merged",
        the_daemon_finishes_a_run_whose_pull_request_is_merged,
    ),
    (
        "the_dashboard_follows_a_run_from_claim_to_end",
        the_dashboard_follows_a_run_from_claim_to_end,
    ),
    (
        "the_daemon_killed_after_the_create_of_the_dashboard_leaves_one",
        the_daemon_killed_after_the_create_of_the_dashboard_leaves_one,
    ),
    (
        "a_daemon_on_an_empty_store_claims_no_dashboard_issue",
        a_daemon_on_an_empty_store_claims_no_dashboard_issue,
    ),
    (
        "a_pull_request_reviewed_in_time_is_not_nudged",
        a_pull_request_reviewed_in_time_is_not_nudged,
    ),
    (
        "a_pull_request_left_without_review_is_nudged_once",
        a_pull_request_left_without_review_is_nudged_once,
    ),
    (
        "the_daemon_claims_ready_issues_in_dispatch_order_and_runs_each_to_human_review",
        the_daemon_claims_ready_issues_in_dispatch_order_and_runs_each_to_human_review,
    ),
    (
        "several_runs_go_on_beside_each_other_under_the_slot_limits",
        several_runs_go_on_beside_each_other_under_the_slot_limits,
    ),
    (
        "a_run_released_by_a_hold_waits_for_a_slot_and_takes_one_again",
        a_run_released_by_a_hold_waits_for_a_slot_and_takes_one_again,
    ),
    (
        "the_policy_of_a_repository_is_read_before_its_first_claim",
        the_policy_of_a_repository_is_read_before_its_first_claim,
    ),
    (
        "sf_status_reads_a_run_at_its_stage_and_asks_nothing_of_the_run",
        sf_status_reads_a_run_at_its_stage_and_asks_nothing_of_the_run,
    ),
    (
        "sf_pause_stops_the_dispatch_across_a_restart_until_sf_resume",
        sf_pause_stops_the_dispatch_across_a_restart_until_sf_resume,
    ),
    (
        "sf_drain_lets_the_stage_under_way_reach_its_checkpoint_until_sf_resume",
        sf_drain_lets_the_stage_under_way_reach_its_checkpoint_until_sf_resume,
    ),
    (
        "sf_drain_ends_the_ci_wait_and_sf_resume_waits_on_to_its_deadline",
        sf_drain_ends_the_ci_wait_and_sf_resume_waits_on_to_its_deadline,
    ),
    (
        "a_stop_interrupts_the_session_and_holds_its_repository_until_it_is_lifted",
        a_stop_interrupts_the_session_and_holds_its_repository_until_it_is_lifted,
    ),
    (
        "a_stop_applied_since_the_last_tick_is_found_before_the_publish",
        a_stop_applied_since_the_last_tick_is_found_before_the_publish,
    ),
    (
        "a_stop_by_an_account_without_the_permission_stops_nothing",
        a_stop_by_an_account_without_the_permission_stops_nothing,
    ),
    (
        "a_close_by_another_or_through_a_pull_request_lifts_no_stop",
        a_close_by_another_or_through_a_pull_request_lifts_no_stop,
    ),
    (
        "a_claim_left_incomplete_waits_for_the_end_of_the_stop",
        a_claim_left_incomplete_waits_for_the_end_of_the_stop,
    ),
    (
        "a_check_of_the_stop_that_fails_three_times_interrupts_the_session",
        a_check_of_the_stop_that_fails_three_times_interrupts_the_session,
    ),
    (
        "sf_cancel_during_a_stage_leaves_github_as_state_triage_does",
        sf_cancel_during_a_stage_leaves_github_as_state_triage_does,
    ),
    (
        "sf_cancel_in_human_review_closes_the_pull_request_and_keeps_the_issue_open",
        sf_cancel_in_human_review_closes_the_pull_request_and_keeps_the_issue_open,
    ),
    (
        "sf_retry_starts_the_stage_again_with_its_stall_and_poison_counters_cleared",
        sf_retry_starts_the_stage_again_with_its_stall_and_poison_counters_cleared,
    ),
    (
        "a_shutdown_stops_the_live_session_of_every_run",
        a_shutdown_stops_the_live_session_of_every_run,
    ),
    (
        "a_panic_in_the_step_of_one_run_leaves_every_other_run_going",
        a_panic_in_the_step_of_one_run_leaves_every_other_run_going,
    ),
    (
        "the_daemon_claims_an_issue_that_the_poll_lists_as_given_state_ready",
        the_daemon_claims_an_issue_that_the_poll_lists_as_given_state_ready,
    ),
    (
        "a_refused_issue_is_not_claimed_again_until_it_changes",
        a_refused_issue_is_not_claimed_again_until_it_changes,
    ),
    (
        "a_blocked_issue_is_passed_over_and_the_next_is_claimed",
        a_blocked_issue_is_passed_over_and_the_next_is_claimed,
    ),
    (
        "the_daemon_probes_at_its_start_and_again_once_a_day_has_passed",
        the_daemon_probes_at_its_start_and_again_once_a_day_has_passed,
    ),
    (
        "a_claim_between_two_probes_records_a_ruleset_that_changed",
        a_claim_between_two_probes_records_a_ruleset_that_changed,
    ),
    (
        "a_blocked_issue_is_claimed_by_the_resync_after_its_blocker_closes",
        a_blocked_issue_is_claimed_by_the_resync_after_its_blocker_closes,
    ),
    (
        "a_repository_at_its_review_queue_limit_claims_again_after_a_merge",
        a_repository_at_its_review_queue_limit_claims_again_after_a_merge,
    ),
    (
        "a_repository_at_its_daily_limit_claims_again_on_the_next_utc_day",
        a_repository_at_its_daily_limit_claims_again_on_the_next_utc_day,
    ),
    (
        "an_installation_whose_budget_is_nearly_used_claims_again_an_hour_later",
        an_installation_whose_budget_is_nearly_used_claims_again_an_hour_later,
    ),
    (
        "the_global_daily_limit_holds_a_run_at_implement_across_a_restart",
        the_global_daily_limit_holds_a_run_at_implement_across_a_restart,
    ),
    (
        "the_plan_limit_pauses_every_session_until_its_reset_and_across_a_restart",
        the_plan_limit_pauses_every_session_until_its_reset_and_across_a_restart,
    ),
    (
        "an_invalid_policy_at_the_head_pauses_its_repository_until_a_valid_one",
        an_invalid_policy_at_the_head_pauses_its_repository_until_a_valid_one,
    ),
    (
        "a_workflow_with_a_finding_pauses_its_repository_until_the_audit_passes",
        a_workflow_with_a_finding_pauses_its_repository_until_the_audit_passes,
    ),
    (
        "a_run_that_returns_holds_its_slot_and_no_other_issue_is_claimed",
        a_run_that_returns_holds_its_slot_and_no_other_issue_is_claimed,
    ),
    (
        "a_run_that_stops_holds_its_slot_and_no_other_issue_is_claimed",
        a_run_that_stops_holds_its_slot_and_no_other_issue_is_claimed,
    ),
    (
        "a_held_run_releases_its_slot_and_the_next_issue_is_claimed",
        a_held_run_releases_its_slot_and_the_next_issue_is_claimed,
    ),
    (
        "the_daemon_drives_a_run_that_it_finds_holding_a_slot",
        the_daemon_drives_a_run_that_it_finds_holding_a_slot,
    ),
    (
        "the_daemon_reviews_a_head_and_a_verdict_that_passes_leads_to_ready",
        the_daemon_reviews_a_head_and_a_verdict_that_passes_leads_to_ready,
    ),
    (
        "the_daemon_plans_and_the_implementer_is_given_the_plan",
        the_daemon_plans_and_the_implementer_is_given_the_plan,
    ),
    (
        "the_daemon_does_not_plan_an_issue_of_tier_zero",
        the_daemon_does_not_plan_an_issue_of_tier_zero,
    ),
    (
        "the_daemon_stops_a_run_whose_plan_the_schema_rejects",
        the_daemon_stops_a_run_whose_plan_the_schema_rejects,
    ),
    (
        "the_daemon_returns_a_run_whose_verdict_holds_a_blocking_finding",
        the_daemon_returns_a_run_whose_verdict_holds_a_blocking_finding,
    ),
    (
        "a_run_at_ready_whose_review_check_is_queued_is_rebuilt_at_ci",
        a_run_at_ready_whose_review_check_is_queued_is_rebuilt_at_ci,
    ),
    (
        "sf_run_reviews_the_head_and_reports_the_checks_of_the_wait_before",
        sf_run_reviews_the_head_and_reports_the_checks_of_the_wait_before,
    ),
    (
        "the_daemon_dispatches_nothing_until_every_run_it_found_is_compared_with_github",
        the_daemon_dispatches_nothing_until_every_run_it_found_is_compared_with_github,
    ),
    (
        "the_daemon_killed_at_each_stage_boundary_comes_to_where_it_would_have",
        the_daemon_killed_at_each_stage_boundary_comes_to_where_it_would_have,
    ),
    (
        "the_daemon_killed_at_each_later_boundary_comes_to_where_it_would_have",
        the_daemon_killed_at_each_later_boundary_comes_to_where_it_would_have,
    ),
    (
        "the_daemon_killed_during_the_ci_wait_waits_on_after_its_start",
        the_daemon_killed_during_the_ci_wait_waits_on_after_its_start,
    ),
    (
        "the_store_rebuilt_from_github_lets_a_daemon_finish_each_run",
        the_store_rebuilt_from_github_lets_a_daemon_finish_each_run,
    ),
    (
        "a_transient_failure_backs_off_and_the_run_goes_on_when_the_call_succeeds",
        a_transient_failure_backs_off_and_the_run_goes_on_when_the_call_succeeds,
    ),
    (
        "a_read_that_fails_twice_at_one_stage_backs_off_longer_the_second_time",
        a_read_that_fails_twice_at_one_stage_backs_off_longer_the_second_time,
    ),
    (
        "the_daemon_killed_during_a_backoff_arms_it_again_at_its_start",
        the_daemon_killed_during_a_backoff_arms_it_again_at_its_start,
    ),
    (
        "the_ci_wait_ends_at_its_deadline_across_a_restart",
        the_ci_wait_ends_at_its_deadline_across_a_restart,
    ),
    (
        "a_ci_deadline_that_passed_while_no_daemon_ran_is_due_at_the_start",
        a_ci_deadline_that_passed_while_no_daemon_ran_is_due_at_the_start,
    ),
    (
        "below_hardened_the_daemon_claims_nothing_with_the_fake_agent",
        below_hardened_the_daemon_claims_nothing_with_the_fake_agent,
    ),
    (
        "a_run_in_human_review_waits_after_a_clean_test_merge",
        a_run_in_human_review_waits_after_a_clean_test_merge,
    ),
    (
        "a_review_that_requests_changes_starts_a_round_that_publishes_to_the_same_pull_request",
        a_review_that_requests_changes_starts_a_round_that_publishes_to_the_same_pull_request,
    ),
    (
        "a_review_that_starts_no_round_leaves_the_run_waiting",
        a_review_that_starts_no_round_leaves_the_run_waiting,
    ),
    (
        "a_review_that_holds_the_value_of_the_scan_stops_the_run",
        a_review_that_holds_the_value_of_the_scan_stops_the_run,
    ),
    (
        "a_review_whose_value_is_edited_out_starts_the_round",
        a_review_whose_value_is_edited_out_starts_the_round,
    ),
    (
        "killed_between_the_steps_of_a_review_return_moves_the_counter_once",
        killed_between_the_steps_of_a_review_return_moves_the_counter_once,
    ),
    (
        "a_test_merge_that_conflicts_stops_the_run_in_human_review",
        a_test_merge_that_conflicts_stops_the_run_in_human_review,
    ),
    (
        "a_changed_body_after_ready_is_noted_and_the_run_waits",
        a_changed_body_after_ready_is_noted_and_the_run_waits,
    ),
    (
        "a_merge_that_left_the_issue_open_closes_it_as_completed_once",
        a_merge_that_left_the_issue_open_closes_it_as_completed_once,
    ),
    (
        "a_cancel_closes_the_pull_request_and_takes_the_state_label",
        a_cancel_closes_the_pull_request_and_takes_the_state_label,
    ),
    (
        "a_pull_request_closed_without_a_merge_stops_the_run",
        a_pull_request_closed_without_a_merge_stops_the_run,
    ),
    (
        "a_cancel_passes_over_a_pull_request_that_github_does_not_give",
        a_cancel_passes_over_a_pull_request_that_github_does_not_give,
    ),
    (
        "a_pull_request_that_github_does_not_give_stops_the_run",
        a_pull_request_that_github_does_not_give_stops_the_run,
    ),
    (
        "a_push_that_github_refuses_stops_the_run_with_its_lines",
        a_push_that_github_refuses_stops_the_run_with_its_lines,
    ),
    (
        "the_installation_token_reaches_the_push_through_the_credential_helper_alone",
        the_installation_token_reaches_the_push_through_the_credential_helper_alone,
    ),
    (
        "a_value_in_the_title_or_the_outcome_stops_the_write_of_the_pull_request",
        a_value_in_the_title_or_the_outcome_stops_the_write_of_the_pull_request,
    ),
    (
        "a_rejected_path_returns_to_implement_and_moves_the_verify_counter",
        a_rejected_path_returns_to_implement_and_moves_the_verify_counter,
    ),
    (
        "a_subject_that_breaks_the_rule_returns_to_implement_with_the_rule",
        a_subject_that_breaks_the_rule_returns_to_implement_with_the_rule,
    ),
    (
        "a_session_that_changed_nothing_returns_with_the_feedback_it_was_given",
        a_session_that_changed_nothing_returns_with_the_feedback_it_was_given,
    ),
    (
        "a_capture_over_its_timeout_stops_the_run_and_the_next_starts_capture_over",
        a_capture_over_its_timeout_stops_the_run_and_the_next_starts_capture_over,
    ),
    (
        "killed_during_capture_the_next_run_reaps_it_and_captures_again",
        killed_during_capture_the_next_run_reaps_it_and_captures_again,
    ),
    (
        "killed_between_the_steps_of_a_capture_return_moves_the_counter_once",
        killed_between_the_steps_of_a_capture_return_moves_the_counter_once,
    ),
    (
        "a_capture_cut_off_after_a_return_is_made_again_from_the_last_tree",
        a_capture_cut_off_after_a_return_is_made_again_from_the_last_tree,
    ),
    (
        "a_session_that_succeeds_is_captured_as_a_candidate_with_its_records",
        a_session_that_succeeds_is_captured_as_a_candidate_with_its_records,
    ),
    (
        "sf_run_logs_json_lines_and_its_commands_get_traceparent",
        sf_run_logs_json_lines_and_its_commands_get_traceparent,
    ),
    (
        "a_driver_advances_the_runs_of_two_repositories_of_one_store",
        a_driver_advances_the_runs_of_two_repositories_of_one_store,
    ),
    (
        "a_failed_setup_command_stops_the_run_and_starts_no_session",
        a_failed_setup_command_stops_the_run_and_starts_no_session,
    ),
    (
        "a_run_fetches_the_advisory_database_into_the_data_directory",
        a_run_fetches_the_advisory_database_into_the_data_directory,
    ),
    (
        "a_fetch_of_the_advisory_database_that_fails_is_reported_and_the_run_goes_on",
        a_fetch_of_the_advisory_database_that_fails_is_reported_and_the_run_goes_on,
    ),
    (
        "a_session_that_ends_without_a_result_returns_as_an_agent_failure",
        a_session_that_ends_without_a_result_returns_as_an_agent_failure,
    ),
    (
        "a_result_that_the_schema_rejects_returns_as_an_agent_failure",
        a_result_that_the_schema_rejects_returns_as_an_agent_failure,
    ),
    (
        "a_success_that_leaves_out_a_criterion_returns_as_an_agent_failure",
        a_success_that_leaves_out_a_criterion_returns_as_an_agent_failure,
    ),
    (
        "a_result_with_the_status_failed_returns_with_its_summary_and_notes",
        a_result_with_the_status_failed_returns_with_its_summary_and_notes,
    ),
    (
        "a_stall_returns_with_the_deadline_that_passed",
        a_stall_returns_with_the_deadline_that_passed,
    ),
    (
        "a_loop_returns_with_the_note_that_describes_it",
        a_loop_returns_with_the_note_that_describes_it,
    ),
    (
        "a_session_limit_returns_with_the_limit_that_it_reached",
        a_session_limit_returns_with_the_limit_that_it_reached,
    ),
    (
        "a_result_that_needs_a_human_stops_the_run_with_its_questions",
        a_result_that_needs_a_human_stops_the_run_with_its_questions,
    ),
    (
        "run_again_after_a_return_a_fresh_session_has_the_feedback_in_its_handoff",
        run_again_after_a_return_a_fresh_session_has_the_feedback_in_its_handoff,
    ),
    (
        "the_proxy_refuses_an_unlisted_host_while_the_activity_lives_and_logs_it",
        the_proxy_refuses_an_unlisted_host_while_the_activity_lives_and_logs_it,
    ),
    (
        "a_session_that_cannot_start_ends_its_activity_as_abandoned",
        a_session_that_cannot_start_ends_its_activity_as_abandoned,
    ),
    (
        "a_workspace_that_is_gone_is_created_again_from_base_sha",
        a_workspace_that_is_gone_is_created_again_from_base_sha,
    ),
    (
        "a_level_that_the_host_cannot_provide_claims_nothing",
        a_level_that_the_host_cannot_provide_claims_nothing,
    ),
    (
        "every_live_activity_of_the_store_is_reaped_before_a_stage_starts",
        every_live_activity_of_the_store_is_reaped_before_a_stage_starts,
    ),
    (
        "an_activity_that_cannot_be_reaped_starts_no_stage_and_claims_nothing",
        an_activity_that_cannot_be_reaped_starts_no_stage_and_claims_nothing,
    ),
    (
        "sigint_during_the_session_stops_it_and_records_it_as_ended",
        sigint_during_the_session_stops_it_and_records_it_as_ended,
    ),
    (
        "sigint_during_a_setup_command_stops_it_and_starts_no_session",
        sigint_during_a_setup_command_stops_it_and_starts_no_session,
    ),
    (
        "sigint_before_the_claim_claims_nothing",
        sigint_before_the_claim_claims_nothing,
    ),
    (
        "killed_during_implement_leaves_no_worker_and_the_next_run_reaps_it",
        killed_during_implement_leaves_no_worker_and_the_next_run_reaps_it,
    ),
    (
        "killed_between_the_steps_of_a_return_comes_to_the_return_again",
        killed_between_the_steps_of_a_return_comes_to_the_return_again,
    ),
    (
        "sigterm_to_sf_run_stops_the_session_records_it_and_releases_the_lock",
        sigterm_to_sf_run_stops_the_session_records_it_and_releases_the_lock,
    ),
    (
        "a_value_in_the_candidate_stops_the_run_at_integrity",
        a_value_in_the_candidate_stops_the_run_at_integrity,
    ),
    (
        "a_run_that_a_hit_stopped_starts_no_stage_again",
        a_run_that_a_hit_stopped_starts_no_stage_again,
    ),
    (
        "an_integrity_fail_returns_to_implement_with_the_rules_that_failed",
        an_integrity_fail_returns_to_implement_with_the_rules_that_failed,
    ),
    (
        "the_size_budget_fails_the_first_time_and_flags_the_second",
        the_size_budget_fails_the_first_time_and_flags_the_second,
    ),
    (
        "an_attribute_added_in_the_candidate_fails_and_a_binary_file_is_flagged",
        an_attribute_added_in_the_candidate_fails_and_a_binary_file_is_flagged,
    ),
    (
        "killed_between_the_steps_of_an_integrity_return_moves_the_counter_once",
        killed_between_the_steps_of_an_integrity_return_moves_the_counter_once,
    ),
    (
        "a_flag_goes_into_the_journal_with_its_listing_and_the_run_goes_on",
        a_flag_goes_into_the_journal_with_its_listing_and_the_run_goes_on,
    ),
    (
        "a_new_dependency_and_a_named_build_script_are_flagged_with_their_reasons",
        a_new_dependency_and_a_named_build_script_are_flagged_with_their_reasons,
    ),
    (
        "a_workflow_change_in_a_type_ci_issue_stops_the_run_and_names_the_candidate",
        a_workflow_change_in_a_type_ci_issue_stops_the_run_and_names_the_candidate,
    ),
    (
        "without_a_token_file_the_integrity_check_does_not_run",
        without_a_token_file_the_integrity_check_does_not_run,
    ),
    (
        "a_failed_verify_command_returns_to_implement_with_the_gate_feedback",
        a_failed_verify_command_returns_to_implement_with_the_gate_feedback,
    ),
    (
        "a_verify_command_over_its_timeout_returns_to_implement",
        a_verify_command_over_its_timeout_returns_to_implement,
    ),
    (
        "a_setup_command_that_fails_in_verify_stops_the_run",
        a_setup_command_that_fails_in_verify_stops_the_run,
    ),
    (
        "killed_during_verify_the_next_run_reaps_it_and_verifies_on_a_new_export",
        killed_during_verify_the_next_run_reaps_it_and_verifies_on_a_new_export,
    ),
    (
        "killed_between_the_steps_of_a_verify_return_moves_the_counter_once",
        killed_between_the_steps_of_a_verify_return_moves_the_counter_once,
    ),
    (
        "a_verify_that_starts_again_runs_on_the_candidates_bytes_in_a_new_export",
        a_verify_that_starts_again_runs_on_the_candidates_bytes_in_a_new_export,
    ),
];

/// The tests of level `process`.
#[cfg(target_os = "linux")]
fn gated_tests() -> &'static [(&'static str, fn())] {
    linux::TESTS
}

#[cfg(not(target_os = "linux"))]
fn gated_tests() -> &'static [(&'static str, fn())] {
    // The backend is compiled out of a macOS build (SPEC 4.4).
    &[]
}

/// The variable that makes the tests of level `process` ordinary tests.
const GATE: &str = "SF_SANDBOX_TESTS";

/// The flags of libtest that take a value, which is no filter.
const WITH_VALUE: &[&str] = &["--format", "--test-threads", "--skip", "--color", "-Z"];

fn main() -> ExitCode {
    // The shim first: it is started with the environment of the command,
    // which names the fake agent's role.
    if std::env::args().nth(1).as_deref() == Some(factory_daemon::supervise::SUBCOMMAND) {
        return factory_daemon::supervise::run(std::env::args_os().skip(2).collect());
    }
    // `sf`'s credential helper (13.5), which a world over HTTP has git
    // start, and which first dumps its arguments and environment.
    if std::env::args().nth(1).as_deref() == Some(factory_daemon::credential::SUBCOMMAND) {
        if let Some(dump) = std::env::var_os("SF_TEST_DUMP") {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dump)
                .unwrap();
            let args: Vec<String> = std::env::args().collect();
            writeln!(file, "argv: {}", args.join(" ")).unwrap();
            for (key, value) in std::env::vars_os() {
                writeln!(file, "{}={}", key.display(), value.display()).unwrap();
            }
        }
        return factory_daemon::credential::run(std::env::args_os().skip(2).collect());
    }
    if std::env::var_os(ROLE).is_some() {
        return fake_agent::main(std::env::args_os().skip(1));
    }
    if let Some(dir) = std::env::var_os(SF_RUN) {
        return be_sf_run(Path::new(&dir));
    }
    if let Some(dir) = std::env::var_os(SF_DAEMON) {
        return be_sf_daemon(Path::new(&dir));
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some(linux::INIT) {
        return factory_daemon::sandbox_init::run(std::env::args_os().skip(2).collect());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    // The tests of level `process` are ignored without the gate, and with it
    // they are ordinary tests, as the others always are.
    let gated = std::env::var_os(GATE).is_some_and(|level| level == "process");
    let ignored_asked = flag("--ignored");
    let tests: Vec<(&str, fn())> = if ignored_asked {
        if gated {
            Vec::new()
        } else {
            gated_tests().to_vec()
        }
    } else if gated || flag("--include-ignored") {
        TESTS.iter().chain(gated_tests()).copied().collect()
    } else {
        TESTS.to_vec()
    };
    if flag("--list") {
        for (name, _) in &tests {
            println!("{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let mut filters = Vec::new();
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            words.next();
        } else if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let exact = flag("--exact");
    let mut failed = 0;
    for (name, test) in tests {
        let selected = filters.is_empty()
            || filters.iter().any(|filter| {
                if exact {
                    filter == &name
                } else {
                    name.contains(filter)
                }
            });
        if selected {
            let passed = std::panic::catch_unwind(test).is_ok();
            println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
            failed += usize::from(!passed);
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
