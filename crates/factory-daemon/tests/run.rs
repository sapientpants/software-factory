//! `sf run` against `fake-github` (CLI-3, 8.8): the start of ORCH-8, step 1
//! of the claim in its order and the run row of step 2 (8.2), and the cases
//! of the row "Issue" of 19.4 that end a claim. In each case that ends the
//! claim the store holds no run row and `fake-github` no write. And the read
//! of ORCH-9 on a run that exists and has no pull request: each row that
//! stops it, `state:ready` on it, the two cancels and the claim after a
//! cancel (19.4, "One foreground run (M1)").

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{Ecosystem as _, HostTriple, Rust};
use factory_core::enforcement::{Mode, Record, Ruleset};
use factory_core::engine::{
    Clock, IdGen, IssueKey, RepoId, Rounds, RunId, RunStatus, Sha, Stage, Timestamp,
};
use factory_core::labels::LABELS;
use factory_core::probe::{Feature, Probe};
use factory_core::snapshot::title_body_sha256;
use factory_core::status::Marker;
use factory_daemon::run::{
    self, Ended, Inputs, OtherRun, Outcome, Report, Target, Uuid7, run_id_text,
};
use factory_github::permissions::TABLE;
use factory_store::{
    NewEvent, RunRow, RunWrite, SqliteStore, Store, StoreError, StoredSnapshot, Transition, Usage,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Entry, FakeGitHub, IssueComment};
use factory_testkit::timer::FakeTimer;
use serde_json::{Value, json};

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
const CLAIMED_AT: Timestamp = Timestamp(1_764_000_000_000);
const RUN: RunId = RunId(0x0190_0000_0000_7000_8000_0000_0000_0001);

const POLICY: &str = "schema_version = 1\necosystem = \"rust\"\n\
    [stages]\nplan = false\n\
    [models]\nplan = { id = \"claude-opus-5-5\", effort = \"high\" }\n\
    implement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
    [verify]\ncommands = [\"make test\"]\n\
    [tools]\nnextest = \"0.9.105\"\n";

const TOOLCHAIN: &str = "[toolchain]\nchannel = \"1.100.0\"\n";

const PRICE: &str = "[prices.\"claude-opus-5-5\"]\ninput = 4.0\noutput = 20.0\n\
    cache_read = 0.2\ncache_write_5m = 5.0\ncache_write_1h = 8.0\n";

const BODY: &str = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n\
    - AC-1 (test): WHEN x THE SYSTEM SHALL y.\n";

/// A token value as long as the scan asks, and made up.
const TOKEN: &str = "sk-made-up-token-value-0123456789abcdef";

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        CLAIMED_AT
    }
}

struct OneId;

impl IdGen for OneId {
    fn run_id(&mut self) -> RunId {
        RUN
    }
}

/// What the host holds.
#[derive(Clone, Copy)]
struct Host {
    toolchain: bool,
    tool: bool,
    price: bool,
}

const EVERYTHING: Host = Host {
    toolchain: true,
    tool: true,
    price: true,
};

/// A scratch directory, `fake-github` with the scratch repository fit for
/// the factory, and the operator.
struct World {
    dir: PathBuf,
    fake: FakeGitHub,
    timer: Arc<FakeTimer>,
    operator: Actor,
    key: PathBuf,
    /// The head of the default branch.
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
    /// The repository holds every label of 5.2.
    fn new(test: &str) -> Self {
        Self::with_labels(test, &LABELS)
    }

