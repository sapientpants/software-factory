//! The dashboard issue of each repository and the nudge of PR-3 (15.5,
//! 8.5), at the end of every tick.
//!
//! - **The body.** Each tick gathers a [`View`] of each repository of
//!   `[[repository]]` whose id a list has read: the enforcement mode that
//!   the store records, the sandbox level and whether the daemon dispatches
//!   (SEC-7), why its dispatch pauses, its non-terminal runs with the
//!   titles that their claims read, the runs that wait on a human with
//!   their age where a record holds it, its queue, and its spend on the UTC
//!   day before. The body that [`dashboard::body`] makes of it goes the way
//!   of every text, with the search of the literal-token scan and the
//!   encoder (SEC-13, GH-5a).
//! - **The write** (15.5, 8.5, 18.1). Where the body differs from the body
//!   of the last write that the table `dashboards` holds as done, the write
//!   is recorded as pending before it is sent and as done once GitHub took
//!   it. The issue is edited in place where the store knows its number.
//!   Where it does not, as after a restart with an empty store, the lookup
//!   of 8.5 lists the issues that the App created for the marker of the
//!   body's first line, and edits the oldest that it finds. Where it finds
//!   none, the issue is created with no label, so that it is no work item
//!   (5.2), and pinned (P-56). A pending create that the lookup does not
//!   find makes no second create until [`dashboard::CREATE_LAG`] has passed
//!   since it was recorded, since a new issue reached the list some seconds
//!   after its create (P-56): a daemon killed after GitHub took the create
//!   leaves one issue. A write that fails is logged once for as long as it
//!   fails in the same way, and the next tick writes again.
//! - **The nudge** (PR-3). A run in `human_review` whose pull request was
//!   last marked ready [`dashboard::NUDGE_AFTER`] ago, with no review by a
//!   User submitted since, is due its nudge: a comment on the dashboard
//!   issue that mentions the approver, whose first line is the marker of
//!   its pull request. The comment is looked up among those of the App on
//!   the dashboard issue before it is posted, so that a pull request is
//!   nudged once, across restarts and with an empty store alike, and never
//!   again: the daemon keeps it as settled, as it keeps one that a review
//!   reached in time.

use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use factory_core::dashboard::{self, Active, Part, Sandbox, View, Waiting};
use factory_core::engine::{RepoId, RunId, Stage, Timestamp};
use factory_core::readiness::AccountKind;
use factory_github::app::Repository;
use factory_github::dashboard::Made;
use factory_github::gateway::{Error, Priority, Scope};
use factory_github::text::{Surface, Text};
use factory_store::{DashboardRow, RunRow, Store as _};
use serde_json::Value;

use super::Dispatch;
use crate::failpoint;
use crate::run::{self, run_id_text, timestamp_of};

/// The writes of a dashboard belong to no run and are state transitions
/// (GH-15).
const SCOPE: Scope = Scope::none(Priority::Transition);

/// What one repository brings to its dashboard from the daemon's ticks.
pub(super) struct Repo {
    pub repository: Repository,
    pub id: RepoId,
    /// The issues that the dispatch may claim, in the order of 5.3.
    pub queue: Vec<u64>,
    /// Why its dispatch pauses.
    pub paused: Vec<String>,
}

/// What the ticks of one daemon keep of the dashboards and the nudges.
#[derive(Debug, Default)]
pub(super) struct Boards {
    /// The time at which each pull request of a run in `human_review` was
    /// last marked ready, by its repository and its number, as its events
    /// gave it. A pull request whose events hold no such event yet is read
    /// again on the next tick, and one whose run left `human_review` is
    /// forgotten, so that it is read again once it is ready again.
    ready: HashMap<RepoId, HashMap<u64, Timestamp>>,
    /// The pull requests that are nudged: by this daemon, or by one before
    /// it, as the dashboard issue showed. PR-3 nudges one once.
    settled: HashSet<(RepoId, u64)>,
    /// The pull requests that a review reached since they were marked ready
    /// at the time given, which are not due a nudge until they are marked
    /// ready again.
    reviewed: HashMap<(RepoId, u64), Timestamp>,
    /// The repositories whose dashboard issue the lookup of 8.5 has been
    /// made for, so that the dispatch knows the issue before it claims.
    looked_up: HashSet<RepoId>,
    /// The number of the dashboard issue of each repository, as the last
    /// write found it, which the dispatch never claims (5.2).
    numbers: HashMap<RepoId, u64>,
    /// The line last logged of each repository whose write failed or waits.
    logged: HashMap<RepoId, String>,
}

