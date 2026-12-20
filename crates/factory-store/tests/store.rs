//! The journal of M1 (SPEC ORCH-6, 18.1) through the `Store` API.

use std::fs;
use std::path::{Path, PathBuf};

use factory_core::enforcement::{Mode, Record, Ruleset};
use factory_core::engine::{
    ActivityId, ActivityOutcome, Effect, EffectId, EngineConfig, Event, IssueKey, MergeStrategy,
    Mode as EngineMode, RepoId, ReviewId, RoundCaps, Rounds, RunId, RunStatus, Sha, Stage, State,
    Timestamp, Write, step,
};
use factory_core::labels::Missing;
use factory_core::probe::{Feature, Probe};
use factory_store::{
    ActivityEnd, ActivityState, ActivityWrite, Candidate, Completion, DashboardRow, DispatchStop,
    ETAG_RETENTION, EngineRun, EtagRow, NewActivity, NewEvent, OutboxWrite, PendingWrite,
    PlanPause, ProcessRecord, Reader, Retry, RunRow, RunWrite, STORE_FILE, SpendKind, SpendRecord,
    SqliteStore, Stopped, Store, StoreError, StoredSnapshot, Transition, UnknownRun, Usage,
};

/// A fresh directory for one test, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sf-store-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("create the scratch directory: {error}"));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The names of the tables of the store, read with SQLite itself.
fn tables(dir: &Path) -> rusqlite::Result<Vec<String>> {
    let db = rusqlite::Connection::open(dir.join(STORE_FILE))?;
    let mut statement = db.prepare(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    statement.query_map([], |row| row.get(0))?.collect()
}

#[test]
fn opening_creates_the_tables_of_the_store_in_wal_mode() {
    let scratch = Scratch::new("tables");
    let store = SqliteStore::open(scratch.path()).unwrap();
    drop(store);

    assert_eq!(
        tables(scratch.path()).unwrap(),
        [
            "activities",
            "dashboards",
            "dispatch",
            "etags",
            "events",
            "modes",
            "outbox",
            "pauses",
            "probes",
            "runs",
            "spend"
        ]
    );
    let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
}

#[test]
fn opening_again_keeps_the_schema() {
    let scratch = Scratch::new("reopen");
    drop(SqliteStore::open(scratch.path()).unwrap());
    drop(SqliteStore::open(scratch.path()).unwrap());

    assert_eq!(
        tables(scratch.path()).unwrap(),
        [
            "activities",
            "dashboards",
            "dispatch",
            "etags",
            "events",
            "modes",
            "outbox",
            "pauses",
            "probes",
            "runs",
            "spend"
        ]
    );
}

const ISSUE: IssueKey = IssueKey {
    repo: RepoId(77),
    number: 193,
};

fn claimed(id: u128) -> RunRow {
    RunRow {
        id: RunId(id),
        issue: ISSUE,
        claimed_at: Timestamp(1_000),
        stage: Stage::Claim,
        status: RunStatus::Active,
        attempt: 1,
        rounds: Rounds::default(),
        deadline: None,
        branch: None,
        pull_request: None,
        status_comment: None,
        snapshot: StoredSnapshot {
            bytes: b"{\"title\":\"The store\"}".to_vec(),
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
        engine: EngineRun::default(),
        spend: Usage::default(),
    }
}

fn event(run: u128, kind: &str) -> NewEvent {
    NewEvent {
        run: RunId(run),
        at: Timestamp(2_000),
        kind: kind.to_owned(),
        detail: "{}".to_owned(),
    }
}

fn claim(store: &SqliteStore, row: RunRow) -> Result<(), StoreError> {
    let id = row.id.0;
    store.commit(Transition::event(event(id, "claim")).with_run(RunWrite::Insert(row)))
}

fn session(run: u128, seq: u64) -> NewActivity {
    NewActivity {
        id: ActivityId {
            run: RunId(run),
            seq,
        },
        kind: Stage::Implement,
        sandbox: "{\"level\":\"process\"}".to_owned(),
        process: Some(ProcessRecord {
            pid: 4242,
            pgid: 4241,
            start_time: 99,
        }),
        model: Some("claude-opus-5-5".to_owned()),
        started_at: Timestamp(3_000),
    }
}

fn usage(input: u64, output: u64, micro_usd: u64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: input * 10,
        cache_write_tokens: input / 2,
        micro_usd,
    }
}

#[test]
fn a_second_opener_of_the_data_directory_is_refused_with_a_report() {
    let scratch = Scratch::new("lock");
    let first = SqliteStore::open(scratch.path()).unwrap();

    let error = SqliteStore::open(scratch.path()).unwrap_err();
    assert!(matches!(error, StoreError::Locked { .. }), "{error:?}");
    let report = error.to_string();
    assert!(
        report.contains("another sf process holds the store lock"),
        "{report}"
    );
    assert!(
        report.contains(&scratch.path().display().to_string()),
        "{report}"
    );

    drop(first);
    SqliteStore::open(scratch.path()).unwrap();
}

#[test]
fn a_claimed_run_reads_back_as_it_was_written() {
    let scratch = Scratch::new("claim");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let row = claimed(1);

    claim(&store, row.clone()).unwrap();

    assert_eq!(store.run(RunId(1)).unwrap(), Some(row.clone()));
    assert_eq!(store.active_run(ISSUE).unwrap(), Some(row));
    assert_eq!(store.run(RunId(2)).unwrap(), None);
}

#[test]
fn every_value_of_orch_6_survives_a_reopen() {
    let scratch = Scratch::new("values");
    let mut row = claimed(1);
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, row.clone()).unwrap();
        row.stage = Stage::Publish;
        row.attempt = 2;
        row.rounds.verify = 3;
        row.deadline = Some(Timestamp(9_000));
        row.branch = Some("factory/issue-193".to_owned());
        row.pull_request = Some(225);
        row.status_comment = Some(u64::from(u32::MAX) + 1);
        row.ref_attempted = true;
        row.candidate = Some(Candidate {
            sha: Sha("c".repeat(40)),
            tree: Sha("d".repeat(40)),
        });
        row.captured_tree = Some(Sha("d".repeat(40)));
        row.pushed_head = Some(Sha("e".repeat(40)));
        row.feedback = Some("implement-7.md".to_owned());
        row.hit = Some("src/lib.rs, line 3".to_owned());
        store
            .commit(Transition::event(event(1, "advance")).with_run(RunWrite::Update(row.clone())))
            .unwrap();
    }

    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap(), Some(row));
}

#[test]
fn a_second_non_terminal_run_of_an_issue_is_refused() {
    let scratch = Scratch::new("unique");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();

    let error = claim(&store, claimed(2)).unwrap_err();
    assert!(
        matches!(error, StoreError::ActiveRunExists { issue } if issue == ISSUE),
        "{error:?}"
    );
    assert_eq!(store.run(RunId(2)).unwrap(), None);

    let other_issue = RunRow {
        issue: IssueKey {
            repo: RepoId(78),
            number: 193,
        },
        ..claimed(3)
    };
    claim(&store, other_issue).unwrap();
}

#[test]
fn a_terminal_run_leaves_the_issue_free_for_the_next() {
    let scratch = Scratch::new("terminal");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ..claimed(1)
    };
    store
        .commit(Transition::event(event(1, "cancel")).with_run(RunWrite::Update(cancelled)))
        .unwrap();

    claim(&store, claimed(2)).unwrap();
    assert_eq!(
        store.active_run(ISSUE).unwrap().map(|row| row.id),
        Some(RunId(2))
    );

    let revived = RunRow {
        stage: Stage::Implement,
        ..claimed(1)
    };
    let error = store
        .commit(Transition::event(event(1, "revive")).with_run(RunWrite::Update(revived)))
        .unwrap_err();
    assert!(
        matches!(error, StoreError::ActiveRunExists { .. }),
        "{error:?}"
    );
}