    /// The repository holds `labels`.
    fn with_labels(test: &str, labels: &[&str]) -> Self {
        let dir = std::env::temp_dir().join(format!("sf-run-{}-{test}", std::process::id()));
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
        for label in labels {
            fake.add_label(SCRATCH, label);
        }
        let head = fake.commit(SCRATCH, &committed());
        let operator = Actor::user("sapientpants", 305_936);
        fake.set_role(SCRATCH, &operator, "admin");
        Self {
            dir,
            fake,
            timer: Arc::new(FakeTimer::new(0.5)),
            operator,
            key: file,
            head,
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.dir.join("data")
    }

    /// The operator configuration of a host that holds what `host` says,
    /// with `token` in the token file.
    fn config(&self, host: Host, token: &str) -> OperatorConfig {
        let toolchains = self.dir.join("toolchains");
        let tools = self.dir.join("tools");
        std::fs::create_dir_all(&toolchains).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        if host.toolchain {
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
        }
        if host.tool {
            executable(&tools.join("nextest/0.9.105/bin/nextest"));
        }
        let token_file = self.dir.join("token");
        std::fs::write(&token_file, format!("{token}\n")).unwrap();
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut text = format!(
            "schema_version = 1\ndata_dir = {:?}\ntools_dir = {tools:?}\n\
             [credentials]\nsubscription_token_file = {token_file:?}\n\
             [sandbox]\nlevel = \"process\"\n\
             [github]\napp_id = {APP}\nprivate_key_file = {:?}\n\
             [ecosystem.rust]\ntoolchains_dir = {toolchains:?}\n",
            self.data_dir(),
            self.key,
        );
        if host.price {
            text.push_str(PRICE);
        }
        text.push_str(&format!(
            "[[repository]]\nname = \"{SCRATCH}\"\nreview = false\n"
        ));
        OperatorConfig::parse(text.as_bytes()).unwrap()
    }

    /// A second passes, for the fake and for the adapter.
    fn tick(&self) {
        self.fake.advance(Duration::from_secs(1));
        self.timer.advance(Duration::from_secs(1));
    }

    fn change(&self, number: u64, change: Change<'_>) {
        self.tick();
        self.fake
            .change_issue(SCRATCH, number, Some(&self.operator), change);
    }

    /// An issue of the operator's with `title` and `body`, approved.
    fn approved(&self, title: &str, body: &str) -> u64 {
        let number = self
            .fake
            .open_issue(SCRATCH, Some(&self.operator), title, body);
        self.change(number, Change::Label("state:ready"));
        number
    }

    async fn run_with(&self, config: &OperatorConfig, number: u64) -> Report {
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        run::run(
            config,
            &target,
            Inputs {
                api: self.fake.url(),
                timer: self.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids: &mut OneId,
                sessions: None,
                shutdown: tokio_util::sync::CancellationToken::new(),
            },
        )
        .await
    }

    async fn run(&self, number: u64) -> Report {
        self.run_with(&self.config(EVERYTHING, TOKEN), number).await
    }

    /// Every request that writes to GitHub: neither a read, nor the mint of
    /// a token, nor a GraphQL query.
    fn writes(&self) -> Vec<String> {
        self.fake
            .requests()
            .into_iter()
            .filter(|request| {
                request.method != "GET"
                    && !request.path.ends_with("/access_tokens")
                    && request.path != "/graphql"
            })
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }

    /// The status comments of the issue `number`: the App's comments whose
    /// body starts with the marker block (GH-5).
    fn status_comments(&self, number: u64) -> Vec<IssueComment> {
        self.fake
            .comments(SCRATCH, number)
            .into_iter()
            .filter(|comment| comment.author.as_deref() == Some("sf-scratch-app[bot]"))
            .filter(|comment| Marker::read(&comment.body).is_some())
            .collect()
    }

    /// The marker of the one status comment of the issue `number`.
    fn marker(&self, number: u64) -> Marker {
        let comments = self.status_comments(number);
        assert_eq!(comments.len(), 1, "{comments:?}");
        Marker::read(&comments[0].body).unwrap()
    }

    /// The edit of the status comment of the issue `number` (5.4).
    fn status_edit(&self, number: u64) -> String {
        let id = self.status_comments(number)[0].id;
        format!("PATCH /repos/{SCRATCH}/issues/comments/{id}")
    }

    fn store(&self) -> SqliteStore {
        SqliteStore::open(&self.data_dir()).unwrap()
    }

    fn issue(&self, number: u64) -> IssueKey {
        IssueKey {
            repo: self.repo(),
            number,
        }
    }

    /// The id that the fake gives the scratch repository.
    fn repo(&self) -> RepoId {
        let request = self
            .fake
            .requests()
            .into_iter()
            .find(|request| request.path == format!("/repos/{SCRATCH}"));
        assert!(request.is_some(), "the repository was not read");
        RepoId(self.fake.repository_id(SCRATCH))
    }

    /// Asserts that the claim of `number` ended with nothing written.
    fn nothing_written(&self, number: u64) {
        assert_eq!(self.writes(), Vec::<String>::new());
        assert_eq!(self.store().active_run(self.issue(number)).unwrap(), None);
    }
}

fn committed() -> Vec<(&'static str, Entry<'static>)> {
    vec![
        ("AGENTS.md", Entry::File(b"# Agents\n")),
        (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
        (Rust.toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ("src/lib.rs", Entry::File(b"")),
    ]
}

fn ended(report: &Report) -> &Ended {
    match &report.outcome {
        Outcome::Ended(ended) => ended,
        other => panic!("{other:?}\n{}", report.text()),
    }
}

fn json(report: &Report) -> Value {
    serde_json::from_str(&report.json()).unwrap()
}

/// The `text` of each item of the JSON report.
fn items(report: &Report) -> Vec<String> {
    json(report)["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap().to_owned())
        .collect()
}

// The target.

#[test]
fn a_target_is_owner_repo_and_a_number() {
    let target = Target::parse("sapientpants/sf-scratch#12").unwrap();
    assert_eq!(target.number, 12);
    assert_eq!(target.to_string(), "sapientpants/sf-scratch#12");
    for refused in [
        "sapientpants/sf-scratch",
        "sapientpants/sf-scratch#",
        "sapientpants/sf-scratch#0",
        "sapientpants/sf-scratch#07",
        "sapientpants/sf-scratch#+7",
        "sapientpants/sf-scratch#7a",
        "sf-scratch#7",
        "#7",
    ] {
        assert_eq!(Target::parse(refused), None, "{refused}");
    }
}

// The run id.

#[test]
fn a_run_id_is_written_as_a_uuid() {
    assert_eq!(run_id_text(RUN), "01900000-0000-7000-8000-000000000001");
    assert_eq!(
        run_id_text(RunId(u128::MAX)),
        "ffffffff-ffff-ffff-ffff-ffffffffffff"
    );
}

#[test]
fn a_run_id_is_a_uuidv7_of_the_time_with_random_bits() {
    let mut ids = Uuid7::new(FixedClock);
    let drawn: Vec<u128> = (0..200).map(|_| ids.run_id().0).collect();
    let (mut rand_a, mut rand_b) = (0, 0);
    for id in &drawn {
        assert_eq!(id >> 80, u128::from(CLAIMED_AT.0), "{id:032x}");
        assert_eq!((id >> 76) & 0xf, 7, "{id:032x}");
        assert_eq!((id >> 62) & 0b11, 0b10, "{id:032x}");
        rand_a |= (id >> 64) & 0xfff;
        rand_b |= id & ((1 << 62) - 1);
    }
    // Every random bit is set in some id, and no two ids are one.
    assert_eq!(rand_a, 0xfff);
    assert_eq!(rand_b, (1 << 62) - 1);
    let distinct: std::collections::BTreeSet<_> = drawn.iter().collect();
    assert_eq!(distinct.len(), drawn.len());
}

// The command.

#[test]
fn main_fails_on_a_target_that_is_no_issue() {
    let code = run::main("sapientpants/sf-scratch", true);
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::FAILURE)
    );
}

// The start of ORCH-8.

#[tokio::test]
async fn a_token_that_is_too_short_ends_the_command_before_the_store_lock() {
    let world = World::new("short-token");
    let number = world.approved("Title", BODY);
    let config = world.config(EVERYTHING, "too short");
    let report = world.run_with(&config, number).await;
    let Outcome::Refused(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(why.contains("9 bytes"), "{why}");
    assert!(!report.text().contains("too short"), "{}", report.text());
    // Nothing was done: no lock, no store and no request.
    assert!(!world.data_dir().exists());
    assert_eq!(world.fake.requests(), []);
}

#[tokio::test]
async fn a_store_that_another_process_holds_is_refused() {
    let world = World::new("locked");
    let number = world.approved("Title", BODY);
    std::fs::create_dir_all(world.data_dir()).unwrap();
    let held = world.store();
    let report = world.run(number).await;
    let Outcome::Refused(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(why.contains("holds the store lock"), "{why}");
    assert_eq!(world.fake.requests(), []);
    drop(held);
}

fn other_row(id: u128, issue: IssueKey, stage: Stage) -> RunRow {
    RunRow {
        id: RunId(id),
        issue,
        claimed_at: Timestamp(id as u64),
        stage,
        status: RunStatus::Active,
        attempt: 1,
        rounds: Rounds::default(),
        deadline: None,
        branch: None,
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{}".to_vec(),
            snapshot_sha256: "a".repeat(64),
            title_body_sha256: "b".repeat(64),
        },
        base_sha: Sha("1".repeat(40)),
        policy_sha: Sha("1".repeat(40)),
        ref_attempted: false,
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
    }
}

fn insert(store: &SqliteStore, row: RunRow) -> Result<(), StoreError> {
    let event = NewEvent {
        run: row.id,
        at: row.claimed_at,
        kind: "claim".to_owned(),
        detail: "{}".to_owned(),
    };
    store.commit(Transition::event(event).with_run(RunWrite::Insert(row)))
}

#[tokio::test]
async fn every_other_non_terminal_run_is_named_with_its_issue_and_its_stage() {
    let world = World::new("others");
    let number = world.approved("Title", BODY);
    let repo = RepoId(world.fake.repository_id(SCRATCH));
    let elsewhere = IssueKey {
        repo: RepoId(99),
        number: 4,
    };
    let here = IssueKey { repo, number: 40 };
    {
        std::fs::create_dir_all(world.data_dir()).unwrap();
        let store = world.store();
        insert(&store, other_row(1, elsewhere, Stage::Implement)).unwrap();
        insert(&store, other_row(2, here, Stage::Ci)).unwrap();
    }
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{report:?}"
    );
    assert_eq!(
        report.others,
        [
            OtherRun {
                run: RunId(1),
                issue: elsewhere,
                stage: Stage::Implement,
            },
            OtherRun {
                run: RunId(2),
                issue: here,
                stage: Stage::Ci,
            },
        ]
    );
    let text = report.text();
    assert!(
        text.contains("issue #4 of repository 99 is not terminal; its stage is `implement`"),
        "{text}"
    );
    assert!(text.contains("issue #40 of repository"), "{text}");
    let others = &json(&report)["others"];
    assert_eq!(others[1]["issue"], 40);
    assert_eq!(others[1]["stage"], "ci");
}

/// A run whose row is of a version that this build does not know is not
/// driven, and the report names it (18.1); the issue named is claimed
/// beside it.
#[tokio::test]
async fn a_run_of_an_unknown_state_version_is_named_and_not_driven() {
    let world = World::new("unknown-version");
    let number = world.approved("Title", BODY);
    let elsewhere = IssueKey {
        repo: RepoId(99),
        number: 4,
    };
    {
        std::fs::create_dir_all(world.data_dir()).unwrap();
        insert(&world.store(), other_row(1, elsewhere, Stage::Implement)).unwrap();
        let db =
            rusqlite::Connection::open(world.data_dir().join(factory_store::STORE_FILE)).unwrap();
        db.execute("UPDATE runs SET state_version = 99", [])
            .unwrap();
    }
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{report:?}"
    );
    assert_eq!(report.others, []);
    assert_eq!(
        report.unknown,
        [factory_store::UnknownRun {
            run: RunId(1),
            issue: elsewhere,
            version: 99,
        }]
    );
    let text = report.text();
    assert!(
        text.contains(
            "issue #4 of repository 99 has state version 99, which this build does not know; \
             it is not driven (18.1)"
        ),
        "{text}"
    );
    assert_eq!(json(&report)["unknown"][0]["state_version"], 99);
    // Nothing of it changed: its row is as it was written.
    let db = rusqlite::Connection::open(world.data_dir().join(factory_store::STORE_FILE)).unwrap();
    let (version, stage): (u32, String) = db
        .query_row(
            "SELECT state_version, stage FROM runs WHERE issue = 4",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((version, stage.as_str()), (99, "implement"));
}

#[tokio::test]
async fn the_other_runs_are_named_also_where_github_does_not_answer() {
    let world = World::new("others-offline");
    let elsewhere = IssueKey {
        repo: RepoId(99),
        number: 4,
    };
    {
        std::fs::create_dir_all(world.data_dir()).unwrap();
        insert(&world.store(), other_row(1, elsewhere, Stage::Implement)).unwrap();
    }
    // An App that is installed on no repository of the allowlist.
    let target = Target::parse("sapientpants/elsewhere#1").unwrap();
    let mut config = world.config(EVERYTHING, TOKEN);
    config.repositories[0].name = "sapientpants/elsewhere".to_owned();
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
            shutdown: tokio_util::sync::CancellationToken::new(),
        },
    )
    .await;
    assert!(matches!(report.outcome, Outcome::Failed(_)), "{report:?}");
    assert_eq!(report.others.len(), 1, "{report:?}");
    assert_eq!(report.others[0].issue, elsewhere);
}

// The claim and its row.