impl Boards {
    /// Whether `number` is the dashboard issue of `repo`, which the
    /// dispatch passes over.
    pub(super) fn is_dashboard(&self, repo: RepoId, number: u64) -> bool {
        self.numbers.get(&repo) == Some(&number)
    }

    /// Learns the number of the dashboard issue of `repo`, which is
    /// `repository`, where no write of this daemon found it yet: from the
    /// store, and where it holds none, as with an empty store, by the lookup
    /// of 8.5, once for each daemon. So the dispatch knows the issue before
    /// it claims one of the repository (5.2).
    ///
    /// # Errors
    ///
    /// Where the lookup fails; the next dispatch makes it again.
    pub(super) async fn know(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: RepoId,
        repository: &Repository,
    ) -> Result<(), Error> {
        if self.numbers.contains_key(&repo) {
            return Ok(());
        }
        if let Ok(Some(DashboardRow {
            issue: Some(number),
            ..
        })) = dispatch.store.dashboard(repo)
        {
            self.numbers.insert(repo, number);
            return Ok(());
        }
        if self.looked_up.contains(&repo) {
            return Ok(());
        }
        if let Some(found) = dispatch.app.find_dashboard(repository).await? {
            self.numbers.insert(repo, found.number);
        }
        self.looked_up.insert(repo);
        Ok(())
    }

    /// Writes the dashboard of each of `repos`, and makes each nudge that is
    /// due, at `now`. `refused` is why the daemon dispatches nothing, where
    /// it does not (SEC-7).
    pub(super) async fn update(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repos: Vec<Repo>,
        refused: Option<&str>,
        now: SystemTime,
    ) {
        let Ok(runs) = dispatch.store.active_runs() else {
            // The tick logged that the store cannot be read.
            return;
        };
        let at = timestamp_of(now);
        for repo in repos {
            // A lookup that fails is made again by the write, which logs it.
            let _ = self.know(dispatch, repo.id, &repo.repository).await;
            let mine: Vec<&RunRow> = runs
                .iter()
                .filter(|row| row.issue.repo == repo.id)
                .collect();
            self.note_ready(dispatch, &repo, &mine).await;
            let view = self.view(dispatch, &repo, &mine, refused, at);
            let written = self.write(dispatch, &repo, &view, at).await;
            if written {
                self.nudge(dispatch, &repo, &mine, at).await;
            }
        }
    }

    /// When the pull request `pull` of `repo` was last marked ready, as a
    /// read of this daemon found it while its run is in `human_review`.
    fn ready_of(&self, repo: RepoId, pull: u64) -> Option<Timestamp> {
        self.ready.get(&repo)?.get(&pull).copied()
    }

    /// Reads, of each run of `rows` in `human_review`, when its pull
    /// request was last marked ready, where no read of this daemon did.
    async fn note_ready(&mut self, dispatch: &Dispatch<'_, '_>, repo: &Repo, rows: &[&RunRow]) {
        let reviewing: HashSet<u64> = rows.iter().filter_map(|row| in_review(row)).collect();
        self.ready
            .entry(repo.id)
            .or_default()
            .retain(|pull, _| reviewing.contains(pull));
        for &pull in &reviewing {
            if self.ready_of(repo.id, pull).is_some() {
                continue;
            }
            if self.settled.contains(&(repo.id, pull)) {
                continue;
            }
            match dispatch.app.ready_since(&repo.repository, pull).await {
                Ok(ready) => {
                    if let Some(ready) = ready {
                        self.ready
                            .entry(repo.id)
                            .or_default()
                            .insert(pull, timestamp_of(ready));
                    }
                }
                Err(error) => self.log_once(
                    dispatch,
                    repo.id,
                    format!(
                        "sf daemon: when the pull request #{pull} of {} was marked ready cannot \
                         be read, and the next tick reads again: {error} (PR-3)",
                        repo.repository
                    ),
                ),
            }
        }
    }

