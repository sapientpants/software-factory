//! What the daemon reads of each repository on a tick, and what it keeps of
//! it from one tick to the next (GH-18, GH-19).
//!
//! - **The poll** (GH-18). Each tick lists the issues of the repository
//!   that changed since the watermark, `GET /repos/{o}/{r}/issues` with
//!   `state=all`, `sort=updated` and `since`, and only those are read
//!   again: an issue that carries `state:ready` is one that the dispatch
//!   may claim, and the run of an issue that the poll lists is read by the
//!   reconcile (7.7). A pull request that the list holds is left out: the
//!   run of one is read on every tick.
//! - **The watermark.** It is the `Date` of GitHub's answer to the first
//!   page of the last list that was read whole, so that it is GitHub's own
//!   clock, and it is kept in memory alone: what the daemon has seen and
//!   not claimed is kept there too, so every start begins with the resync.
//!   The poll asks `since` the watermark set back by [`SETBACK`]: GitHub
//!   gives `updated_at` and `Date` in whole seconds, and a change made in
//!   the second of the answer after it was made is listed by the next poll
//!   whichever side of that second GitHub's `since` compares on. An issue
//!   that a poll lists with the `updated_at` that it had when it was read
//!   already is not read again; an `updated_at` is final once it is older
//!   than the `Date` of the answer that gave it, and only a final one is
//!   kept. A list that fails, or gives no `Date`, leaves the watermark
//!   where it was.
//! - **The resync** (GH-19). On its first tick, and then once [`RESYNC`]
//!   has passed by the daemon's clock since the last one, every open issue
//!   of the repository is listed, `state=open`: the issues that the
//!   dispatch may claim are those of them that carry `state:ready`, and
//!   every run of the store is read. A change that the poll did not list is
//!   found there. The watermark is the `Date` of the resync's answer. An
//!   issue closed while the pages are read moves those after it up by one,
//!   and one of them can then be left out until the next resync (GH-19).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime};

use factory_core::config::OperatorConfig;
use factory_core::engine::{IssueKey, RepoId};
use factory_core::labels::READY;
use factory_core::readiness::{DispatchKey, Timestamp};
use factory_github::app::{App, Repository, timestamp};
use factory_github::reads::{ListedIssue, Listing};

use crate::run::Target;
use crate::run::driver::Driver;

/// The time from one resync to the next (GH-19), an hour *(tunable)*.
pub const RESYNC: Duration = Duration::from_secs(3_600);

/// How far the poll's `since` is set back from the watermark: one whole
/// second, the unit of GitHub's times (GH-18).
pub const SETBACK: Duration = Duration::from_secs(1);

/// What the intake of every repository keeps.
#[derive(Debug)]
pub(super) struct Intake {
    watches: Vec<Watch>,
}

/// What the intake keeps of one repository of `[[repository]]` (16.4).
#[derive(Debug)]
struct Watch {
    /// Its index in `[[repository]]`, which orders issues of one key (5.3).
    entry: usize,
    repository: Repository,
    /// Its id, once read.
    id: Option<RepoId>,
    /// The `Date` of the last list that was read whole.
    watermark: Option<SystemTime>,
    /// When the last resync was read whole, by the daemon's clock.
    resynced: Option<SystemTime>,
    /// The final `updated_at` of each issue of the last list, with which it
    /// was read.
    seen: HashMap<u64, Timestamp>,
    /// The issues that the dispatch may claim: the open issues that carry
    /// `state:ready`, by their numbers, with their keys of 5.3.
    ready: HashMap<u64, DispatchKey>,
}

/// What the intake of one tick found.
#[derive(Debug, Default)]
pub(super) struct Polled {
    /// Whether a repository was resynced, so that every run is read.
    pub resynced: bool,
    /// The issues that a poll listed as changed.
    pub changed: HashSet<IssueKey>,
}

impl Intake {
    /// The intake of each repository of `config` whose name parses, with
    /// nothing read yet.
    pub(super) fn new(config: &OperatorConfig) -> Self {
        let watches = config
            .repositories
            .iter()
            .enumerate()
            .filter_map(|(entry, configured)| {
                Some(Watch {
                    entry,
                    repository: Repository::parse(&configured.name)?,
                    id: None,
                    watermark: None,
                    resynced: None,
                    seen: HashMap::new(),
                    ready: HashMap::new(),
                })
            })
            .collect();
        Self { watches }
    }