#[tokio::test]
async fn a_claim_inserts_the_row_creates_the_ref_and_changes_the_labels() {
    let world = World::new("claimed");
    let number = world.approved("Fix the thing", &format!("<!-- hidden -->\n{BODY}"));
    world.change(number, Change::Label("risk:high"));
    // The labels of a class come after the approval, but the claim reads
    // them under SEC-1 all the same.
    let report = world.run(number).await;
    let branch = format!("factory/issue-{number}");
    assert_eq!(
        report.outcome,
        Outcome::Claimed {
            run: RUN,
            stage: Stage::Plan,
            branch: branch.clone(),
        },
        "{}",
        report.text()
    );
    assert!(
        report
            .text()
            .contains("whose session this build does not start"),
        "{}",
        report.text()
    );
    assert_eq!(report.exit_code(), std::process::ExitCode::FAILURE);
    // Steps 3 to 5, in their order (ORCH-7).
    assert_eq!(
        world.writes(),
        [
            format!("POST /repos/{SCRATCH}/git/refs"),
            format!("POST /repos/{SCRATCH}/issues/{number}/labels"),
            format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Aready"),
            format!("POST /repos/{SCRATCH}/issues/{number}/comments"),
        ]
    );
    // 5.4: the marker holds the fields of `v1` that the run has.
    let marker = world.marker(number);
    assert_eq!(marker.run_id, run::run_id_text(RUN));
    assert_eq!(marker.stage, "claim");
    assert_eq!(marker.attempt, 1);
    assert_eq!(marker.branch.as_deref(), Some(branch.as_str()));
    assert_eq!(marker.base_sha.as_deref(), Some(world.head.as_str()));
    assert_eq!(marker.policy_sha.as_deref(), Some(world.head.as_str()));
    assert_eq!(marker.risk.as_deref(), Some("high"));
    assert_eq!(marker.pr, None);
    assert_eq!(marker.head_sha, None);
    assert_eq!(marker.factory_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(
        world.fake.branch(SCRATCH, &branch),
        Some(world.head.clone())
    );
    assert_eq!(
        world.fake.issue_labels(SCRATCH, number),
        ["risk:high", "state:in-progress"]
    );

    let head = world.head.clone();
    let store = world.store();
    let row = store.active_run(world.issue(number)).unwrap().unwrap();
    assert_eq!(row.id, RUN);
    // 7.4, CFG-1: the policy's `false` never removes the plan gate, so an
    // issue of `risk:high` plans.
    assert_eq!(row.stage, Stage::Plan);
    assert!(row.engine.plans);
    assert_eq!(row.status, RunStatus::Active);
    assert_eq!(row.claimed_at, CLAIMED_AT);
    assert_eq!(row.base_sha, Sha(head.clone()));
    assert_eq!(row.policy_sha, Sha(head));
    assert!(row.ref_attempted);
    assert_eq!(row.branch, Some(branch.clone()));
    assert_eq!(
        row.status_comment,
        Some(world.status_comments(number)[0].id)
    );
    assert_eq!(
        row.snapshot.snapshot_sha256,
        marker.snapshot_sha256.unwrap()
    );
    assert_eq!(
        row.snapshot.title_body_sha256,
        marker.title_body_sha256.unwrap()
    );
    assert_eq!(row.snapshot.snapshot_sha256.len(), 64);
    assert_eq!(row.snapshot.title_body_sha256.len(), 64);
    let snapshot: Value = serde_json::from_slice(&row.snapshot.bytes).unwrap();
    assert_eq!(snapshot["title"]["text"], "Fix the thing");
    assert_eq!(snapshot["body"]["text"], format!("\n{BODY}"));
    assert_eq!(snapshot["body"]["removed"]["html_comments"], 15);
    assert_eq!(snapshot["title"]["removed"]["html_comments"], 0);
    assert_eq!(snapshot["classes"]["risk"], "high");
    assert_eq!(snapshot["classes"]["labels"], json!(["risk:high"]));
    let data = json(&report);
    assert_eq!(data["outcome"], "claimed");
    assert_eq!(data["stage"], "plan");
    assert_eq!(data["branch"], branch);
    assert_eq!(data["run"], "01900000-0000-7000-8000-000000000001");
    assert_eq!(data["ok"], false);
}

#[tokio::test]
async fn a_second_run_finds_the_row_past_its_claim_and_claims_nothing_anew() {
    let world = World::new("second");
    let number = world.approved("Title", BODY);
    world.run(number).await;
    let requests = world.fake.requests().len();
    let report = world.run(number).await;
    assert_eq!(
        report.outcome,
        Outcome::Exists {
            run: RUN,
            stage: Stage::Implement
        }
    );
    assert_eq!(report.others, []);
    // It read the repository's id and made the capability probe, its labels
    // (GH-3a) and one query of its features (4.3); then the detection of
    // the mode that is due with the probe, from the policy at the head of
    // the default branch (4.1); then the issue in one query and the head of
    // the work branch (ORCH-9), and nothing of the claim. The run has no
    // pull request to read.
    let after: Vec<String> = world.fake.requests()[requests..]
        .iter()
        .map(|request| {
            // The objects of the policy, by their kind alone.
            let path = request.path.clone();
            match path.rsplit_once('/') {
                Some((kind, _)) if kind.ends_with("/git/trees") || kind.ends_with("/git/blobs") => {
                    kind.to_owned()
                }
                _ => path,
            }
        })
        .filter(|path| path.starts_with("/repos/") && !path.ends_with("/installation"))
        .collect();
    let trees = format!("/repos/{SCRATCH}/git/trees");
    let blobs = format!("/repos/{SCRATCH}/git/blobs");
    assert_eq!(
        after,
        [
            format!("/repos/{SCRATCH}"),
            format!("/repos/{SCRATCH}/labels?per_page=100&page=1"),
            format!("/repos/{SCRATCH}"),
            format!("/repos/{SCRATCH}/git/ref/heads/main"),
            trees.clone(),
            trees,
            blobs.clone(),
            blobs.clone(),
            blobs,
            format!("/repos/{SCRATCH}"),
            format!("/repos/{SCRATCH}/rules/branches/main?per_page=100&page=1"),
            format!("/repos/{SCRATCH}/git/ref/heads/factory/issue-{number}"),
        ]
    );
    let queries = world.fake.requests()[requests..]
        .iter()
        .filter(|request| request.path == "/graphql")
        .count();
    assert_eq!(queries, 2);
    assert_eq!(json(&report)["outcome"], "exists");
    // GH-14, P-53: the store's cache outlives the first `sf run`. The second
    // mints a token of its own, to which GitHub answers each first read
    // whole, and its read of the installation, with the App's JSON Web
    // Token, is answered 304, as are its later reads of the repository
    // with its own token.
    let answered_304: Vec<String> = world.fake.requests()[requests..]
        .iter()
        .filter(|request| request.not_modified)
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(
        answered_304,
        [
            format!("/repos/{SCRATCH}/installation"),
            format!("/repos/{SCRATCH}"),
            format!("/repos/{SCRATCH}"),
        ]
    );
}

#[tokio::test]
async fn step_1_is_made_in_its_order() {
    let world = World::new("order");
    let number = world.approved("Title", BODY);
    world.run(number).await;
    let kind = |path: &str| -> Option<&'static str> {
        let path = path.split('?').next().unwrap();
        let rest = path.strip_prefix(&format!("/repos/{SCRATCH}"))?;
        Some(if rest.is_empty() {
            "repository"
        } else if rest.starts_with("/labels") {
            "labels"
        } else if rest.starts_with("/rules/branches/") {
            "rules"
        } else if rest.contains("/permission") {
            "permission"
        } else if rest.starts_with("/git/ref/") {
            "head"
        } else if rest.starts_with("/git/trees/") {
            "tree"
        } else if rest.starts_with("/git/blobs/") {
            "blob"
        } else {
            return None;
        })
    };
    let mut order: Vec<&str> = Vec::new();
    for request in world.fake.requests() {
        // The query that follows the labels is that of the features (4.3).
        let step = if request.path == "/graphql" {
            Some(if order.last() == Some(&"labels") {
                "probe"
            } else {
                "issue"
            })
        } else if request.path.starts_with("/users/") {
            Some("bot")
        } else {
            kind(&request.path)
        };
        if let Some(step) = step
            && order.last() != Some(&step)
        {
            order.push(step);
        }
    }
    assert_eq!(
        order,
        [
            "repository",
            "labels",
            "probe",
            "rules",
            "issue",
            "permission",
            "bot",
            "repository",
            "head",
            "tree",
            "blob",
            // 4.1: the mode, with the required checks of the policy.
            "repository",
            "rules",
        ]
    );
    let trees: Vec<String> = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.path.contains("/git/trees/"))
        .map(|request| request.path)
        .collect();
    assert!(trees[0].ends_with("?recursive=1"), "{trees:?}");
}

// The cases that end a claim.

#[tokio::test]
async fn a_repository_that_lacks_labels_is_named_label_by_label() {
    let labels: Vec<&str> = LABELS
        .into_iter()
        .filter(|label| *label != "risk:low")
        .map(|label| {
            if label == "state:ready" {
                "State:Ready"
            } else {
                label
            }
        })
        .collect();
    let world = World::with_labels("labels", &labels);
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    assert!(matches!(ended(&report), Ended::Labels(_)), "{report:?}");
    assert_eq!(
        items(&report),
        [
            "`state:ready` is missing: the repository has `State:Ready`, which differs only in \
             letter case",
            "`risk:low` is missing",
        ]
    );
    assert!(report.text().contains("GH-3a"), "{}", report.text());
    world.nothing_written(number);
    // The probe that found them missing is in the store (4.3).
    let probe = world.store().probe(world.repo()).unwrap().unwrap();
    let names: Vec<&str> = probe.missing.iter().map(|missing| missing.name).collect();
    assert_eq!(names, ["state:ready", "risk:low"]);
}

// The capability probe (4.3).