    /// The view of the dashboard of `repo`, whose non-terminal runs are
    /// `rows`, at `now`.
    fn view(
        &self,
        dispatch: &Dispatch<'_, '_>,
        repo: &Repo,
        rows: &[&RunRow],
        refused: Option<&str>,
        now: Timestamp,
    ) -> View {
        let store = dispatch.store;
        let mode = store
            .mode(repo.id)
            .ok()
            .flatten()
            .map(|record| record.mode.key().to_owned());
        let (from, to) = dashboard::yesterday(now);
        let spend_yesterday = store
            .spend_by_repository(from, to)
            .ok()
            .map(|sums| dashboard::spend_of(&sums, repo.id));
        let active = rows
            .iter()
            .map(|row| Active {
                issue: row.issue.number,
                title: title(row),
                stage: row.stage.name().to_owned(),
                pull_request: row.pull_request,
                claimed_at: row.claimed_at,
            })
            .collect();
        let waiting = rows
            .iter()
            .filter_map(|row| {
                let wait = dashboard::wait_of(row.stage, row.engine.rest.as_ref())?;
                // Only a review has a record of when the wait began.
                let since = in_review(row).and_then(|pull| self.ready_of(repo.id, pull));
                Some(Waiting {
                    issue: row.issue.number,
                    pull_request: row.pull_request,
                    wait,
                    since,
                })
            })
            .collect();
        let mut paused = repo.paused.clone();
        if let Some(stop) = dispatch.switch.view().stop {
            paused.push(format!(
                "the kill switch holds the dispatch: it is {} (13.7)",
                stop.stopped.key()
            ));
        }
        if let Some(stop) = dispatch.stops.stop_of(&repo.repository) {
            paused.push(format!("{} (13.7)", stop.text()));
        }
        View {
            repository: repo.repository.to_string(),
            mode,
            sandbox: Sandbox {
                level: level(dispatch.config.sandbox.level).to_owned(),
                refused: refused.map(str::to_owned),
            },
            paused,
            active,
            // 5.2: the dashboard issue is no work item, whatever its labels.
            queue: repo
                .queue
                .iter()
                .copied()
                .filter(|number| !self.is_dashboard(repo.id, *number))
                .collect(),
            waiting,
            spend_yesterday,
        }
    }

    /// Writes the body of `view` to the dashboard issue of `repo` where it
    /// differs from the last write, and says whether the issue holds it.
    async fn write(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: &Repo,
        view: &View,
        now: Timestamp,
    ) -> bool {
        let text = text(&dashboard::body(view, now));
        let body = match text.written(dispatch.app.scan(), Surface::Dashboard) {
            Ok(body) => body,
            Err(error) => {
                self.log_once(dispatch, repo.id, failed_line(&repo.repository, &error));
                return false;
            }
        };
        let store = dispatch.store;
        let last = match store.dashboard(repo.id) {
            Ok(last) => last,
            Err(error) => {
                self.log_once(
                    dispatch,
                    repo.id,
                    format!(
                        "sf daemon: the dashboard of {} is not written, since the store cannot \
                         be read: {error} (15.5)",
                        repo.repository
                    ),
                );
                return false;
            }
        };
        if let Some(DashboardRow {
            issue: Some(number),
            body: written,
            pending: false,
            ..
        }) = &last
        {
            self.numbers.insert(repo.id, *number);
            if *written == body {
                return true;
            }
        }
        // A create that may have reached GitHub, and when it was recorded.
        let creating = match &last {
            Some(DashboardRow {
                issue: None,
                recorded_at,
                ..
            }) => Some(*recorded_at),
            _ => None,
        };
        let issue = last.as_ref().and_then(|row| row.issue);
        match self
            .deliver(dispatch, repo, (issue, creating), &text, &body, now)
            .await
        {
            Ok(Some(number)) => {
                self.numbers.insert(repo.id, number);
                self.logged.remove(&repo.id);
                true
            }
            Ok(None) => false,
            Err(error) => {
                self.log_once(dispatch, repo.id, failed_line(&repo.repository, &error));
                false
            }
        }
    }

