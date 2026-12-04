//! `sf run` against `fake-github` (CLI-3, 8.8): the start of ORCH-8, step 1
//! of the claim in its order and the run row of step 2 (8.2), and the cases
//! of the row "Issue" of 19.4 that end a claim. In each case that ends the
//! claim the store holds no run row and `fake-github` no write.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{Ecosystem as _, HostTriple, Rust};
use factory_core::engine::{
    Clock, IdGen, IssueKey, RepoId, Rounds, RunId, RunStatus, Sha, Stage, Timestamp,
};
use factory_core::labels::LABELS;
use factory_daemon::run::{
    self, Ended, Inputs, OtherRun, Outcome, Report, Target, Uuid7, run_id_text,
};
use factory_github::permissions::TABLE;
use factory_store::{
    NewEvent, RunRow, RunWrite, SqliteStore, Store, StoreError, StoredSnapshot, Transition, Usage,
};
use factory_testkit::app_key::MadeUpKey;
use factory_testkit::fake_github::{Actor, Change, Entry, FakeGitHub};
use factory_testkit::timer::FakeTimer;
use serde_json::{Value, json};

const APP: u64 = 5_926_866;
const SCRATCH: &str = "sapientpants/sf-scratch";
const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
const CLAIMED_AT: Timestamp = Timestamp(1_764_000_000_000);
const RUN: RunId = RunId(0x0190_0000_0000_7000_8000_0000_0000_0001);

const POLICY: &str = "schema_version = 1\necosystem = \"rust\"\n\
    [models]\nimplement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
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
        text.push_str(&format!("[[repository]]\nname = \"{SCRATCH}\"\n"));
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
            stage: Stage::Implement,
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
    // Steps 3 and 4, in their order, and no status comment (ORCH-7).
    assert_eq!(
        world.writes(),
        [
            format!("POST /repos/{SCRATCH}/git/refs"),
            format!("POST /repos/{SCRATCH}/issues/{number}/labels"),
            format!("DELETE /repos/{SCRATCH}/issues/{number}/labels/state%3Aready"),
        ]
    );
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
    assert_eq!(row.stage, Stage::Implement);
    assert_eq!(row.status, RunStatus::Active);
    assert_eq!(row.claimed_at, CLAIMED_AT);
    assert_eq!(row.base_sha, Sha(head.clone()));
    assert_eq!(row.policy_sha, Sha(head));
    assert!(row.ref_attempted);
    assert_eq!(row.branch, Some(branch.clone()));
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
    assert_eq!(data["stage"], "implement");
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
    // It read the repository's id and its labels (GH-3a), and nothing of
    // the claim.
    let after: Vec<String> = world.fake.requests()[requests..]
        .iter()
        .map(|request| request.path.clone())
        .filter(|path| path.starts_with("/repos/") && !path.ends_with("/installation"))
        .collect();
    assert_eq!(
        after,
        [
            format!("/repos/{SCRATCH}"),
            format!("/repos/{SCRATCH}/labels?per_page=100&page=1"),
        ]
    );
    assert_eq!(json(&report)["outcome"], "exists");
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
        let step = if request.path == "/graphql" {
            Some("issue")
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
            "rules",
            "issue",
            "permission",
            "bot",
            "repository",
            "head",
            "tree",
            "blob",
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
    // The issue was not read.
    assert!(
        !world
            .fake
            .requests()
            .iter()
            .any(|request| request.path == "/graphql")
    );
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
    fn left_at(&self, number: u64, stage: Stage, ref_attempted: bool) -> RunRow {
        std::fs::create_dir_all(self.data_dir()).unwrap();
        let repo = RepoId(self.fake.repository_id(SCRATCH));
        let row = RunRow {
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
        .filter(|request| request.path.contains("/rules/branches/"))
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