#[test]
fn every_non_terminal_run_of_the_store_is_listed_in_the_order_claimed() {
    let scratch = Scratch::new("active-runs");
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.active_runs().unwrap(), []);
    let other = |id: u128, number: u64, at: u64| RunRow {
        issue: IssueKey {
            repo: RepoId(78),
            number,
        },
        claimed_at: Timestamp(at),
        ..claimed(id)
    };
    claim(&store, other(3, 7, 3_000)).unwrap();
    claim(&store, claimed(1)).unwrap();
    claim(&store, other(2, 8, 2_000)).unwrap();
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ..other(2, 8, 2_000)
    };
    store
        .commit(Transition::event(event(2, "cancel")).with_run(RunWrite::Update(cancelled)))
        .unwrap();
    let listed: Vec<u128> = store
        .active_runs()
        .unwrap()
        .into_iter()
        .map(|row| row.id.0)
        .collect();
    assert_eq!(listed, [1, 3]);
}

#[test]
fn every_run_of_an_issue_is_listed_terminal_or_not_in_the_order_claimed() {
    let scratch = Scratch::new("issue-runs");
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.issue_runs(ISSUE).unwrap(), []);
    let at = |id: u128, at: u64| RunRow {
        claimed_at: Timestamp(at),
        ..claimed(id)
    };
    claim(&store, at(2, 2_000)).unwrap();
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ..at(2, 2_000)
    };
    store
        .commit(Transition::event(event(2, "cancel")).with_run(RunWrite::Update(cancelled)))
        .unwrap();
    claim(&store, at(1, 3_000)).unwrap();
    let elsewhere = RunRow {
        issue: IssueKey {
            repo: RepoId(78),
            number: ISSUE.number,
        },
        ..claimed(3)
    };
    claim(&store, elsewhere).unwrap();
    let listed: Vec<(u128, RunStatus)> = store
        .issue_runs(ISSUE)
        .unwrap()
        .into_iter()
        .map(|row| (row.id.0, row.status))
        .collect();
    assert_eq!(listed, [(2, RunStatus::Cancelled), (1, RunStatus::Active)]);
}

/// The number of rows of `events`, read with SQLite itself: the store has no
/// call that reads an event (ORCH-2).
fn event_count(dir: &Path) -> rusqlite::Result<u64> {
    let db = rusqlite::Connection::open(dir.join(STORE_FILE))?;
    db.query_row("SELECT count(*) FROM events", [], |row| row.get(0))
}

#[test]
fn the_event_and_the_run_row_are_committed_together_or_not_at_all() {
    let scratch = Scratch::new("atomic");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let before = store.run(RunId(1)).unwrap();

    // The update of the row succeeds, and the activity that follows it in the
    // same transition fails: neither the event nor the row is changed.
    let advanced = RunRow {
        stage: Stage::Capture,
        ..claimed(1)
    };
    let error = store
        .commit(
            Transition::event(event(1, "advance"))
                .with_run(RunWrite::Update(advanced))
                .with_activity(ActivityWrite::Abandon {
                    id: ActivityId {
                        run: RunId(1),
                        seq: 9,
                    },
                    at: Timestamp(5_000),
                }),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::ActivityNotLive(_)), "{error:?}");
    assert_eq!(store.run(RunId(1)).unwrap(), before);
    drop(store);
    assert_eq!(event_count(scratch.path()).unwrap(), 1);

    // A claim that the unique index refuses appends no event either.
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(2)).unwrap_err();
    drop(store);
    assert_eq!(event_count(scratch.path()).unwrap(), 1);
}

#[test]
fn an_event_of_a_run_with_no_row_is_refused() {
    let scratch = Scratch::new("orphan");
    let store = SqliteStore::open(scratch.path()).unwrap();

    let error = store
        .commit(Transition::event(event(5, "stray")))
        .unwrap_err();
    assert!(
        matches!(error, StoreError::RunMissing(RunId(5))),
        "{error:?}"
    );
}

#[test]
fn a_record_of_another_run_is_refused() {
    let scratch = Scratch::new("other-run");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();

    let error = store
        .commit(
            Transition::event(event(1, "start")).with_activity(ActivityWrite::Start(session(2, 1))),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::OtherRun(RunId(1))), "{error:?}");
}

#[test]
fn an_activity_is_live_until_it_takes_its_outcome_usage_and_digest() {
    let scratch = Scratch::new("activity");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let start = session(1, 4);
    let id = start.id;

    store
        .commit(
            Transition::event(event(1, "activity_started"))
                .with_activity(ActivityWrite::Start(start)),
        )
        .unwrap();
    let live = store.activity(id).unwrap().unwrap();
    assert_eq!(live.state, ActivityState::Live);
    assert_eq!(live.kind, Stage::Implement);
    assert_eq!(live.process.map(|process| process.pid), Some(4242));
    assert_eq!(store.live_activities().unwrap(), [live]);

    let end = ActivityEnd {
        at: Timestamp(8_000),
        outcome: ActivityOutcome::Succeeded,
        usage: usage(100, 20, 3_500),
        chain_digest: Some("f".repeat(64)),
    };
    store
        .commit(
            Transition::event(event(1, "activity_ended")).with_activity(ActivityWrite::End {
                id,
                end: end.clone(),
            }),
        )
        .unwrap();
    assert_eq!(
        store.activity(id).unwrap().unwrap().state,
        ActivityState::Ended(end.clone())
    );
    assert_eq!(store.live_activities().unwrap(), []);

    let error = store
        .commit(Transition::event(event(1, "again")).with_activity(ActivityWrite::End { id, end }))
        .unwrap_err();
    assert!(matches!(error, StoreError::ActivityNotLive(_)), "{error:?}");
}

#[test]
fn a_live_activity_that_a_killed_run_left_is_found_and_abandoned() {
    let scratch = Scratch::new("reap");
    let id = session(1, 2).id;
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, claimed(1)).unwrap();
        store
            .commit(
                Transition::event(event(1, "activity_started"))
                    .with_activity(ActivityWrite::Start(session(1, 2))),
            )
            .unwrap();
    }

    let store = SqliteStore::open(scratch.path()).unwrap();
    let live = store.live_activities().unwrap();
    assert_eq!(live.iter().map(|row| row.id).collect::<Vec<_>>(), [id]);
    store
        .commit(
            Transition::event(event(1, "activity_abandoned")).with_activity(
                ActivityWrite::Abandon {
                    id,
                    at: Timestamp(6_000),
                },
            ),
        )
        .unwrap();
    assert_eq!(
        store.activity(id).unwrap().unwrap().state,
        ActivityState::Abandoned {
            at: Timestamp(6_000)
        }
    );
    assert_eq!(store.live_activities().unwrap(), []);
}

#[test]
fn each_record_of_usage_is_a_spend_row_and_the_run_row_holds_the_sums() {
    let scratch = Scratch::new("spend");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let activity = session(1, 1).id;
    store
        .commit(
            Transition::event(event(1, "activity_started"))
                .with_activity(ActivityWrite::Start(session(1, 1))),
        )
        .unwrap();
    let records = vec![
        SpendRecord {
            activity,
            at: Timestamp(4_000),
            model: "claude-opus-5-5".to_owned(),
            kind: SpendKind::Call,
            usage: usage(100, 10, 1_000),
        },
        SpendRecord {
            activity,
            at: Timestamp(4_001),
            model: "claude-opus-5-5".to_owned(),
            kind: SpendKind::Call,
            usage: usage(200, 20, 2_000),
        },
    ];
    store
        .commit(Transition::event(event(1, "usage_batch")).with_spend(records.clone()))
        .unwrap();
    let remainder = SpendRecord {
        activity,
        at: Timestamp(4_002),
        model: "claude-haiku-5-5".to_owned(),
        kind: SpendKind::SubagentRemainder,
        usage: usage(40, 0, 500),
    };
    store
        .commit(Transition::event(event(1, "usage_batch")).with_spend(vec![remainder.clone()]))
        .unwrap();

    let mut all = records;
    all.push(remainder);
    assert_eq!(store.spend(RunId(1)).unwrap(), all);
    let sums = Usage {
        input_tokens: 340,
        output_tokens: 30,
        cache_read_tokens: 3_400,
        cache_write_tokens: 170,
        micro_usd: 3_500,
    };
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().spend, sums);

    // An update of the row from the engine leaves the sums as they are.
    let advanced = RunRow {
        stage: Stage::Capture,
        ..claimed(1)
    };
    store
        .commit(Transition::event(event(1, "advance")).with_run(RunWrite::Update(advanced)))
        .unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().spend, sums);
}