    /// Delivers the write of `body`, the text `text` as written, to the
    /// dashboard issue of `repo`, the issue `issue` where the store knows it,
    /// after a create recorded at `creating` where one has no result. The
    /// number of the issue that holds it, or `None` where a create waits
    /// for the lag of the lookup.
    async fn deliver(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: &Repo,
        (issue, creating): (Option<u64>, Option<Timestamp>),
        text: &Text,
        body: &str,
        now: Timestamp,
    ) -> Result<Option<u64>, Error> {
        let (app, store) = (dispatch.app, dispatch.store);
        let record = |issue: Option<u64>, pending: bool, at: Timestamp| {
            store
                .record_dashboard(
                    repo.id,
                    &DashboardRow {
                        issue,
                        body: body.to_owned(),
                        pending,
                        recorded_at: at,
                    },
                )
                .map_err(|error| Error::Invalid(format!("the store: {error}")))
        };
        record(issue, true, creating.unwrap_or(now))?;
        let number = match issue {
            Some(number) => {
                app.edit_dashboard(SCOPE, &repo.repository, number, text)
                    .await?;
                number
            }
            None => match app.find_dashboard(&repo.repository).await? {
                Some(found) => {
                    app.edit_dashboard(SCOPE, &repo.repository, found.number, text)
                        .await?;
                    // A daemon killed between the create and the pin: the
                    // pin is made again, which leaves a pinned issue pinned.
                    if creating.is_some() {
                        self.pin(dispatch, repo, &found).await;
                    }
                    found.number
                }
                None => {
                    if let Some(at) = creating
                        && now.0 < at.0.saturating_add(dashboard::CREATE_LAG)
                    {
                        self.log_once(
                            dispatch,
                            repo.id,
                            format!(
                                "sf daemon: a create of the dashboard issue of {} that has no \
                                 result is not listed yet, so none is created before {} \
                                 (8.5, P-56)",
                                repo.repository,
                                dashboard::minute(Timestamp(
                                    at.0.saturating_add(dashboard::CREATE_LAG)
                                )),
                            ),
                        );
                        return Ok(None);
                    }
                    record(None, true, now)?;
                    let made = app.create_dashboard(SCOPE, &repo.repository, text).await?;
                    failpoint::hit("dashboard-created");
                    record(Some(made.number), true, now)?;
                    self.pin(dispatch, repo, &made).await;
                    (dispatch.log)(&format!(
                        "sf daemon: the dashboard issue of {} is #{} (15.5)",
                        repo.repository, made.number
                    ));
                    made.number
                }
            },
        };
        record(Some(number), false, now)?;
        Ok(Some(number))
    }

    /// Pins the dashboard issue `made` of `repo` (15.5, P-56). A pin that
    /// GitHub refuses, as where the repository has as many pinned issues as
    /// it allows, is logged, and the operator pins the issue.
    async fn pin(&self, dispatch: &Dispatch<'_, '_>, repo: &Repo, made: &Made) {
        if let Err(error) = dispatch
            .app
            .pin_issue(SCOPE, &repo.repository, &made.node_id)
            .await
        {
            (dispatch.log)(&format!(
                "sf daemon: the dashboard issue #{} of {} is not pinned, and the operator pins \
                 it: {error} (15.5)",
                made.number, repo.repository
            ));
        }
    }

    /// Makes the nudge of PR-3 of each run of `rows` that is due it at
    /// `now`, on the dashboard issue of `repo`.
    async fn nudge(
        &mut self,
        dispatch: &Dispatch<'_, '_>,
        repo: &Repo,
        rows: &[&RunRow],
        now: Timestamp,
    ) {
        let Some(&board) = self.numbers.get(&repo.id) else {
            return;
        };
        for row in rows {
            let Some(pull) = in_review(row) else {
                continue;
            };
            let key = (repo.id, pull);
            if self.settled.contains(&key) {
                continue;
            }
            let Some(ready) = self.ready_of(repo.id, pull) else {
                continue;
            };
            // Not yet due, or reviewed since it was last marked ready: no
            // read of its reviews is made.
            if !dashboard::waited(ready, now) {
                continue;
            }
            if self.reviewed.get(&key) == Some(&ready) {
                continue;
            }
            match self
                .nudge_one(dispatch, repo, (row, pull, board), ready, now)
                .await
            {
                Ok(Nudge::Made) => {
                    self.settled.insert(key);
                }
                Ok(Nudge::Reviewed) => {
                    self.reviewed.insert(key, ready);
                }
                Err(error) => self.log_once(
                    dispatch,
                    repo.id,
                    format!(
                        "sf daemon: the nudge of the pull request #{pull} of {} is not made, and \
                         the next tick tries again: {error} (PR-3)",
                        repo.repository
                    ),
                ),
            }
        }
    }

