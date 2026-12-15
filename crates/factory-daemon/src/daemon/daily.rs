//! The daily limits of section 14, which pause dispatch until the next UTC
//! day (BUD-2, 8.3).
//!
//! On each dispatch the spend of the UTC day of the daemon's clock is summed
//! from the `spend` table for each repository (BUD-4, ORCH-6), the clock
//! that stamps those rows. A repository whose spend reaches
//! `[limits.daily] per_repository_usd` less its headroom (BUD-1) is held, and
//! every repository is held where the spend of all of them together reaches
//! `global_usd` less its headroom. The start of each hold is logged once. No
//! issue of a held repository is claimed, and no stage of it that runs an
//! agent session starts (`Stage::runs_session`); a session that runs
//! finishes its stage, and the stages that the host runs alone go on. The
//! store holds the spend, so a daemon that starts in the pause finds it
//! again on its first dispatch. The first dispatch of the next UTC day finds
//! no spend that reaches a limit, which ends each hold with no command, and
//! logs it.

use std::collections::BTreeSet;

use factory_core::config::DailyLimits;
use factory_core::engine::{RepoId, Timestamp};
use factory_store::{SqliteStore, Store as _};

use crate::run::system_time_of;
use crate::session::{micro_usd, micro_usd_threshold};

/// The milliseconds of a day, in which [`Timestamp`] counts.
const DAY_MILLIS: u64 = 86_400_000;

/// What the dispatches of one daemon keep of the daily limits: what the
/// spend that the last read summed held.
#[derive(Debug, Default)]
pub(super) struct Daily {
    /// Whether the spend of every repository together reached the global
    /// limit.
    global: bool,
    /// The repositories whose spend reached the limit of a repository.
    repositories: BTreeSet<RepoId>,
    /// The line last logged of a read that failed.
    failed: Option<String>,
}

impl Daily {
    /// Sums the spend of the UTC day of `now` from `store`, holds what it
    /// reaches of `limits`, and logs with `log` each hold that starts or
    /// ends, naming a repository by `name`. A read that fails leaves the
    /// holds as the last read left them, and is logged once for as long as
    /// it fails in the same way.
    pub(super) fn read(
        &mut self,
        store: &SqliteStore,
        limits: &DailyLimits,
        now: Timestamp,
        name: &dyn Fn(RepoId) -> String,
        log: &dyn Fn(&str),
    ) {
        let day = now.0 / DAY_MILLIS;
        let from = Timestamp(day * DAY_MILLIS);
        let to = Timestamp((day + 1) * DAY_MILLIS);
        match store.spend_by_repository(from, to) {
            Ok(spent) => {
                self.failed = None;
                self.update(&spent, limits, day, name, log);
            }
            Err(error) => self.unreadable(
                format!(
                    "sf daemon: the spend of the UTC day {} cannot be read, so the daily limits \
                     hold what the last read found (BUD-2): {error}",
                    date(day),
                ),
                log,
            ),
        }
    }

    /// Logs `line`, of a read that failed, unless the last read failed with
    /// the same line.
    fn unreadable(&mut self, line: String, log: &dyn Fn(&str)) {
        if self.failed.as_ref() != Some(&line) {
            log(&line);
            self.failed = Some(line);
        }
    }