#[test]
fn the_spend_of_an_issue_sums_its_runs_the_cancelled_ones_among_them() {
    let scratch = Scratch::new("issue-spend");
    let store = SqliteStore::open(scratch.path()).unwrap();
    for (run, micro_usd) in [(1, 1_000), (2, 250)] {
        claim(&store, claimed(run)).unwrap();
        let activity = session(run, 1);
        let id = activity.id;
        store
            .commit(
                Transition::event(event(run, "activity_started"))
                    .with_activity(ActivityWrite::Start(activity)),
            )
            .unwrap();
        store
            .commit(
                Transition::event(event(run, "usage_batch")).with_spend(vec![SpendRecord {
                    activity: id,
                    at: Timestamp(4_000),
                    model: "claude-opus-5-5".to_owned(),
                    kind: SpendKind::Call,
                    usage: usage(10, 1, micro_usd),
                }]),
            )
            .unwrap();
        let cancelled = RunRow {
            status: RunStatus::Cancelled,
            ..claimed(run)
        };
        store
            .commit(Transition::event(event(run, "cancel")).with_run(RunWrite::Update(cancelled)))
            .unwrap();
    }

    assert_eq!(store.issue_spend(ISSUE).unwrap().micro_usd, 1_250);
    assert_eq!(store.issue_spend(ISSUE).unwrap().input_tokens, 20);
}

/// BUD-2, ORCH-6: the spend of a time span is summed from the `spend` rows
/// whose time lies in it, its start in and its end out, for each repository
/// that spent in it; a repository that spent nothing in it is not named.
#[test]
fn the_spend_of_a_span_is_summed_by_repository() {
    let scratch = Scratch::new("span-spend");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let other = IssueKey {
        repo: RepoId(78),
        number: 4,
    };
    let quiet = IssueKey {
        repo: RepoId(79),
        number: 5,
    };
    let second = IssueKey {
        number: 194,
        ..ISSUE
    };
    let runs = [
        (1, ISSUE, [(999, 1), (1_000, 10), (1_500, 100)]),
        (2, second, [(1_999, 1_000), (2_000, 10_000), (2_500, 1)]),
        (3, other, [(1_000, 7), (1_999, 70), (900, 1)]),
        (4, quiet, [(10, 1), (2_000, 2), (3_000, 3)]),
    ];
    for (run, issue, records) in runs {
        claim(
            &store,
            RunRow {
                issue,
                ..claimed(run)
            },
        )
        .unwrap();
        let activity = session(run, 1);
        let id = activity.id;
        store
            .commit(
                Transition::event(event(run, "activity_started"))
                    .with_activity(ActivityWrite::Start(activity)),
            )
            .unwrap();
        let spend = records
            .iter()
            .map(|(at, micro_usd)| SpendRecord {
                activity: id,
                at: Timestamp(*at),
                model: "claude-opus-5-5".to_owned(),
                kind: SpendKind::Call,
                usage: usage(1, 1, *micro_usd),
            })
            .collect();
        store
            .commit(Transition::event(event(run, "usage_batch")).with_spend(spend))
            .unwrap();
    }

    let mut spent = store
        .spend_by_repository(Timestamp(1_000), Timestamp(2_000))
        .unwrap();
    spent.sort_unstable();
    assert_eq!(spent, [(RepoId(77), 1_110), (RepoId(78), 77)]);
    assert!(
        store
            .spend_by_repository(Timestamp(5_000), Timestamp(6_000))
            .unwrap()
            .is_empty()
    );
}

/// 8.3, BUD-9: the store keeps each plan-limit pause, so that a daemon that
/// starts during one finds the time until which it holds: the latest of
/// them, which another store opened on the same directory reads too. A
/// store that recorded none has no pause.
#[test]
fn the_latest_plan_limit_pause_is_found_again_after_a_restart() {
    let scratch = Scratch::new("pauses");
    let pause = |seq: u64, at: u64, until: u64| PlanPause {
        activity: ActivityId { run: RunId(1), seq },
        repo: (seq == 2).then_some(RepoId(77)),
        at: Timestamp(at),
        until: Timestamp(until),
        info: format!("{{\"status\":\"rejected\",\"seq\":{seq}}}"),
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(store.pause_until().unwrap(), None);
        store.record_pause(&pause(2, 1_000, 9_000)).unwrap();
        store.record_pause(&pause(3, 2_000, 5_000)).unwrap();
        assert_eq!(store.pause_until().unwrap(), Some(Timestamp(9_000)));
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.pause_until().unwrap(), Some(Timestamp(9_000)));
    assert_eq!(
        store.pauses().unwrap(),
        [pause(2, 1_000, 9_000), pause(3, 2_000, 5_000)]
    );
}

/// 13.7: the store keeps the stop of the daemon's dispatch, one at most,
/// so that a stop outlasts a restart: a drain that a pause replaces, read
/// by another store opened on the same directory, and none once dispatch
/// resumes. A stop that the build does not know is refused.
#[test]
fn the_stop_of_dispatch_is_found_again_after_a_restart() {
    let scratch = Scratch::new("dispatch");
    let stop = |stopped, since| DispatchStop {
        stopped,
        since: Timestamp(since),
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(store.dispatch().unwrap(), None);
        store
            .record_dispatch(Some(stop(Stopped::Draining, 1_000)))
            .unwrap();
        assert_eq!(
            store.dispatch().unwrap(),
            Some(stop(Stopped::Draining, 1_000))
        );
        store
            .record_dispatch(Some(stop(Stopped::Paused, 2_000)))
            .unwrap();
    }
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(
            store.dispatch().unwrap(),
            Some(stop(Stopped::Paused, 2_000))
        );
        store.record_dispatch(None).unwrap();
        assert_eq!(store.dispatch().unwrap(), None);
        store.record_dispatch(None).unwrap();
    }
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute_batch(
            "DROP TABLE dispatch; CREATE TABLE dispatch (id INTEGER PRIMARY KEY, state TEXT, \
             since INTEGER); INSERT INTO dispatch VALUES (1, 'halted', 3);",
        )
        .unwrap();
    }
    let error = SqliteStore::open(scratch.path())
        .unwrap()
        .dispatch()
        .unwrap_err();
    assert!(
        matches!(&error, StoreError::Corrupt(what) if what.contains("`halted`")),
        "{error:?}"
    );
}

/// The last enforcement mode of each repository (4.1, 18.1): none at
/// first, then the one recorded with its time and the `updated_at` of each
/// contributing ruleset (DEP-4), which a later detection replaces and which
/// is found again after a restart. A mode that the build does not know is
/// refused.
#[test]
fn the_last_mode_of_each_repository_is_kept_with_its_rulesets() {
    let scratch = Scratch::new("modes");
    let (repo, other) = (RepoId(77), RepoId(78));
    let first = Record {
        mode: Mode::EnforcedUnverified,
        at: Timestamp(1_000),
        rulesets: vec![
            Ruleset {
                id: 27_671_324,
                updated_at: "2026-11-19T10:00:00Z".to_owned(),
                current_user_can_bypass: Some("never".to_owned()),
            },
            Ruleset {
                id: 28_133_233,
                updated_at: "2026-12-09T12:00:00Z".to_owned(),
                current_user_can_bypass: None,
            },
        ],
    };
    let second = Record {
        mode: Mode::FactoryEnforced,
        at: Timestamp(5_000),
        rulesets: Vec::new(),
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(store.mode(repo).unwrap(), None);
        store.record_mode(repo, &first).unwrap();
        assert_eq!(store.mode(repo).unwrap(), Some(first.clone()));
        assert_eq!(store.mode(other).unwrap(), None);
        store.record_mode(repo, &second).unwrap();
        store.record_mode(other, &first).unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.mode(repo).unwrap(), Some(second));
    assert_eq!(store.mode(other).unwrap(), Some(first));
    drop(store);
    for (repo, column, value, what) in [
        (other, "mode", "enforced", "`enforced`"),
        (repo, "rulesets", "{", "the rulesets of a mode"),
    ] {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute(
            &format!("UPDATE modes SET {column} = ?1 WHERE repo_id = ?2"),
            (value, repo.0),
        )
        .unwrap();
        drop(db);
        let error = SqliteStore::open(scratch.path())
            .unwrap()
            .mode(repo)
            .unwrap_err();
        assert!(
            matches!(&error, StoreError::Corrupt(found) if found.contains(what)),
            "{error:?}"
        );
    }
}