    /// Makes the nudge of the pull request `pull` of the run of `row`, on
    /// the dashboard issue `board`, where no review reached it since
    /// `ready` and the dashboard issue holds no nudge of it: what came of
    /// it.
    async fn nudge_one(
        &self,
        dispatch: &Dispatch<'_, '_>,
        repo: &Repo,
        (row, pull, board): (&RunRow, u64, u64),
        ready: Timestamp,
        now: Timestamp,
    ) -> Result<Nudge, String> {
        let app = dispatch.app;
        let reviews = app
            .reviews(&repo.repository, pull)
            .await
            .map_err(|error| error.to_string())?;
        // PR-2: a review of an App or a bot is none of a human's.
        let submitted: Vec<Timestamp> = reviews
            .iter()
            .filter(|review| review.author_kind == Some(AccountKind::User))
            .filter_map(|review| review.submitted_at.map(timestamp_of))
            .collect();
        if !dashboard::nudge_due(ready, &submitted, now) {
            return Ok(Nudge::Reviewed);
        }
        if app
            .nudged(&repo.repository, board, pull)
            .await
            .map_err(|error| error.to_string())?
        {
            return Ok(Nudge::Made);
        }
        let approver = run::approver(&row.snapshot)?;
        let text = Text::new(dashboard::nudge(
            pull,
            row.issue.number,
            &approver.login,
            ready,
        ));
        app.comment(SCOPE, &repo.repository, board, &text)
            .await
            .map_err(|error| error.to_string())?;
        (dispatch.log)(&nudged_line(&repo.repository, row.id, pull, board));
        Ok(Nudge::Made)
    }

    /// Logs `line` for `repo`, where it is not the line last logged of it.
    fn log_once(&mut self, dispatch: &Dispatch<'_, '_>, repo: RepoId, line: String) {
        if self.logged.get(&repo) != Some(&line) {
            (dispatch.log)(&line);
            self.logged.insert(repo, line);
        }
    }
}

/// What came of a nudge that was due by the time alone (PR-3).
enum Nudge {
    /// It is made, by this daemon or by one before it.
    Made,
    /// A review by a User reached the pull request since it was marked
    /// ready.
    Reviewed,
}

/// The pull request of the run of `row`, where the run is in
/// `human_review`: the one that may be due a nudge (PR-3).
fn in_review(row: &RunRow) -> Option<u64> {
    match row.stage {
        Stage::HumanReview => row.pull_request,
        _ => None,
    }
}

/// The line that the daemon logs of a nudge that it made.
fn nudged_line(repository: &Repository, run: RunId, pull: u64, board: u64) -> String {
    format!(
        "sf daemon: run {} of {repository}: its pull request #{pull} has waited for a review \
         for the time of PR-3, and is nudged once on the dashboard issue #{board} (PR-3)",
        run_id_text(run),
    )
}

/// The line that the daemon logs of a write of the dashboard of
/// `repository` that failed.
fn failed_line(repository: &Repository, error: &Error) -> String {
    format!(
        "sf daemon: the dashboard issue of {repository} is not written, and the next tick \
         writes again: {error} (15.5)"
    )
}

/// The text of `parts`: the host's own as it is, and the text of an issue
/// fenced and neutralised (GH-5a).
fn text(parts: &[Part]) -> Text {
    let mut text: Option<Text> = None;
    for part in parts {
        text = Some(match (text, part) {
            (None, Part::Host(host)) => Text::new(host.clone()),
            (Some(text), Part::Host(host)) => text.host(host.clone()),
            (None, Part::Fenced(fenced)) => {
                // A body never starts with such text, so this is none that
                // `dashboard::body` makes; it is refused when written.
                Text::new(String::new()).fenced(fenced.clone(), dashboard::TITLES_CAP)
            }
            (Some(text), Part::Fenced(fenced)) => {
                text.fenced(fenced.clone(), dashboard::TITLES_CAP)
            }
        });
    }
    text.unwrap_or_else(|| Text::new(String::new()))
}

/// The title of the issue of the run of `row`, as its claim read it.
fn title(row: &RunRow) -> String {
    serde_json::from_slice::<Value>(&row.snapshot.bytes)
        .ok()
        .and_then(|value| value["title"]["text"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The key of a sandbox level, as `[sandbox] level` spells it.
const fn level(level: factory_core::config::SandboxLevel) -> &'static str {
    match level {
        factory_core::config::SandboxLevel::None => "none",
        factory_core::config::SandboxLevel::Process => "process",
        factory_core::config::SandboxLevel::Hardened => "hardened",
    }
}