    /// Takes in `spent`, the spend of each repository on the UTC `day` in
    /// millionths of a dollar, as [`Daily::read`] says.
    fn update(
        &mut self,
        spent: &[(RepoId, u64)],
        limits: &DailyLimits,
        day: u64,
        name: &dyn Fn(RepoId) -> String,
        log: &dyn Fn(&str),
    ) {
        let threshold = micro_usd_threshold(limits.per_repository_usd.get());
        let reached: BTreeSet<RepoId> = spent
            .iter()
            .filter(|(_, micro)| *micro >= threshold)
            .map(|(repo, _)| *repo)
            .collect();
        for repo in self.repositories.difference(&reached) {
            log(&format!(
                "sf daemon: the UTC day {} began, and the daily limit no longer pauses the \
                 dispatch of {} (BUD-2)",
                date(day),
                name(*repo),
            ));
        }
        for (repo, micro) in spent {
            if reached.contains(repo) && !self.repositories.contains(repo) {
                log(&format!(
                    "sf daemon: {} spent ${} on the UTC day {}, which reaches its daily limit of \
                     ${} less the headroom of BUD-1. Until the next UTC day no issue of it is \
                     claimed and no stage of it that runs a session starts; a session that runs \
                     finishes its stage, and every other repository is dispatched (BUD-2, 8.3)",
                    name(*repo),
                    dollars(*micro),
                    date(day),
                    dollars(micro_usd(limits.per_repository_usd.get())),
                ));
            }
        }
        self.repositories = reached;
        let total: u64 = spent.iter().map(|(_, micro)| micro).sum();
        let global = total >= micro_usd_threshold(limits.global_usd.get());
        if global && !self.global {
            log(&format!(
                "sf daemon: the repositories spent ${} together on the UTC day {}, which reaches \
                 the global daily limit of ${} less the headroom of BUD-1. Until the next UTC \
                 day no issue is claimed and no stage that runs a session starts in any \
                 repository; a session that runs finishes its stage (BUD-2, 8.3)",
                dollars(total),
                date(day),
                dollars(micro_usd(limits.global_usd.get())),
            ));
        } else if !global && self.global {
            log(&format!(
                "sf daemon: the UTC day {} began, and the global daily limit no longer pauses \
                 the dispatch of every repository (BUD-2)",
                date(day),
            ));
        }
        self.global = global;
    }

    /// Whether a daily limit holds the repository `repo`: no issue of it is
    /// claimed, and no stage of it that runs a session starts (BUD-2).
    pub(super) fn holds(&self, repo: RepoId) -> bool {
        self.global || self.repositories.contains(&repo)
    }
}

/// The UTC `day`, in days since 1970-01-01, as `YYYY-MM-DD`.
fn date(day: u64) -> String {
    let iso = factory_github::app::iso(system_time_of(Timestamp(day * DAY_MILLIS)));
    iso.get(..10).unwrap_or(&iso).to_owned()
}

