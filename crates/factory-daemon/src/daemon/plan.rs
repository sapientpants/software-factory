//! The plan-limit pause of 8.3: a session that meets the limit of the plan
//! pauses the dispatch of every repository until the reset time that the
//! provider reports (BUD-9).
//!
//! The session that reads a `rate_limit_event` whose `status` is `rejected`
//! reports it to the [`PlanLimit`] that every session of the daemon shares,
//! and from then each of them is interrupted through the stop sequence
//! (AG-12), as a shutdown interrupts it: its run keeps its stage, and no
//! round and no failure is counted. On each dispatch the daemon takes the
//! reports, and records each in the store's `pauses` with the time until
//! which it holds: the reset time that it names, and [`MARGIN`] after it,
//! since the host's clock and the provider's may differ by a little. A
//! report that names no reset time, or one that is not after the time of
//! the report, holds for [`NO_RESET`]: a session after it that meets the
//! limit again starts the pause again. The latest time that the store
//! records is read on each dispatch, so a daemon that starts during a pause
//! finds it again. While it holds, no issue is claimed and no stage that
//! runs a session starts; the stages that the host runs alone go on. The
//! first dispatch after it lifts the pause with no command, and the stages
//! that were interrupted start again with a fresh session. Each start and
//! each end is logged once.

use std::time::Duration;

use factory_core::engine::{RunId, Timestamp};
use factory_store::{PlanPause, SqliteStore, Store as _};

use crate::run::{run_id_text, system_time_of};
use crate::session::{PlanLimit, Rejection};

/// How long after the reported reset time the pause holds *(tunable)*.
pub(super) const MARGIN: Duration = Duration::from_secs(60);

/// How long a pause holds whose report names no reset time to come
/// *(tunable)*.
pub(super) const NO_RESET: Duration = Duration::from_secs(30 * 60);

/// What the dispatches of one daemon keep of the plan-limit pause.
#[derive(Debug, Default)]
pub(super) struct Plan {
    /// The latest time until which a pause holds, past or not, that this
    /// daemon knows of.
    until: Option<Timestamp>,
    /// Whether the last read found a pause that holds, as the store and the
    /// reports taken in record it.
    holding: bool,
    /// The line last logged of a read or a write of the store that failed.
    failed: Option<String>,
}

impl Plan {
    /// Takes the reports of `limit` in at `now`, by the daemon's clock, and
    /// records each in `store`; reads the latest pause that `store` records;
    /// and holds or lifts `limit` by it, logging with `log` each pause that
    /// starts or ends.
    pub(super) fn read(
        &mut self,
        store: &SqliteStore,
        limit: &PlanLimit,
        now: Timestamp,
        log: &dyn Fn(&str),
    ) {
        for rejection in limit.take() {
            let (until, reset) = until_of(&rejection, now);
            log(&started_line(&rejection, until, reset));
            self.extend(until);
            let repo = match store.run(rejection.activity.run) {
                Ok(row) => row.map(|row| row.issue.repo),
                Err(error) => {
                    self.failed_once(
                        format!(
                            "sf daemon: the run of a report of the plan's limit cannot be read, \
                             so the pause is recorded without its repository (8.3): {error}"
                        ),
                        log,
                    );
                    None
                }
            };
            let pause = PlanPause {
                activity: rejection.activity,
                repo,
                at: now,
                until,
                info: rejection.info.to_string(),
            };
            if let Err(error) = store.record_pause(&pause) {
                self.failed_once(
                    format!(
                        "sf daemon: the pause for the limit of the plan cannot be recorded in \
                         the store, so a daemon that starts before {} does not find it (8.3): \
                         {error}",
                        when(until),
                    ),
                    log,
                );
            }
        }
        match store.pause_until() {
            Ok(recorded) => {
                if let Some(recorded) = recorded {
                    self.extend(recorded);
                }
            }
            Err(error) => self.failed_once(
                format!(
                    "sf daemon: the pauses for the limit of the plan cannot be read, so the \
                     dispatch holds what this daemon knows of them (8.3): {error}"
                ),
                log,
            ),
        }
        self.update(limit, now, log);
    }

    /// Holds or lifts `limit` at `now` by the latest pause known, and logs a
    /// pause that this daemon found and one that ended.
    fn update(&mut self, limit: &PlanLimit, now: Timestamp, log: &dyn Fn(&str)) {
        let holds = self.until.is_some_and(|until| until > now);
        if holds {
            if !self.holding && !limit.is_met() {
                // A pause that the store holds from before this daemon.
                log(&format!(
                    "sf daemon: the store records a pause for the limit of the plan until {}: \
                     no issue is claimed and no stage that runs a session starts before then \
                     (8.3)",
                    when(self.until.unwrap_or(now)),
                ));
            }
            limit.hold();
        } else if limit.lift() {
            log(&format!(
                "sf daemon: the pause for the limit of the plan ended at {}, and the stages \
                 that it held start again, each with a fresh session (8.3)",
                when(self.until.unwrap_or(now)),
            ));
        }
        self.holding = holds;
    }