#[tokio::test]
async fn the_probe_is_made_at_the_start_and_recorded_with_what_it_found() {
    let world = World::new("probe");
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{report:?}"
    );
    assert_eq!(
        world.store().probe(world.repo()).unwrap(),
        Some(Probe {
            at: CLAIMED_AT,
            missing: Vec::new(),
            found: BTreeSet::from([
                Feature::Rulesets,
                Feature::IssueTypes,
                Feature::SubIssues,
                Feature::IssueDependencies,
            ]),
        })
    );
    // A second `sf run` makes it again, though it is not due.
    world.fake.offer_every_feature(SCRATCH);
    world.run(number).await;
    let probe = world.store().probe(world.repo()).unwrap().unwrap();
    assert_eq!(probe.found, BTreeSet::from(Feature::ALL));
}

// The enforcement mode of the repository (4.1, DEP-4).

/// The ruleset of 20.3 for `main`, with the factory checks from the App of
/// these tests and no CI check, since the policy names none (VAL-8).
fn recommended(world: &World, ruleset: u64) {
    let entry = |kind: &str, parameters: Value| {
        json!({
            "type": kind,
            "ruleset_source_type": "Repository",
            "ruleset_source": SCRATCH,
            "ruleset_id": ruleset,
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
            }),
        ),
        entry(
            "required_status_checks",
            json!({
                "required_status_checks": [
                    { "context": "factory/integrity", "integration_id": APP },
                    { "context": "factory/verify", "integration_id": APP },
                    { "context": "factory/review", "integration_id": APP },
                ],
            }),
        ),
        entry("non_fast_forward", Value::Null),
        entry("deletion", Value::Null),
    ] {
        world.fake.add_rule(SCRATCH, "main", rule);
    }
}

fn ruleset(id: u64, updated_at: &str) -> Ruleset {
    Ruleset {
        id,
        updated_at: updated_at.to_owned(),
        current_user_can_bypass: Some("never".to_owned()),
    }
}

/// 4.1, DEP-4, 18.1: the claim's detection is recorded as the repository's
/// last, with its time and the `updated_at` of each contributing ruleset,
/// and the row holds the claim's mode, as before (DEP-1).
#[tokio::test]
async fn the_claims_detection_is_recorded_with_its_rulesets() {
    let world = World::new("mode-recorded");
    recommended(&world, 28_133_233);
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{report:?}"
    );
    assert_eq!(
        world.store().mode(world.repo()).unwrap(),
        Some(Record {
            mode: Mode::EnforcedUnverified,
            at: CLAIMED_AT,
            rulesets: vec![ruleset(28_133_233, "2026-11-19T10:00:00Z")],
        })
    );
    let row = world.store().run(RUN).unwrap().unwrap();
    assert_eq!(row.enforcement_mode, Some(Mode::EnforcedUnverified));
}

/// 4.1: a detection is due with the probe. A claim that ends before step 1
/// detects the mode makes it all the same, and records it; the claim's
/// outcome is the one it had.
#[tokio::test]
async fn a_claim_that_ends_before_its_detection_makes_the_one_that_is_due() {
    let world = World::new("mode-due");
    recommended(&world, 28_133_233);
    // No `state:ready`: the claim ends at the issue's rules (5.3).
    let number = world
        .fake
        .open_issue(SCRATCH, Some(&world.operator), "Title", BODY);
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Ended(Ended::Issue(_))),
        "{report:?}"
    );
    let record = world.store().mode(world.repo()).unwrap().unwrap();
    assert_eq!(record.mode, Mode::EnforcedUnverified);
    assert_eq!(record.at, CLAIMED_AT);
    assert_eq!(
        record.rulesets,
        [ruleset(28_133_233, "2026-11-19T10:00:00Z")]
    );
    world.nothing_written(number);
}

/// DEP-4: a later detection reads the `updated_at` of each contributing
/// ruleset again, and the record takes the one that moved. The mode stays
/// `enforced (bypass list unverified)`, since no build verifies the list.
#[tokio::test]
async fn a_ruleset_whose_updated_at_moved_is_recorded_anew() {
    let world = World::new("mode-moved");
    recommended(&world, 28_133_233);
    let number = world.approved("Title", BODY);
    world.run(number).await;
    world.fake.advance(Duration::from_secs(60));
    world.fake.change_ruleset(SCRATCH, 28_133_233);
    let moved = factory_testkit::fake_github::iso(world.fake.now());
    // The second `sf run` makes the probe, and the detection with it.
    world.run(number).await;
    let record = world.store().mode(world.repo()).unwrap().unwrap();
    assert_eq!(record.mode, Mode::EnforcedUnverified);
    assert_eq!(record.rulesets, [ruleset(28_133_233, &moved)]);
}

/// 4.1: a 403 of the rules read is `factory-enforced` in the record, with
/// no ruleset; the claim then meets it at the read of GH-22, as before.
#[tokio::test]
async fn a_403_of_the_rules_read_is_recorded_as_factory_enforced() {
    let world = World::new("mode-403");
    world.fake.without_rulesets(SCRATCH);
    let number = world.approved("Title", BODY);
    world.run(number).await;
    let record = world.store().mode(world.repo()).unwrap().unwrap();
    assert_eq!(record.mode, Mode::FactoryEnforced);
    assert_eq!(record.rulesets, []);
    world.nothing_written(number);
}

#[tokio::test]
async fn a_feature_that_is_not_found_refuses_no_run() {
    let world = World::new("probe-none");
    world.fake.offer_no_feature(SCRATCH);
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    assert!(
        !matches!(report.outcome, Outcome::Ended(Ended::Labels(_))),
        "{report:?}"
    );
    let probe = world.store().probe(world.repo()).unwrap().unwrap();
    assert_eq!(probe.found, BTreeSet::new());
    assert_eq!(probe.missing, []);
}