/// The last capability probe of each repository (4.3, 18.1): none and due
/// at first, then the one recorded with its labels and its features, which
/// a later probe replaces and which is found again after a restart. It is
/// due once it is a day old. A label or a feature that the build does not
/// know is refused.
#[test]
fn the_last_probe_of_each_repository_is_kept_and_is_due_a_day_later() {
    const DAY: u64 = 24 * 60 * 60 * 1000;
    let scratch = Scratch::new("probes");
    let (repo, other) = (RepoId(77), RepoId(78));
    let first = Probe {
        at: Timestamp(1_000),
        missing: vec![
            Missing {
                name: "state:ready",
                spelled: Some("State:Ready".to_owned()),
            },
            Missing {
                name: "risk:low",
                spelled: None,
            },
        ],
        found: [Feature::Rulesets, Feature::IssueTypes].into(),
    };
    let second = Probe {
        at: Timestamp(5_000),
        missing: Vec::new(),
        found: Feature::ALL.into(),
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(store.probe(repo).unwrap(), None);
        assert!(store.probe_due(repo, Timestamp(0)).unwrap());
        store.record_probe(repo, &first).unwrap();
        assert_eq!(store.probe(repo).unwrap(), Some(first.clone()));
        assert!(!store.probe_due(repo, Timestamp(1_000 + DAY - 1)).unwrap());
        assert!(store.probe_due(repo, Timestamp(1_000 + DAY)).unwrap());
        assert_eq!(store.probe(other).unwrap(), None);
        assert!(store.probe_due(other, Timestamp(1_000)).unwrap());
        store.record_probe(repo, &second).unwrap();
        store.record_probe(other, &first).unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.probe(repo).unwrap(), Some(second));
    assert_eq!(store.probe(other).unwrap(), Some(first));
    assert!(!store.probe_due(repo, Timestamp(5_000 + DAY - 1)).unwrap());
    drop(store);
    for (column, value, what) in [
        (
            "missing_labels",
            r#"[{"name":"state:Ready","spelled":null}]"#,
            "`state:Ready`",
        ),
        ("features", r#"["projects"]"#, "`projects`"),
        ("features", "{", "the features of a probe"),
        ("missing_labels", "[1]", "the labels of a probe"),
    ] {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute(
            &format!("UPDATE probes SET {column} = ?1 WHERE repo_id = 77"),
            [value],
        )
        .unwrap();
        drop(db);
        let error = SqliteStore::open(scratch.path())
            .unwrap()
            .probe(repo)
            .unwrap_err();
        assert!(
            matches!(&error, StoreError::Corrupt(text) if text.contains(what)),
            "{error:?}"
        );
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute(
            "UPDATE probes SET missing_labels = '[]', features = '[]' WHERE repo_id = 77",
            [],
        )
        .unwrap();
    }
}

#[test]
fn run_state_is_read_from_the_row_and_never_from_events() {
    let scratch = Scratch::new("no-replay");
    let row = RunRow {
        stage: Stage::Verify,
        ..claimed(1)
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, claimed(1)).unwrap();
        store
            .commit(Transition::event(event(1, "advance")).with_run(RunWrite::Update(row.clone())))
            .unwrap();
    }
    {
        // Empty the audit journal behind the store's back.
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute_batch("DROP TRIGGER events_no_delete; DELETE FROM events;")
            .unwrap();
    }

    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap(), Some(row.clone()));
    assert_eq!(store.active_run(ISSUE).unwrap(), Some(row));
}

#[test]
fn events_are_append_only() {
    let scratch = Scratch::new("append-only");
    drop({
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, claimed(1)).unwrap();
        store
    });

    let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
    assert!(db.execute("UPDATE events SET kind = 'forged'", []).is_err());
    assert!(db.execute("DELETE FROM events", []).is_err());
}

#[test]
fn a_row_of_an_unknown_state_version_is_reported() {
    let scratch = Scratch::new("version");
    drop({
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, claimed(1)).unwrap();
        store
    });
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute("UPDATE runs SET state_version = 99", [])
            .unwrap();
    }

    let store = SqliteStore::open(scratch.path()).unwrap();
    let error = store.run(RunId(1)).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::UnknownStateVersion {
                run: RunId(1),
                issue: ISSUE,
                version: 99
            }
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("not driven"), "{error}");
    // It is not driven: it is no active run to go on, and it is named.
    assert_eq!(store.active_runs().unwrap(), []);
    assert_eq!(
        store.unknown_runs().unwrap(),
        [UnknownRun {
            run: RunId(1),
            issue: ISSUE,
            version: 99
        }]
    );
}

/// A run of an unknown version leaves the others of the store to be driven.
#[test]
fn a_row_of_an_unknown_state_version_leaves_the_other_runs_known() {
    let scratch = Scratch::new("version-others");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let other = RunRow {
        issue: IssueKey {
            repo: RepoId(77),
            number: 194,
        },
        ..claimed(2)
    };
    claim(&store, other.clone()).unwrap();
    drop(store);
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute("UPDATE runs SET state_version = 99 WHERE issue = 193", [])
            .unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.active_runs().unwrap(), [other]);
    assert_eq!(store.unknown_runs().unwrap().len(), 1);
}

#[test]
fn the_enforcement_mode_of_a_row_reads_back_and_a_row_without_one_reads_none() {
    let scratch = Scratch::new("mode");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().enforcement_mode, None);
    for mode in [Mode::FactoryEnforced, Mode::EnforcedUnverified] {
        let mut row = store.run(RunId(1)).unwrap().unwrap();
        row.enforcement_mode = Some(mode);
        store
            .commit(Transition::event(event(1, "mode")).with_run(RunWrite::Update(row)))
            .unwrap();
        assert_eq!(
            store.run(RunId(1)).unwrap().unwrap().enforcement_mode,
            Some(mode)
        );
    }
    drop(store);
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute("UPDATE runs SET enforcement_mode = 'enforced'", [])
            .unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    let error = store.run(RunId(1)).unwrap_err();
    assert!(
        matches!(&error, StoreError::Corrupt(what) if what.contains("`enforced`")),
        "{error:?}"
    );
}

/// The count of the size budget is on the row (ORCH-6, 11.3): 0 for a new
/// row, and what an update wrote.
#[test]
fn the_size_strikes_of_a_row_read_back() {
    let scratch = Scratch::new("strikes");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().size_strikes, 0);
    let mut row = store.run(RunId(1)).unwrap().unwrap();
    row.size_strikes = 2;
    store
        .commit(Transition::event(event(1, "strike")).with_run(RunWrite::Update(row)))
        .unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().size_strikes, 2);
}

/// A store of version 2, the last of M1a's builds and the first of M1b,
/// gains the column with every row at 0 (18.1).
#[test]
fn a_store_of_version_2_gains_the_size_strikes_at_0() {
    let scratch = Scratch::new("strikes-migrate");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    drop(store);
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute_batch(
            "DROP TABLE dashboards; DROP TABLE modes; DROP TABLE probes; DROP TABLE etags; DROP TABLE dispatch; DROP TABLE pauses; DROP TABLE outbox; ALTER TABLE events DROP COLUMN effect_seq; \
             ALTER TABLE runs DROP COLUMN engine; \
             UPDATE runs SET state_version = 1; \
             ALTER TABLE runs DROP COLUMN review_id; ALTER TABLE runs DROP COLUMN size_strikes; \
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().size_strikes, 0);
}

/// The id of the review that last started a round is on the row (ORCH-6):
/// none for a new row, and what an update wrote.
#[test]
fn the_review_of_a_row_reads_back() {
    let scratch = Scratch::new("review");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().review, None);
    let mut row = store.run(RunId(1)).unwrap().unwrap();
    row.review = Some(ReviewId(4_000_000_001));
    store
        .commit(Transition::event(event(1, "review")).with_run(RunWrite::Update(row)))
        .unwrap();
    assert_eq!(
        store.run(RunId(1)).unwrap().unwrap().review,
        Some(ReviewId(4_000_000_001))
    );
}

