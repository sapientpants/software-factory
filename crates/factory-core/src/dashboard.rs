//! The dashboard issue of a repository (SPEC 15.5, 8.5, PR-3): what its
//! body holds, the marker by which the factory finds it again, and the nudge
//! of a pull request that waits for its review.
//!
//! Each is a pure function. The daemon gathers a [`View`] of each repository
//! on every tick, from its store and from what it read of GitHub, and writes
//! the [`body`] where it differs from the body that it wrote last. The body
//! is made of [`Part`]s: the host's own text, and the text of an issue,
//! which the outbound encoder fences and neutralises (GH-5a). The body
//! changes only where what it shows changes: a time is a date to the
//! minute, and an age is in whole hours below two days and in whole days
//! from there, so that a run that waits edits the issue once an hour at
//! most.
//!
//! The body starts with [`MARKER`] on its first line, by which the lookup of
//! 8.5 finds the issue again. A nudge of PR-3 is a comment on the dashboard
//! issue whose first line is [`nudge_marker`] of its pull request.

use std::fmt::Write as _;

use crate::engine::{RepoId, Rest, Stage, Timestamp};

/// The first line of the body of a dashboard issue (8.5).
pub const MARKER: &str = "<!-- factory:dashboard v1 -->";

/// The title of a dashboard issue.
pub const TITLE: &str = "Factory dashboard";

/// How long a ready pull request waits without a review before it is
/// nudged (PR-3) *(tunable)*: 3 days, in milliseconds.
pub const NUDGE_AFTER: u64 = 3 * DAY;

/// How long after a create of the dashboard issue that has no result the
/// lookup of 8.5 may still miss the issue that it made *(tunable)*, in
/// milliseconds: a list of a repository's issues first showed a new issue
/// 5.7 to 8.6 s after its create (P-56). Until this time has passed, a
/// lookup that finds nothing makes no second create.
pub const CREATE_LAG: u64 = 60_000;

/// The cap of the fenced block of the titles, with its fence *(tunable)*:
/// 32 KiB. GitHub takes a body of 65,536 characters.
pub const TITLES_CAP: usize = 32_768;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

/// Whether `body` is that of a dashboard issue: its first line is
/// [`MARKER`].
#[must_use]
pub fn is_dashboard(body: &str) -> bool {
    body.lines().next() == Some(MARKER)
}

/// The marker that opens the comment of the nudge of the pull request
/// `pull_request` (PR-3, 8.5).
#[must_use]
pub fn nudge_marker(pull_request: u64) -> String {
    format!("<!-- factory:nudge pull-request {pull_request} -->")
}

/// Whether `body` is that of the nudge of the pull request `pull_request`:
/// its first line is [`nudge_marker`] of it.
#[must_use]
pub fn is_nudge(body: &str, pull_request: u64) -> bool {
    body.lines().next() == Some(nudge_marker(pull_request).as_str())
}

/// Whether the pull request that was last marked ready at `ready_at`, and
/// whose reviews were submitted at `reviews`, is due its nudge at `now`
/// (PR-3): [`NUDGE_AFTER`] has passed since `ready_at`, and no review was
/// submitted at that time or since.
#[must_use]
pub fn nudge_due(ready_at: Timestamp, reviews: &[Timestamp], now: Timestamp) -> bool {
    waited(ready_at, now) && reviews.iter().all(|submitted| submitted.0 < ready_at.0)
}

/// Whether a pull request marked ready at `ready_at` has waited for the
/// time of PR-3 by `now`, [`NUDGE_AFTER`]: before that no read of its
/// reviews is needed.
#[must_use]
pub const fn waited(ready_at: Timestamp, now: Timestamp) -> bool {
    now.0 >= ready_at.0.saturating_add(NUDGE_AFTER)
}

/// The UTC day before the day of `now`, from its first millisecond to the
/// first of the next day: the window of the spend that the body shows.
#[must_use]
pub const fn yesterday(now: Timestamp) -> (Timestamp, Timestamp) {
    let today = now.0 / DAY * DAY;
    (Timestamp(today.saturating_sub(DAY)), Timestamp(today))
}

/// The spend of `repo` among `sums`, each the spend of a repository, in
/// micro-dollars.
#[must_use]
pub fn spend_of(sums: &[(RepoId, u64)], repo: RepoId) -> u64 {
    sums.iter()
        .filter(|(id, _)| *id == repo)
        .map(|(_, micro)| *micro)
        .sum()
}