    /// Whether the pause holds: no issue is claimed, and no stage that runs
    /// a session starts (8.3). A report of `limit` that came since the last
    /// read holds it too, before the next read takes it in.
    pub(super) fn holds(&self, limit: &PlanLimit) -> bool {
        self.holding || limit.is_met()
    }

    /// The time until which the pause holds, where it holds.
    pub(super) fn until(&self) -> Option<Timestamp> {
        self.until.filter(|_| self.holding)
    }

    fn extend(&mut self, until: Timestamp) {
        self.until = Some(self.until.map_or(until, |known| known.max(until)));
    }

    /// Logs `line`, of a read or a write of the store that failed, unless
    /// the last one failed with the same line.
    fn failed_once(&mut self, line: String, log: &dyn Fn(&str)) {
        if self.failed.as_ref() != Some(&line) {
            log(&line);
            self.failed = Some(line);
        }
    }
}

/// The time until which `rejection`, taken in at `now`, holds the pause,
/// with the reset time that it rests on: [`MARGIN`] after the reset time
/// that the report names, where that is after `now`, and [`NO_RESET`] after
/// `now`, with none, otherwise.
fn until_of(rejection: &Rejection, now: Timestamp) -> (Timestamp, Option<Timestamp>) {
    let millis = |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
    let reset = rejection
        .resets_at
        .map(of_unix_seconds)
        .filter(|reset| *reset > now);
    let until = reset.map_or_else(
        || Timestamp(now.0.saturating_add(millis(NO_RESET))),
        |reset| Timestamp(reset.0.saturating_add(millis(MARGIN))),
    );
    (until, reset)
}

/// A time in Unix seconds, as the provider gives a reset time.
fn of_unix_seconds(seconds: u64) -> Timestamp {
    Timestamp(seconds.saturating_mul(1_000))
}

/// The line that the daemon logs when `rejection` starts a pause until
/// `until`, which rests on the reset time `reset` where it rests on one.
fn started_line(rejection: &Rejection, until: Timestamp, reset: Option<Timestamp>) -> String {
    let reset = match reset {
        Some(reset) => format!(
            "the provider reports that it resets at {}, so dispatch pauses until {}, {} s after \
             it",
            when(reset),
            when(until),
            MARGIN.as_secs(),
        ),
        None => format!(
            "the report names no reset time to come, so dispatch pauses for {} minutes, until {}",
            NO_RESET.as_secs() / 60,
            when(until),
        ),
    };
    format!(
        "sf daemon: the session of stage execution {} of run {} met the limit of the plan \
         (BUD-9): {reset}. Every session that runs is interrupted by the stop sequence, no issue \
         is claimed and no stage that runs a session starts; each stage that was interrupted \
         starts again after the pause with a fresh session, with no round and no failure \
         counted (8.3, AG-12)",
        rejection.activity.seq,
        run_id_text(rejection.activity.run),
    )
}

/// The line that the daemon logs of the run `run`, of the issue `target`,
/// whose session the pause interrupted at the stage `stage`.
pub(super) fn interrupted_line(target: &str, run: RunId, stage: &str) -> String {
    format!(
        "sf daemon: the session of run {} of {target} was interrupted by the pause for the limit \
         of the plan. The run keeps the stage `{stage}`, which starts again with a fresh session \
         after the pause, with no round and no failure counted (8.3)",
        run_id_text(run),
    )
}