/// A store of version 3 gains the column with no review on any row.
#[test]
fn a_store_of_version_3_gains_the_review_as_none() {
    let scratch = Scratch::new("review-migrate");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    drop(store);
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute_batch(
            "DROP TABLE dashboards; DROP TABLE modes; DROP TABLE probes; DROP TABLE etags; DROP TABLE dispatch; DROP TABLE pauses; DROP TABLE outbox; ALTER TABLE events DROP COLUMN effect_seq; \
             ALTER TABLE runs DROP COLUMN engine; \
             UPDATE runs SET state_version = 1; \
             ALTER TABLE runs DROP COLUMN review_id; PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap().review, None);
}

/// A store that a build of M1b wrote, at version 4 with rows of state
/// version 1, opens, and each of its non-terminal runs goes on at its
/// recorded stage (18.1): the row reads back with what its columns held,
/// and the engine's run of it starts that stage over, as `sf run` did
/// through M1 (ORCH-8).
#[test]
fn a_store_of_m1b_opens_and_its_runs_go_on_at_their_recorded_stage() {
    let scratch = Scratch::new("m1b");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "start")).with_activity(ActivityWrite::Start(session(1, 0))),
        )
        .unwrap();
    let mut row = store.run(RunId(1)).unwrap().unwrap();
    row.stage = Stage::Verify;
    row.candidate = Some(Candidate {
        sha: Sha("c".repeat(40)),
        tree: Sha("d".repeat(40)),
    });
    row.status_comment = Some(31);
    row.review = Some(ReviewId(8));
    row.pushed_head = Some(Sha("e".repeat(40)));
    row.pull_request = Some(12);
    store
        .commit(Transition::event(event(1, "captured")).with_run(RunWrite::Update(row)))
        .unwrap();
    // A run of another issue that a hit stopped (SEC-13).
    let hit = RunRow {
        issue: IssueKey {
            repo: RepoId(77),
            number: 194,
        },
        hit: Some("src/lib.rs".to_owned()),
        ..claimed(2)
    };
    claim(&store, hit).unwrap();
    drop(store);
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute_batch(
            "DROP TABLE dashboards; DROP TABLE modes; DROP TABLE probes; DROP TABLE etags; DROP TABLE dispatch; DROP TABLE pauses; DROP TABLE outbox; ALTER TABLE events DROP COLUMN effect_seq; \
             ALTER TABLE runs DROP COLUMN engine; \
             UPDATE runs SET state_version = 1; \
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }

    let store = SqliteStore::open(scratch.path()).unwrap();
    let row = store.run(RunId(1)).unwrap().unwrap();
    assert_eq!(row.stage, Stage::Verify);
    assert_eq!(
        row.engine,
        EngineRun {
            candidate: Some(Sha("c".repeat(40))),
            head: Some(Sha("e".repeat(40))),
            pushed: [Sha("e".repeat(40))].into(),
            pull_request: true,
            status_comment: true,
            reviews: [ReviewId(8)].into(),
            next_seq: 1,
            ..EngineRun::default()
        }
    );
    let hit = store.run(RunId(2)).unwrap().unwrap();
    assert_eq!(
        hit.engine,
        EngineRun {
            hit: true,
            ..EngineRun::default()
        }
    );
    assert_eq!(store.active_runs().unwrap(), [row.clone(), hit]);
    // The outbox that the migration adds holds nothing of them (ORCH-7).
    assert_eq!(store.pending_writes(RunId(1)).unwrap(), []);

    // The run goes on at `verify`: the status comment shows the stage, and
    // the stage execution that follows takes the next number.
    let mut state = State::new(EngineConfig {
        caps: RoundCaps::default(),
        merge_strategy: MergeStrategy::Human,
        mode: EngineMode::Foreground,
    });
    state.runs.insert(row.id, row.engine_run());
    let (state, effects) = step(
        state,
        Event::Resume {
            run: row.id,
            observed: Vec::new(),
        },
    );
    let run = &state.runs[&row.id];
    assert_eq!(run.stage, Stage::Verify);
    assert_eq!(run.starting.map(|activity| activity.seq), Some(1));
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::Write {
                write: Write::UpdateStatusComment,
                ..
            }]
        ),
        "{effects:?}"
    );

    // Written again, the row is of the current version.
    let mut row = row;
    row.engine = EngineRun::of(run);
    store
        .commit(Transition::event(event(1, "resume")).with_run(RunWrite::Update(row.clone())))
        .unwrap();
    assert_eq!(store.run(RunId(1)).unwrap().unwrap(), row);
}

/// A row of the current version holds the engine's run: one without it is
/// no row that a release writes.
#[test]
fn a_row_of_the_current_version_without_the_engines_run_is_refused() {
    let scratch = Scratch::new("no-engine");
    drop({
        let store = SqliteStore::open(scratch.path()).unwrap();
        claim(&store, claimed(1)).unwrap();
        store
    });
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.execute("UPDATE runs SET engine = NULL", []).unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    let error = store.run(RunId(1)).unwrap_err();
    assert!(
        matches!(&error, StoreError::Corrupt(what) if what.contains("without the engine's run")),
        "{error:?}"
    );
}

#[test]
fn a_store_migrated_by_a_newer_release_is_refused() {
    let scratch = Scratch::new("newer");
    drop(SqliteStore::open(scratch.path()).unwrap());
    {
        let db = rusqlite::Connection::open(scratch.path().join(STORE_FILE)).unwrap();
        db.pragma_update(None, "user_version", 13).unwrap();
    }

    let error = SqliteStore::open(scratch.path()).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::NewerSchema {
                found: 13,
                known: 12
            }
        ),
        "{error:?}"
    );
}

#[test]
fn a_dropped_store_is_closed_before_its_lock_is_released() {
    let scratch = Scratch::new("close");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    assert!(scratch.path().join(format!("{STORE_FILE}-wal")).exists());

    drop(store);

    // The last connection to close checkpoints the WAL and removes it.
    assert!(!scratch.path().join(format!("{STORE_FILE}-wal")).exists());
}

#[test]
fn a_run_id_claimed_twice_is_not_taken_for_a_second_active_run() {
    let scratch = Scratch::new("same-id");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ..claimed(1)
    };
    store
        .commit(Transition::event(event(1, "cancel")).with_run(RunWrite::Update(cancelled)))
        .unwrap();

    let error = claim(&store, claimed(1)).unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error:?}");
}

#[test]
fn an_update_that_names_another_issue_finds_no_row() {
    let scratch = Scratch::new("other-issue");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let moved = RunRow {
        issue: IssueKey {
            repo: RepoId(77),
            number: 194,
        },
        ..claimed(1)
    };

    let error = store
        .commit(Transition::event(event(1, "move")).with_run(RunWrite::Update(moved)))
        .unwrap_err();
    assert!(
        matches!(error, StoreError::RunMissing(RunId(1))),
        "{error:?}"
    );
}

#[test]
fn the_activities_of_a_run_are_listed_in_the_order_of_their_seq_whatever_their_state() {
    let scratch = Scratch::new("activities");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    for (run, seq) in [(1, 5), (1, 2)] {
        store
            .commit(
                Transition::event(event(run, "activity_started"))
                    .with_activity(ActivityWrite::Start(session(run, seq))),
            )
            .unwrap();
    }
    store
        .commit(
            Transition::event(event(1, "activity_abandoned")).with_activity(
                ActivityWrite::Abandon {
                    id: session(1, 2).id,
                    at: Timestamp(6_000),
                },
            ),
        )
        .unwrap();

    let seqs: Vec<u64> = store
        .activities(RunId(1))
        .unwrap()
        .iter()
        .map(|row| row.id.seq)
        .collect();
    assert_eq!(seqs, [2, 5]);
    assert_eq!(store.activities(RunId(2)).unwrap(), []);
}