/// What a run at `stage`, at rest at `rest` where it is, waits on a human
/// for, where it does: a return waits for `sf retry`, a stop for its cause
/// to be removed, and a run in `human_review` for a review.
#[must_use]
pub fn wait_of(stage: Stage, rest: Option<&Rest>) -> Option<Wait> {
    match rest {
        Some(Rest::Returned) => Some(Wait::Returned),
        Some(Rest::Stopped(_)) => Some(Wait::Stopped),
        _ if stage == Stage::HumanReview => Some(Wait::Review),
        _ => None,
    }
}

/// The text of the nudge of the pull request `pull_request` of the issue
/// `issue`, ready since `ready_at`, which mentions `approver` (PR-3). It is
/// the host's own text: the mention is what notifies the approver.
#[must_use]
pub fn nudge(pull_request: u64, issue: u64, approver: &str, ready_at: Timestamp) -> String {
    format!(
        "{}\n@{approver}, the pull request #{pull_request} of issue #{issue} has been ready for \
         review since {} with no review. This is its one nudge (PR-3).\n",
        nudge_marker(pull_request),
        minute(ready_at),
    )
}

/// One part of a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// The host's own text, written as it is.
    Host(String),
    /// The text of an issue, which the encoder fences and neutralises,
    /// capped at [`TITLES_CAP`] with its fence (GH-5a).
    Fenced(String),
}

/// The sandbox level of the daemon, and whether it dispatches (SEC-7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// The level of the operator configuration, by its key.
    pub level: String,
    /// Why the daemon claims no issue and starts no stage, where it does
    /// not.
    pub refused: Option<String>,
}

/// A run that the store holds as non-terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub issue: u64,
    /// The title of the issue as the claim's snapshot holds it.
    pub title: String,
    /// The stage, by its name.
    pub stage: String,
    pub pull_request: Option<u64>,
    pub claimed_at: Timestamp,
}

/// What a run waits on a human for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Its pull request is ready, and waits for a review (12.2).
    Review,
    /// It returned to `implement`, and waits for `sf retry` (ORCH-10).
    Returned,
    /// It stopped in its stage, and waits for the operator to remove the
    /// cause (ORCH-11).
    Stopped,
}

/// An item that waits on a human.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub issue: u64,
    pub pull_request: Option<u64>,
    pub wait: Wait,
    /// Since when it waits, where a record says: for [`Wait::Review`], when
    /// the pull request was last marked ready.
    pub since: Option<Timestamp>,
}

/// What the dashboard of one repository shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// The repository, `owner/name`.
    pub repository: String,
    /// The enforcement mode that the last detection found (4.1), by its key.
    pub mode: Option<String>,
    pub sandbox: Sandbox,
    /// Why the dispatch of the repository pauses, one line each. A reason
    /// can quote the repository, as a fault of its policy does, so the
    /// lines are written as the text of an issue (GH-5a).
    pub paused: Vec<String>,
    /// The non-terminal runs, in the order of their claims.
    pub active: Vec<Active>,
    /// The issues that the dispatch may claim, in the order of 5.3.
    pub queue: Vec<u64>,
    /// The items that wait on a human.
    pub waiting: Vec<Waiting>,
    /// The spend of the repository on the UTC day before `now`, in millionths
    /// of a dollar, where the store could be read.
    pub spend_yesterday: Option<u64>,
}