    /// The intake of one tick at `now`, by the daemon's clock: the resync
    /// of each repository that is due for one, and the poll of each other.
    /// A read that fails is logged and leaves what the repository's intake
    /// keeps as it was.
    pub(super) async fn read(
        &mut self,
        driver: &Driver<'_>,
        app: &App,
        now: SystemTime,
        log: &dyn Fn(&str),
    ) -> Polled {
        let mut found = Polled::default();
        for watch in &mut self.watches {
            let repository = &watch.repository.clone();
            let id = match watch.id {
                Some(id) => id,
                None => match driver.repository_id(repository).await {
                    Ok(id) => *watch.id.insert(id),
                    Err(error) => {
                        log(&format!(
                            "sf daemon: {repository} cannot be read, so none of its issues is \
                             read on this tick: {error}"
                        ));
                        continue;
                    }
                },
            };
            if watch.due(now) {
                match app.open_issues(repository).await {
                    Ok(listing) => {
                        watch.resync(&listing, now);
                        found.resynced = true;
                        log(&format!(
                            "sf daemon: {repository} is resynced: {} open issues, of which {} \
                             carry `{READY}` (GH-19)",
                            listing.issues.len(),
                            watch.ready.len(),
                        ));
                    }
                    Err(error) => log(&format!(
                        "sf daemon: the resync of {repository} failed, and the next tick tries \
                         again (GH-19): {error}"
                    )),
                }
                continue;
            }
            let since = watch.watermark.map_or(now, |watermark| {
                watermark.checked_sub(SETBACK).unwrap_or(watermark)
            });
            match app.issues_changed_since(repository, since).await {
                Ok(listing) => {
                    for number in watch.poll(&listing) {
                        found.changed.insert(IssueKey { repo: id, number });
                    }
                }
                Err(error) => log(&format!(
                    "sf daemon: the issues of {repository} that changed cannot be listed, and \
                     the next tick lists them again (GH-18): {error}"
                )),
            }
        }
        found
    }

    /// The issues that the dispatch may claim, in the order of 5.3: issues
    /// of one key in the order of the entries of `[[repository]]`, and then
    /// of their numbers.
    pub(super) fn ready(&self) -> Vec<Target> {
        let mut listed: Vec<_> = self
            .watches
            .iter()
            .flat_map(|watch| {
                watch
                    .ready
                    .iter()
                    .map(move |(number, key)| (key, watch.entry, *number, &watch.repository))
            })
            .collect();
        listed.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
        listed
            .into_iter()
            .map(|(_, _, number, repository)| Target {
                repository: repository.clone(),
                number,
            })
            .collect()
    }

    /// Each repository of `[[repository]]` whose name parses, with its id
    /// once a list has read it, and the issues of it that the dispatch may
    /// claim, in the order of 5.3: the queue of its dashboard (15.5).
    pub(super) fn repositories(&self) -> Vec<(Repository, Option<RepoId>, Vec<u64>)> {
        self.watches
            .iter()
            .map(|watch| {
                let mut ready: Vec<_> = watch.ready.iter().collect();
                ready.sort_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
                (
                    watch.repository.clone(),
                    watch.id,
                    ready.into_iter().map(|(number, _)| *number).collect(),
                )
            })
            .collect()
    }

    /// Takes `target` off the issues that the dispatch may claim, until a
    /// poll lists it as changed or a resync finds it.
    pub(super) fn take(&mut self, target: &Target) {
        for watch in &mut self.watches {
            if watch.repository == target.repository {
                watch.ready.remove(&target.number);
            }
        }
    }
}

impl Watch {
    /// Whether a resync is due at `now`: none was read whole yet, or
    /// [`RESYNC`] has passed since the last, or the clock went back past it,
    /// or no list gave a watermark.
    fn due(&self, now: SystemTime) -> bool {
        self.watermark.is_none()
            || self.resynced.is_none_or(|resynced| {
                // A clock that went back resyncs at once.
                now.duration_since(resynced)
                    .map_or(true, |passed| passed >= RESYNC)
            })
    }

    /// Takes `listing`, every open issue, read whole at `now`.
    fn resync(&mut self, listing: &Listing, now: SystemTime) {
        self.ready = listing
            .issues
            .iter()
            .filter(|issue| ready(issue))
            .map(|issue| (issue.number, key(issue)))
            .collect();
        self.keep_final(listing);
        if listing.date.is_some() {
            self.watermark = listing.date;
            self.resynced = Some(now);
        }
    }

    /// Takes `listing`, the issues that changed since the watermark, and
    /// gives the numbers of those that it reads again.
    fn poll(&mut self, listing: &Listing) -> Vec<u64> {
        let mut changed = Vec::new();
        for issue in &listing.issues {
            if self.seen.get(&issue.number) == Some(&issue.updated_at) {
                continue;
            }
            if ready(issue) {
                self.ready.insert(issue.number, key(issue));
            } else {
                self.ready.remove(&issue.number);
            }
            changed.push(issue.number);
        }
        self.keep_final(listing);
        self.watermark = listing.date.or(self.watermark);
        changed
    }

    /// Keeps the `updated_at` of each issue of `listing` that is final:
    /// older than the `Date` of the answer. An issue that `listing` leaves
    /// out cannot be listed by the next poll with the time that it had: the
    /// watermark does not go back.
    fn keep_final(&mut self, listing: &Listing) {
        self.seen = listing
            .issues
            .iter()
            .filter(|issue| {
                listing.date.is_some_and(|date| {
                    timestamp(issue.updated_at.as_str()).is_some_and(|at| at < date)
                })
            })
            .map(|issue| (issue.number, issue.updated_at.clone()))
            .collect();
    }
}

/// Whether the dispatch may claim `issue`: open, and carrying
/// `state:ready`.
fn ready(issue: &ListedIssue) -> bool {
    issue.open && issue.labels.iter().any(|label| label == READY)
}

/// The key of `issue` in the dispatch order of 5.3.
fn key(issue: &ListedIssue) -> DispatchKey {
    DispatchKey::of(&issue.labels, issue.created_at.clone())
}
