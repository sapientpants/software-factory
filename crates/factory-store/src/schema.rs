//! The migrations of the store: forward-only, hand-rolled on `PRAGMA
//! user_version` (SPEC 18.1).
//!
//! Migration `n` takes the store from version `n - 1` to `n`, in one
//! transaction with the new version. M1a creates four tables of 18.1:
//! `runs`, `events`, `activities` and `spend` (ORCH-6), and M1b gives `runs`
//! the enforcement mode (DEP-1), the count of the size budget (11.3) and
//! the id of the review that last started a round (ORCH-10). Milestone M2
//! gives it what the engine keeps of a run beyond those columns (ORCH-6),
//! and adds `outbox` (ORCH-3), `pauses` (8.3), `dispatch` (13.7) and
//! `etags` (GH-14), `probes` (4.3), `modes` (4.1) and `dashboards`
//! (15.5).

use rusqlite::{Connection, TransactionBehavior};

use crate::StoreError;

/// The migrations, in order; the store's version is the count it has run.
const MIGRATIONS: &[&str] = &[M1, M2, M3, M4, M5, M6, M7, M8, M9, M10, M11, M12];

/// The four tables of M1a (ORCH-6).
///
/// Every table names the repository, so that one daemon serves several
/// (18.1). A run id is its 16 bytes, big-endian. The partial unique index on
/// `runs` is the authoritative local claim: one non-terminal run of an issue
/// of a repository (8.2). The `runs` row holds the sums of `spend` (ORCH-6).
/// `events` is append-only, so its triggers refuse an update and a delete.
const M1: &str = "
CREATE TABLE runs (
    run_id BLOB PRIMARY KEY NOT NULL CHECK (length(run_id) = 16),
    repo_id INTEGER NOT NULL,
    issue INTEGER NOT NULL,
    state_version INTEGER NOT NULL,
    claimed_at INTEGER NOT NULL,
    stage TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'done', 'cancelled')),
    attempt INTEGER NOT NULL,
    rounds_plan INTEGER NOT NULL,
    rounds_verify INTEGER NOT NULL,
    rounds_ci INTEGER NOT NULL,
    rounds_review INTEGER NOT NULL,
    rounds_human INTEGER NOT NULL,
    rounds_merge_conflict INTEGER NOT NULL,
    deadline INTEGER,
    branch TEXT,
    pull_request INTEGER,
    status_comment INTEGER,
    snapshot BLOB NOT NULL,
    snapshot_sha256 TEXT NOT NULL,
    title_body_sha256 TEXT NOT NULL,
    base_sha TEXT NOT NULL,
    policy_sha TEXT NOT NULL,
    ref_attempted INTEGER NOT NULL CHECK (ref_attempted IN (0, 1)),
    candidate_sha TEXT,
    candidate_tree TEXT,
    captured_tree TEXT,
    pushed_head TEXT,
    feedback TEXT,
    hit TEXT,
    spend_input_tokens INTEGER NOT NULL DEFAULT 0,
    spend_output_tokens INTEGER NOT NULL DEFAULT 0,
    spend_cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    spend_cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    spend_micro_usd INTEGER NOT NULL DEFAULT 0,
    CHECK ((candidate_sha IS NULL) = (candidate_tree IS NULL))
) STRICT;

CREATE UNIQUE INDEX runs_one_active ON runs (repo_id, issue) WHERE status = 'active';

CREATE TABLE events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id BLOB NOT NULL REFERENCES runs (run_id),
    repo_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    detail TEXT NOT NULL
) STRICT;

CREATE INDEX events_run ON events (run_id, seq);

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;

CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;

CREATE TABLE activities (
    run_id BLOB NOT NULL REFERENCES runs (run_id),
    seq INTEGER NOT NULL,
    repo_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    sandbox TEXT NOT NULL,
    pid INTEGER,
    pgid INTEGER,
    process_start INTEGER,
    started_at INTEGER NOT NULL,
    model TEXT,
    state TEXT NOT NULL CHECK (state IN ('live', 'ended', 'abandoned')),
    ended_at INTEGER,
    outcome TEXT,
    chain_digest TEXT,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cache_read_tokens INTEGER,
    cache_write_tokens INTEGER,
    micro_usd INTEGER,
    PRIMARY KEY (run_id, seq),
    CHECK ((pid IS NULL) = (pgid IS NULL) AND (pid IS NULL) = (process_start IS NULL)),
    CHECK ((state = 'live') = (ended_at IS NULL)),
    CHECK ((state = 'ended') = (outcome IS NOT NULL))
) STRICT;

CREATE INDEX activities_live ON activities (state) WHERE state = 'live';

CREATE TABLE spend (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id BLOB NOT NULL,
    activity_seq INTEGER NOT NULL,
    repo_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    model TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('call', 'subagent_remainder')),
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    micro_usd INTEGER NOT NULL,
    FOREIGN KEY (run_id, activity_seq) REFERENCES activities (run_id, seq)
) STRICT;

CREATE INDEX spend_run ON spend (run_id);
";

/// The enforcement mode that the claim detected (4.1, DEP-1), by its key.
/// A row claimed before it is `NULL`: its mode was not detected.
const M2: &str = "ALTER TABLE runs ADD COLUMN enforcement_mode TEXT;";

/// `size_strikes`, the count of the `fail`s of the size budget (11.3,
/// ORCH-6). A row of an earlier build has none, so it starts at 0.
const M3: &str = "ALTER TABLE runs ADD COLUMN size_strikes INTEGER NOT NULL DEFAULT 0 \
                  CHECK (size_strikes >= 0);";

/// The id of the review that last started a round (ORCH-6, ORCH-10). A row
/// of an earlier build has none: no review had started a round.
const M4: &str = "ALTER TABLE runs ADD COLUMN review_id INTEGER CHECK (review_id >= 0);";

