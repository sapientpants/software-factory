//! The recovery simulation of 19.4: the real engine and the real SQLite
//! store, with a scripted executor in the place of GitHub, driven by a
//! fault plan. Each life of the process is cut off once, where the plan
//! says, and the next life goes on from the store as the driver does: it
//! completes a claim whose writes are left, from the engine's run on the
//! row where the outbox holds one of them pending, delivers what the outbox
//! holds pending at a later stage (8.4), and shows the stage that the run
//! stands at (GH-4).
//!
//! The property, under each fault: no external write is made twice, and the
//! store and GitHub come to where a life with no fault leaves them.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use factory_core::engine::{
    self, EffectId, Event, IssueKey, RepoId, RunId, Sha, Stage, State, Timestamp, Write,
    WriteOutcome,
};
use factory_store::{
    Completion, EngineRun, NewEvent, RunRow, RunWrite, SqliteStore, Store as _, StoredSnapshot,
    Transition, Usage,
};
use serde_json::json;

use super::super::{SystemClock, Written, engine_config, engine_run, stored_run};
use super::{Entry, Maker, Pass, WriteStop, deliver, outbox_writes, recovering, resumed_claim};

const RUN: RunId = RunId(0x0190_0000_0000_7000_8000_0000_0000_0001);

const ISSUE: IssueKey = IssueKey {
    repo: RepoId(77),
    number: 321,
};

/// A transition of a life that the fault plan can cut off before its
/// commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The claim, whose transaction inserts the row and records its writes.
    Claim,
    /// The resume that shows the stage, whose writes the executor records.
    Show,
}

/// What the fault plan cuts off a life at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The life ends after the step and before its transaction is
    /// committed.
    BeforeCommit(Step),
    /// The life ends after the transaction that records the `n`-th write
    /// sent and before the write is made.
    BeforeEffect(usize),
    /// The life ends after the `n`-th write sent is made and before its
    /// completion is committed.
    AfterEffect(usize),
}

/// The repository on GitHub, as the keys of 8.5 find it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct GitHub {
    branch: Option<Sha>,
    labels: BTreeSet<String>,
    /// The ids of the status comments created.
    comments: Vec<u64>,
    /// Each write that changed something, by its name, in order.
    changes: Vec<&'static str>,
    /// Each write sent, by its name, in order, whether or not its key found
    /// it made.
    sent: Vec<&'static str>,
}

/// The scripted executor: it makes each write on [`GitHub`] under the
/// replay rule of its key, and ends the life where its fault says.
struct Scripted<'g> {
    github: &'g RefCell<GitHub>,
    fault: Cell<Option<Fault>>,
    sent: Cell<usize>,
}

const CRASH: &str = "the life ended";

impl Scripted<'_> {
    fn fault(&self, at: Fault) -> Result<(), String> {
        if self.fault.get() == Some(at) {
            self.fault.set(None);
            return Err(CRASH.to_owned());
        }
        Ok(())
    }
}

impl Maker for Scripted<'_> {
    async fn make(
        &self,
        row: &mut RunRow,
        _: &engine::Run,
        write: &Write,
        _: (Option<&WriteStop>, &[Entry]),
    ) -> Result<Written, String> {
        let sent = self.sent.get();
        self.sent.set(sent + 1);
        self.fault(Fault::BeforeEffect(sent))?;
        {
            let mut github = self.github.borrow_mut();
            github.sent.push(write.name());
            match write {
                // 8.2: an existing ref at `base_sha` counts as created.
                Write::CreateBranch { base_sha } => {
                    if github.branch.is_none() {
                        github.branch = Some(base_sha.clone());
                        github.changes.push("create_branch");
                    }
                }
                // 8.5: a label is added only where the issue lacks it.
                Write::SetState(state) => {
                    if github.labels.insert(format!("{state:?}")) {
                        github.changes.push("add_label");
                    }
                }
                // GH-5: the comment is looked up before a second create.
                Write::CreateStatusComment => {
                    let id = if let Some(id) = github.comments.first() {
                        *id
                    } else {
                        github.comments.push(31);
                        github.changes.push("create_status_comment");
                        31
                    };
                    row.status_comment = Some(id);
                }
                Write::UpdateStatusComment => {}
                other => return Err(format!("the simulation makes no {other:?}")),
            }
        }
        self.fault(Fault::AfterEffect(sent))?;
        Ok(Written::succeeded(json!({})))
    }
}