#[test]
fn a_row_committed_live_without_a_process_takes_its_first_process_once() {
    let scratch = Scratch::new("process");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let mut start = session(1, 3);
    let process = start.process.take().unwrap();
    let id = start.id;
    store
        .commit(
            Transition::event(event(1, "activity_started"))
                .with_activity(ActivityWrite::Start(start)),
        )
        .unwrap();
    assert_eq!(store.activity(id).unwrap().unwrap().process, None);

    store
        .commit(
            Transition::event(event(1, "activity_spawned"))
                .with_activity(ActivityWrite::Process { id, process }),
        )
        .unwrap();
    assert_eq!(store.activity(id).unwrap().unwrap().process, Some(process));

    let error = store
        .commit(
            Transition::event(event(1, "again"))
                .with_activity(ActivityWrite::Process { id, process }),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::ActivityNotLive(_)), "{error:?}");
}

/// The external write of effect `seq` of run `run`, as `step` returns it.
fn write(run: u128, seq: u64, write: Write) -> OutboxWrite {
    OutboxWrite {
        id: EffectId {
            run: RunId(run),
            seq,
        },
        write,
    }
}

fn pending_seqs(store: &SqliteStore, run: u128) -> Result<Vec<u64>, StoreError> {
    Ok(store
        .pending_writes(RunId(run))?
        .iter()
        .map(|pending| pending.id.seq)
        .collect())
}

/// A transition records its external writes with its event and its run row
/// (ORCH-3), and the pending writes of a run read back in the order in
/// which they were recorded, whatever their effect ids.
#[test]
fn the_writes_of_a_transition_are_pending_in_the_order_recorded() {
    let scratch = Scratch::new("outbox-order");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(Transition::event(event(1, "claimed")).with_writes(vec![
            write(
                1,
                4,
                Write::CreateBranch {
                    base_sha: Sha("1".repeat(40)),
                },
            ),
            write(1, 2, Write::CreateStatusComment),
        ]))
        .unwrap();
    store
        .commit(Transition::event(event(1, "next")).with_writes(vec![write(
            1,
            3,
            Write::UpdateStatusComment,
        )]))
        .unwrap();

    let pending = store.pending_writes(RunId(1)).unwrap();
    assert_eq!(
        pending,
        [
            PendingWrite {
                id: effect(1, 4),
                write: Write::CreateBranch {
                    base_sha: Sha("1".repeat(40)),
                },
                recorded_at: Timestamp(2_000),
                retry: Retry::default(),
            },
            PendingWrite {
                id: effect(1, 2),
                write: Write::CreateStatusComment,
                recorded_at: Timestamp(2_000),
                retry: Retry::default(),
            },
            PendingWrite {
                id: effect(1, 3),
                write: Write::UpdateStatusComment,
                recorded_at: Timestamp(2_000),
                retry: Retry::default(),
            },
        ]
    );
    drop(store);
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(pending_seqs(&store, 1).unwrap(), [4, 2, 3]);
    assert_eq!(pending_seqs(&store, 2).unwrap(), Vec::<u64>::new());
}

/// The event, the run row and the external writes of one transition are in
/// the store together or not at all (ORCH-3).
#[test]
fn the_writes_of_a_transition_are_committed_with_it_or_not_at_all() {
    let scratch = Scratch::new("outbox-atomic");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    let before = store.run(RunId(1)).unwrap();

    // The writes are recorded, and the activity that the transition also
    // carries fails: neither the row, the event nor any write is kept.
    let error = store
        .commit(
            Transition::event(event(1, "advance"))
                .with_run(RunWrite::Update(RunRow {
                    stage: Stage::Publish,
                    ..claimed(1)
                }))
                .with_writes(vec![write(1, 1, Write::UpsertPullRequest)])
                .with_activity(ActivityWrite::Abandon {
                    id: session(1, 9).id,
                    at: Timestamp(5_000),
                }),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::ActivityNotLive(_)), "{error:?}");

    // A write of another run is refused, with the write before it.
    let error = store
        .commit(Transition::event(event(1, "stray")).with_writes(vec![
            write(1, 2, Write::MarkReady),
            write(2, 3, Write::MarkReady),
        ]))
        .unwrap_err();
    assert!(matches!(error, StoreError::OtherRun(RunId(1))), "{error:?}");

    assert_eq!(store.run(RunId(1)).unwrap(), before);
    assert_eq!(pending_seqs(&store, 1).unwrap(), Vec::<u64>::new());
    drop(store);
    assert_eq!(event_count(scratch.path()).unwrap(), 1);
}

/// A completion is one transaction that marks the row done and appends the
/// result event with the effect id (ORCH-3): the write is pending no more,
/// and the rest of the run's writes keep their order.
#[test]
fn a_completion_marks_its_write_done_and_appends_the_result_event() {
    let scratch = Scratch::new("outbox-complete");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(Transition::event(event(1, "published")).with_writes(vec![
            write(1, 1, Write::UpsertPullRequest),
            write(1, 2, Write::UpdateStatusComment),
        ]))
        .unwrap();

    let effect = effect(1, 1);
    let opened = RunRow {
        pull_request: Some(12),
        ..store.run(RunId(1)).unwrap().unwrap()
    };
    let completion = store
        .complete(
            effect,
            Transition::event(event(1, "write_completed"))
                .with_run(RunWrite::Update(opened.clone())),
        )
        .unwrap();

    assert_eq!(completion, Completion::Completed);
    assert_eq!(pending_seqs(&store, 1).unwrap(), [2]);
    assert_eq!(store.run(RunId(1)).unwrap(), Some(opened));
    drop(store);
    assert_eq!(event_count(scratch.path()).unwrap(), 3);
}

/// A second completion of the same effect changes nothing and appends no
/// event (ORCH-3): delivery is at least once (INV-7).
#[test]
fn a_second_completion_of_an_effect_changes_nothing() {
    let scratch = Scratch::new("outbox-twice");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "published")).with_writes(vec![write(
                1,
                1,
                Write::UpsertPullRequest,
            )]),
        )
        .unwrap();
    let effect = effect(1, 1);
    store
        .complete(effect, Transition::event(event(1, "write_completed")))
        .unwrap();
    let before = store.run(RunId(1)).unwrap();

    let completion = store
        .complete(
            effect,
            Transition::event(event(1, "write_completed")).with_run(RunWrite::Update(RunRow {
                stage: Stage::Ci,
                ..claimed(1)
            })),
        )
        .unwrap();

    assert_eq!(completion, Completion::AlreadyDone);
    assert_eq!(store.run(RunId(1)).unwrap(), before);
    drop(store);
    // The claim, the transition that recorded the write and the first
    // completion.
    assert_eq!(event_count(scratch.path()).unwrap(), 3);
}

/// A completion of an effect that the outbox does not hold, or of another
/// run than its event, is refused, and its transition is not committed.
#[test]
fn a_completion_of_a_write_that_the_outbox_does_not_hold_is_refused() {
    let scratch = Scratch::new("outbox-missing");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "published")).with_writes(vec![write(
                1,
                1,
                Write::UpsertPullRequest,
            )]),
        )
        .unwrap();

    let missing = effect(1, 7);
    let error = store
        .complete(missing, Transition::event(event(1, "write_completed")))
        .unwrap_err();
    assert!(
        matches!(error, StoreError::WriteMissing(id) if id == missing),
        "{error:?}"
    );

    let mut other = claimed(2);
    other.issue.number = 194;
    claim(&store, other).unwrap();
    let error = store
        .complete(effect(1, 1), Transition::event(event(2, "write_completed")))
        .unwrap_err();
    assert!(matches!(error, StoreError::OtherRun(RunId(2))), "{error:?}");

    // A transition that fails leaves the write pending.
    let error = store
        .complete(
            effect(1, 1),
            Transition::event(event(1, "write_completed")).with_activity(ActivityWrite::Abandon {
                id: session(1, 9).id,
                at: Timestamp(5_000),
            }),
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::ActivityNotLive(_)), "{error:?}");
    assert_eq!(pending_seqs(&store, 1).unwrap(), [1]);
    drop(store);
    assert_eq!(event_count(scratch.path()).unwrap(), 3);
}