#[tokio::test]
async fn a_probe_that_fails_ends_the_command_with_nothing_written() {
    let world = World::new("probe-fails");
    let number = world.approved("Title", BODY);
    for _ in 0..6 {
        world.fake.refuse_once(
            "POST",
            "/graphql",
            &factory_testkit::fake_github::Refusal::new(502, &[], "Bad Gateway"),
        );
    }
    let report = world.run(number).await;
    let Outcome::Failed(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(
        why.starts_with(&format!("the capability probe of {SCRATCH} failed: ")),
        "{why}"
    );
    world.nothing_written(number);
    assert_eq!(world.store().probe(world.repo()).unwrap(), None);
}

#[tokio::test]
async fn every_rule_on_the_work_branch_is_reported_of_whatever_type_and_on_whatever_page() {
    let world = World::new("rules");
    let number = world.approved("Title", BODY);
    let branch = format!("factory/issue-{number}");
    let entry = |kind: &str, id: u64| {
        json!({
            "type": kind,
            "ruleset_source_type": "Repository",
            "ruleset_source": SCRATCH,
            "ruleset_id": id,
        })
    };
    for id in 0..100 {
        world.fake.add_rule(SCRATCH, &branch, entry("creation", id));
    }
    world
        .fake
        .add_rule(SCRATCH, &branch, entry("a_rule_of_tomorrow", 100));
    world
        .fake
        .add_rule(SCRATCH, &branch, json!({ "type": "update" }));
    let report = world.run(number).await;
    let Ended::BranchRules {
        branch: named,
        rules,
    } = ended(&report)
    else {
        panic!("{report:?}");
    };
    assert_eq!(named, &branch);
    assert_eq!(rules.len(), 102);
    let items = items(&report);
    assert_eq!(items.len(), 102);
    assert_eq!(
        items[0],
        format!("a rule of type `creation`, of ruleset 0 of the Repository `{SCRATCH}`")
    );
    assert_eq!(
        items[100],
        format!(
            "a rule of type `a_rule_of_tomorrow`, of ruleset 100 of the Repository `{SCRATCH}`"
        )
    );
    assert_eq!(
        items[101],
        "a rule of type `update`, of a ruleset that it does not name"
    );
    let data = json(&report);
    assert_eq!(data["reason"], "branch_rules");
    assert_eq!(data["items"][100]["type"], "a_rule_of_tomorrow");
    assert_eq!(data["items"][100]["ruleset_id"], 100);
    assert!(
        report.text().contains("refs/heads/factory/**"),
        "{}",
        report.text()
    );
    world.nothing_written(number);
    // The issue was not read: the one query is that of the features (4.3).
    let queries = world
        .fake
        .requests()
        .iter()
        .filter(|request| request.path == "/graphql")
        .count();
    assert_eq!(queries, 1);
}

#[tokio::test]
async fn an_issue_that_fails_rules_of_5_3_is_reported_with_every_rule_it_fails() {
    let world = World::new("issue");
    // Not approved.
    let unapproved = world
        .fake
        .open_issue(SCRATCH, Some(&world.operator), "Title", BODY);
    let report = world.run(unapproved).await;
    assert_eq!(
        items(&report),
        ["the issue does not carry `state:ready` (rule 1 of 5.3)"]
    );
    world.nothing_written(unapproved);

    // Approved, then held, closed, and its body edited by a stranger.
    let number = world.approved("Title", BODY);
    let stranger = Actor::user("octocat", 583_231);
    world.tick();
    world
        .fake
        .change_issue(SCRATCH, number, Some(&stranger), Change::Body("Theirs."));
    world.change(number, Change::Label("factory:hold"));
    world.change(number, Change::Close);
    let report = world.run(number).await;
    assert!(matches!(ended(&report), Ended::Issue(_)), "{report:?}");
    let items = items(&report);
    assert_eq!(items.len(), 4, "{items:#?}");
    assert_eq!(items[0], "the issue is closed (rule 1 of 5.3)");
    assert!(
        items[1].starts_with("the body was edited at "),
        "{items:#?}"
    );
    assert_eq!(items[2], "the issue carries `factory:hold` (rule 2 of 5.3)");
    assert!(
        items[3].starts_with("`octocat`, the editor of the body at ")
            && items[3].ends_with(", is not admitted (rule 7 of 5.3, SEC-2)"),
        "{items:#?}"
    );
    world.nothing_written(number);
}

/// `committed`, with a policy that names no model for `plan`.
fn without_a_planner() -> Vec<(&'static str, Entry<'static>)> {
    let policy = POLICY.replace(
        "plan = { id = \"claude-opus-5-5\", effort = \"high\" }\n",
        "",
    );
    assert_ne!(policy, POLICY);
    let policy: &'static str = Box::leak(policy.into_boxed_str());
    let mut files = committed();
    files[1] = (".factory/policy.toml", Entry::File(policy.as_bytes()));
    files
}

/// BUD-3, PLAN-0: an issue of `risk:high` plans whatever `[stages] plan`
/// holds (7.4, CFG-1), so a policy that names no model for `plan` has its
/// claim refused, with nothing written.
#[tokio::test]
async fn a_claim_that_plans_is_refused_where_the_policy_names_no_planner() {
    let world = World::new("no-planner");
    world.fake.commit(SCRATCH, &without_a_planner());
    let number = world.approved("Title", BODY);
    world.change(number, Change::Label("risk:high"));
    let report = world.run(number).await;
    assert!(matches!(ended(&report), Ended::Host { .. }), "{report:?}");
    let items = items(&report);
    assert_eq!(items.len(), 1, "{items:#?}");
    assert!(
        items[0].starts_with("the policy names no model for `plan`"),
        "{}",
        items[0]
    );
    world.nothing_written(number);
}

/// PLAN-0, BUD-3: an issue of tier 1 without the plan gate does not plan
/// where the policy turns `plan` off, so the claim needs no model for it and
/// leads to `implement`.
#[tokio::test]
async fn a_claim_that_does_not_plan_needs_no_planner() {
    let world = World::new("no-plan");
    world.fake.commit(SCRATCH, &without_a_planner());
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    let Outcome::Claimed { stage, .. } = &report.outcome else {
        panic!("{report:?}\n{}", report.text());
    };
    assert_eq!(*stage, Stage::Implement);
}

#[tokio::test]
async fn a_base_tree_with_a_submodule_or_the_layout_of_a_repository_is_refused() {
    let world = World::new("tree");
    let mut files = committed();
    files.push(("vendor/lib", Entry::Submodule));
    files.push(("HEAD", Entry::File(b"ref: refs/heads/main\n")));
    files.push(("commondir", Entry::File(b"..")));
    let head = world.fake.commit(SCRATCH, &files);
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    let Ended::BaseTree { commit, .. } = ended(&report) else {
        panic!("{report:?}");
    };
    assert_eq!(commit, &Sha(head.clone()));
    assert_eq!(
        items(&report),
        [
            "`vendor/lib` is a submodule entry",
            "the root has the layout of a git repository: an entry `HEAD` with `objects` and \
             `refs`, or with `commondir` (WS-13)",
        ]
    );
    assert_eq!(json(&report)["commit"], head);
    world.nothing_written(number);
}

#[tokio::test]
async fn a_commit_without_a_policy_ends_the_claim() {
    let world = World::new("policy");
    world
        .fake
        .commit(SCRATCH, &[("README.md", Entry::File(b"Hello"))]);
    let number = world.approved("Title", BODY);
    let report = world.run(number).await;
    assert!(matches!(ended(&report), Ended::Policy { .. }), "{report:?}");
    assert!(
        report
            .text()
            .contains("the commit holds no `.factory/policy.toml`"),
        "{}",
        report.text()
    );
    world.nothing_written(number);
}

#[tokio::test]
async fn the_three_checks_of_the_host_each_end_the_claim_alone_and_together() {
    let toolchain = "the toolchain 1.100.0 is missing";
    let tool = "the check tool nextest 0.9.105 is missing";
    let price =
        "the price table has no row for `claude-opus-5-5`, the model of `implement` (BUD-3)";
    let cases: [(&str, Host, &[&str]); 4] = [
        (
            "no-toolchain",
            Host {
                toolchain: false,
                ..EVERYTHING
            },
            &[toolchain],
        ),
        (
            "no-tool",
            Host {
                tool: false,
                ..EVERYTHING
            },
            &[tool],
        ),
        (
            "no-price",
            Host {
                price: false,
                ..EVERYTHING
            },
            &[price],
        ),
        (
            "nothing",
            Host {
                toolchain: false,
                tool: false,
                price: false,
            },
            &[toolchain, tool, price],
        ),
    ];
    for (test, host, expected) in cases {
        let world = World::new(test);
        let number = world.approved("Title", BODY);
        let config = world.config(host, TOKEN);
        let report = world.run_with(&config, number).await;
        assert!(matches!(ended(&report), Ended::Host { .. }), "{report:?}");
        let items = items(&report);
        assert_eq!(items.len(), expected.len(), "{test}: {items:#?}");
        for (item, expected) in items.iter().zip(expected) {
            assert!(item.starts_with(expected), "{test}: {item} / {expected}");
        }
        world.nothing_written(number);
    }
}

#[tokio::test]
async fn each_rule_of_wi_4_ends_the_claim_alone_and_with_another() {
    let no_outcome = "### Acceptance criteria\n\n- AC-1 (test): WHEN x THE SYSTEM SHALL y.\n";
    let empty_outcome =
        "### Outcome\n\n### Acceptance criteria\n\n- AC-1 (test): WHEN x THE SYSTEM SHALL y.\n";
    let no_criteria = "### Outcome\n\nIt works.\n";
    let bad_line = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n\
        - AC-1 (test): WHEN x THE SYSTEM SHALL y.\nsome prose\n";
    let repeated = "### Outcome\n\nIt works.\n\n### Outcome\n\nAgain.\n";
    let large = BODY.replace("It works.", &"x".repeat(33 * 1024));
    let cases: Vec<(&str, &str, String, Vec<&str>)> = vec![
        (
            "skip",
            "[skip ci] Title",
            BODY.to_owned(),
            vec!["title_not_fit"],
        ),
        ("large", "Title", large, vec!["body_too_large"]),
        (
            "repeated",
            "Title",
            repeated.to_owned(),
            vec!["repeated_names"],
        ),
        (
            "no-outcome",
            "Title",
            no_outcome.to_owned(),
            vec!["no_outcome"],
        ),
        (
            "empty-outcome",
            "Title",
            empty_outcome.to_owned(),
            vec!["empty_outcome"],
        ),
        (
            "no-criteria",
            "Title",
            no_criteria.to_owned(),
            vec!["no_acceptance_criteria"],
        ),
        ("bad-line", "Title", bad_line.to_owned(), vec!["criteria"]),
        (
            "two",
            "[skip ci] Title",
            no_criteria.to_owned(),
            vec!["title_not_fit", "no_acceptance_criteria"],
        ),
        (
            "three",
            "[skip ci] Title",
            no_outcome.replace("AC-1 (test)", "AC-1 (guess)"),
            vec!["title_not_fit", "no_outcome", "criteria"],
        ),
    ];
    for (test, title, body, expected) in cases {
        let world = World::new(&format!("wi4-{test}"));
        let number = world.approved(title, &body);
        let report = world.run(number).await;
        assert!(
            matches!(ended(&report), Ended::Rules(_)),
            "{test}: {report:?}"
        );
        let data = json(&report);
        let kinds: Vec<&str> = data["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, expected, "{test}: {}", report.text());
        let text = report.text();
        assert_eq!(text.matches("\n  - ").count(), expected.len(), "{text}");
        assert!(text.contains("apply it again"), "{text}");
        world.nothing_written(number);
    }
}

#[tokio::test]
async fn a_failing_line_of_the_criteria_is_named_by_its_number() {
    let world = World::new("criteria-line");
    let body = "### Outcome\n\nIt works.\n\n### Acceptance criteria\n\n\
        - AC-1 (test): WHEN x THE SYSTEM SHALL y.\n- AC-1 (test): again.\nsome prose\n";
    let number = world.approved("Title", body);
    let report = world.run(number).await;
    assert_eq!(
        items(&report),
        [
            "the Acceptance criteria section fails WI-3: line 2: its id stood on line 1 already; \
          line 3: it is no criterion"
        ]
    );
    world.nothing_written(number);
}

// The writes of the claim (8.2, steps 3 and 4).

/// Ids that rise from 1, for a test that claims an issue more than once.
struct Rising(u128);

impl IdGen for Rising {
    fn run_id(&mut self) -> RunId {
        self.0 += 1;
        RunId(self.0)
    }
}

impl World {
    /// `sf run` on `number`, with run ids from `ids`.
    async fn run_ids(&self, number: u64, ids: &mut dyn IdGen) -> Report {
        let target = Target::parse(&format!("{SCRATCH}#{number}")).unwrap();
        run::run(
            &self.config(EVERYTHING, TOKEN),
            &target,
            Inputs {
                api: self.fake.url(),
                timer: self.timer.clone(),
                triple: Some(HOST),
                clock: &FixedClock,
                ids,
                sessions: None,
                shutdown: tokio_util::sync::CancellationToken::new(),
            },
        )
        .await
    }

    /// A row of the issue `number` at `stage`, at the head of the default
    /// branch, as a `sf run` that was cut off left it.
    /// The row that a claim of the issue `number`, approved as `Title`
    /// with [`BODY`] and no class label, left at `stage`.
    fn left_at(&self, number: u64, stage: Stage, ref_attempted: bool) -> RunRow {
        std::fs::create_dir_all(self.data_dir()).unwrap();
        let repo = RepoId(self.fake.repository_id(SCRATCH));
        let row = RunRow {
            snapshot: StoredSnapshot {
                bytes: json!({ "classes": { "labels": [] } })
                    .to_string()
                    .into_bytes(),
                snapshot_sha256: "a".repeat(64),
                title_body_sha256: title_body_sha256("Title", BODY),
            },
            base_sha: Sha(self.head.clone()),
            policy_sha: Sha(self.head.clone()),
            ref_attempted,
            claimed_at: CLAIMED_AT,
            ..other_row(1, IssueKey { repo, number }, stage)
        };
        let row = RunRow { id: RUN, ..row };
        insert(&self.store(), row.clone()).unwrap();
        row
    }

    fn row(&self, run: RunId) -> RunRow {
        self.store().run(run).unwrap().unwrap()
    }
}

fn stop(report: &Report) -> &run::WriteStop {
    match &report.outcome {
        Outcome::Stopped { stop, .. } => stop,
        other => panic!("{other:?}\n{}", report.text()),
    }
}

#[tokio::test]
async fn a_replayed_create_takes_the_ref_at_base_sha_and_changes_no_label_twice() {
    let world = World::new("replay");
    let number = world.approved("Title", BODY);
    let branch = format!("factory/issue-{number}");
    // The last `sf run` journalled the attempt, created the ref and added
    // the label, and was cut off before either result was committed.
    world.left_at(number, Stage::Claim, true);
    world.fake.set_branch(SCRATCH, &branch, &world.head);
    world.fake.change_issue(
        SCRATCH,
        number,
        world.fake.bot(APP).as_ref(),
        Change::Label("state:in-progress"),
    );
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{}",
        report.text()
    );
    // The create was sent again and met the ref, which the read found at
    // `base_sha`; the label was not added again.
    assert_eq!(
        world.writes(),
        [
            format!("POST /repos/{SCRATCH}/git/refs"),
            format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Aready"),
            format!("POST /repos/{SCRATCH}/issues/{number}/comments"),
        ]
    );
    let added: Vec<_> = world
        .fake
        .label_changes(SCRATCH, number)
        .into_iter()
        .filter(|change| change.added && change.label == "state:in-progress")
        .collect();
    assert_eq!(added.len(), 1);
    let row = world.row(RUN);
    assert_eq!(row.stage, Stage::Implement);
    assert_eq!(
        world.fake.branch(SCRATCH, &branch),
        Some(world.head.clone())
    );
}

#[tokio::test]
async fn a_ref_that_the_run_did_not_make_cancels_the_run_and_keeps_ready() {
    let world = World::new("foreign");
    let number = world.approved("Title", BODY);
    let branch = format!("factory/issue-{number}");
    // A ref at `base_sha` that answers the first create of the run is
    // foreign too (8.2).
    world.fake.set_branch(SCRATCH, &branch, &world.head);
    let mut ids = Rising(0);
    let report = world.run_ids(number, &mut ids).await;
    assert_eq!(
        stop(&report),
        &run::WriteStop::ForeignRef {
            branch: branch.clone(),
            sha: Sha(world.head.clone()),
        }
    );
    let text = report.text();
    assert!(
        text.contains(&format!("the ref `{branch}` exists")),
        "{text}"
    );
    assert!(text.contains("keeps `state:ready`"), "{text}");
    assert_eq!(json(&report)["outcome"], "cancelled");
    assert_eq!(json(&report)["reason"], "foreign_ref");
    assert_eq!(json(&report)["branch"], branch);
    let row = world.row(RunId(1));
    assert_eq!(row.status, RunStatus::Cancelled);
    assert_eq!(row.stage, Stage::Claim);
    // The row records no branch: its cancel left no ref (8.2).
    assert_eq!(row.branch, None);
    // No label changed, and no `state:needs-human` (ORCH-11).
    assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);
    assert_eq!(world.writes(), [format!("POST /repos/{SCRATCH}/git/refs")]);
    assert_eq!(world.store().active_run(world.issue(number)).unwrap(), None);

    // The next claim meets it again: a run closed so left no ref.
    let report = world.run_ids(number, &mut ids).await;
    assert!(
        matches!(stop(&report), run::WriteStop::ForeignRef { .. }),
        "{report:?}"
    );
    assert_eq!(world.row(RunId(2)).status, RunStatus::Cancelled);
    // Once the operator deleted the branch, the claim goes through.
    world.fake.delete_branch(SCRATCH, &branch);
    let report = world.run_ids(number, &mut ids).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{}",
        report.text()
    );
}