/// A fresh directory for one simulation, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sf-recovery-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error}"));
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The row that the claim inserts for the run that the engine made.
fn claimed(run: &engine::Run) -> RunRow {
    RunRow {
        id: run.id,
        issue: run.issue,
        claimed_at: run.claimed_at,
        stage: run.stage,
        status: run.status,
        attempt: run.attempt,
        rounds: run.rounds,
        deadline: None,
        branch: None,
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{}".to_vec(),
            snapshot_sha256: "a".repeat(64),
            title_body_sha256: "b".repeat(64),
        },
        base_sha: run.base_sha.clone(),
        policy_sha: run.base_sha.clone(),
        ref_attempted: true,
        candidate: None,
        captured_tree: None,
        pushed_head: None,
        feedback: None,
        hit: None,
        enforcement_mode: None,
        size_strikes: 0,
        review: None,
        engine: EngineRun::of(run),
        spend: Usage::default(),
    }
}

fn stored(error: factory_store::StoreError) -> String {
    error.to_string()
}

/// The state of the engine that holds `run` alone.
fn holding(run: engine::Run) -> State {
    let mut state = State::new(engine_config());
    state.runs.insert(run.id, run);
    state
}

/// One life of the process on the store of `dir`, cut off where `fault`
/// says: the claim, where the store holds no run yet; the delivery of what
/// the outbox holds pending; the writes of a claim that are left; and the
/// status comment that shows the stage that the run stands at.
async fn life(dir: &Path, github: &RefCell<GitHub>, fault: Option<Fault>) -> Result<(), String> {
    let store = SqliteStore::open(dir).map_err(stored)?;
    let clock = SystemClock;
    let maker = Scripted {
        github,
        fault: Cell::new(fault),
        sent: Cell::new(0),
    };
    let pass = Pass::default();
    if store.run(RUN).map_err(stored)?.is_none() {
        let (state, writes) = engine::step(
            State::new(engine_config()),
            Event::Claim {
                run: RUN,
                issue: ISSUE,
                base_sha: Sha("1".repeat(40)),
                at: Timestamp(1_000),
                plans: false,
            },
        );
        if fault == Some(Fault::BeforeCommit(Step::Claim)) {
            return Err(CRASH.to_owned());
        }
        let mut row = claimed(&state.runs[&RUN]);
        store
            .commit(
                Transition::event(NewEvent {
                    run: RUN,
                    at: Timestamp(1_000),
                    kind: "claim".to_owned(),
                    detail: "{}".to_owned(),
                })
                .with_run(RunWrite::Insert(row.clone()))
                .with_writes(outbox_writes(&writes)),
            )
            .map_err(stored)?;
        deliver(&store, &clock, &maker, &mut row, state, writes, &pass).await?;
    }
    // 8.2: a claim whose writes are left, as the driver completes it.
    let (mut row, _) = stored_run(&store, RUN)?;
    if row.stage == Stage::Claim {
        let (state, writes) = resumed_claim(&store, &row)?;
        deliver(&store, &clock, &maker, &mut row, state, writes, &pass).await?;
    }
    // 8.4: what an earlier life recorded at a later stage and did not
    // complete, as the driver delivers it.
    let (mut row, next_seq) = stored_run(&store, RUN)?;
    if !store.pending_writes(RUN).map_err(stored)?.is_empty() {
        let state = recovering(&row, next_seq);
        deliver(&store, &clock, &maker, &mut row, state, Vec::new(), &pass).await?;
    }
    // GH-4: the status comment shows the stage.
    let (mut row, next_seq) = stored_run(&store, RUN)?;
    let (state, effects) = engine::step(
        holding(engine_run(&row, next_seq)),
        Event::Resume {
            run: RUN,
            observed: Vec::new(),
        },
    );
    if fault == Some(Fault::BeforeCommit(Step::Show)) {
        return Err(CRASH.to_owned());
    }
    deliver(&store, &clock, &maker, &mut row, state, effects, &pass).await?;
    Ok(())
}

/// What a simulation came to: GitHub, the store's row of the run, and the
/// writes that the outbox holds pending for it.
#[derive(Debug, PartialEq, Eq)]
struct Came {
    github: GitHub,
    row: RunRow,
    pending: usize,
}

/// Lives on the store of `dir` until one is not cut off, the first with
/// `fault` and the others with none, and calls `between` on the store after
/// each life that was cut off.
async fn simulate(name: &str, fault: Option<Fault>, between: impl Fn(&Path)) -> Came {
    let scratch = Scratch::new(name);
    let github = RefCell::new(GitHub::default());
    let mut fault = fault;
    let mut lives = 0;
    while let Err(error) = life(&scratch.0, &github, fault.take()).await {
        assert_eq!(error, CRASH, "{name}");
        between(&scratch.0);
        lives += 1;
        assert!(lives < 4, "{name}: the lives do not converge");
    }
    let store = SqliteStore::open(&scratch.0).unwrap();
    Came {
        github: github.into_inner(),
        row: store.run(RUN).unwrap().unwrap(),
        pending: store.pending_writes(RUN).unwrap().len(),
    }
}

/// The writes that a life with no fault sends.
const SENT: usize = 4;