/// A pending write holds its retry state (18.1), the backoff of 8.6, and a
/// write that is done takes none.
#[test]
fn a_pending_write_holds_its_retry_state() {
    let scratch = Scratch::new("outbox-retry");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(Transition::event(event(1, "published")).with_writes(vec![
            write(1, 1, Write::UpsertPullRequest),
            write(1, 2, Write::MarkReady),
        ]))
        .unwrap();
    let first = effect(1, 1);
    let backoff = Retry {
        attempts: 3,
        not_before: Some(Timestamp(2_240)),
    };

    store.retry(first, backoff).unwrap();
    drop(store);
    let store = SqliteStore::open(scratch.path()).unwrap();
    let retries: Vec<Retry> = store
        .pending_writes(RunId(1))
        .unwrap()
        .iter()
        .map(|pending| pending.retry)
        .collect();
    assert_eq!(retries, [backoff, Retry::default()]);

    store
        .complete(first, Transition::event(event(1, "write_completed")))
        .unwrap();
    let error = store.retry(first, backoff).unwrap_err();
    assert!(
        matches!(error, StoreError::WriteMissing(id) if id == first),
        "{error:?}"
    );
    let missing = effect(1, 9);
    let error = store.retry(missing, backoff).unwrap_err();
    assert!(
        matches!(error, StoreError::WriteMissing(id) if id == missing),
        "{error:?}"
    );
}

/// The id of effect `seq` of run `run`.
const fn effect(run: u128, seq: u64) -> EffectId {
    EffectId {
        run: RunId(run),
        seq,
    }
}

/// The effect that each event of the store names, in the order appended,
/// read with SQLite itself: the store has no call that reads an event back
/// (ORCH-2).
fn event_effects(dir: &Path) -> rusqlite::Result<Vec<(String, Option<u64>)>> {
    let db = rusqlite::Connection::open(dir.join(STORE_FILE))?;
    let mut statement = db.prepare("SELECT kind, effect_seq FROM events ORDER BY seq")?;
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// The result event that a completion appends carries the effect id
/// (ORCH-3), and no other event carries one.
#[test]
fn the_result_event_of_a_completion_carries_its_effect_id() {
    let scratch = Scratch::new("outbox-event");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "published")).with_writes(vec![write(
                1,
                6,
                Write::UpsertPullRequest,
            )]),
        )
        .unwrap();
    store
        .complete(effect(1, 6), Transition::event(event(1, "write_completed")))
        .unwrap();
    drop(store);

    assert_eq!(
        event_effects(scratch.path()).unwrap(),
        [
            ("claim".to_owned(), None),
            ("published".to_owned(), None),
            ("write_completed".to_owned(), Some(6)),
        ]
    );
}

/// An effect id is recorded once: a transition that records it again is
/// refused, and nothing of it is committed.
#[test]
fn an_effect_recorded_twice_is_refused() {
    let scratch = Scratch::new("outbox-dup");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "published")).with_writes(vec![write(
                1,
                1,
                Write::UpsertPullRequest,
            )]),
        )
        .unwrap();

    let error = store
        .commit(Transition::event(event(1, "again")).with_writes(vec![
            write(1, 2, Write::MarkReady),
            write(1, 1, Write::MarkReady),
        ]))
        .unwrap_err();

    assert!(
        matches!(error, StoreError::WriteRecorded(id) if id == effect(1, 1)),
        "{error:?}"
    );
    assert_eq!(pending_seqs(&store, 1).unwrap(), [1]);
}

/// An effect id that a done write holds is taken again by a later write of
/// the run: a run's effect ids are unique among its pending writes, and an
/// advance that starts the stage over numbers its effects anew (ORCH-3,
/// ORCH-8). The write is pending again, with no retry state.
#[test]
fn the_id_of_a_done_write_is_taken_again_by_a_later_one() {
    let scratch = Scratch::new("outbox-again");
    let store = SqliteStore::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    store
        .commit(
            Transition::event(event(1, "published")).with_writes(vec![write(
                1,
                1,
                Write::UpsertPullRequest,
            )]),
        )
        .unwrap();
    store
        .retry(
            effect(1, 1),
            Retry {
                attempts: 2,
                not_before: Some(Timestamp(2_100)),
            },
        )
        .unwrap();
    store
        .complete(effect(1, 1), Transition::event(event(1, "write_completed")))
        .unwrap();

    store
        .commit(
            Transition::event(NewEvent {
                at: Timestamp(4_000),
                ..event(1, "resumed")
            })
            .with_writes(vec![write(1, 1, Write::MarkReady)]),
        )
        .unwrap();

    assert_eq!(
        store.pending_writes(RunId(1)).unwrap(),
        [PendingWrite {
            id: effect(1, 1),
            write: Write::MarkReady,
            recorded_at: Timestamp(4_000),
            retry: Retry::default(),
        }]
    );
}

/// CLI-2: the reader of the control API reads what the writer committed,
/// while the writer holds the store lock, and its answers are those of the
/// store: the non-terminal runs in the order of their claims, a run of any
/// status by its id, and none for an id that has no row.
#[test]
fn a_reader_reads_the_runs_beside_the_writer_that_holds_the_lock() {
    let scratch = Scratch::new("reader-runs");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let reader = Reader::open(scratch.path()).unwrap();
    assert_eq!(reader.active_runs().unwrap(), []);

    claim(&store, claimed(1)).unwrap();
    let other = RunRow {
        issue: IssueKey {
            repo: RepoId(78),
            number: 4,
        },
        claimed_at: Timestamp(500),
        ..claimed(2)
    };
    claim(&store, other.clone()).unwrap();
    let cancelled = RunRow {
        status: RunStatus::Cancelled,
        ..claimed(1)
    };
    store
        .commit(Transition::event(event(1, "cancel")).with_run(RunWrite::Update(cancelled.clone())))
        .unwrap();
    claim(&store, claimed(3)).unwrap();

    let active: Vec<_> = reader
        .active_runs()
        .unwrap()
        .into_iter()
        .map(|run| run.unwrap().id)
        .collect();
    assert_eq!(active, [RunId(2), RunId(3)]);
    assert_eq!(reader.run(RunId(1)).unwrap(), Some(Ok(cancelled)));
    assert_eq!(reader.run(RunId(9)).unwrap(), None);
}

/// CLI-2: the events of a run are read in their order from a place on, at
/// most as many as asked, and none of another run.
#[test]
fn a_reader_reads_the_events_of_a_run_from_a_place_on() {
    let scratch = Scratch::new("reader-events");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let reader = Reader::open(scratch.path()).unwrap();
    claim(&store, claimed(1)).unwrap();
    claim(
        &store,
        RunRow {
            issue: IssueKey {
                repo: RepoId(78),
                number: 4,
            },
            ..claimed(2)
        },
    )
    .unwrap();
    for kind in ["first", "second", "third"] {
        store.commit(Transition::event(event(1, kind))).unwrap();
    }

    let all = reader.events(RunId(1), 0, 100).unwrap();
    let kinds: Vec<_> = all.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["claim", "first", "second", "third"]);
    assert_eq!(all[1].at, Timestamp(2_000));
    assert_eq!(all[1].detail, "{}");
    let after: Vec<_> = reader
        .events(RunId(1), all[1].seq, 1)
        .unwrap()
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert_eq!(after, ["second"]);
    let others = reader.events(RunId(2), 0, 100).unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(reader.events(RunId(1), all[3].seq, 100).unwrap(), []);
}

/// DEP-1: the enforcement mode of each repository is that of its latest
/// claim that detected one, terminal or not; a repository whose runs hold
/// none has none.
#[test]
fn a_reader_gives_each_repository_the_mode_of_its_latest_claim() {
    let scratch = Scratch::new("reader-modes");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let reader = Reader::open(scratch.path()).unwrap();
    let in_repo = |id: u128, repo: u64, at: u64, mode: Option<Mode>| RunRow {
        issue: IssueKey {
            repo: RepoId(repo),
            number: u64::try_from(id).unwrap(),
        },
        claimed_at: Timestamp(at),
        enforcement_mode: mode,
        ..claimed(id)
    };
    claim(&store, in_repo(1, 10, 100, Some(Mode::FactoryEnforced))).unwrap();
    claim(&store, in_repo(2, 10, 200, Some(Mode::EnforcedUnverified))).unwrap();
    claim(&store, in_repo(3, 10, 300, None)).unwrap();
    claim(&store, in_repo(4, 20, 50, Some(Mode::FactoryEnforced))).unwrap();
    claim(&store, in_repo(5, 30, 50, None)).unwrap();
    let done = RunRow {
        status: RunStatus::Done,
        ..in_repo(2, 10, 200, Some(Mode::EnforcedUnverified))
    };
    store
        .commit(Transition::event(event(2, "done")).with_run(RunWrite::Update(done)))
        .unwrap();

    assert_eq!(
        reader.modes().unwrap(),
        [
            (RepoId(10), Mode::EnforcedUnverified),
            (RepoId(20), Mode::FactoryEnforced)
        ]
    );
}