#[tokio::test]
async fn a_ref_that_a_cancelled_run_left_is_force_updated() {
    let world = World::new("cancelled-ref");
    let number = world.approved("Title", BODY);
    let branch = format!("factory/issue-{number}");
    let old = world.fake.commit(SCRATCH, &committed());
    let head = world.fake.commit(SCRATCH, &committed());
    world.fake.set_branch(SCRATCH, &branch, &old);
    std::fs::create_dir_all(world.data_dir()).unwrap();
    let repo = RepoId(world.fake.repository_id(SCRATCH));
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ref_attempted: true,
        branch: Some(branch.clone()),
        ..other_row(9, IssueKey { repo, number }, Stage::Implement)
    };
    insert(&world.store(), cancelled).unwrap();
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{}",
        report.text()
    );
    assert_eq!(world.fake.branch(SCRATCH, &branch), Some(head.clone()));
    let patch = world
        .fake
        .requests()
        .into_iter()
        .find(|request| request.method == "PATCH")
        .unwrap();
    assert_eq!(
        patch.path,
        format!("/repos/{SCRATCH}/git/refs/heads/{branch}")
    );
    assert_eq!(patch.body, Some(json!({ "sha": head, "force": true })));
}

#[tokio::test]
async fn a_create_refused_while_the_ref_is_absent_reports_a_second_read_of_the_rules() {
    // A branch `factory` collides with every work branch, and GitHub lists
    // no rule (P-1).
    let world = World::new("refused");
    let number = world.approved("Title", BODY);
    world.fake.set_branch(SCRATCH, "factory", &world.head);
    let report = world.run(number).await;
    let run::WriteStop::CreateRefused { message, rules, .. } = stop(&report) else {
        panic!("{report:?}");
    };
    assert_eq!(message, "Reference update failed");
    assert_eq!(rules, &Ok(Vec::new()));
    assert_eq!(
        items(&report),
        ["a second read of the rules lists none for the name of the work branch (GH-22)"]
    );
    let text = report.text();
    assert!(text.contains("a branch `factory`"), "{text}");
    assert_eq!(json(&report)["outcome"], "stopped");
    assert_eq!(json(&report)["reason"], "create_refused");
    let row = world.row(RUN);
    assert_eq!(row.stage, Stage::Claim);
    assert_eq!(row.status, RunStatus::Active);
    assert!(row.ref_attempted);
    assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);
    let reads = world
        .fake
        .requests()
        .into_iter()
        .filter(|request| request.path.contains("/rules/branches/factory/"))
        .count();
    assert_eq!(reads, 2);

    // A rule that a ruleset gained after the claim's first read is named.
    let world = World::new("refused-rule");
    let number = world.approved("Title", BODY);
    world.left_at(number, Stage::Claim, false);
    world.fake.add_rule(
        SCRATCH,
        &format!("factory/issue-{number}"),
        json!({ "type": "creation", "ruleset_id": 77, "ruleset_source_type": "Repository",
                "ruleset_source": SCRATCH }),
    );
    let report = world.run(number).await;
    let run::WriteStop::CreateRefused { rules, .. } = stop(&report) else {
        panic!("{report:?}");
    };
    assert_eq!(rules.as_ref().unwrap()[0].kind, "creation");
    assert_eq!(
        items(&report),
        [format!(
            "a rule of type `creation`, of ruleset 77 of the Repository `{SCRATCH}`"
        )]
    );
    assert_eq!(world.row(RUN).stage, Stage::Claim);
}

