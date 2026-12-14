//! The backoff of 8.6 in `sf daemon`, and the deadlines that it arms again
//! from the store at its start (ORCH-3).
//!
//! - **The failure.** A drive that ends in an error after a call of the
//!   App's gateway ended in a Transient failure or a rate limit, after the
//!   gateway's own attempts (GH-14), met a Transient failure: the gateway's
//!   count of such calls ([`factory_github::app::App::exhausted`]) moved during the drive. The
//!   run keeps its stage, and no round and no failure is counted. The engine
//!   arms its backoff from the time of the failure ([`Event::TransientFailed`],
//!   ORCH-1), and one transaction commits it on the `runs` row. Where the
//!   outbox holds a write of the run pending, the call that failed was that
//!   write's, since the writes of a run are made first and in order (8.4):
//!   the count of its failures, the retry state of its row (18.1), carries
//!   the series on, and its row takes the same time as the run's.
//! - **The wait.** A run whose backoff, or the retry state of its first
//!   pending write, names a time that has not come is not driven, and it
//!   keeps its slot (7.3). The reconcile reads it as it reads every run.
//! - **The time.** Once the time has come, the engine is told so
//!   ([`Event::TimerFired`]) in a transaction of its own, and the run is
//!   driven at the start of its recorded stage, as any drive does (ORCH-8):
//!   the call is made again, and the run goes on where it succeeds. A step
//!   that moves the run to another stage ends the backoff.
//! - **The start.** The times are on the rows, and the daemon reads them
//!   from the store on every tick, so a daemon that starts arms them again
//!   as they were: it logs each, and one that passed while no daemon ran is
//!   due at once.

use std::time::SystemTime;

use factory_core::engine::{self, Event, Jitter, RunId, State, Timestamp};
use factory_github::app::iso;
use factory_github::gateway::Exhausted;
use factory_github::timer::Timer;
use factory_store::{NewEvent, Retry, RunRow, RunWrite, SqliteStore, Store as _, Transition};
use serde_json::json;

use crate::run::{system_time_of, timestamp_of};

/// The time before which the run of `row` is not driven, where it has not
/// come by `now`: the later of its backoff and the retry state of its first
/// pending write (8.6, 18.1).
///
/// # Errors
///
/// Where the store fails.
pub(super) fn waits_until(
    store: &SqliteStore,
    row: &RunRow,
    now: Timestamp,
) -> Result<Option<Timestamp>, String> {
    let backoff = row.engine.backoff.and_then(|backoff| backoff.until);
    let write = store
        .pending_writes(row.id)
        .map_err(|error| error.to_string())?
        .first()
        .and_then(|pending| pending.retry.not_before);
    Ok(ahead(backoff.max(write), now))
}

/// `until`, where it has not come by `now`: a time that is now has come.
fn ahead(until: Option<Timestamp>, now: Timestamp) -> Option<Timestamp> {
    until.filter(|until| *until > now)
}

/// Tells the engine that the time is `now`, where the backoff of the run of
/// `row` names a time that has come, and commits what it says (ORCH-1,
/// ORCH-3). Whether it fired.
///
/// # Errors
///
/// Where the store fails.
pub(super) fn fire(
    store: &SqliteStore,
    clock: &dyn engine::Clock,
    row: &RunRow,
    now: Timestamp,
) -> Result<bool, String> {
    let Some(until) = row.engine.backoff.and_then(|backoff| backoff.until) else {
        return Ok(false);
    };
    if ahead(Some(until), now).is_some() {
        return Ok(false);
    }
    let run = step(
        row,
        Event::TimerFired {
            run: row.id,
            at: now,
        },
    )?;
    let mut row = row.clone();
    row.engine = factory_store::EngineRun::of(&run);
    store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at: clock.now(),
                kind: "timer_fired".to_owned(),
                detail: json!({ "timer": "backoff", "at": now.0, "until": until.0 }).to_string(),
            })
            .with_run(RunWrite::Update(row)),
        )
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// What the gateway's count of the calls of a drive that failed says of it
/// (`gateway::counted`): `None` where no call of it ended in a Transient
/// failure or a rate limit, and otherwise the end of the rate limit that the
/// last one met, where it met one.
pub(super) fn transient(exhausted: Exhausted) -> Option<Option<SystemTime>> {
    (exhausted.count > 0).then_some(exhausted.until)
}