/// The body of the dashboard issue of `view` at `now`: [`MARKER`], then a
/// section for each item of 15.5 that the daemon knows, and last the
/// reasons why dispatch pauses and the titles of the issues that it names,
/// each as the text of an issue (GH-5a).
#[must_use]
pub fn body(view: &View, now: Timestamp) -> Vec<Part> {
    let mut host = String::new();
    let _ = writeln!(host, "{MARKER}");
    let _ = writeln!(
        host,
        "The factory keeps this issue for {} and edits it in place (15.5). It is no work item, \
         and the factory never claims it.\n",
        view.repository
    );
    let _ = writeln!(host, "## The factory\n");
    let _ = writeln!(
        host,
        "- Enforcement mode: {}",
        view.mode
            .as_deref()
            .map_or_else(|| "not detected yet".to_owned(), |mode| format!("`{mode}`"))
    );
    let _ = match &view.sandbox.refused {
        None => writeln!(
            host,
            "- Sandbox level: `{}`, at which the daemon dispatches",
            view.sandbox.level
        ),
        Some(why) => writeln!(
            host,
            "- Sandbox level: `{}`, at which the daemon dispatches nothing: {why}",
            view.sandbox.level
        ),
    };
    if view.paused.is_empty() {
        let _ = writeln!(host, "- Dispatch: not paused");
    } else {
        let _ = writeln!(
            host,
            "- Dispatch: paused, for the reasons under \"Why dispatch pauses\""
        );
    }
    let _ = match view.spend_yesterday {
        Some(micro) => writeln!(
            host,
            "- Spend on {} (UTC): ${}",
            day(Timestamp(now.0.saturating_sub(DAY))),
            dollars(micro)
        ),
        None => writeln!(host, "- Spend yesterday: the store could not be read"),
    };
    let _ = writeln!(host, "\n## Active runs\n");
    if view.active.is_empty() {
        let _ = writeln!(host, "None.");
    } else {
        let _ = writeln!(host, "| Issue | Stage | Pull request | Claimed |");
        let _ = writeln!(host, "|---|---|---|---|");
        for run in &view.active {
            let _ = writeln!(
                host,
                "| #{} | `{}` | {} | {} |",
                run.issue,
                run.stage,
                pull(run.pull_request),
                minute(run.claimed_at)
            );
        }
    }
    let _ = writeln!(host, "\n## Waiting on a human\n");
    if view.waiting.is_empty() {
        let _ = writeln!(host, "None.");
    } else {
        let _ = writeln!(host, "| Issue | Pull request | Waits for | Age |");
        let _ = writeln!(host, "|---|---|---|---|");
        for item in &view.waiting {
            let what = match item.wait {
                Wait::Review => "a review (12.2)",
                Wait::Returned => "`sf retry` (ORCH-10)",
                Wait::Stopped => "the cause to be removed (ORCH-11)",
            };
            let age = item
                .since
                .map_or_else(|| "not recorded".to_owned(), |since| age(since, now));
            let _ = writeln!(
                host,
                "| #{} | {} | {what} | {age} |",
                item.issue,
                pull(item.pull_request)
            );
        }
    }
    let _ = writeln!(host, "\n## Queue\n");
    if view.queue.is_empty() {
        let _ = writeln!(host, "None.");
    } else {
        let issues: Vec<String> = view
            .queue
            .iter()
            .map(|number| format!("#{number}"))
            .collect();
        let _ = writeln!(host, "{}", issues.join(", "));
    }
    let mut parts = vec![Part::Host(host)];
    if !view.paused.is_empty() {
        parts.push(Part::Host("\n## Why dispatch pauses\n\n".to_owned()));
        let reasons: String = view
            .paused
            .iter()
            .map(|why| format!("{}\n", one_line(why)))
            .collect();
        parts.push(Part::Fenced(reasons));
    }
    if !view.active.is_empty() {
        parts.push(Part::Host(
            "\n## Titles\n\nThe titles of the active runs' issues, as their claims read them:\n\n"
                .to_owned(),
        ));
        let titles: String = view
            .active
            .iter()
            .map(|run| format!("{}: {}\n", run.issue, one_line(&run.title)))
            .collect();
        parts.push(Part::Fenced(titles));
    }
    parts
}

/// The pull request `number` as a cell of a table.
fn pull(number: Option<u64>) -> String {
    number.map_or_else(|| "none".to_owned(), |number| format!("#{number}"))
}

/// `text` on one line: its white space made single spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `micro` millionths of a dollar, in dollars with two decimals.
fn dollars(micro: u64) -> String {
    let cents = micro.saturating_add(5_000) / 10_000;
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// The age of what waits since `since` at `now`: in whole hours below two
/// days, and in whole days from there.
#[must_use]
pub fn age(since: Timestamp, now: Timestamp) -> String {
    let elapsed = now.0.saturating_sub(since.0);
    if elapsed < 2 * DAY {
        let hours = elapsed / HOUR;
        format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
    } else {
        format!("{} days", elapsed / DAY)
    }
}

/// `time` as `YYYY-MM-DD HH:MM UTC`.
#[must_use]
pub fn minute(time: Timestamp) -> String {
    let in_day = time.0 % DAY;
    format!(
        "{} {:02}:{:02} UTC",
        day(time),
        in_day / HOUR,
        in_day % HOUR / 60_000
    )
}

/// The UTC day of `time` as `YYYY-MM-DD`.
#[must_use]
pub fn day(time: Timestamp) -> String {
    // The civil date of a count of days since 1970-01-01, after Howard
    // Hinnant's `civil_from_days`, for days on or after the epoch.
    let days = time.0 / DAY + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