#[tokio::test]
async fn a_401_a_403_and_a_422_from_another_call_leave_the_stage_and_the_next_run_completes_it() {
    for (status, message) in [
        (401, "Bad credentials"),
        (403, "Resource not accessible by integration"),
        (422, "Validation Failed"),
    ] {
        let world = World::new(&format!("refused-{status}"));
        let number = world.approved("Title", BODY);
        let add = format!("/repos/{SCRATCH}/issues/{number}/labels");
        world.fake.refuse_once(
            "POST",
            &add,
            &factory_testkit::fake_github::Refusal::new(status, &[], message),
        );
        let report = world.run(number).await;
        let run::WriteStop::Failed { error } = stop(&report) else {
            panic!("{report:?}");
        };
        assert!(error.contains(&status.to_string()), "{error}");
        assert!(error.contains(message), "{error}");
        assert!(
            report.text().contains("Deterministic failure"),
            "{}",
            report.text()
        );
        let row = world.row(RUN);
        assert_eq!(row.stage, Stage::Claim, "{status}");
        assert_eq!(row.status, RunStatus::Active);
        assert_eq!(world.fake.issue_labels(SCRATCH, number), ["state:ready"]);

        // The cause is gone: the next `sf run` completes the claim, and the
        // create is a replay that takes the ref it made.
        let report = world.run(number).await;
        assert!(
            matches!(report.outcome, Outcome::Claimed { .. }),
            "{}",
            report.text()
        );
        assert_eq!(
            world.fake.issue_labels(SCRATCH, number),
            ["state:in-progress"]
        );
        assert_eq!(world.row(RUN).stage, Stage::Implement);
    }
}