/// Arms the backoff of the run `run`, whose drive met a Transient failure at
/// the timer's time now, with a rate limit that ends at `limit` where it
/// met one (8.6), and keeps it on the row of the write that failed, where
/// one is pending. What it armed.
///
/// # Errors
///
/// Where the store fails.
pub(super) fn arm(
    store: &SqliteStore,
    clock: &dyn engine::Clock,
    timer: &dyn Timer,
    run: RunId,
    limit: Option<SystemTime>,
    error: &str,
) -> Result<Armed, String> {
    let stored = |error: factory_store::StoreError| error.to_string();
    let mut row = store
        .run(run)
        .map_err(stored)?
        .ok_or_else(|| "the store lost the run of the backoff".to_owned())?;
    let pending = store
        .pending_writes(run)
        .map_err(stored)?
        .into_iter()
        .next();
    let failed_before = pending.as_ref().map_or(0, |pending| pending.retry.attempts);
    let at = timestamp_of(timer.wall());
    let engine_run = step(
        &row,
        Event::TransientFailed {
            run,
            at,
            jitter: Jitter::of(timer.jitter()),
            not_before: limit.map(timestamp_of),
            failed_before,
        },
    )?;
    let backoff = engine_run
        .backoff
        .ok_or_else(|| "the engine armed no backoff".to_owned())?;
    let until = backoff
        .until
        .ok_or_else(|| "the engine armed a backoff with no time".to_owned())?;
    row.engine = factory_store::EngineRun::of(&engine_run);
    let mut detail = json!({
        "error": error,
        "failures": backoff.failures,
        "at": at.0,
        "until": until.0,
    });
    if let Some(pending) = &pending {
        detail["effect"] = json!(pending.id.seq);
        detail["write"] = json!(pending.write.name());
    }
    store
        .commit(
            Transition::event(NewEvent {
                run,
                at: clock.now(),
                kind: "transient_failed".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(stored)?;
    // 18.1: the backoff of a pending write is the retry state of its row.
    if let Some(pending) = pending {
        store
            .retry(
                pending.id,
                Retry {
                    attempts: failed_before.saturating_add(1),
                    not_before: Some(until),
                },
            )
            .map_err(stored)?;
    }
    Ok(Armed {
        row,
        failures: backoff.failures,
        wait_secs: until.0.saturating_sub(at.0) / 1_000,
        until,
    })
}

/// The backoff that [`arm`] armed.
pub(super) struct Armed {
    /// The row that holds it.
    pub(super) row: RunRow,
    /// The calls of the run that failed so in a row.
    pub(super) failures: u32,
    /// The seconds to its end.
    pub(super) wait_secs: u64,
    /// Its end.
    pub(super) until: Timestamp,
}

/// The time `at` as the log writes it.
pub(super) fn when(at: Timestamp) -> String {
    iso(system_time_of(at))
}

/// The lines that a daemon logs at its start of the deadlines that the
/// runs of `rows` hold, which it arms again (ORCH-3), with `now` as the
/// timer's time: the backoff of a run, and the end of a `ci` wait (8.2).
pub(super) fn rearmed(
    rows: &[RunRow],
    now: Timestamp,
    target: &dyn Fn(&RunRow) -> String,
) -> Vec<String> {
    let mut lines = Vec::new();
    for row in rows {
        let run = crate::run::run_id_text(row.id);
        let target = target(row);
        let due = |until: Timestamp| {
            if until <= now {
                "which passed while no daemon ran, so it is due now".to_owned()
            } else {
                "which is armed again from the store".to_owned()
            }
        };
        if let Some(until) = row.engine.backoff.and_then(|backoff| backoff.until) {
            lines.push(format!(
                "sf daemon: run {run} of {target} backs off until {}, {} (8.6, ORCH-3)",
                when(until),
                due(until),
            ));
        }
        if row.stage == engine::Stage::Ci
            && let Some(deadline) = row.deadline
        {
            lines.push(format!(
                "sf daemon: the `ci` wait of run {run} of {target} ends at {}, {} (8.2, ORCH-3)",
                when(deadline),
                due(deadline),
            ));
        }
    }
    lines
}

/// The engine's run of `row` after `event`.
fn step(row: &RunRow, event: Event) -> Result<engine::Run, String> {
    let mut state = State::new(crate::run::engine_config());
    state.runs.insert(row.id, row.engine_run());
    let (state, _) = engine::step(state, event);
    state
        .runs
        .get(&row.id)
        .cloned()
        .ok_or_else(|| "the engine lost the run of the backoff".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8.6: a time that is now has come, one a millisecond later has not.
    #[test]
    fn a_time_that_is_now_has_come() {
        let now = Timestamp(1_000);
        assert_eq!(ahead(Some(Timestamp(1_001)), now), Some(Timestamp(1_001)));
        assert_eq!(ahead(Some(now), now), None);
        assert_eq!(ahead(Some(Timestamp(999)), now), None);
        assert_eq!(ahead(None, now), None);
    }

    /// The log writes a time as GitHub does.
    #[test]
    fn the_log_writes_a_time_as_github_does() {
        assert_eq!(when(Timestamp(1_797_160_767_000)), "2026-12-13T11:19:27Z");
    }
}
