//! The SQLite store of 18.1: one connection, owned by one writer thread,
//! which every call reaches through a channel.

use std::path::Path;
use std::sync::{Arc, Weak, mpsc};
use std::thread::JoinHandle;

use factory_core::enforcement::Mode;
use factory_core::enforcement::Record;
use factory_core::engine::{
    ActivityId, EffectId, IssueKey, RepoId, ReviewId, Rounds, RunId, Sha, Timestamp,
};
use factory_core::probe::Probe;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Row, ToSql, Transaction, TransactionBehavior,
    named_params,
};

use crate::codec;
use crate::lock::DataDirLock;
use crate::schema;
use crate::{
    ActivityEnd, ActivityRow, ActivityState, ActivityWrite, Candidate, Completion, DashboardRow,
    DispatchStop, ETAG_RETENTION, EngineRun, EtagRow, NewActivity, NewEvent, OutboxWrite,
    PendingWrite, PlanPause, ProcessRecord, Retry, RunRow, RunWrite, STATE_VERSION, SpendRecord,
    Stopped, Store, StoreError, StoredSnapshot, Transition, UnknownRun, Usage,
};

/// The columns of a `runs` row as it is read, with `next_seq`: the
/// sequence number one above the last stage execution that the store
/// records of the run, which a row of version 1 is converted with (18.1).
const SELECT_RUNS: &str = "SELECT runs.*, (SELECT coalesce(max(seq) + 1, 0) FROM activities \
     WHERE activities.run_id = runs.run_id) AS next_seq FROM runs";

/// The name of the database file in the data directory.
pub const STORE_FILE: &str = "store.db";

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// The store of a data directory, which holds its lock while it is open.
#[derive(Debug)]
pub struct SqliteStore {
    /// The one strong reference: an [`Etags`] holds a weak one, so that
    /// dropping the store closes the channel and ends the writer.
    jobs: Option<Arc<mpsc::Sender<Job>>>,
    writer: Option<JoinHandle<()>>,
    // Dropped after the writer has closed the database.
    _lock: DataDirLock,
}

impl SqliteStore {
    /// Takes the store lock of the data directory, opens its store, migrates
    /// it and starts the writer thread.
    ///
    /// # Errors
    ///
    /// [`StoreError::Locked`] where another process holds the lock, and the
    /// errors of SQLite and of the migration.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let lock = DataDirLock::acquire(dir)?;
        let mut db = Connection::open(dir.join(STORE_FILE))?;
        schema::prepare(&mut db)?;
        let (jobs, inbox) = mpsc::channel::<Job>();
        let writer = std::thread::Builder::new()
            .name("store-writer".to_owned())
            .spawn(move || {
                for job in inbox {
                    job(&mut db);
                }
            })
            .map_err(|source| StoreError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        Ok(Self {
            jobs: Some(Arc::new(jobs)),
            writer: Some(writer),
            _lock: lock,
        })
    }

    /// Whether the store holds a run, terminal or not: `sf rebuild` writes
    /// only into a store that holds none (8.4).
    ///
    /// # Errors
    ///
    /// What failed in SQLite.
    pub fn holds_runs(&self) -> Result<bool, StoreError> {
        self.call(
            |db| Ok(db.query_row("SELECT EXISTS (SELECT 1 FROM runs)", [], |row| row.get(0))?),
        )
    }

