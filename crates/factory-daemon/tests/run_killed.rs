//! `sf run` killed with SIGKILL after each external write of `claim`, and
//! run again (the row "One foreground run (M1)" of 19.4, ORCH-7): the next
//! `sf run` completes the claim, and `fake-github` holds no second ref, no
//! second label change and no second status comment (INV-7, GH-5).
//!
//! This test binary has a harness of its own, so that it can also be the
//! `sf run` that is killed: run with [`ROLE`] set, it runs the command on
//! what the variables name, with the failpoints of this crate (19.2), and
//! runs no test. `fake-github` lives in the test process, so it outlives
//! every `sf run` that is killed (19.4).

#![expect(
    clippy::unwrap_used,
    reason = "a test binary whose harness is its own, which clippy does not see as test code (19.3)"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{Ecosystem as _, HostTriple, Rust};
use factory_core::engine::{
    Clock, IdGen, IssueKey, RepoId, Rounds, RunId, RunStatus, Sha, Stage, Timestamp,
};
use factory_core::labels::LABELS;
use factory_core::status::Marker;
use factory_daemon::failpoint;
use factory_daemon::process::{Command, Line};
use factory_daemon::run::{self, Inputs, Target};
use factory_github::permissions::TABLE;
use factory_store::{
    NewEvent, RunRow, RunWrite, SqliteStore, Store as _, StoredSnapshot, Transition, Usage,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Entry, FakeGitHub};
use factory_testkit::kill::sigkill;
use factory_testkit::timer::FakeTimer;
use serde_json::Value;

/// The variable that makes this binary the `sf run` under test. It holds
/// the directory of the test, which holds `config.toml`, `api` and `target`.
const ROLE: &str = "SF_TEST_RUN_KILLED_ROLE";

/// The longest that one `sf run` may take.
const LIMIT: Duration = Duration::from_secs(60);

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
const RUN: RunId = RunId(0x0190_0000_0000_7000_8000_0000_0000_0001);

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