#[tokio::test]
async fn a_failed_read_of_the_ref_after_a_422_is_a_deterministic_failure() {
    let world = World::new("ref-read");
    let number = world.approved("Title", BODY);
    let branch = branch_of(number);
    world.fake.set_branch(SCRATCH, &branch, &world.head);
    world.fake.refuse_once(
        "GET",
        &format!("/repos/{SCRATCH}/git/ref/heads/{branch}"),
        &factory_testkit::fake_github::Refusal::new(403, &[], "Forbidden"),
    );
    let report = world.run(number).await;
    assert!(
        matches!(stop(&report), run::WriteStop::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(world.row(RUN).stage, Stage::Claim);
    assert_eq!(world.row(RUN).status, RunStatus::Active);
}

#[tokio::test]
async fn a_transient_failure_that_outlasts_the_retries_ends_the_command_with_the_stage() {
    let world = World::new("transient");
    let number = world.approved("Title", BODY);
    let add = format!("/repos/{SCRATCH}/issues/{number}/labels");
    for _ in 0..6 {
        world.fake.refuse_once(
            "POST",
            &add,
            &factory_testkit::fake_github::Refusal::new(502, &[], "Bad Gateway"),
        );
    }
    let report = world.run(number).await;
    let Outcome::Failed(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(
        why.contains("the next `sf run` completes the claim"),
        "{why}"
    );
    assert_eq!(world.row(RUN).stage, Stage::Claim);
    let report = world.run(number).await;
    assert!(
        matches!(report.outcome, Outcome::Claimed { .. }),
        "{}",
        report.text()
    );
}

fn branch_of(number: u64) -> String {
    format!("factory/issue-{number}")
}

// ORCH-9 on a run that exists, at `implement`, with no pull request.

impl World {
    /// The issue `number` claimed by a first `sf run`, with ids from `ids`.
    async fn claimed(&self, number: u64, ids: &mut dyn IdGen) -> RunRow {
        let report = self.run_ids(number, ids).await;
        assert!(
            matches!(report.outcome, Outcome::Claimed { .. }),
            "{}",
            report.text()
        );
        self.store()
            .active_run(self.issue(number))
            .unwrap()
            .unwrap()
    }
}

fn found(report: &Report) -> &run::Found {
    match &report.outcome {
        Outcome::Found { found, .. } => found,
        other => panic!("{other:?}\n{}", report.text()),
    }
}

/// ORCH-9, ORCH-11: each row of 7.7 that stops a run stops it at its stage,
/// whoever made the change, and writes nothing; once the cause is gone, the
/// next `sf run` goes on.
#[tokio::test]
async fn each_row_that_stops_the_run_leaves_its_stage_and_writes_nothing() {
    /// A change of the issue or of its branch, or the undoing of one.
    type Make = fn(&World, u64);
    let cases: [(&str, Make, Make, &str); 7] = [
        (
            "needs-human",
            |w, n| w.change(n, Change::Label("state:needs-human")),
            |w, n| w.change(n, Change::Unlabel("state:needs-human")),
            "needs_human_applied",
        ),
        (
            "hold",
            |w, n| w.change(n, Change::Label("factory:hold")),
            |w, n| w.change(n, Change::Unlabel("factory:hold")),
            "hold",
        ),
        (
            "restart",
            |w, n| w.change(n, Change::Label("factory:restart")),
            |w, n| w.change(n, Change::Unlabel("factory:restart")),
            "restart",
        ),
        (
            "tier",
            |w, n| w.change(n, Change::Label("tier:2")),
            |w, n| w.change(n, Change::Unlabel("tier:2")),
            "classes_changed",
        ),
        (
            "title",
            |w, n| w.change(n, Change::Title("Another title")),
            |w, n| w.change(n, Change::Title("Title")),
            "title_or_body_changed",
        ),
        (
            "body",
            |w, n| w.change(n, Change::Body("Another body.")),
            |w, n| w.change(n, Change::Body(BODY)),
            "title_or_body_changed",
        ),
        (
            "foreign",
            |w, n| {
                let foreign = w.fake.commit(SCRATCH, &committed());
                w.fake
                    .set_branch(SCRATCH, &format!("factory/issue-{n}"), &foreign);
            },
            |w, n| {
                w.fake
                    .set_branch(SCRATCH, &format!("factory/issue-{n}"), &w.head);
            },
            "foreign_commit",
        ),
    ];
    for (tag, make, undo, kind) in cases {
        let world = World::new(&format!("row-{tag}"));
        let number = world.approved("Title", BODY);
        let claimed = world.claimed(number, &mut Rising(0)).await;
        assert_eq!(claimed.stage, Stage::Implement, "{tag}");
        make(&world, number);
        let written = world.writes();

        let report = world.run_ids(number, &mut Rising(10)).await;

        assert_eq!(json(&report)["reason"], kind, "{tag}: {}", report.text());
        assert_eq!(json(&report)["outcome"], "stopped", "{tag}");
        assert_eq!(report.exit_code(), std::process::ExitCode::FAILURE, "{tag}");
        assert!(report.text().contains("keeps its stage"), "{tag}");
        // ORCH-11: the report goes into the status comment, as its last
        // error, and nothing else is written.
        let mut expected = written.clone();
        expected.push(world.status_edit(number));
        assert_eq!(world.writes(), expected, "{tag}");
        let body = &world.status_comments(number)[0].body;
        assert!(body.contains("**Last error**"), "{tag}: {body}");
        assert!(body.contains("keeps its stage"), "{tag}: {body}");
        assert_eq!(world.marker(number).stage, "implement", "{tag}");
        let row = world.row(claimed.id);
        assert_eq!(
            (row.stage, row.status),
            (Stage::Implement, RunStatus::Active),
            "{tag}"
        );

        undo(&world, number);
        let report = world.run_ids(number, &mut Rising(20)).await;
        assert_eq!(
            report.outcome,
            Outcome::Exists {
                run: claimed.id,
                stage: Stage::Implement
            },
            "{tag}: {}",
            report.text()
        );
    }
}

/// ORCH-9: a changed class names the labels of the claim and those carried.
#[tokio::test]
async fn a_changed_class_is_reported_with_both_sets_of_labels() {
    let world = World::new("row-classes");
    let number = world.approved("Title", BODY);
    world.change(number, Change::Label("risk:high"));
    world.claimed(number, &mut Rising(0)).await;
    world.change(number, Change::Unlabel("risk:high"));
    world.change(number, Change::Label("risk:low"));

    let report = world.run_ids(number, &mut Rising(10)).await;

    assert_eq!(
        found(&report),
        &run::Found::Classes {
            claimed: vec!["risk:high".to_owned()],
            carried: vec!["risk:low".to_owned()],
        }
    );
    let text = report.text();
    assert!(text.contains("at the claim: `risk:high`"), "{text}");
    assert!(text.contains("now: `risk:low`"), "{text}");
}

/// ORCH-9: a branch that is gone is no head of the factory's.
#[tokio::test]
async fn a_work_branch_that_is_gone_stops_the_run() {
    let world = World::new("row-gone");
    let number = world.approved("Title", BODY);
    world.claimed(number, &mut Rising(0)).await;
    world
        .fake
        .delete_branch(SCRATCH, &format!("factory/issue-{number}"));

    let report = world.run_ids(number, &mut Rising(10)).await;

    assert_eq!(
        found(&report),
        &run::Found::ForeignCommit {
            branch: format!("factory/issue-{number}"),
            sha: None,
        }
    );
}

/// 7.7, ORCH-9: `state:ready` on a run is removed, and the run goes on.
#[tokio::test]
async fn state_ready_on_a_run_is_removed_and_the_run_goes_on() {
    let world = World::new("row-ready");
    let number = world.approved("Title", BODY);
    let claimed = world.claimed(number, &mut Rising(0)).await;
    world.change(number, Change::Label("state:ready"));
    let written = world.writes().len();

    let report = world.run_ids(number, &mut Rising(10)).await;

    assert_eq!(
        report.outcome,
        Outcome::Exists {
            run: claimed.id,
            stage: Stage::Implement
        },
        "{}",
        report.text()
    );
    assert_eq!(
        world.writes()[written..],
        [format!(
            "DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Aready"
        )]
    );
    assert_eq!(
        world.fake.issue_labels(SCRATCH, number),
        ["state:in-progress"]
    );
}

/// 7.7, ORCH-9: a closed issue cancels the run. The cancel takes the state
/// label that the run set and leaves every other label, the issue stays
/// closed, and `sf run` exits with 0 and claims nothing.
#[tokio::test]
async fn a_closed_issue_cancels_the_run_and_takes_its_state_label_alone() {
    let world = World::new("cancel-closed");
    let number = world.approved("Title", BODY);
    world.change(number, Change::Label("priority:p1"));
    let claimed = world.claimed(number, &mut Rising(0)).await;
    world.change(number, Change::Close);
    let written = world.writes().len();

    let report = world.run_ids(number, &mut Rising(10)).await;

    let Outcome::Cancelled {
        run,
        cause,
        pull_request,
        removed,
        ..
    } = &report.outcome
    else {
        panic!("{:?}\n{}", report.outcome, report.text());
    };
    assert_eq!(*run, claimed.id);
    assert_eq!(*cause, factory_core::engine::CancelCause::IssueClosed);
    assert_eq!(*pull_request, None);
    assert_eq!(removed, &["state:in-progress".to_owned()]);
    assert_eq!(report.exit_code(), std::process::ExitCode::SUCCESS);
    assert_eq!(json(&report)["outcome"], "cancelled");
    assert_eq!(json(&report)["reason"], "issue_closed");
    // The final status comment is the cancel's last write (GH-4).
    assert_eq!(
        world.writes()[written..],
        [
            format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Ain-progress"),
            world.status_edit(number),
        ]
    );
    assert_eq!(world.marker(number).stage, "cancelled");
    assert_eq!(world.fake.issue_labels(SCRATCH, number), ["priority:p1"]);
    let row = world.row(claimed.id);
    assert_eq!(
        (row.stage, row.status),
        (Stage::Implement, RunStatus::Cancelled)
    );
    assert_eq!(world.store().active_run(world.issue(number)).unwrap(), None);
}

/// 7.7, ORCH-9, 8.2, 19.4: `state:triage` cancels the run and leaves the
/// issue open; `sf run` claims nothing in the same invocation. The operator
/// approves the issue again, with `state:ready` beside `state:triage` at the
/// cancel or applied after it, and the next `sf run` claims it with a new
/// run whose claim force-updates the ref that the cancelled run left.
#[tokio::test]
async fn a_triage_label_cancels_the_run_and_the_next_claim_takes_its_ref() {
    for beside in [false, true] {
        let world = World::new(&format!("cancel-triage-{beside}"));
        let number = world.approved("Title", BODY);
        let mut ids = Rising(0);
        let claimed = world.claimed(number, &mut ids).await;
        let branch = format!("factory/issue-{number}");
        world.change(number, Change::Label("state:triage"));
        if beside {
            world.change(number, Change::Label("state:ready"));
        }
        let written = world.writes().len();

        let report = world.run_ids(number, &mut ids).await;

        let Outcome::Cancelled { cause, removed, .. } = &report.outcome else {
            panic!("{beside}: {:?}\n{}", report.outcome, report.text());
        };
        assert_eq!(*cause, factory_core::engine::CancelCause::TriageApplied);
        assert_eq!(removed, &["state:in-progress".to_owned()]);
        assert_eq!(report.exit_code(), std::process::ExitCode::SUCCESS);
        // The cancel's writes, the last the final status comment, and no
        // claim in the same invocation.
        assert_eq!(
            world.writes()[written..],
            [
                format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Ain-progress"),
                world.status_edit(number),
            ],
            "{beside}"
        );
        assert_eq!(world.marker(number).stage, "cancelled", "{beside}");
        let mut left = vec!["state:triage"];
        if beside {
            left.push("state:ready");
        }
        assert_eq!(world.fake.issue_labels(SCRATCH, number), left, "{beside}");
        assert_eq!(world.row(claimed.id).status, RunStatus::Cancelled);
        assert_eq!(
            world.fake.branch(SCRATCH, &branch),
            Some(world.head.clone())
        );

        // The default branch moved on, and the operator approves again.
        let head = world.fake.commit(SCRATCH, &committed());
        if !beside {
            world.change(number, Change::Label("state:ready"));
        }
        let report = world.run_ids(number, &mut ids).await;

        let Outcome::Claimed { run, .. } = &report.outcome else {
            panic!("{beside}: {:?}\n{}", report.outcome, report.text());
        };
        assert_ne!(*run, claimed.id);
        assert_eq!(world.fake.branch(SCRATCH, &branch), Some(head), "{beside}");
        assert_eq!(
            world.fake.issue_labels(SCRATCH, number),
            ["state:in-progress"],
            "{beside}"
        );
        let runs = world.store().issue_runs(world.issue(number)).unwrap();
        assert_eq!(runs.len(), 2, "{beside}");
    }
}

/// ORCH-9, D-63: a pull request that GitHub answers with `404 Not Found`
/// passes the cancel, which leaves it as it is. A read of it that fails in
/// another way fails the read, and the run is not cancelled.
#[tokio::test]
async fn a_cancel_passes_over_a_pull_request_that_is_not_found_alone() {
    for refused in [None, Some(403)] {
        let world = World::new(&format!("cancel-unread-{refused:?}"));
        let number = world.approved("Title", BODY);
        let mut row = world.claimed(number, &mut Rising(0)).await;
        // A number that the fake holds no pull request under: a 404.
        row.pull_request = Some(999);
        world
            .store()
            .commit(
                Transition::event(NewEvent {
                    run: row.id,
                    at: row.claimed_at,
                    kind: "published".to_owned(),
                    detail: "{}".to_owned(),
                })
                .with_run(RunWrite::Update(row.clone())),
            )
            .unwrap();
        world.change(number, Change::Label("state:triage"));
        if let Some(status) = refused {
            world.fake.refuse_once(
                "GET",
                &format!("/repos/{SCRATCH}/pulls/999"),
                &factory_testkit::fake_github::Refusal::new(status, &[], "Forbidden"),
            );
        }

        let report = world.run_ids(number, &mut Rising(10)).await;

        if refused.is_some() {
            assert_eq!(report.exit_code(), std::process::ExitCode::FAILURE);
            let text = report.text();
            assert!(text.contains("pull request #999 cannot be read"), "{text}");
            assert_eq!(world.row(row.id).status, RunStatus::Active);
            continue;
        }
        let Outcome::Cancelled {
            pull_request,
            unreadable,
            ..
        } = &report.outcome
        else {
            panic!("{:?}\n{}", report.outcome, report.text());
        };
        assert_eq!((*pull_request, *unreadable), (None, Some(999)));
        assert_eq!(world.row(row.id).status, RunStatus::Cancelled);
        assert!(
            !world
                .fake
                .requests()
                .iter()
                .any(|request| request.method == "PATCH" && request.path.contains("/pulls/")),
        );
    }
}

/// ORCH-9, 8.6, ORCH-11: a write of the cancel that GitHub refuses stops the
/// run in its stage, which is not cancelled; the next `sf run` cancels it.
/// Each write of the read is an effect after the last stage execution.
#[tokio::test]
async fn a_refused_write_of_the_cancel_stops_the_run_and_the_next_cancels_it() {
    let world = World::new("cancel-refused");
    let number = world.approved("Title", BODY);
    let claimed = world.claimed(number, &mut Rising(0)).await;
    world.change(number, Change::Label("state:triage"));
    world.fake.refuse_once(
        "DELETE",
        &format!("/repos/{SCRATCH}/issues/{number}/labels/state%3Ain-progress"),
        &factory_testkit::fake_github::Refusal::new(403, &[], "Forbidden"),
    );

    let report = world.run_ids(number, &mut Rising(10)).await;

    assert!(
        matches!(
            stop(&report),
            run::WriteStop::Failed { error } if error.contains("403")
        ),
        "{}",
        report.text()
    );
    assert_eq!(report.exit_code(), std::process::ExitCode::FAILURE);
    let row = world.row(claimed.id);
    assert_eq!(
        (row.stage, row.status),
        (Stage::Implement, RunStatus::Active)
    );

    let report = world.run_ids(number, &mut Rising(20)).await;
    assert!(
        matches!(report.outcome, Outcome::Cancelled { .. }),
        "{}",
        report.text()
    );
    assert_eq!(world.row(claimed.id).status, RunStatus::Cancelled);
}
