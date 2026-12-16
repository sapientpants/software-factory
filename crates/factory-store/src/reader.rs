//! A reader of the store beside its writer: what the control API of the
//! daemon answers from (CLI-2). It takes no lock and writes nothing.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use factory_core::enforcement::Mode;
use factory_core::engine::{RepoId, RunId, Timestamp};
use rusqlite::{Connection, OpenFlags};

use crate::codec;
use crate::sqlite::{self, STORE_FILE};
use crate::{RunRow, StoreError, UnknownRun};

/// An entry of the journal of a run (18.1, `events`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    /// Its place in the journal, which rises with each entry of any run.
    pub seq: u64,
    pub at: Timestamp,
    pub kind: String,
    /// The JSON text that the journal holds.
    pub detail: String,
}

/// A connection to the store of a data directory that reads alone: SQLite
/// in WAL mode lets it read while the writer writes (18.1). It holds no
/// store lock, so it neither waits for the one that the daemon holds nor
/// keeps it held.
#[derive(Debug)]
pub struct Reader {
    db: Mutex<Connection>,
}

impl Reader {
    /// Opens the store of the data directory `dir` to read it. The store has
    /// to exist: the reader creates and migrates nothing.
    ///
    /// # Errors
    ///
    /// The errors of SQLite, where the file cannot be opened or does not
    /// exist.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let db = Connection::open_with_flags(
            dir.join(STORE_FILE),
            OpenFlags::default().difference(OpenFlags::SQLITE_OPEN_CREATE),
        )?;
        // Read-write only for the shared memory of WAL mode: the connection
        // refuses every write.
        db.pragma_update(None, "query_only", true)?;
        Ok(Self { db: Mutex::new(db) })
    }

    fn with<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        read(&db)
    }

    /// Every non-terminal run, in the order of their claims: the row of each
    /// that is of a version this release knows, and the run, its issue and
    /// its version of each that is not (18.1).
    ///
    /// # Errors
    ///
    /// The errors of SQLite and of a row that cannot be read.
    pub fn active_runs(&self) -> Result<Vec<Result<RunRow, UnknownRun>>, StoreError> {
        self.with(sqlite::active_runs)
    }

    /// The run `id`, as [`Reader::active_runs`] gives a run, whatever its
    /// status, or `None` where the store has no row of it.
    ///
    /// # Errors
    ///
    /// The errors of SQLite and of a row that cannot be read.
    pub fn run(&self, id: RunId) -> Result<Option<Result<RunRow, UnknownRun>>, StoreError> {
        self.with(|db| sqlite::any_run(db, id))
    }

    /// The entries of the journal of the run `run` after the place `after`,
    /// in their order, at most `limit` of them.
    ///
    /// # Errors
    ///
    /// The errors of SQLite.
    pub fn events(&self, run: RunId, after: u64, limit: u32) -> Result<Vec<EventRow>, StoreError> {
        self.with(|db| {
            let mut statement = db.prepare(
                "SELECT seq, at, kind, detail FROM events WHERE run_id = ?1 AND seq > ?2 \
                 ORDER BY seq LIMIT ?3",
            )?;
            let rows = statement.query_map((codec::run_id(run), after, limit), |row| {
                Ok(EventRow {
                    seq: row.get("seq")?,
                    at: Timestamp(row.get("at")?),
                    kind: row.get("kind")?,
                    detail: row.get("detail")?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// For each repository that a run of the store holds an enforcement mode
    /// of, the mode that the latest claim in it detected (DEP-1), whether its
    /// run is terminal or not.
    ///
    /// # Errors
    ///
    /// The errors of SQLite, and [`StoreError::Corrupt`] for a mode that the
    /// release does not know.
    pub fn modes(&self) -> Result<Vec<(RepoId, Mode)>, StoreError> {
        self.with(|db| {
            let mut statement = db.prepare(
                "SELECT repo_id, enforcement_mode FROM runs AS latest \
                 WHERE enforcement_mode IS NOT NULL AND NOT EXISTS ( \
                     SELECT 1 FROM runs AS later \
                     WHERE later.repo_id = latest.repo_id \
                       AND later.enforcement_mode IS NOT NULL \
                       AND (later.claimed_at, later.run_id) > (latest.claimed_at, latest.run_id)) \
                 ORDER BY repo_id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((RepoId(row.get(0)?), row.get::<_, String>(1)?))
            })?;
            rows.map(|row| {
                let (repo, key) = row?;
                let mode = Mode::from_key(&key).ok_or_else(|| {
                    StoreError::Corrupt(format!("the enforcement mode `{key}` of a run"))
                })?;
                Ok((repo, mode))
            })
            .collect()
        })
    }
}