/// Every fault of the plan.
fn plan() -> Vec<Fault> {
    let mut plan = vec![
        Fault::BeforeCommit(Step::Claim),
        Fault::BeforeCommit(Step::Show),
    ];
    for sent in 0..SENT {
        plan.push(Fault::BeforeEffect(sent));
        plan.push(Fault::AfterEffect(sent));
    }
    plan
}

/// That `came` is where a life with no fault, `clean`, came to: the row and
/// GitHub are the same, but for the writes sent. A write is sent at least
/// once (ORCH-3) and at most three times: by the life that was cut off, by
/// the delivery of what it left pending (8.4), and by the stage that starts
/// over and asks for it again (ORCH-8). The key of each finds it made, so
/// GitHub holds none twice (INV-7).
fn converged(came: &Came, clean: &Came, what: &str) {
    assert_eq!(came.row, clean.row, "{what}");
    assert_eq!(came.pending, 0, "{what}");
    assert_eq!(came.github.changes, clean.github.changes, "{what}");
    assert_eq!(
        GitHub {
            sent: Vec::new(),
            ..came.github.clone()
        },
        GitHub {
            sent: Vec::new(),
            ..clean.github.clone()
        },
        "{what}"
    );
    for write in &came.github.sent {
        let times = came
            .github
            .sent
            .iter()
            .filter(|sent| *sent == write)
            .count();
        assert!(times <= 3, "{what}: {write} sent {times} times");
    }
}

/// Under each fault of the plan, the lives come to where one with no fault
/// does, and GitHub holds no write made twice (19.4, INV-7).
#[tokio::test]
async fn every_fault_of_the_plan_converges_with_no_write_made_twice() {
    let clean = simulate("clean", None, |_| {}).await;
    assert_eq!(
        clean.github.changes,
        ["create_branch", "add_label", "create_status_comment"]
    );
    assert_eq!(clean.github.sent.len(), SENT);
    assert_eq!(clean.row.stage, Stage::Implement);
    assert!(clean.row.branch.is_some());
    assert_eq!(clean.row.status_comment, Some(31));
    assert_eq!(clean.pending, 0);

    for fault in plan() {
        let came = simulate(&format!("{fault:?}"), Some(fault), |_| {}).await;
        converged(&came, &clean, &format!("{fault:?}"));
    }
}

/// Completes again every write of the store of `dir` that is done, the
/// latest first, so that each comes again and the earlier ones late behind
/// those after them, while the engine's run on the row awaits the write
/// that was in flight. Each changes nothing: the outbox appends no event
/// and leaves the row as it was, and the engine leaves the run as it was
/// and asks for nothing (ORCH-3).
fn complete_again(dir: &Path) {
    let db = rusqlite::Connection::open(dir.join(factory_store::STORE_FILE)).unwrap();
    let events = || -> u64 {
        db.query_row("SELECT count(*) FROM events", [], |row| row.get(0))
            .unwrap()
    };
    let done: Vec<u64> = db
        .prepare("SELECT effect_seq FROM events WHERE effect_seq IS NOT NULL ORDER BY seq DESC")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!done.is_empty());
    let store = SqliteStore::open(dir).unwrap();
    let row = store.run(RUN).unwrap().unwrap();
    let awaiting = row.engine.awaiting;
    assert!(awaiting.is_some(), "the engine awaits the write in flight");
    let before = events();
    for seq in done {
        let effect = EffectId { run: RUN, seq };
        let completion = store
            .complete(
                effect,
                Transition::event(NewEvent {
                    run: RUN,
                    at: Timestamp(9_000),
                    kind: "write_completed".to_owned(),
                    detail: "{}".to_owned(),
                })
                .with_run(RunWrite::Update(RunRow {
                    stage: Stage::Done,
                    ..row.clone()
                })),
            )
            .unwrap();
        assert_eq!(completion, Completion::AlreadyDone, "{seq}");
        let state = holding(row.engine_run());
        let (after, effects) = engine::step(
            state.clone(),
            Event::WriteCompleted {
                effect,
                outcome: WriteOutcome::Succeeded,
            },
        );
        assert_eq!(after.runs, state.runs, "{seq}");
        assert!(effects.is_empty(), "{seq}");
    }
    assert_eq!(events(), before);
    assert_eq!(store.run(RUN).unwrap(), Some(row));
}

/// A completion that comes again, or late behind the ones after it, while
/// the engine awaits a later write, changes nothing, and the lives that
/// follow still come to where one with no fault does (ORCH-3, 19.4).
#[tokio::test]
async fn a_completion_that_comes_again_or_late_changes_nothing() {
    let clean = simulate("again-clean", None, |_| {}).await;
    // Cut off after the label and after the status comment of the claim
    // were made: the writes before them are done, and the engine on the
    // row awaits the one in flight.
    for sent in [1, 2] {
        let fault = Fault::AfterEffect(sent);
        let came = simulate(&format!("again-{sent}"), Some(fault), complete_again).await;
        converged(&came, &clean, &format!("{fault:?}"));
    }
}