fn main() -> ExitCode {
    if let Some(dir) = std::env::var_os(ROLE) {
        return be_sf_run(Path::new(&dir));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    if flag("--list") {
        // No test is ignored.
        if !flag("--ignored") {
            for (name, _) in TESTS {
                println!("{name}: test");
            }
        }
        return ExitCode::SUCCESS;
    }
    let mut filters = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            rest.next();
        } else if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let exact = flag("--exact");
    let mut failed = 0;
    for (name, test) in TESTS {
        let name: &str = name;
        let selected = filters.is_empty()
            || filters.iter().any(|filter| {
                if exact {
                    *filter == name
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

/// The tests, by name.
const TESTS: [(&str, fn()); 5] = [
    (
        "killed_after_the_create_of_the_ref",
        killed_after_the_create_of_the_ref,
    ),
    (
        "killed_after_the_force_update_of_a_cancelled_runs_ref",
        killed_after_the_force_update_of_a_cancelled_runs_ref,
    ),
    (
        "killed_after_the_label_is_added",
        killed_after_the_label_is_added,
    ),
    (
        "killed_after_a_label_is_removed",
        killed_after_a_label_is_removed,
    ),
    (
        "killed_after_the_create_of_the_status_comment",
        killed_after_the_create_of_the_status_comment,
    ),
];

/// The options of libtest that take a value, which a filter is not.
const WITH_VALUE: &[&str] = &["--format", "--test-threads", "--skip", "--color", "-Z"];

/// `sf run` on what `dir` names, with the report as JSON on stdout.
fn be_sf_run(dir: &Path) -> ExitCode {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let config = OperatorConfig::parse(read("config.toml").as_bytes()).unwrap();
    let target = Target::parse(read("target").trim()).unwrap();
    let api = read("api");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let report = runtime.block_on(run::run(
        &config,
        &target,
        Inputs {
            api: api.trim(),
            timer: Arc::new(FakeTimer::new(0.5)),
            triple: Some(HOST),
            clock: &FixedClock,
            ids: &mut OneId,
            sessions: None,
            shutdown: tokio_util::sync::CancellationToken::new(),
        },
    ));
    println!("{}", report.json());
    ExitCode::SUCCESS
}

/// A scratch directory and `fake-github` with the scratch repository fit
/// for the factory, and an issue of the operator's that is approved.
struct World {
    dir: PathBuf,
    fake: FakeGitHub,
    number: u64,
    head: String,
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

impl World {
    /// The issue carries `labels` besides `state:ready`.
    fn new(test: &str, labels: &[&str]) -> Self {
        let dir = std::env::temp_dir().join(format!("sf-run-killed-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = MadeUpKey::generate();
        let key_file = dir.join("app-key.pem");
        std::fs::write(&key_file, &key.private_pem).unwrap();
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600)).unwrap();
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
        let head = fake.commit(
            SCRATCH,
            &[
                ("AGENTS.md", Entry::File(b"# Agents\n")),
                (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
                (Rust.toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
                ("src/lib.rs", Entry::File(b"")),
            ],
        );
        let operator = Actor::user("sapientpants", 305_936);
        fake.set_role(SCRATCH, &operator, "admin");
        let number = fake.open_issue(SCRATCH, Some(&operator), "Title", BODY);
        for label in labels {
            fake.change_issue(SCRATCH, number, Some(&operator), Change::Label(label));
        }
        fake.advance(Duration::from_secs(1));
        fake.change_issue(
            SCRATCH,
            number,
            Some(&operator),
            Change::Label("state:ready"),
        );

        let toolchains = dir.join("toolchains");
        let tools = dir.join("tools");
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
        let token_file = dir.join("token");
        std::fs::write(&token_file, format!("{TOKEN}\n")).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let config = format!(
            "schema_version = 1\ndata_dir = {:?}\ntools_dir = {tools:?}\n\
             [credentials]\nsubscription_token_file = {token_file:?}\n\
             [sandbox]\nlevel = \"process\"\n\
             [github]\napp_id = {APP}\nprivate_key_file = {key_file:?}\n\
             [ecosystem.rust]\ntoolchains_dir = {toolchains:?}\n\
             {PRICE}[[repository]]\nname = \"{SCRATCH}\"\nreview = false\n",
            dir.join("data"),
        );
        std::fs::write(dir.join("config.toml"), config).unwrap();
        std::fs::write(dir.join("target"), format!("{SCRATCH}#{number}")).unwrap();
        std::fs::write(dir.join("api"), fake.url()).unwrap();
        Self {
            dir,
            fake,
            number,
            head,
        }
    }

    fn branch(&self) -> String {
        format!("factory/issue-{}", self.number)
    }

    fn store(&self) -> SqliteStore {
        std::fs::create_dir_all(self.dir.join("data")).unwrap();
        SqliteStore::open(&self.dir.join("data")).unwrap()
    }

    /// Runs `sf run` as a process of its own. With a failpoint, it is
    /// killed with SIGKILL once it reports that it reached it, and `None`
    /// is returned; without, its report.
    fn sf_run(&self, failpoint: Option<&str>) -> Option<Value> {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            tokio::time::timeout(LIMIT, self.sf_run_async(failpoint))
                .await
                .unwrap_or_else(|_| panic!("`sf run` took longer than {LIMIT:?}"))
        })
    }

    async fn sf_run_async(&self, failpoint: Option<&str>) -> Option<Value> {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env(ROLE, &self.dir);
        if let Some(name) = failpoint {
            command.env(failpoint::VARIABLE, name);
        }
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            let Line::Text(text) = line else { continue };
            if let Some(name) = failpoint
                && text == format!("failpoint {name}")
            {
                sigkill(process.id()).unwrap();
                process.wait().await.unwrap();
                return None;
            }
            stdout.push_str(&text);
        }
        let status = process.wait().await.unwrap();
        assert!(
            failpoint.is_none(),
            "`sf run` never reached the failpoint {failpoint:?}: {status:?} {stdout}"
        );
        Some(serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}")))
    }

    /// Kills `sf run` at `failpoint`, runs it again, and asserts that the
    /// claim is complete with one ref, one change of each label and one
    /// status comment.
    fn killed_at(&self, failpoint: &str, removed: &[&str]) {
        assert_eq!(self.sf_run(Some(failpoint)), None);
        {
            // The attempt was on the row before the create was sent (8.5).
            let store = self.store();
            let row = store.run(RUN).unwrap().unwrap();
            assert_eq!(row.stage, Stage::Claim, "{failpoint}");
            assert!(row.ref_attempted, "{failpoint}");
        }
        let report = self.sf_run(None).unwrap();
        assert_eq!(report["outcome"], "claimed", "{failpoint}: {report}");
        assert_eq!(report["stage"], "implement", "{report}");
        let row = self.store().run(RUN).unwrap().unwrap();
        assert_eq!(row.stage, Stage::Implement);
        assert_eq!(row.status, RunStatus::Active);
        // One ref, at `base_sha`.
        assert_eq!(
            self.fake.branch(SCRATCH, &self.branch()),
            Some(self.head.clone())
        );
        let created = self
            .fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path.ends_with("/git/refs"))
            .count();
        assert!(created <= 2, "{created} creates");
        let forced = self
            .fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "PATCH")
            .count();
        assert!(forced <= 1, "{forced} force-updates");
        // One change of each label of the claim, by the App's bot.
        let changes: Vec<(bool, String)> = self
            .fake
            .label_changes(SCRATCH, self.number)
            .into_iter()
            .filter(|change| change.actor.as_deref() == Some("sf-scratch-app"))
            .map(|change| (change.added, change.label))
            .collect();
        let mut expected = vec![(true, "state:in-progress".to_owned())];
        expected.extend(removed.iter().map(|label| (false, (*label).to_owned())));
        assert_eq!(changes, expected, "{failpoint}");
        assert_eq!(
            self.fake.issue_labels(SCRATCH, self.number),
            ["state:in-progress"]
        );
        // One status comment, whose id the row holds (GH-5, 8.5).
        let comments = self.fake.comments(SCRATCH, self.number);
        assert_eq!(comments.len(), 1, "{failpoint}: {comments:?}");
        let marker = Marker::read(&comments[0].body).unwrap();
        assert_eq!(marker.run_id, run::run_id_text(RUN), "{failpoint}");
        assert_eq!(row.status_comment, Some(comments[0].id), "{failpoint}");
    }
}

fn killed_after_the_create_of_the_status_comment() {
    let world = World::new("status", &[]);
    world.killed_at("create-status-comment", &["state:ready"]);
    // The next `sf run` found it by its marker and made no second create.
    let creates = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/comments"))
        .count();
    assert_eq!(creates, 1);
}

fn killed_after_the_create_of_the_ref() {
    let world = World::new("create", &[]);
    world.killed_at("create-ref", &["state:ready"]);
}

fn killed_after_the_label_is_added() {
    let world = World::new("add", &[]);
    world.killed_at("add-label", &["state:ready"]);
}

fn killed_after_a_label_is_removed() {
    // Two labels to remove: the kill comes after the first.
    let world = World::new("remove", &["needs:clarification"]);
    world.killed_at("remove-label", &["needs:clarification", "state:ready"]);
}

fn killed_after_the_force_update_of_a_cancelled_runs_ref() {
    let mut world = World::new("force", &[]);
    // A cancelled run of the store left the ref, at an older commit.
    let old = world
        .fake
        .commit(SCRATCH, &[("old.md", Entry::File(b"old\n"))]);
    let head = world.fake.commit(
        SCRATCH,
        &[
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
            (Rust.toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
            ("src/lib.rs", Entry::File(b"")),
        ],
    );
    world.fake.set_branch(SCRATCH, &world.branch(), &old);
    let issue = IssueKey {
        repo: RepoId(world.fake.repository_id(SCRATCH)),
        number: world.number,
    };
    let cancelled = RunRow {
        id: RunId(9),
        issue,
        claimed_at: Timestamp(9),
        stage: Stage::Implement,
        status: RunStatus::Cancelled,
        attempt: 1,
        rounds: Rounds::default(),
        deadline: None,
        branch: Some(world.branch()),
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{}".to_vec(),
            snapshot_sha256: "a".repeat(64),
            title_body_sha256: "b".repeat(64),
        },
        base_sha: Sha(old.clone()),
        policy_sha: Sha(old),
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
    let event = NewEvent {
        run: RunId(9),
        at: Timestamp(9),
        kind: "claim".to_owned(),
        detail: "{}".to_owned(),
    };
    world
        .store()
        .commit(Transition::event(event).with_run(RunWrite::Insert(cancelled)))
        .unwrap();
    world.head = head;
    world.killed_at("force-ref", &["state:ready"]);
}