/// `micro` millionths of a dollar, in dollars, with no trailing zero.
fn dollars(micro: u64) -> String {
    let text = format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use factory_core::config::OperatorConfig;

    use super::*;

    /// 2026-12-15, in days since 1970-01-01.
    const DAY: u64 = 20_802;
    const FIRST: RepoId = RepoId(1);
    const SECOND: RepoId = RepoId(2);

    /// A log that keeps its lines.
    #[derive(Default)]
    struct Log(RefCell<Vec<String>>);

    impl Log {
        fn take(&self) -> Vec<String> {
            self.0.take()
        }
    }

    /// The daily limits of `text`, a table `[limits.daily]`.
    fn limits(text: &str) -> DailyLimits {
        let file = format!(
            "schema_version = 1\ndata_dir = \"/d\"\n[sandbox]\nlevel = \"hardened\"\n\
             [limits.daily]\n{text}"
        );
        OperatorConfig::parse(file.as_bytes()).unwrap().limits.daily
    }

    fn name(repo: RepoId) -> String {
        format!("o/r{}", repo.0)
    }

    /// Updates `daily` with `spent` on `day`, and the lines that it logged.
    fn update(
        daily: &mut Daily,
        spent: &[(RepoId, u64)],
        limits: &DailyLimits,
        day: u64,
    ) -> Vec<String> {
        let log = Log::default();
        daily.update(spent, limits, day, &name, &|line| {
            log.0.borrow_mut().push(line.to_owned());
        });
        log.take()
    }

    /// A read that fails is logged once for as long as it fails in the same
    /// way, and keeps the holds that the last read found.
    #[test]
    fn a_failed_read_is_logged_once_and_keeps_the_holds() {
        let limits = limits("per_repository_usd = 1.0\n");
        let mut daily = Daily::default();
        update(&mut daily, &[(FIRST, 1_000_000)], &limits, DAY);
        let log = Log::default();
        let line = |line: &str| log.0.borrow_mut().push(line.to_owned());
        daily.unreadable("locked".to_owned(), &line);
        daily.unreadable("locked".to_owned(), &line);
        daily.unreadable("gone".to_owned(), &line);
        assert_eq!(log.take(), ["locked", "gone"]);
        assert!(daily.holds(FIRST));
    }

    #[test]
    fn the_utc_day_and_the_dollars_are_written_as_the_log_names_them() {
        assert_eq!(date(DAY), "2026-12-15");
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(dollars(100_000_000), "100");
        assert_eq!(dollars(1_600), "0.0016");
        assert_eq!(dollars(90_500_000), "90.5");
        assert_eq!(dollars(0), "0");
    }

    /// BUD-1, BUD-2: a repository is held from its limit less 10%, and the
    /// other is not; the start is logged once for the day, however much more
    /// the repository spends.
    #[test]
    fn a_repository_is_held_from_its_limit_less_the_headroom() {
        let limits = limits("per_repository_usd = 1.0\nglobal_usd = 10.0\n");
        let mut daily = Daily::default();

        let lines = update(&mut daily, &[(FIRST, 899_999), (SECOND, 1)], &limits, DAY);
        assert!(lines.is_empty(), "{lines:?}");
        assert!(!daily.holds(FIRST));

        let lines = update(&mut daily, &[(FIRST, 900_000), (SECOND, 1)], &limits, DAY);
        assert!(daily.holds(FIRST));
        assert!(!daily.holds(SECOND));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("o/r1 spent $0.9 on the UTC day 2026-12-15"));
        assert!(lines[0].contains("its daily limit of $1"));
        assert!(lines[0].contains("BUD-2"));

        let lines = update(&mut daily, &[(FIRST, 5_000_000)], &limits, DAY);
        assert!(lines.is_empty(), "{lines:?}");
        assert!(daily.holds(FIRST));
    }

    /// BUD-2: the spend of every repository together holds every one of
    /// them at the global limit less 10%, each below its own; logged once.
    #[test]
    fn the_global_limit_holds_every_repository() {
        let limits = limits("per_repository_usd = 1.0\nglobal_usd = 1.5\n");
        let mut daily = Daily::default();

        let lines = update(
            &mut daily,
            &[(FIRST, 700_000), (SECOND, 649_999)],
            &limits,
            DAY,
        );
        assert!(lines.is_empty(), "{lines:?}");

        let lines = update(
            &mut daily,
            &[(FIRST, 700_000), (SECOND, 650_000)],
            &limits,
            DAY,
        );
        assert!(daily.holds(FIRST));
        assert!(daily.holds(SECOND));
        assert!(daily.holds(RepoId(3)), "a repository that spent nothing");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("$1.35 together on the UTC day 2026-12-15"));
        assert!(lines[0].contains("the global daily limit of $1.5"));

        let lines = update(
            &mut daily,
            &[(FIRST, 700_000), (SECOND, 700_000)],
            &limits,
            DAY,
        );
        assert!(lines.is_empty(), "{lines:?}");
    }

    /// BUD-2: the next UTC day ends each hold with no command, which is
    /// logged once for each; a daemon that starts in a pause, with nothing
    /// kept, finds it again from the spend.
    #[test]
    fn the_next_utc_day_ends_every_hold() {
        let limits = limits("per_repository_usd = 1.0\nglobal_usd = 1.5\n");
        let mut daily = Daily::default();
        update(
            &mut daily,
            &[(FIRST, 1_000_000), (SECOND, 500_000)],
            &limits,
            DAY,
        );
        assert!(daily.holds(SECOND), "globally");

        let lines = update(&mut daily, &[], &limits, DAY + 1);
        assert!(!daily.holds(FIRST));
        assert!(!daily.holds(SECOND));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| line.contains("UTC day 2026-12-16 began"))
        );
        assert!(lines.iter().any(|line| line.contains("o/r1")));
        assert!(lines.iter().any(|line| line.contains("every repository")));

        let lines = update(&mut daily, &[], &limits, DAY + 1);
        assert!(lines.is_empty(), "{lines:?}");

        let mut started = Daily::default();
        let lines = update(&mut started, &[(FIRST, 1_000_000)], &limits, DAY);
        assert!(started.holds(FIRST));
        assert_eq!(lines.len(), 1, "{lines:?}");
    }
}
