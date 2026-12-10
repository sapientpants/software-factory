//! The `runs` row holds the whole of what the engine keeps of a run (SPEC
//! ORCH-2, ORCH-6): a run that the engine made, committed and read back, is
//! the same run. The runs are those that the property tests of the row
//! "Engine" of 19.4 reach, through the walk that they run.

#[path = "../../factory-core/tests/engine_walk/mod.rs"]
mod engine_walk;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use engine_walk::{Driver, action, mode, strategy};
use factory_core::engine::Run;
use factory_store::{
    EngineRun, RunRow, RunWrite, SqliteStore, Store, StoredSnapshot, Transition, Usage,
};
use proptest::prelude::*;

/// A fresh directory for one case, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "sf-store-round-trip-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("create the scratch directory: {error}"));
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The row of a run as the engine left it, with what the host adds to it
/// made up.
fn row_of(run: &Run) -> RunRow {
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
        ref_attempted: false,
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

fn event(run: &Run) -> factory_store::NewEvent {
    factory_store::NewEvent {
        run: run.id,
        at: run.claimed_at,
        kind: "step".to_owned(),
        detail: "{}".to_owned(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// After every step of a sequence, each run of the engine's state,
    /// committed as its row and read back, is the run that was committed.
    #[test]
    fn a_run_committed_and_read_back_is_the_same_run(
        merge_strategy in strategy(),
        mode in mode(),
        actions in prop::collection::vec(action(), 1..200),
    ) {
        let scratch = Scratch::new();
        let store = SqliteStore::open(&scratch.0).unwrap();
        let mut driver = Driver::new(merge_strategy, mode);
        let mut written: std::collections::BTreeMap<_, Run> = std::collections::BTreeMap::new();
        for action in &actions {
            driver.apply(action)?;
            for run in driver.state.runs.values() {
                if written.get(&run.id) == Some(run) {
                    continue;
                }
                let row = row_of(run);
                let write = if written.contains_key(&run.id) {
                    RunWrite::Update(row)
                } else {
                    RunWrite::Insert(row)
                };
                store.commit(Transition::event(event(run)).with_run(write)).unwrap();
                let read = store.run(run.id).unwrap().unwrap();
                prop_assert_eq!(&read.engine_run(), run);
                written.insert(run.id, run.clone());
            }
        }
    }
}