/// What the engine keeps of a run beyond the other columns, as one JSON
/// value whose form is that of the row's `state_version` (ORCH-6, 18.1). A
/// row of an earlier build has none: it is of version 1, and is converted
/// when it is read.
const M5: &str = "ALTER TABLE runs ADD COLUMN engine TEXT;";

/// The outbox (18.1, ORCH-3): one row for each external write that a
/// transition recorded, by its effect id, the run and the run's sequence
/// number of the request. `id` is the order in which the rows were
/// recorded, which orders the pending writes of a run. The write is the
/// JSON of the engine's `Write`. A row is `pending` until its completion
/// marks it `done`, and holds its retry state: the count of the Transient
/// failures and the time before which it is not sent again (8.6). The
/// result event of a completion carries the effect id: its run is the
/// event's, and `effect_seq` is the run's sequence number of the request,
/// which no other event holds.
const M6: &str = "
CREATE TABLE outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id BLOB NOT NULL REFERENCES runs (run_id),
    seq INTEGER NOT NULL CHECK (seq >= 0),
    repo_id INTEGER NOT NULL,
    write TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'done')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    not_before INTEGER,
    UNIQUE (run_id, seq)
) STRICT;

CREATE INDEX outbox_pending ON outbox (run_id, id) WHERE state = 'pending';

ALTER TABLE events ADD COLUMN effect_seq INTEGER CHECK (effect_seq >= 0);
";

/// The plan-limit pauses (8.3, 18.1): one row for each report of the
/// plan's limit that a session of the daemon read, with the stage execution
/// of the session, the repository of its run where it could be read, when
/// the daemon took it in,
/// the time until which it holds, and the `rate_limit_info` of the line as
/// it was read (BUD-9). A daemon that starts reads the latest `until`.
const M7: &str = "
CREATE TABLE pauses (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id BLOB NOT NULL CHECK (length(run_id) = 16),
    activity_seq INTEGER NOT NULL CHECK (activity_seq >= 0),
    repo_id INTEGER,
    at INTEGER NOT NULL,
    until INTEGER NOT NULL,
    info TEXT NOT NULL
) STRICT;
";

/// The stop of the daemon's dispatch by `sf pause` or `sf drain` (13.7,
/// 18.1): one row at most, with whether dispatch is paused or draining and
/// since when. No row is a daemon that dispatches. A daemon that starts
/// reads it, so that the stop outlasts a restart.
const M8: &str = "
CREATE TABLE dispatch (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL CHECK (state IN ('paused', 'draining')),
    since INTEGER NOT NULL
) STRICT;
";

/// The conditional-request cache of the gateway (GH-14, 18.1): one row for
/// each read whose last answer was a 200 with an `ETag`, by the path and
/// query of the request, with the `ETag`, the `Link` of the answer and its
/// body, and when it was stored, from which 18.2 removes it.
const M9: &str = "
CREATE TABLE etags (
    key TEXT PRIMARY KEY NOT NULL,
    etag TEXT NOT NULL,
    link TEXT,
    body BLOB NOT NULL,
    stored_at INTEGER NOT NULL
) STRICT;

CREATE INDEX etags_stored ON etags (stored_at);
";

/// The results of the capability probe (4.3, 18.1): one row for each
/// repository, the last probe made of it, with its time, the labels of 5.2
/// that the repository lacks as a JSON list of objects with `name` and
/// `spelled` (GH-3a), and the keys of the features that it found as a JSON
/// list. Each feature of 4.3 that the list does not hold was not found.
const M10: &str = "
CREATE TABLE probes (
    repo_id INTEGER PRIMARY KEY NOT NULL,
    probed_at INTEGER NOT NULL,
    missing_labels TEXT NOT NULL,
    features TEXT NOT NULL
) STRICT;
";

/// The enforcement mode of each repository between two detections (4.1,
/// 18.1): one row for each repository, the last detection made of it, with
/// the key of its mode, its time, and each contributing ruleset as a JSON
/// list of objects with `id`, `updated_at` and `current_user_can_bypass`
/// (DEP-4).
const M11: &str = "
CREATE TABLE modes (
    repo_id INTEGER PRIMARY KEY NOT NULL,
    mode TEXT NOT NULL,
    detected_at INTEGER NOT NULL,
    rulesets TEXT NOT NULL
) STRICT;
";

/// The dashboard issue of each repository (15.5, 8.5, 18.1): one row for
/// each repository, with the number of its dashboard issue once it is known,
/// the body of the last write of it that was recorded, whether that write
/// has its result, and when it was recorded. A write is recorded `pending`
/// before it is sent, and `done` once GitHub took it, so that a create that
/// a kill cut off is looked up before it is made again (8.5).
const M12: &str = "
CREATE TABLE dashboards (
    repo_id INTEGER PRIMARY KEY NOT NULL,
    issue INTEGER CHECK (issue > 0),
    body TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'done')),
    recorded_at INTEGER NOT NULL,
    CHECK (state = 'pending' OR issue IS NOT NULL)
) STRICT;
";

/// Sets the connection up and runs every migration the store has not run.
///
/// # Errors
///
/// [`StoreError::NewerSchema`] where the store was migrated by a newer
/// release, and [`StoreError::Sqlite`] where SQLite fails.
pub(crate) fn prepare(db: &mut Connection) -> Result<(), StoreError> {
    let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::NotWal(mode));
    }
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "synchronous", "FULL")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: usize = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema {
            found: version,
            known: MIGRATIONS.len(),
        });
    }
    for migration in &MIGRATIONS[version..] {
        tx.execute_batch(migration)?;
    }
    tx.pragma_update(None, "user_version", MIGRATIONS.len())?;
    tx.commit()?;
    Ok(())
}