    /// Commits every transition of `transitions` in one transaction, so that
    /// either all of them are in the store or none is: the rows of
    /// `sf rebuild` (8.4).
    ///
    /// # Errors
    ///
    /// As [`Store::commit`] for any of them.
    pub fn commit_all(&self, transitions: Vec<Transition>) -> Result<(), StoreError> {
        self.call(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for transition in &transitions {
                commit(&tx, transition, None)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// The table `etags`, the gateway's cache (GH-14), through a handle
    /// that does not keep the store open: once the store is dropped, every
    /// call of the handle fails with [`StoreError::WriterGone`].
    #[must_use]
    pub fn etags(&self) -> Etags {
        Etags {
            jobs: self.jobs.as_ref().map_or_else(Weak::new, Arc::downgrade),
        }
    }

    /// Runs `work` on the writer thread and waits for its answer.
    fn call<T, F>(&self, work: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    {
        call(self.jobs.as_ref().ok_or(StoreError::WriterGone)?, work)
    }
}

/// Runs `work` on the writer thread of `jobs` and waits for its answer.
fn call<T, F>(jobs: &mpsc::Sender<Job>, work: F) -> Result<T, StoreError>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
{
    let (answer, reply) = mpsc::sync_channel(1);
    jobs.send(Box::new(move |db| {
        let _ = answer.send(work(db));
    }))
    .map_err(|_| StoreError::WriterGone)?;
    reply.recv().map_err(|_| StoreError::WriterGone)?
}

/// The table `etags` of a store: the gateway's conditional-request cache
/// (GH-14, 18.1), by the path and query of a read. A row is removed
/// [`ETAG_RETENTION`] after it was stored, by the next row stored (18.2).
#[derive(Debug, Clone)]
pub struct Etags {
    jobs: Weak<mpsc::Sender<Job>>,
}

impl Etags {
    /// The row of `key`, where there is one.
    ///
    /// # Errors
    ///
    /// [`StoreError::WriterGone`] once the store is closed, and what failed
    /// in SQLite.
    pub fn get(&self, key: &str) -> Result<Option<EtagRow>, StoreError> {
        let key = key.to_owned();
        self.call(move |db| {
            Ok(db
                .query_row(
                    "SELECT etag, link, body FROM etags WHERE key = ?1",
                    [key],
                    |row| {
                        Ok(EtagRow {
                            etag: row.get(0)?,
                            link: row.get(1)?,
                            body: row.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// Stores `row` as the row of `key` at `now`, in the place of the one
    /// before it, and removes every row stored more than [`ETAG_RETENTION`]
    /// before `now` (18.2).
    ///
    /// # Errors
    ///
    /// As [`Etags::get`].
    pub fn put(&self, key: &str, row: &EtagRow, now: Timestamp) -> Result<(), StoreError> {
        let key = key.to_owned();
        let row = row.clone();
        let retention = u64::try_from(ETAG_RETENTION.as_millis()).unwrap_or(u64::MAX);
        self.call(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "DELETE FROM etags WHERE stored_at < ?1",
                [now.0.saturating_sub(retention)],
            )?;
            tx.execute(
                "INSERT INTO etags (key, etag, link, body, stored_at) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (key) DO UPDATE SET etag = excluded.etag, link = excluded.link, \
                 body = excluded.body, stored_at = excluded.stored_at",
                (key, row.etag, row.link, row.body, now.0),
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Removes the row of `key`, where there is one.
    ///
    /// # Errors
    ///
    /// As [`Etags::get`].
    pub fn remove(&self, key: &str) -> Result<(), StoreError> {
        let key = key.to_owned();
        self.call(move |db| {
            db.execute("DELETE FROM etags WHERE key = ?1", [key])?;
            Ok(())
        })
    }

    fn call<T, F>(&self, work: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    {
        let jobs = self.jobs.upgrade().ok_or(StoreError::WriterGone)?;
        call(&jobs, work)
    }
}

impl SqliteStore {
    /// Every non-terminal run, in the order of their claims: the row of each
    /// that is of a version this release knows, and the run, its issue and
    /// its version of each that is not (18.1).
    fn stored_active_runs(&self) -> Result<Vec<Result<RunRow, UnknownRun>>, StoreError> {
        self.call(|db| active_runs(db))
    }
}

/// Every non-terminal run of the store of `db`, in the order of their
/// claims: the row of each that is of a version this release knows, and the
/// run, its issue and its version of each that is not (18.1).
pub(crate) fn active_runs(db: &Connection) -> Result<Vec<Result<RunRow, UnknownRun>>, StoreError> {
    let mut statement = db.prepare(&format!(
        "{SELECT_RUNS} WHERE status = 'active' ORDER BY claimed_at, run_id"
    ))?;
    let rows = statement.query_map([], read_run)?;
    rows.map(|row| known(row?)).collect()
}

/// The run of `db` whose id is `id`, as [`active_runs`] gives a run, or
/// `None` where the store has no row of it.
pub(crate) fn any_run(
    db: &Connection,
    id: RunId,
) -> Result<Option<Result<RunRow, UnknownRun>>, StoreError> {
    db.query_row(
        &format!("{SELECT_RUNS} WHERE run_id = ?1"),
        [codec::run_id(id)],
        read_run,
    )
    .optional()?
    .map(known)
    .transpose()
}

/// A row as [`read_run`] read it: a row of a version that the release does
/// not know is that run, its issue and its version (18.1).
fn known(row: Result<RunRow, StoreError>) -> Result<Result<RunRow, UnknownRun>, StoreError> {
    match row {
        Ok(row) => Ok(Ok(row)),
        Err(StoreError::UnknownStateVersion {
            run,
            issue,
            version,
        }) => Ok(Err(UnknownRun {
            run,
            issue,
            version,
        })),
        Err(error) => Err(error),
    }
}

impl Drop for SqliteStore {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl Store for SqliteStore {
    fn commit(&self, transition: Transition) -> Result<(), StoreError> {
        self.call(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            commit(&tx, &transition, None)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn complete(&self, effect: EffectId, transition: Transition) -> Result<Completion, StoreError> {
        self.call(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let completion = complete(&tx, effect, &transition)?;
            if completion == Completion::Completed {
                tx.commit()?;
            }
            Ok(completion)
        })
    }

    fn retry(&self, effect: EffectId, retry: Retry) -> Result<(), StoreError> {
        self.call(move |db| {
            let (run, seq) = codec::effect(effect);
            let kept = db.execute(
                "UPDATE outbox SET attempts = ?3, not_before = ?4
                 WHERE run_id = ?1 AND seq = ?2 AND state = 'pending'",
                (run, seq, retry.attempts, retry.not_before.map(|at| at.0)),
            )?;
            if kept == 0 {
                return Err(StoreError::WriteMissing(effect));
            }
            Ok(())
        })
    }

    fn pending_writes(&self, run: RunId) -> Result<Vec<PendingWrite>, StoreError> {
        self.call(move |db| {
            let mut statement = db.prepare(
                "SELECT * FROM outbox WHERE run_id = ?1 AND state = 'pending' ORDER BY id",
            )?;
            let rows = statement.query_map([codec::run_id(run)], read_pending)?;
            rows.map(|row| row?).collect()
        })
    }

    fn run(&self, id: RunId) -> Result<Option<RunRow>, StoreError> {
        self.call(move |db| {
            db.query_row(
                &format!("{SELECT_RUNS} WHERE run_id = ?1"),
                [codec::run_id(id)],
                read_run,
            )
            .optional()?
            .transpose()
        })
    }

    fn active_run(&self, issue: IssueKey) -> Result<Option<RunRow>, StoreError> {
        self.call(move |db| {
            db.query_row(
                &format!("{SELECT_RUNS} WHERE repo_id = ?1 AND issue = ?2 AND status = 'active'"),
                (issue.repo.0, issue.number),
                read_run,
            )
            .optional()?
            .transpose()
        })
    }

    fn active_runs(&self) -> Result<Vec<RunRow>, StoreError> {
        Ok(self
            .stored_active_runs()?
            .into_iter()
            .filter_map(Result::ok)
            .collect())
    }

    fn unknown_runs(&self) -> Result<Vec<UnknownRun>, StoreError> {
        Ok(self
            .stored_active_runs()?
            .into_iter()
            .filter_map(Result::err)
            .collect())
    }

    fn issue_runs(&self, issue: IssueKey) -> Result<Vec<RunRow>, StoreError> {
        self.call(move |db| {
            let mut statement = db.prepare(&format!(
                "{SELECT_RUNS} WHERE repo_id = ?1 AND issue = ?2 ORDER BY claimed_at, run_id"
            ))?;
            let rows = statement.query_map((issue.repo.0, issue.number), read_run)?;
            rows.map(|row| row?).collect()
        })
    }

    fn activity(&self, id: ActivityId) -> Result<Option<ActivityRow>, StoreError> {
        self.call(move |db| {
            db.query_row(
                "SELECT * FROM activities WHERE run_id = ?1 AND seq = ?2",
                (codec::run_id(id.run), id.seq),
                read_activity,
            )
            .optional()?
            .transpose()
        })
    }

    fn live_activities(&self) -> Result<Vec<ActivityRow>, StoreError> {
        self.call(|db| {
            let mut statement =
                db.prepare("SELECT * FROM activities WHERE state = 'live' ORDER BY run_id, seq")?;
            let rows = statement.query_map([], read_activity)?;
            rows.map(|row| row?).collect()
        })
    }

    fn activities(&self, run: RunId) -> Result<Vec<ActivityRow>, StoreError> {
        self.call(move |db| {
            let mut statement =
                db.prepare("SELECT * FROM activities WHERE run_id = ?1 ORDER BY seq")?;
            let rows = statement.query_map([codec::run_id(run)], read_activity)?;
            rows.map(|row| row?).collect()
        })
    }

    fn spend(&self, run: RunId) -> Result<Vec<SpendRecord>, StoreError> {
        self.call(move |db| {
            let mut statement = db.prepare("SELECT * FROM spend WHERE run_id = ?1 ORDER BY id")?;
            let rows = statement.query_map([codec::run_id(run)], read_spend)?;
            rows.map(|row| row?).collect()
        })
    }

    fn issue_spend(&self, issue: IssueKey) -> Result<Usage, StoreError> {
        self.call(move |db| {
            Ok(db.query_row(
                "SELECT
                    coalesce(sum(spend_input_tokens), 0),
                    coalesce(sum(spend_output_tokens), 0),
                    coalesce(sum(spend_cache_read_tokens), 0),
                    coalesce(sum(spend_cache_write_tokens), 0),
                    coalesce(sum(spend_micro_usd), 0)
                FROM runs WHERE repo_id = ?1 AND issue = ?2",
                (issue.repo.0, issue.number),
                |row| {
                    Ok(Usage {
                        input_tokens: row.get(0)?,
                        output_tokens: row.get(1)?,
                        cache_read_tokens: row.get(2)?,
                        cache_write_tokens: row.get(3)?,
                        micro_usd: row.get(4)?,
                    })
                },
            )?)
        })
    }

    fn spend_by_repository(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> Result<Vec<(RepoId, u64)>, StoreError> {
        self.call(move |db| spend_sums(db, from, to))
    }

    fn record_pause(&self, pause: &PlanPause) -> Result<(), StoreError> {
        let pause = pause.clone();
        self.call(move |db| {
            db.execute(
                "INSERT INTO pauses (run_id, activity_seq, repo_id, at, until, info) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    codec::run_id(pause.activity.run),
                    pause.activity.seq,
                    pause.repo.map(|repo| repo.0),
                    pause.at.0,
                    pause.until.0,
                    pause.info,
                ),
            )?;
            Ok(())
        })
    }

    fn pause_until(&self) -> Result<Option<Timestamp>, StoreError> {
        self.call(|db| {
            let until: Option<u64> =
                db.query_row("SELECT max(until) FROM pauses", [], |row| row.get(0))?;
            Ok(until.map(Timestamp))
        })
    }

    fn pauses(&self) -> Result<Vec<PlanPause>, StoreError> {
        self.call(|db| {
            let mut statement = db.prepare(
                "SELECT run_id, activity_seq, repo_id, at, until, info FROM pauses ORDER BY id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get(1)?,
                    row.get::<_, Option<u64>>(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?;
            rows.map(|row| {
                let (run, seq, repo, at, until, info) = row?;
                Ok(PlanPause {
                    activity: ActivityId {
                        run: codec::read_run_id(&run)?,
                        seq,
                    },
                    repo: repo.map(RepoId),
                    at: Timestamp(at),
                    until: Timestamp(until),
                    info,
                })
            })
            .collect()
        })
    }

    fn record_dispatch(&self, stop: Option<DispatchStop>) -> Result<(), StoreError> {
        self.call(move |db| {
            match stop {
                None => db.execute("DELETE FROM dispatch", [])?,
                Some(stop) => db.execute(
                    "INSERT INTO dispatch (id, state, since) VALUES (1, ?1, ?2) \
                     ON CONFLICT (id) DO UPDATE SET state = excluded.state, \
                     since = excluded.since",
                    (stop.stopped.key(), stop.since.0),
                )?,
            };
            Ok(())
        })
    }

    fn dispatch(&self) -> Result<Option<DispatchStop>, StoreError> {
        self.call(|db| {
            let row: Option<(String, u64)> = db
                .query_row("SELECT state, since FROM dispatch", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            row.map(|(state, since)| {
                let stopped = Stopped::from_key(&state).ok_or_else(|| {
                    StoreError::Corrupt(format!("the dispatch is stopped as `{state}`"))
                })?;
                Ok(DispatchStop {
                    stopped,
                    since: Timestamp(since),
                })
            })
            .transpose()
        })
    }

    fn record_probe(&self, repo: RepoId, probe: &Probe) -> Result<(), StoreError> {
        let (at, missing, features) = (
            probe.at.0,
            codec::missing_labels(&probe.missing),
            codec::features(&probe.found),
        );
        self.call(move |db| {
            db.execute(
                "INSERT INTO probes (repo_id, probed_at, missing_labels, features) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (repo_id) DO UPDATE SET \
                 probed_at = excluded.probed_at, missing_labels = excluded.missing_labels, \
                 features = excluded.features",
                (repo.0, at, missing, features),
            )?;
            Ok(())
        })
    }

    fn probe(&self, repo: RepoId) -> Result<Option<Probe>, StoreError> {
        self.call(move |db| {
            let row: Option<(u64, String, String)> = db
                .query_row(
                    "SELECT probed_at, missing_labels, features FROM probes WHERE repo_id = ?1",
                    [repo.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            row.map(|(at, missing, features)| {
                Ok(Probe {
                    at: Timestamp(at),
                    missing: codec::read_missing_labels(&missing)?,
                    found: codec::read_features(&features)?,
                })
            })
            .transpose()
        })
    }

    fn record_mode(&self, repo: RepoId, record: &Record) -> Result<(), StoreError> {
        let (mode, at, rulesets) = (
            record.mode.key(),
            record.at.0,
            codec::rulesets(&record.rulesets),
        );
        self.call(move |db| {
            db.execute(
                "INSERT INTO modes (repo_id, mode, detected_at, rulesets) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (repo_id) DO UPDATE SET \
                 mode = excluded.mode, detected_at = excluded.detected_at, \
                 rulesets = excluded.rulesets",
                (repo.0, mode, at, rulesets),
            )?;
            Ok(())
        })
    }

    fn mode(&self, repo: RepoId) -> Result<Option<Record>, StoreError> {
        self.call(move |db| {
            let row: Option<(String, u64, String)> = db
                .query_row(
                    "SELECT mode, detected_at, rulesets FROM modes WHERE repo_id = ?1",
                    [repo.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            row.map(|(mode, at, rulesets)| {
                Ok(Record {
                    mode: Mode::from_key(&mode).ok_or_else(|| {
                        StoreError::Corrupt(format!("the mode `{mode}` of a repository"))
                    })?,
                    at: Timestamp(at),
                    rulesets: codec::read_rulesets(&rulesets)?,
                })
            })
            .transpose()
        })
    }
    fn record_dashboard(&self, repo: RepoId, row: &DashboardRow) -> Result<(), StoreError> {
        let row = row.clone();
        self.call(move |db| {
            db.execute(
                "INSERT INTO dashboards (repo_id, issue, body, state, recorded_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (repo_id) DO UPDATE SET \
                 issue = excluded.issue, body = excluded.body, state = excluded.state, \
                 recorded_at = excluded.recorded_at",
                (
                    repo.0,
                    row.issue,
                    row.body,
                    if row.pending { "pending" } else { "done" },
                    row.recorded_at.0,
                ),
            )?;
            Ok(())
        })
    }

    fn dashboard(&self, repo: RepoId) -> Result<Option<DashboardRow>, StoreError> {
        self.call(move |db| {
            let row: Option<(Option<u64>, String, String, u64)> = db
                .query_row(
                    "SELECT issue, body, state, recorded_at FROM dashboards WHERE repo_id = ?1",
                    [repo.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            row.map(|(issue, body, state, at)| {
                let pending = match state.as_str() {
                    "pending" => true,
                    "done" => false,
                    other => {
                        return Err(StoreError::Corrupt(format!(
                            "the state `{other}` of a dashboard"
                        )));
                    }
                };
                Ok(DashboardRow {
                    issue,
                    body,
                    pending,
                    recorded_at: Timestamp(at),
                })
            })
            .transpose()
        })
    }
}

/// The sums of [`Store::spend_by_repository`], from the statement's rows.
fn spend_sums(
    db: &Connection,
    from: Timestamp,
    to: Timestamp,
) -> Result<Vec<(RepoId, u64)>, StoreError> {
    let mut statement = db.prepare(
        "SELECT repo_id, sum(micro_usd) FROM spend WHERE at >= ?1 AND at < ?2 GROUP BY repo_id",
    )?;
    let rows = statement.query_map((from.0, to.0), |row| Ok((RepoId(row.get(0)?), row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Writes a transition in the open transaction: the run row first, so that
/// the event and the other records find it. The event carries `effect`, the
/// sequence number of the effect that it completes, where it is a result
/// event (ORCH-3).
fn commit(
    tx: &Transaction<'_>,
    transition: &Transition,
    effect: Option<u64>,
) -> Result<(), StoreError> {
    let run = transition.event.run;
    match &transition.run {
        Some(RunWrite::Insert(row)) => insert_run(tx, run, row)?,
        Some(RunWrite::Rebuild(row)) => {
            insert_run(tx, run, row)?;
            rebuilt_spend(tx, run, row)?;
        }
        Some(RunWrite::Update(row)) => update_run(tx, run, row)?,
        None => {}
    }
    append_event(tx, &transition.event, effect)?;
    match &transition.activity {
        Some(ActivityWrite::Start(activity)) => start_activity(tx, run, activity)?,
        Some(ActivityWrite::End { id, end }) => end_activity(tx, run, *id, end)?,
        Some(ActivityWrite::Abandon { id, at }) => abandon_activity(tx, run, *id, *at)?,
        Some(ActivityWrite::Process { id, process }) => record_process(tx, run, *id, *process)?,
        None => {}
    }
    for record in &transition.spend {
        record_spend(tx, run, record)?;
    }
    for write in &transition.writes {
        record_write(tx, &transition.event, write)?;
    }
    Ok(())
}

/// Marks the write `effect` done and writes the transition of its result,
/// in the open transaction, where the write is pending (ORCH-3).
fn complete(
    tx: &Transaction<'_>,
    effect: EffectId,
    transition: &Transition,
) -> Result<Completion, StoreError> {
    same_run(transition.event.run, effect.run)?;
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM outbox WHERE run_id = ?1 AND seq = ?2",
            codec::effect(effect),
            |row| row.get(0),
        )
        .optional()?;
    let Some(state) = state else {
        return Err(StoreError::WriteMissing(effect));
    };
    if codec::read_write_done(&state)? {
        return Ok(Completion::AlreadyDone);
    }
    tx.execute(
        "UPDATE outbox SET state = 'done' WHERE run_id = ?1 AND seq = ?2",
        codec::effect(effect),
    )?;
    commit(tx, transition, Some(effect.seq))?;
    Ok(Completion::Completed)
}

/// Records an external write in the outbox as pending, at the time of the
/// event of its transition (ORCH-3).
fn record_write(
    tx: &Transaction<'_>,
    event: &NewEvent,
    write: &OutboxWrite,
) -> Result<(), StoreError> {
    same_run(event.run, write.id.run)?;
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM outbox WHERE run_id = ?1 AND seq = ?2",
            codec::effect(write.id),
            |row| row.get(0),
        )
        .optional()?;
    if let Some(state) = state {
        if !codec::read_write_done(&state)? {
            return Err(StoreError::WriteRecorded(write.id));
        }
        // A done write whose id a later advance takes again: the new write
        // takes its place at the end of the order (ORCH-3, ORCH-8).
        tx.execute(
            "DELETE FROM outbox WHERE run_id = ?1 AND seq = ?2",
            codec::effect(write.id),
        )?;
    }
    tx.execute(
        "INSERT INTO outbox (run_id, seq, repo_id, write, recorded_at, state)
         SELECT run_id, ?2, repo_id, ?3, ?4, 'pending' FROM runs WHERE run_id = ?1",
        (
            codec::run_id(event.run),
            write.id.seq,
            codec::write(&write.write)?,
            event.at.0,
        ),
    )?;
    Ok(())
}

fn same_run(event: RunId, record: RunId) -> Result<(), StoreError> {
    if event == record {
        Ok(())
    } else {
        Err(StoreError::OtherRun(event))
    }
}

/// Maps the failure of the partial unique index of `runs` to the claim that
/// it refused (8.2).
fn claim_refused(issue: IssueKey) -> impl FnOnce(rusqlite::Error) -> StoreError {
    move |error| match &error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == ErrorCode::ConstraintViolation
                && failure.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            StoreError::ActiveRunExists { issue }
        }
        _ => StoreError::Sqlite(error),
    }
}

/// The values of a run row, each by its name.
type RunParams<'a> = Vec<(&'static str, Box<dyn ToSql + 'a>)>;

/// The values of a run row, by the names that the statements of `runs` bind.
fn run_params(row: &RunRow) -> Result<RunParams<'_>, StoreError> {
    let candidate = row.candidate.as_ref();
    let engine = serde_json::to_string(&row.engine)
        .map_err(|error| StoreError::Corrupt(format!("the engine's run: {error}")))?;
    Ok(vec![
        (":run_id", Box::new(codec::run_id(row.id))),
        (":repo_id", Box::new(row.issue.repo.0)),
        (":issue", Box::new(row.issue.number)),
        (":state_version", Box::new(STATE_VERSION)),
        (":claimed_at", Box::new(row.claimed_at.0)),
        (":stage", Box::new(row.stage.name())),
        (":status", Box::new(codec::status(row.status))),
        (":attempt", Box::new(row.attempt)),
        (":rounds_plan", Box::new(row.rounds.plan)),
        (":rounds_verify", Box::new(row.rounds.verify)),
        (":rounds_ci", Box::new(row.rounds.ci)),
        (":rounds_review", Box::new(row.rounds.review)),
        (":rounds_human", Box::new(row.rounds.human)),
        (
            ":rounds_merge_conflict",
            Box::new(row.rounds.merge_conflict),
        ),
        (":deadline", Box::new(row.deadline.map(|at| at.0))),
        (":branch", Box::new(&row.branch)),
        (":pull_request", Box::new(row.pull_request)),
        (":status_comment", Box::new(row.status_comment)),
        (":snapshot", Box::new(&row.snapshot.bytes)),
        (":snapshot_sha256", Box::new(&row.snapshot.snapshot_sha256)),
        (
            ":title_body_sha256",
            Box::new(&row.snapshot.title_body_sha256),
        ),
        (":base_sha", Box::new(&row.base_sha.0)),
        (":policy_sha", Box::new(&row.policy_sha.0)),
        (":ref_attempted", Box::new(row.ref_attempted)),
        (
            ":candidate_sha",
            Box::new(candidate.map(|candidate| &candidate.sha.0)),
        ),
        (
            ":candidate_tree",
            Box::new(candidate.map(|candidate| &candidate.tree.0)),
        ),
        (
            ":captured_tree",
            Box::new(row.captured_tree.as_ref().map(|sha| &sha.0)),
        ),
        (
            ":pushed_head",
            Box::new(row.pushed_head.as_ref().map(|sha| &sha.0)),
        ),
        (":feedback", Box::new(&row.feedback)),
        (":hit", Box::new(&row.hit)),
        (
            ":enforcement_mode",
            Box::new(row.enforcement_mode.map(Mode::key)),
        ),
        (":size_strikes", Box::new(row.size_strikes)),
        (":review_id", Box::new(row.review.map(|review| review.0))),
        (":engine", Box::new(engine)),
    ])
}

/// Executes a statement of `runs` with the values of the row.
fn execute_run(tx: &Transaction<'_>, sql: &str, row: &RunRow) -> Result<usize, StoreError> {
    let params = run_params(row)?;
    let params: Vec<(&str, &dyn ToSql)> = params
        .iter()
        .map(|(name, value)| (*name, value.as_ref() as &dyn ToSql))
        .collect();
    tx.execute(sql, params.as_slice())
        .map_err(claim_refused(row.issue))
}

fn insert_run(tx: &Transaction<'_>, run: RunId, row: &RunRow) -> Result<(), StoreError> {
    same_run(run, row.id)?;
    execute_run(
        tx,
        "INSERT INTO runs (
            run_id, repo_id, issue, state_version, claimed_at, stage, status, attempt,
            rounds_plan, rounds_verify, rounds_ci, rounds_review, rounds_human,
            rounds_merge_conflict, deadline, branch, pull_request, status_comment, snapshot,
            snapshot_sha256, title_body_sha256, base_sha, policy_sha, ref_attempted,
            candidate_sha, candidate_tree, captured_tree, pushed_head, feedback, hit,
            enforcement_mode, size_strikes, review_id, engine
        ) VALUES (
            :run_id, :repo_id, :issue, :state_version, :claimed_at, :stage, :status, :attempt,
            :rounds_plan, :rounds_verify, :rounds_ci, :rounds_review, :rounds_human,
            :rounds_merge_conflict, :deadline, :branch, :pull_request, :status_comment, :snapshot,
            :snapshot_sha256, :title_body_sha256, :base_sha, :policy_sha, :ref_attempted,
            :candidate_sha, :candidate_tree, :captured_tree, :pushed_head, :feedback, :hit,
            :enforcement_mode, :size_strikes, :review_id, :engine
        )",
        row,
    )?;
    Ok(())
}

/// The sums of spend of a rebuilt row, as the row holds them (GH-5b).
fn rebuilt_spend(tx: &Transaction<'_>, run: RunId, row: &RunRow) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE runs SET
            spend_input_tokens = :input_tokens,
            spend_output_tokens = :output_tokens,
            spend_cache_read_tokens = :cache_read_tokens,
            spend_cache_write_tokens = :cache_write_tokens,
            spend_micro_usd = :micro_usd
        WHERE run_id = :run_id",
        named_params! {
            ":run_id": codec::run_id(run),
            ":input_tokens": row.spend.input_tokens,
            ":output_tokens": row.spend.output_tokens,
            ":cache_read_tokens": row.spend.cache_read_tokens,
            ":cache_write_tokens": row.spend.cache_write_tokens,
            ":micro_usd": row.spend.micro_usd,
        },
    )?;
    Ok(())
}

/// Updates the row of the run. Its issue and its claim time are those of the
/// row in the store: an update that names others finds no row.
fn update_run(tx: &Transaction<'_>, run: RunId, row: &RunRow) -> Result<(), StoreError> {
    same_run(run, row.id)?;
    let changed = execute_run(
        tx,
        "UPDATE runs SET
            state_version = :state_version, stage = :stage, status = :status,
            attempt = :attempt, rounds_plan = :rounds_plan, rounds_verify = :rounds_verify,
            rounds_ci = :rounds_ci, rounds_review = :rounds_review,
            rounds_human = :rounds_human, rounds_merge_conflict = :rounds_merge_conflict,
            deadline = :deadline, branch = :branch, pull_request = :pull_request,
            status_comment = :status_comment, snapshot = :snapshot,
            snapshot_sha256 = :snapshot_sha256, title_body_sha256 = :title_body_sha256,
            base_sha = :base_sha, policy_sha = :policy_sha, ref_attempted = :ref_attempted,
            candidate_sha = :candidate_sha, candidate_tree = :candidate_tree,
            captured_tree = :captured_tree, pushed_head = :pushed_head,
            feedback = :feedback, hit = :hit, enforcement_mode = :enforcement_mode,
            size_strikes = :size_strikes, review_id = :review_id, engine = :engine
        WHERE run_id = :run_id AND repo_id = :repo_id AND issue = :issue
            AND claimed_at = :claimed_at",
        row,
    )?;
    if changed == 0 {
        return Err(StoreError::RunMissing(row.id));
    }
    Ok(())
}

/// Appends the event, with the repository of its run, which has to exist,
/// and the sequence number of the effect that it completes, if any.
fn append_event(
    tx: &Transaction<'_>,
    event: &NewEvent,
    effect: Option<u64>,
) -> Result<(), StoreError> {
    let appended = tx.execute(
        "INSERT INTO events (run_id, repo_id, at, kind, detail, effect_seq)
         SELECT run_id, repo_id, ?2, ?3, ?4, ?5 FROM runs WHERE run_id = ?1",
        (
            codec::run_id(event.run),
            event.at.0,
            &event.kind,
            &event.detail,
            effect,
        ),
    )?;
    if appended == 0 {
        return Err(StoreError::RunMissing(event.run));
    }
    Ok(())
}

fn start_activity(
    tx: &Transaction<'_>,
    run: RunId,
    activity: &NewActivity,
) -> Result<(), StoreError> {
    same_run(run, activity.id.run)?;
    tx.execute(
        "INSERT INTO activities (
            run_id, seq, repo_id, kind, sandbox, pid, pgid, process_start, started_at, model,
            state
        )
        SELECT run_id, :seq, repo_id, :kind, :sandbox, :pid, :pgid, :process_start,
            :started_at, :model, 'live'
        FROM runs WHERE run_id = :run_id",
        named_params! {
            ":run_id": codec::run_id(run),
            ":seq": activity.id.seq,
            ":kind": activity.kind.name(),
            ":sandbox": activity.sandbox,
            ":pid": activity.process.map(|process| process.pid),
            ":pgid": activity.process.map(|process| process.pgid),
            ":process_start": activity.process.map(|process| process.start_time),
            ":started_at": activity.started_at.0,
            ":model": activity.model,
        },
    )?;
    Ok(())
}

fn end_activity(
    tx: &Transaction<'_>,
    run: RunId,
    id: ActivityId,
    end: &ActivityEnd,
) -> Result<(), StoreError> {
    same_run(run, id.run)?;
    let ended = tx.execute(
        "UPDATE activities SET
            state = 'ended', ended_at = :ended_at, outcome = :outcome,
            chain_digest = :chain_digest, input_tokens = :input_tokens,
            output_tokens = :output_tokens, cache_read_tokens = :cache_read_tokens,
            cache_write_tokens = :cache_write_tokens, micro_usd = :micro_usd
        WHERE run_id = :run_id AND seq = :seq AND state = 'live'",
        named_params! {
            ":run_id": codec::run_id(id.run),
            ":seq": id.seq,
            ":ended_at": end.at.0,
            ":outcome": codec::outcome(&end.outcome),
            ":chain_digest": end.chain_digest,
            ":input_tokens": end.usage.input_tokens,
            ":output_tokens": end.usage.output_tokens,
            ":cache_read_tokens": end.usage.cache_read_tokens,
            ":cache_write_tokens": end.usage.cache_write_tokens,
            ":micro_usd": end.usage.micro_usd,
        },
    )?;
    if ended == 0 {
        return Err(StoreError::ActivityNotLive(id));
    }
    Ok(())
}

fn abandon_activity(
    tx: &Transaction<'_>,
    run: RunId,
    id: ActivityId,
    at: Timestamp,
) -> Result<(), StoreError> {
    same_run(run, id.run)?;
    let abandoned = tx.execute(
        "UPDATE activities SET state = 'abandoned', ended_at = ?3
         WHERE run_id = ?1 AND seq = ?2 AND state = 'live'",
        (codec::run_id(id.run), id.seq, at.0),
    )?;
    if abandoned == 0 {
        return Err(StoreError::ActivityNotLive(id));
    }
    Ok(())
}

/// Writes the first process of a live row that holds none yet (AG-15).
fn record_process(
    tx: &Transaction<'_>,
    run: RunId,
    id: ActivityId,
    process: ProcessRecord,
) -> Result<(), StoreError> {
    same_run(run, id.run)?;
    let recorded = tx.execute(
        "UPDATE activities SET pid = ?3, pgid = ?4, process_start = ?5
         WHERE run_id = ?1 AND seq = ?2 AND state = 'live' AND pid IS NULL",
        (
            codec::run_id(id.run),
            id.seq,
            process.pid,
            process.pgid,
            process.start_time,
        ),
    )?;
    if recorded == 0 {
        return Err(StoreError::ActivityNotLive(id));
    }
    Ok(())
}

/// Inserts a `spend` row and adds it to the sums of the run row.
fn record_spend(tx: &Transaction<'_>, run: RunId, record: &SpendRecord) -> Result<(), StoreError> {
    same_run(run, record.activity.run)?;
    let params = named_params! {
        ":run_id": codec::run_id(run),
        ":activity_seq": record.activity.seq,
        ":at": record.at.0,
        ":model": record.model,
        ":kind": codec::spend_kind(record.kind),
        ":input_tokens": record.usage.input_tokens,
        ":output_tokens": record.usage.output_tokens,
        ":cache_read_tokens": record.usage.cache_read_tokens,
        ":cache_write_tokens": record.usage.cache_write_tokens,
        ":micro_usd": record.usage.micro_usd,
    };
    tx.execute(
        "INSERT INTO spend (
            run_id, activity_seq, repo_id, at, model, kind, input_tokens, output_tokens,
            cache_read_tokens, cache_write_tokens, micro_usd
        )
        SELECT run_id, :activity_seq, repo_id, :at, :model, :kind, :input_tokens,
            :output_tokens, :cache_read_tokens, :cache_write_tokens, :micro_usd
        FROM runs WHERE run_id = :run_id",
        params,
    )?;
    tx.execute(
        "UPDATE runs SET
            spend_input_tokens = spend_input_tokens + :input_tokens,
            spend_output_tokens = spend_output_tokens + :output_tokens,
            spend_cache_read_tokens = spend_cache_read_tokens + :cache_read_tokens,
            spend_cache_write_tokens = spend_cache_write_tokens + :cache_write_tokens,
            spend_micro_usd = spend_micro_usd + :micro_usd
        WHERE run_id = :run_id",
        named_params! {
            ":run_id": codec::run_id(run),
            ":input_tokens": record.usage.input_tokens,
            ":output_tokens": record.usage.output_tokens,
            ":cache_read_tokens": record.usage.cache_read_tokens,
            ":cache_write_tokens": record.usage.cache_write_tokens,
            ":micro_usd": record.usage.micro_usd,
        },
    )?;
    Ok(())
}

/// Reads a run row. The outer result is SQLite's; the inner one says whether
/// the row is of a form that this release knows.
fn read_run(row: &Row<'_>) -> rusqlite::Result<Result<RunRow, StoreError>> {
    let id = row.get_ref("run_id")?.as_blob()?.to_vec();
    let version: u32 = row.get("state_version")?;
    let stage: String = row.get("stage")?;
    let status: String = row.get("status")?;
    let candidate_sha: Option<String> = row.get("candidate_sha")?;
    let candidate_tree: Option<String> = row.get("candidate_tree")?;
    let rounds = Rounds {
        plan: row.get("rounds_plan")?,
        verify: row.get("rounds_verify")?,
        ci: row.get("rounds_ci")?,
        review: row.get("rounds_review")?,
        human: row.get("rounds_human")?,
        merge_conflict: row.get("rounds_merge_conflict")?,
    };
    let issue = IssueKey {
        repo: RepoId(row.get("repo_id")?),
        number: row.get("issue")?,
    };
    let claimed_at = Timestamp(row.get("claimed_at")?);
    let attempt = row.get("attempt")?;
    let deadline = row.get::<_, Option<u64>>("deadline")?.map(Timestamp);
    let branch = row.get("branch")?;
    let pull_request = row.get("pull_request")?;
    let status_comment = row.get("status_comment")?;
    let snapshot = StoredSnapshot {
        bytes: row.get("snapshot")?,
        snapshot_sha256: row.get("snapshot_sha256")?,
        title_body_sha256: row.get("title_body_sha256")?,
    };
    let base_sha = Sha(row.get("base_sha")?);
    let policy_sha = Sha(row.get("policy_sha")?);
    let ref_attempted = row.get("ref_attempted")?;
    let captured_tree = row.get::<_, Option<String>>("captured_tree")?.map(Sha);
    let pushed_head = row.get::<_, Option<String>>("pushed_head")?.map(Sha);
    let feedback = row.get("feedback")?;
    let hit = row.get("hit")?;
    let enforcement_mode: Option<String> = row.get("enforcement_mode")?;
    let size_strikes = row.get("size_strikes")?;
    let review = row.get::<_, Option<u64>>("review_id")?.map(ReviewId);
    let engine: Option<String> = row.get("engine")?;
    let next_seq: u64 = row.get("next_seq")?;
    let spend = Usage {
        input_tokens: row.get("spend_input_tokens")?,
        output_tokens: row.get("spend_output_tokens")?,
        cache_read_tokens: row.get("spend_cache_read_tokens")?,
        cache_write_tokens: row.get("spend_cache_write_tokens")?,
        micro_usd: row.get("spend_micro_usd")?,
    };
    Ok((|| {
        let id = codec::read_run_id(&id)?;
        // 18.1: a row of version 1 is converted once its columns are read.
        let engine = match (version, engine) {
            (1, _) => None,
            (STATE_VERSION, Some(engine)) => {
                Some(serde_json::from_str::<EngineRun>(&engine).map_err(|error| {
                    StoreError::Corrupt(format!("the engine's run of a row: {error}"))
                })?)
            }
            (STATE_VERSION, None) => {
                return Err(StoreError::Corrupt(
                    "a row of the current version without the engine's run".to_owned(),
                ));
            }
            _ => {
                return Err(StoreError::UnknownStateVersion {
                    run: id,
                    issue,
                    version,
                });
            }
        };
        let mut row = RunRow {
            id,
            issue,
            claimed_at,
            stage: codec::read_stage(&stage)?,
            status: codec::read_status(&status)?,
            attempt,
            rounds,
            deadline,
            branch,
            pull_request,
            status_comment,
            snapshot,
            base_sha,
            policy_sha,
            ref_attempted,
            candidate: candidate_sha
                .zip(candidate_tree)
                .map(|(sha, tree)| Candidate {
                    sha: Sha(sha),
                    tree: Sha(tree),
                }),
            captured_tree,
            pushed_head,
            feedback,
            hit,
            enforcement_mode: enforcement_mode
                .map(|key| {
                    Mode::from_key(&key)
                        .ok_or_else(|| StoreError::Corrupt(format!("the enforcement mode `{key}`")))
                })
                .transpose()?,
            size_strikes,
            review,
            engine: engine.clone().unwrap_or_default(),
            spend,
        };
        if engine.is_none() {
            row.engine = EngineRun::of_version_1(&row, next_seq);
        }
        Ok(row)
    })())
}

fn read_activity(row: &Row<'_>) -> rusqlite::Result<Result<ActivityRow, StoreError>> {
    let run = row.get_ref("run_id")?.as_blob()?.to_vec();
    let seq = row.get("seq")?;
    let kind: String = row.get("kind")?;
    let state: String = row.get("state")?;
    let pid: Option<u32> = row.get("pid")?;
    let pgid: Option<u32> = row.get("pgid")?;
    let start_time: Option<u64> = row.get("process_start")?;
    let ended_at = row.get::<_, Option<u64>>("ended_at")?.map(Timestamp);
    let outcome: Option<String> = row.get("outcome")?;
    let chain_digest = row.get("chain_digest")?;
    let usage = Usage {
        input_tokens: row.get::<_, Option<u64>>("input_tokens")?.unwrap_or(0),
        output_tokens: row.get::<_, Option<u64>>("output_tokens")?.unwrap_or(0),
        cache_read_tokens: row.get::<_, Option<u64>>("cache_read_tokens")?.unwrap_or(0),
        cache_write_tokens: row
            .get::<_, Option<u64>>("cache_write_tokens")?
            .unwrap_or(0),
        micro_usd: row.get::<_, Option<u64>>("micro_usd")?.unwrap_or(0),
    };
    let sandbox = row.get("sandbox")?;
    let model = row.get("model")?;
    let started_at = Timestamp(row.get("started_at")?);
    Ok((|| {
        let id = ActivityId {
            run: codec::read_run_id(&run)?,
            seq,
        };
        let state = match (state.as_str(), ended_at, outcome) {
            ("live", None, None) => ActivityState::Live,
            ("ended", Some(at), Some(outcome)) => ActivityState::Ended(ActivityEnd {
                at,
                outcome: codec::read_outcome(&outcome)?,
                usage,
                chain_digest,
            }),
            ("abandoned", Some(at), None) => ActivityState::Abandoned { at },
            (other, ..) => {
                return Err(StoreError::Corrupt(format!("the activity state `{other}`")));
            }
        };
        let process = match (pid, pgid, start_time) {
            (Some(pid), Some(pgid), Some(start_time)) => Some(ProcessRecord {
                pid,
                pgid,
                start_time,
            }),
            _ => None,
        };
        Ok(ActivityRow {
            id,
            kind: codec::read_stage(&kind)?,
            sandbox,
            process,
            model,
            started_at,
            state,
        })
    })())
}

fn read_spend(row: &Row<'_>) -> rusqlite::Result<Result<SpendRecord, StoreError>> {
    let run = row.get_ref("run_id")?.as_blob()?.to_vec();
    let seq = row.get("activity_seq")?;
    let at = Timestamp(row.get("at")?);
    let model = row.get("model")?;
    let kind: String = row.get("kind")?;
    let usage = Usage {
        input_tokens: row.get("input_tokens")?,
        output_tokens: row.get("output_tokens")?,
        cache_read_tokens: row.get("cache_read_tokens")?,
        cache_write_tokens: row.get("cache_write_tokens")?,
        micro_usd: row.get("micro_usd")?,
    };
    Ok((|| {
        Ok(SpendRecord {
            activity: ActivityId {
                run: codec::read_run_id(&run)?,
                seq,
            },
            at,
            model,
            kind: codec::read_spend_kind(&kind)?,
            usage,
        })
    })())
}

fn read_pending(row: &Row<'_>) -> rusqlite::Result<Result<PendingWrite, StoreError>> {
    let run = row.get_ref("run_id")?.as_blob()?.to_vec();
    let seq = row.get("seq")?;
    let write: String = row.get("write")?;
    let recorded_at = Timestamp(row.get("recorded_at")?);
    let retry = Retry {
        attempts: row.get("attempts")?,
        not_before: row.get::<_, Option<u64>>("not_before")?.map(Timestamp),
    };
    Ok((|| {
        Ok(PendingWrite {
            id: EffectId {
                run: codec::read_run_id(&run)?,
                seq,
            },
            write: codec::read_write(&write)?,
            recorded_at,
            retry,
        })
    })())
}