/// CLI-2: the reader creates no store where there is none.
#[test]
fn a_reader_creates_no_store() {
    let scratch = Scratch::new("reader-none");
    assert!(Reader::open(scratch.path()).is_err());
    assert!(!scratch.path().join(STORE_FILE).exists());
}

/// 8.4, GH-5b: a row that `sf rebuild` inserts keeps the spend that it was
/// given, the marker's as a lower bound, and a later `spend` row adds to
/// it; the daily sums of the `spend` rows leave it out. A store holds runs
/// once a row is in it.
#[test]
fn a_rebuilt_row_keeps_its_spend_and_later_spend_adds_to_it() {
    let scratch = Scratch::new("rebuilt-spend");
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert!(!store.holds_runs().unwrap());
    let rebuilt = RunRow {
        spend: usage(0, 0, 3_410_000),
        ..claimed(1)
    };

    // 8.4: the rows go in together, or none does.
    let twice = |row: &RunRow| {
        vec![
            Transition::event(event(1, "rebuild")).with_run(RunWrite::Rebuild(row.clone())),
            Transition::event(event(1, "rebuild")).with_run(RunWrite::Rebuild(row.clone())),
        ]
    };
    assert!(store.commit_all(twice(&rebuilt)).is_err());
    assert!(!store.holds_runs().unwrap());
    store
        .commit_all(vec![
            Transition::event(event(1, "rebuild")).with_run(RunWrite::Rebuild(rebuilt)),
        ])
        .unwrap();

    assert!(store.holds_runs().unwrap());
    assert_eq!(
        store.run(RunId(1)).unwrap().unwrap().spend.micro_usd,
        3_410_000
    );
    let activity = session(1, 0);
    let id = activity.id;
    store
        .commit(
            Transition::event(event(1, "activity_started"))
                .with_activity(ActivityWrite::Start(activity)),
        )
        .unwrap();
    store
        .commit(
            Transition::event(event(1, "usage_batch")).with_spend(vec![SpendRecord {
                activity: id,
                at: Timestamp(4_000),
                model: "claude-opus-5-5".to_owned(),
                kind: SpendKind::Call,
                usage: usage(10, 1, 90_000),
            }]),
        )
        .unwrap();
    assert_eq!(store.issue_spend(ISSUE).unwrap().micro_usd, 3_500_000);
    assert_eq!(
        store
            .spend_by_repository(Timestamp(0), Timestamp(10_000))
            .unwrap(),
        [(ISSUE.repo, 90_000)]
    );
}

fn etag_row(etag: &str, body: &str) -> EtagRow {
    EtagRow {
        etag: format!("\"{etag}\""),
        link: Some("<https://api.github.com/x?page=2>; rel=\"next\"".to_owned()),
        body: body.as_bytes().to_vec(),
    }
}

/// GH-14, 18.1: the gateway's cache keeps the last answer of a read, by its
/// path, across a restart; a newer answer replaces it, and a removed row is
/// gone. A row without a `Link` is kept as such.
#[test]
fn the_cache_of_the_gateway_outlives_the_process() {
    let scratch = Scratch::new("etags");
    let at = Timestamp(1_000_000);
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        let etags = store.etags();
        assert_eq!(etags.get("/a").unwrap(), None);
        etags.put("/a", &etag_row("1", "[1]"), at).unwrap();
        etags.put("/a", &etag_row("2", "[2]"), at).unwrap();
        let unlinked = EtagRow {
            link: None,
            ..etag_row("3", "{}")
        };
        etags.put("/b", &unlinked, at).unwrap();
        etags.put("/c", &etag_row("4", "[]"), at).unwrap();
        etags.remove("/c").unwrap();
        etags.remove("/none").unwrap();
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    let etags = store.etags();
    assert_eq!(etags.get("/a").unwrap(), Some(etag_row("2", "[2]")));
    assert_eq!(etags.get("/b").unwrap().unwrap().link, None);
    assert_eq!(etags.get("/c").unwrap(), None);
}

/// 18.2: a row stored more than [`ETAG_RETENTION`] before a later row is
/// stored is removed then, and one within it is kept.
#[test]
fn a_row_of_the_cache_is_removed_an_hour_after_it_was_stored() {
    let scratch = Scratch::new("etags-retention");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let etags = store.etags();
    let hour = u64::try_from(ETAG_RETENTION.as_millis()).unwrap();
    etags
        .put("/old", &etag_row("1", "[]"), Timestamp(0))
        .unwrap();
    etags
        .put("/kept", &etag_row("2", "[]"), Timestamp(1))
        .unwrap();
    assert!(etags.get("/old").unwrap().is_some());
    etags
        .put("/new", &etag_row("3", "[]"), Timestamp(hour + 1))
        .unwrap();
    assert_eq!(etags.get("/old").unwrap(), None);
    assert!(etags.get("/kept").unwrap().is_some());
    assert!(etags.get("/new").unwrap().is_some());
    assert_eq!(ETAG_RETENTION.as_secs(), 3_600);
}

/// The handle of the cache does not keep the store open: once the store is
/// dropped, its lock is free and the handle fails as a store whose writer
/// is gone.
#[test]
fn the_handle_of_the_cache_does_not_hold_the_store() {
    let scratch = Scratch::new("etags-handle");
    let store = SqliteStore::open(scratch.path()).unwrap();
    let etags = store.etags();
    drop(store);
    let again = SqliteStore::open(scratch.path()).unwrap();
    assert!(matches!(etags.get("/a"), Err(StoreError::WriterGone)));
    assert!(matches!(
        etags.put("/a", &etag_row("1", "[]"), Timestamp(0)),
        Err(StoreError::WriterGone)
    ));
    assert!(matches!(etags.remove("/a"), Err(StoreError::WriterGone)));
    drop(again);
}

/// 15.5, 8.5, 18.1: the dashboard issue of each repository with the last
/// write of its body, which a later write replaces and which is found again
/// after a restart. A pending write without an issue is a create that may
/// have reached GitHub; a done one names its issue, or the store refuses it.
#[test]
fn the_dashboard_of_each_repository_is_kept_with_its_last_write() {
    let scratch = Scratch::new("dashboards");
    let (repo, other) = (RepoId(77), RepoId(78));
    let creating = DashboardRow {
        issue: None,
        body: "<!-- factory:dashboard v1 -->\nfirst".to_owned(),
        pending: true,
        recorded_at: Timestamp(1_000),
    };
    let written = DashboardRow {
        issue: Some(9),
        body: "<!-- factory:dashboard v1 -->\nsecond".to_owned(),
        pending: false,
        recorded_at: Timestamp(2_000),
    };
    {
        let store = SqliteStore::open(scratch.path()).unwrap();
        assert_eq!(store.dashboard(repo).unwrap(), None);
        store.record_dashboard(repo, &creating).unwrap();
        assert_eq!(store.dashboard(repo).unwrap(), Some(creating.clone()));
        assert_eq!(store.dashboard(other).unwrap(), None);
        store.record_dashboard(repo, &written).unwrap();
        store.record_dashboard(other, &creating).unwrap();
        let done_without_issue = DashboardRow {
            issue: None,
            pending: false,
            ..creating.clone()
        };
        assert!(matches!(
            store.record_dashboard(other, &done_without_issue),
            Err(StoreError::Sqlite(_))
        ));
    }
    let store = SqliteStore::open(scratch.path()).unwrap();
    assert_eq!(store.dashboard(repo).unwrap(), Some(written));
    assert_eq!(store.dashboard(other).unwrap(), Some(creating));
}