/// `at` as an ISO 8601 time.
pub(super) fn when(at: Timestamp) -> String {
    factory_github::app::iso(system_time_of(at))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use factory_core::engine::ActivityId;
    use serde_json::json;

    use super::*;

    /// 2026-12-15T00:00:00Z, in milliseconds.
    const NOW: u64 = 1_797_292_800_000;

    /// A log that keeps its lines.
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl Log {
        fn line(&self, line: &str) {
            self.0.borrow_mut().push(line.to_owned());
        }

        fn take(&self) -> Vec<String> {
            self.0.take()
        }
    }

    fn rejection(resets_at: Option<u64>) -> Rejection {
        Rejection {
            activity: ActivityId {
                run: RunId(7),
                seq: 3,
            },
            resets_at,
            info: json!({"status": "rejected"}),
        }
    }

    /// 8.3: the reported reset time and the margin after it; a report with
    /// no reset time, or one that is not after the report, holds for the
    /// fixed time.
    #[test]
    fn a_pause_holds_past_the_reset_time_or_for_the_fixed_time_without_one() {
        let now = Timestamp(NOW);
        let hour = NOW / 1_000 + 3_600;
        let reset = Timestamp(hour * 1_000);
        assert_eq!(
            until_of(&rejection(Some(hour)), now),
            (Timestamp(hour * 1_000 + 60_000), Some(reset))
        );
        let fixed = (Timestamp(NOW + 30 * 60 * 1_000), None);
        assert_eq!(until_of(&rejection(None), now), fixed);
        assert_eq!(until_of(&rejection(Some(NOW / 1_000)), now), fixed);
        assert_eq!(until_of(&rejection(Some(NOW / 1_000 - 5)), now), fixed);

        let line = |seconds: Option<u64>| {
            let (until, reset) = until_of(&rejection(seconds), now);
            started_line(&rejection(seconds), until, reset)
        };
        assert!(line(Some(hour)).contains(
            "resets at 2026-12-15T01:00:00Z, so dispatch pauses until 2026-12-15T01:01:00Z, 60 s \
             after it"
        ));
        let none = "names no reset time to come, so dispatch pauses for 30 minutes, until \
                    2026-12-15T00:30:00Z";
        assert!(line(None).contains(none));
        assert!(line(Some(NOW / 1_000 - 5)).contains(none));
    }

    /// 8.3: a pause holds `limit` until its time, a later one makes it hold
    /// longer, and the first update after it lifts `limit` and logs the end
    /// once.
    #[test]
    fn a_pause_holds_until_its_time_and_then_lifts_once() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let limit = PlanLimit::default();
        let mut plan = Plan::default();
        plan.update(&limit, Timestamp(NOW), &log_line);
        assert!(!plan.holds(&limit) && !limit.is_met());
        assert!(log.take().is_empty());

        // As a report holds it: the start was logged with the report.
        limit.hold();
        plan.extend(Timestamp(NOW + 1_000));
        plan.update(&limit, Timestamp(NOW), &log_line);
        assert!(plan.holds(&limit) && limit.is_met());
        assert!(log.take().is_empty());
        plan.extend(Timestamp(NOW + 500));
        plan.update(&limit, Timestamp(NOW + 999), &log_line);
        assert!(plan.holds(&limit));
        assert_eq!(plan.until(), Some(Timestamp(NOW + 1_000)));

        plan.update(&limit, Timestamp(NOW + 1_000), &log_line);
        assert!(!plan.holds(&limit) && !limit.is_met());
        assert_eq!(plan.until(), None);
        let lines = log.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("ended at 2026-12-15T00:00:01Z"),
            "{lines:?}"
        );
        plan.update(&limit, Timestamp(NOW + 2_000), &log_line);
        assert!(log.take().is_empty());
    }

    /// 8.3, 8.4: a daemon that starts during a pause that the store holds
    /// holds `limit` and logs it once.
    #[test]
    fn a_pause_of_the_store_is_found_by_a_daemon_that_starts() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let limit = PlanLimit::default();
        let mut plan = Plan::default();
        plan.extend(Timestamp(NOW + 60_000));
        plan.update(&limit, Timestamp(NOW), &log_line);
        plan.update(&limit, Timestamp(NOW + 1), &log_line);
        assert!(plan.holds(&limit) && limit.is_met());
        let lines = log.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains(
                "the store records a pause for the limit of the plan until 2026-12-15T00:01:00Z"
            ),
            "{lines:?}"
        );
    }

    /// A report that the daemon has not taken keeps `limit` held, past any
    /// time that it knows.
    #[test]
    fn a_report_not_yet_taken_keeps_the_pause() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let limit = PlanLimit::default();
        let mut plan = Plan::default();
        limit.report(rejection(None));
        assert!(plan.holds(&limit), "before any read");
        plan.update(&limit, Timestamp(NOW), &log_line);
        assert!(plan.holds(&limit) && limit.is_met());
        assert_eq!(limit.take().len(), 1);
        plan.update(&limit, Timestamp(NOW), &log_line);
        assert!(!plan.holds(&limit) && !limit.is_met());
        assert_eq!(log.take().len(), 1, "the end, logged once");
    }

    /// A read or a write of the store that fails is logged once for as long
    /// as it fails in the same way, and again where it fails in another.
    #[test]
    fn a_failure_of_the_store_is_logged_once_for_each_failure() {
        let log = Log::default();
        let log_line = |line: &str| log.line(line);
        let mut plan = Plan::default();
        plan.failed_once("a".to_owned(), &log_line);
        plan.failed_once("a".to_owned(), &log_line);
        plan.failed_once("b".to_owned(), &log_line);
        assert_eq!(log.take(), ["a", "b"]);
    }
}
