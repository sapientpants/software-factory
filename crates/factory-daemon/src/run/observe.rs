//! What `sf run` reads of GitHub on a run that exists, before any stage
//! starts, and what it makes of it (ORCH-9, ORCH-8 step 3).
//!
//! - **The read.** Of the issue its state, its labels, its title and its
//!   body, in one query and none of the lists of GH-21: the title and the
//!   body are the fields whose hash the claim recorded. The head
//!   of the work branch. Where the row holds the number of its pull request,
//!   that pull request with its reviews. No row of 7.7 reads a review: the
//!   reviews go into the journal of a run that ends, and to the run that
//!   goes on in `human_review`, where a review that requests changes starts
//!   a round (ORCH-10, ORCH-12).
//! - **A pull request that GitHub does not give.** Where GitHub answers the
//!   read of the pull request with `404 Not Found`, neither it nor its
//!   reviews are read. A cancel goes on and leaves the pull request as it
//!   is; anything else fails as a read that failed (D-63).
//! - **The rows.** The read gives the rows of 7.7 that it found true, as the
//!   engine's [`Observation`]s, and [`engine::step`] evaluates them in the
//!   order of that table on [`Event::Resume`]. A changed title or body is
//!   one whose `title_body_sha256` is not the row's (SEC-4); a changed
//!   class is a set of `tier:*`, `risk:*` and `type:*` labels that is not
//!   the claim's (8.2). A head that is `base_sha`, the head last pushed or
//!   the candidate of the row is the factory's own; any other, or none, is a
//!   foreign commit.
//! - **The answer.** A merged pull request: the run enters `done`, whose
//!   writes are those of step 4 of 12.3, each after a read that finds it
//!   still to be made: the issue closed as completed where it is open, the
//!   work branch deleted, and as the last the final status comment, whose
//!   marker is `done` (GH-4). The row is `done` once every write has its
//!   result (ORCH-7). A title or a body changed after the pull request is
//!   ready is noted in each status comment that this `sf run` writes, and
//!   the run goes on (ORCH-9). A
//!   closed issue or `state:triage`: the cancel, which closes the pull
//!   request, takes the state label that the run had set and writes the
//!   final status comment, whose marker is `cancelled`, each write made by
//!   the executor of `sf run` under its key of 8.5 and with its result
//!   committed with the row, as its module `execute` says (ORCH-7); the row
//!   is `cancelled` once every write has its result. A row that stops: the
//!   run keeps its stage, and the report goes into the status comment as its
//!   last error (ORCH-11). `state:ready` on the run is removed and
//!   ignored. Otherwise the run goes on at the start of its recorded stage,
//!   which is [`super::go_on`]'s; a run that a hit stopped reports it there
//!   (SEC-13).

use factory_core::engine::{
    self, CancelCause, Clock, Event, Observation, Rest, RunId, RunStatus, Sha, Stage, State, Stop,
    Write,
};
use factory_core::labels::{HOLD, IN_PROGRESS, IN_REVIEW, NEEDS_HUMAN, READY, RESTART, TRIAGE};
use factory_core::readiness::is_class;
use factory_core::snapshot::title_body_sha256;
use factory_github::app::{App, Repository};
use factory_github::gateway::Scope;
use factory_github::issue::IssueFields;
use factory_github::pulls::{PullRequestRead, Review};
use factory_github::reads::work_branch;
use factory_store::{NewEvent, RunRow, RunWrite, SqliteStore, Store as _, Transition};
use serde_json::{Value, json};

use super::execute::{Entry, Executor, Pass, Says};
use super::{
    Found, Outcome, WriteStop, Written, claimed_classes, deterministic, engine_config, engine_run,
    outcome_text,
};
use crate::failpoint;

/// The state labels that a run sets: `state:in-progress` from its claim,
/// and from M1b `state:in-review` (7.2). The cancel takes whichever the
/// issue carries.
const SET_BY_A_RUN: [&str; 2] = [IN_PROGRESS, IN_REVIEW];

/// What the read of ORCH-9 found.
struct Read {
    issue: IssueFields,
    /// The head of the work branch, where it is there.
    head: Option<Sha>,
    /// The run's pull request, where the row holds its number and GitHub
    /// gives it.
    pull: Option<PullRequestRead>,
    reviews: Vec<Review>,
    /// Where GitHub answered the read of the run's pull request with
    /// `404 Not Found`, the report of that read (D-63).
    unreadable: Option<String>,
}

/// The rows of 7.7 that `read` found true of the run of `row`, in the order
/// of that table.
fn observations(row: &RunRow, read: &Read, claimed: &[String]) -> Vec<Observation> {
    let carries = |label: &str| read.issue.labels.iter().any(|carried| carried == label);
    let merged = read.pull.as_ref().is_some_and(|pull| pull.merged);
    let mut found = Vec::new();
    let mut row_of = |holds: bool, observation| {
        if holds {
            found.push(observation);
        }
    };
    row_of(merged, Observation::Merged);
    row_of(!read.issue.open && !merged, Observation::IssueClosed);
    row_of(carries(TRIAGE), Observation::TriageApplied);
    row_of(carries(NEEDS_HUMAN), Observation::NeedsHumanApplied);
    row_of(carries(READY), Observation::ReadyApplied);
    row_of(carries(HOLD), Observation::HoldApplied);
    row_of(carries(RESTART), Observation::RestartApplied);
    row_of(
        carried_classes(&read.issue) != sorted(claimed),
        Observation::LabelsChanged,
    );
    row_of(
        title_body_sha256(&read.issue.title, &read.issue.body) != row.snapshot.title_body_sha256,
        Observation::TitleOrBodyChanged,
    );
    row_of(
        read.pull.as_ref().is_some_and(|pull| !pull.open && !merged),
        Observation::PullRequestClosed,
    );
    row_of(
        !own_head(row, read.head.as_ref()),
        Observation::ForeignCommit,
    );
    found
}

/// Whether `head` is the factory's own: `base_sha`, at which the claim
/// created the ref, the head that it last pushed, or the candidate of the
/// row, whose push was cut off before its result was recorded (ORCH-9).
fn own_head(row: &RunRow, head: Option<&Sha>) -> bool {
    head.is_some_and(|head| {
        *head == row.base_sha
            || row.pushed_head.as_ref() == Some(head)
            || row
                .candidate
                .as_ref()
                .is_some_and(|candidate| candidate.sha == *head)
    })
}

/// The tier, risk and type labels that `issue` carries, sorted.
fn carried_classes(issue: &IssueFields) -> Vec<String> {
    sorted(
        &issue
            .labels
            .iter()
            .filter(|label| is_class(label))
            .cloned()
            .collect::<Vec<_>>(),
    )
}

fn sorted(labels: &[String]) -> Vec<String> {
    let mut labels = labels.to_vec();
    labels.sort();
    labels.dedup();
    labels
}

/// The read of ORCH-9 for the run of `row`.
async fn read(app: &App, repository: &Repository, row: &RunRow) -> Result<Read, String> {
    let failed = |what: &str| {
        let what = what.to_owned();
        move |error: factory_github::gateway::Error| format!("{what} cannot be read: {error}")
    };
    let number = row.issue.number;
    let issue = app
        .issue_fields(repository, number)
        .await
        .map_err(failed(&format!("issue #{number}")))?;
    let branch = work_branch(number);
    let head = app
        .branch_head(repository, &branch)
        .await
        .map_err(failed(&format!("the head of `{branch}`")))?;
    let (pull, reviews, unreadable) = match row.pull_request {
        None => (None, Vec::new(), None),
        Some(pull) => {
            let what = format!("pull request #{pull}");
            let read = match app.pull_request(repository, pull).await {
                Ok(read) => read,
                // D-63: GitHub does not give the App the pull request. Its
                // merge cannot be known, and the cancel passes over it.
                Err(error) if error.is_not_found() => {
                    return Ok(Read {
                        issue,
                        head,
                        pull: None,
                        reviews: Vec::new(),
                        unreadable: Some(failed(&what)(error)),
                    });
                }
                Err(error) => return Err(failed(&what)(error)),
            };
            let reviews = app
                .reviews(repository, pull)
                .await
                .map_err(failed(&format!("the reviews of {what}")))?;
            (Some(read), reviews, None)
        }
    };
    Ok(Read {
        issue,
        head,
        pull,
        reviews,
        unreadable,
    })
}

/// What the read of ORCH-9 came to.
#[derive(Debug)]
pub(crate) enum Settled {
    /// The run ended or stopped.
    Ended(Box<Outcome>),
    /// The run goes on at the start of its recorded stage, or reports its
    /// hit there (SEC-13).
    GoesOn {
        /// Whether the title or the body changed after the pull request
        /// was ready, which the status comment notes (ORCH-9).
        edited: bool,
        /// The reviews of the pull request, the oldest first, which a run
        /// in `human_review` reads for one that starts a round (ORCH-12).
        reviews: Vec<Review>,
    },
}

/// What `sf run` reads and writes of GitHub for the answer of ORCH-9.
pub(super) struct Settling<'a> {
    pub(super) app: &'a App,
    pub(super) store: &'a SqliteStore,
    pub(super) repository: &'a Repository,
    pub(super) clock: &'a dyn Clock,
    /// The stop that the caller's last read of this run came to, whose
    /// report the status comment holds already as its last error. A read
    /// that comes to the same stop writes it no second time, so that the
    /// tick of `sf daemon` edits no comment every 30 s (GH-16). `sf run`
    /// reads once and gives none.
    pub(super) reported: Option<&'a Outcome>,
}

impl Settling<'_> {
    /// Reads GitHub for the run `run` and answers the rows of 7.7 that the
    /// read found: the outcome of a run that ends or stops, or that it goes
    /// on at the start of its recorded stage.
    ///
    /// # Errors
    ///
    /// What failed in the store, a read that failed, or a write that met a
    /// Transient failure that the retries of GH-14 did not end (8.6): the run
    /// then keeps its stage, and the next `sf run` reads again.
    pub(super) async fn settle(&self, run: RunId) -> Result<Settled, String> {
        let (mut row, next_seq) = super::stored_run(self.store, run)?;
        let read = read(self.app, self.repository, &row).await?;
        let claimed = claimed_classes(&row.snapshot)?;
        let observed = observations(&row, &read, &claimed);
        let mut state = State::new(engine_config());
        state.runs.insert(row.id, engine_run(&row, next_seq));
        let (state, effects) = engine::step(
            state,
            Event::Resume {
                run,
                observed: observed.clone(),
            },
        );
        let engine_run = |state: &State| {
            state
                .runs
                .get(&run)
                .cloned()
                .ok_or_else(|| "the engine lost the run of the read".to_owned())
        };
        let cause = if observed.contains(&Observation::IssueClosed) {
            CancelCause::IssueClosed
        } else {
            CancelCause::TriageApplied
        };
        let cancelling = engine_run(&state)?.cancelling;
        // The stop that the caller reported already, found again.
        let reported = self.reported.is_some()
            && stopped_outcome(
                &row,
                &engine_run(&state)?,
                None,
                (&read, &observed, &claimed),
            )
            .as_ref()
                == self.reported;
        if let Some(unreadable) = &read.unreadable
            && !cancelling
        {
            // D-63: without the pull request no row of 7.7 is answered but
            // the cancel, which the operator can always ask for.
            return Err(format!(
                "{unreadable}. GitHub does not give the App the run's pull request, so \
                 whether it is merged or closed cannot be known. The run keeps its stage. To \
                 end it, apply `state:triage` or close the issue, and run `sf run` again: the \
                 cancel leaves the pull request as it is (ORCH-9, D-63)"
            ));
        }
        if cancelling {
            self.commit(
                &row,
                "cancel",
                json!({
                    "cause": cause.name(),
                    "reviews": reviews_json(&read.reviews),
                    "unreadable": read.unreadable,
                }),
            )?;
        }
        // 7.7: a merged head that the factory did not push.
        let merged_head = read.pull.as_ref().and_then(|pull| pull.head.clone());
        let foreign_merge = merged_head.is_some() && merged_head != row.pushed_head;
        // The status comment of a stop takes its report as the last error
        // (ORCH-11); the final one of `done` or of a cancel takes none (GH-4).
        let says = |row: &RunRow, now: &engine::Run, stop: Option<&WriteStop>, _: &[Entry]| {
            let stopped = matches!(now.rest, Some(Rest::Stopped(stopped)) if stopped != Stop::Hit);
            let last_error = if stopped {
                let outcome =
                    stopped_outcome(row, now, stop.cloned(), (&read, &observed, &claimed));
                let target = format!("{}#{}", self.repository, row.issue.number);
                outcome.map(|outcome| outcome_text(&target, &outcome))
            } else {
                None
            };
            Ok(Says {
                last_error,
                foreign_merge: now.stage == Stage::Done && foreign_merge,
            })
        };
        // The writes of the stage that goes on are its own (ORCH-8), its
        // status comment among them, as is the report of a hit (SEC-13).
        let makes = |now: &engine::Run, write: &Write| {
            if reported && *write == Write::UpdateStatusComment {
                return false;
            }
            *write == Write::RemoveReady
                || matches!(now.rest, Some(Rest::Stopped(_)))
                || now.cancelling
                || now.stage == Stage::Done
        };
        let pass = Pass {
            report: Some(&says),
            makes: Some(&makes),
            unreadable: read.unreadable.is_some(),
            ..Pass::default()
        };
        let executor = Executor {
            app: self.app,
            store: self.store,
            repository: self.repository,
            clock: self.clock,
            host: None,
        };
        let made = executor.execute(&mut row, state, effects, pass).await?;
        let state = made.state;
        let stop = made.stop;
        let detail = |write: &Write| {
            made.written
                .iter()
                .find(|entry| entry.write == *write)
                .map(|entry| &entry.detail)
        };
        let removed: Vec<String> = detail(&Write::RemoveState)
            .and_then(|detail| detail["removed"].as_array())
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let issue_closed =
            detail(&Write::CloseIssue).is_some_and(|detail| detail["closed"] == true);
        let branch_deleted = detail(&Write::DeleteBranch)
            .is_some_and(|detail| detail["deleted"] == true)
            .then(|| work_branch(row.issue.number));
        let now = engine_run(&state)?;
        match now.status {
            RunStatus::Done => {
                row.stage = now.stage;
                row.status = now.status;
                row.engine = factory_store::EngineRun::of(&now);
                let head = merged_head;
                self.commit(
                    &row,
                    "done",
                    json!({
                        "pull_request": row.pull_request,
                        "merged_head": head.as_ref().map(|head| &head.0),
                        "foreign_merge": foreign_merge,
                        "issue_closed": issue_closed,
                        "branch_deleted": branch_deleted.is_some(),
                        "edited": now.edited,
                        "reviews": reviews_json(&read.reviews),
                    }),
                )?;
                return Ok(Settled::Ended(Box::new(Outcome::Finished {
                    run,
                    pull_request: row.pull_request.unwrap_or_default(),
                    head,
                    foreign_merge,
                    issue_closed,
                    branch_deleted,
                })));
            }
            RunStatus::Cancelled => {
                let unreadable = read.unreadable.as_ref().and(row.pull_request);
                return Ok(Settled::Ended(Box::new(Outcome::Cancelled {
                    run,
                    stage: row.stage,
                    cause,
                    pull_request: row.pull_request.filter(|_| unreadable.is_none()),
                    unreadable,
                    removed,
                })));
            }
            RunStatus::Active => {}
        }
        // A hit, or no row that stops: `go_on` starts the stage or reports
        // the hit (SEC-13).
        Ok(
            match stopped_outcome(&row, &now, stop, (&read, &observed, &claimed)) {
                Some(outcome) => Settled::Ended(Box::new(outcome)),
                None => Settled::GoesOn {
                    edited: now.edited,
                    reviews: read.reviews,
                },
            },
        )
    }

    /// Commits an event of `kind` with `detail`, and the row.
    fn commit(&self, row: &RunRow, kind: &str, detail: Value) -> Result<(), String> {
        self.store
            .commit(
                Transition::event(NewEvent {
                    run: row.id,
                    at: self.clock.now(),
                    kind: kind.to_owned(),
                    detail: detail.to_string(),
                })
                .with_run(RunWrite::Update(row.clone())),
            )
            .map_err(|error| error.to_string())
    }
}

/// The writes of the answer of ORCH-9, as the executor makes them, each
/// under its key of 8.5 (ORCH-7).
pub(super) struct Writing<'a> {
    pub(super) app: &'a App,
    pub(super) repository: &'a Repository,
    /// The run of the writes and their priority (GH-15).
    pub(super) scope: Scope,
}

impl Writing<'_> {
    /// Removes `state:ready`, which was applied while the run is active, and
    /// ignores it (7.7).
    pub(super) async fn remove_ready(&self, row: &RunRow) -> Result<Written, String> {
        self.remove(row, &[READY]).await
    }

    /// Removes the state label that the run had set (ORCH-9, on a cancel).
    pub(super) async fn remove_state(&self, row: &RunRow) -> Result<Written, String> {
        self.remove(row, &SET_BY_A_RUN).await
    }

    /// Removes from the issue each label of `labels` that it carries, with
    /// the endpoints of GH-1, after a read of its labels (8.5).
    async fn remove(&self, row: &RunRow, labels: &[&str]) -> Result<Written, String> {
        let number = row.issue.number;
        let carried = match self.app.issue_labels(self.repository, number).await {
            Ok(carried) => carried,
            Err(error) => {
                return deterministic("the read of the issue's labels", row.stage, &error);
            }
        };
        let mut removed = Vec::new();
        for label in labels {
            if !carried.iter().any(|carried| carried == label) {
                continue;
            }
            if let Err(error) = self
                .app
                .remove_label(self.scope, self.repository, number, label)
                .await
            {
                return deterministic(&format!("the removal of `{label}`"), row.stage, &error);
            }
            failpoint::hit("remove-state-label");
            removed.push(*label);
        }
        Ok(Written::succeeded(json!({ "removed": removed })))
    }

    /// Closes the issue as completed where it is open (12.3, step 4).
    pub(super) async fn close_issue(&self, row: &RunRow) -> Result<Written, String> {
        let number = row.issue.number;
        match self
            .app
            .close_issue(self.scope, self.repository, number)
            .await
        {
            Ok(closed) => {
                failpoint::hit("close-issue");
                Ok(Written::succeeded(json!({ "closed": closed })))
            }
            Err(error) => deterministic("the close of the issue", row.stage, &error),
        }
    }

    /// Deletes the work branch where it is there (12.3, step 4, 18.2).
    pub(super) async fn delete_branch(&self, row: &RunRow) -> Result<Written, String> {
        let branch = work_branch(row.issue.number);
        match self
            .app
            .delete_branch(self.scope, self.repository, &branch)
            .await
        {
            Ok(deleted) => {
                failpoint::hit("delete-branch");
                Ok(Written::succeeded(
                    json!({ "branch": branch, "deleted": deleted }),
                ))
            }
            Err(error) => deterministic("the delete of the work branch", row.stage, &error),
        }
    }

    /// Closes the run's pull request under its key of 8.5.
    pub(super) async fn close(&self, row: &RunRow) -> Result<Written, String> {
        let number = row
            .pull_request
            .ok_or("the engine asked to close a pull request that the row does not hold")?;
        if let Err(error) = self
            .app
            .close_pull_request(self.scope, self.repository, number)
            .await
        {
            return deterministic("the close of the pull request", row.stage, &error);
        }
        failpoint::hit("close-pull-request");
        Ok(Written::succeeded(json!({ "pull_request": number })))
    }
}

/// The outcome of the run of `row`, whose engine is `now`, where it stopped
/// for a row of 7.7 or for `stop`, a write that failed: `None` for a run
/// that goes on or that a hit stopped.
fn stopped_outcome(
    row: &RunRow,
    now: &engine::Run,
    stop: Option<WriteStop>,
    (read, observed, claimed): (&Read, &[Observation], &[String]),
) -> Option<Outcome> {
    let Some(Rest::Stopped(stopped)) = now.rest else {
        return None;
    };
    let found = match stopped {
        Stop::WriteFailed => {
            return stop.map(|stop| Outcome::Stopped {
                run: row.id,
                stage: row.stage,
                status: row.status,
                stop,
            });
        }
        Stop::NeedsHumanApplied => Found::NeedsHuman,
        Stop::Hold => Found::Hold,
        Stop::Restart => Found::Restart,
        Stop::SpecChanged if observed.contains(&Observation::LabelsChanged) => Found::Classes {
            claimed: sorted(claimed),
            carried: carried_classes(&read.issue),
        },
        Stop::SpecChanged => Found::TitleOrBody,
        Stop::PullRequestClosed => Found::PullRequestClosed {
            number: row.pull_request.unwrap_or_default(),
        },
        Stop::ForeignCommit => Found::ForeignCommit {
            branch: work_branch(row.issue.number),
            sha: read.head.clone(),
        },
        _ => return None,
    };
    Some(Outcome::Found {
        run: row.id,
        stage: row.stage,
        found,
    })
}

fn reviews_json(reviews: &[Review]) -> Value {
    reviews
        .iter()
        .map(|review| {
            json!({
                "id": review.id,
                "login": review.login,
                "state": review.state,
                "commit": review.commit.as_ref().map(|commit| &commit.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use factory_core::engine::{
        IssueKey, Observation, RepoId, RunId, RunStatus, Sha, Stage, Timestamp,
    };
    use factory_github::issue::IssueFields;
    use factory_github::pulls::PullRequestRead;
    use factory_store::{Candidate, RunRow, StoredSnapshot, Usage};

    use super::{Read, observations, own_head};

    fn sha(name: &str) -> Sha {
        Sha(name.to_owned())
    }

    const TITLE: &str = "Do the thing";
    const BODY: &str = "The body.";

    fn row() -> RunRow {
        RunRow {
            id: RunId(1),
            issue: IssueKey {
                repo: RepoId(1),
                number: 7,
            },
            claimed_at: Timestamp(0),
            stage: Stage::Ci,
            status: RunStatus::Active,
            attempt: 1,
            rounds: factory_core::engine::Rounds::default(),
            deadline: None,
            branch: None,
            pull_request: Some(8),
            status_comment: None,
            snapshot: StoredSnapshot {
                bytes: Vec::new(),
                snapshot_sha256: String::new(),
                title_body_sha256: factory_core::snapshot::title_body_sha256(TITLE, BODY),
            },
            base_sha: sha("base"),
            policy_sha: sha("base"),
            ref_attempted: true,
            candidate: Some(Candidate {
                sha: sha("candidate"),
                tree: sha("tree"),
            }),
            captured_tree: None,
            pushed_head: Some(sha("pushed")),
            feedback: None,
            hit: None,
            enforcement_mode: None,
            size_strikes: 0,
            review: None,
            engine: factory_store::EngineRun::default(),
            spend: Usage::default(),
        }
    }

    /// A read that finds every row false.
    fn quiet() -> Read {
        Read {
            issue: IssueFields {
                open: true,
                title: TITLE.to_owned(),
                body: BODY.to_owned(),
                labels: vec!["risk:high".to_owned(), "state:in-progress".to_owned()],
            },
            head: Some(sha("pushed")),
            pull: Some(PullRequestRead {
                number: 8,
                open: true,
                merged: false,
                draft: false,
                head: Some(sha("pushed")),
            }),
            reviews: Vec::new(),
            unreadable: None,
        }
    }

    fn found(read: &Read) -> Vec<Observation> {
        observations(&row(), read, &["risk:high".to_owned()])
    }

    #[test]
    fn a_read_that_finds_nothing_gives_no_row() {
        assert_eq!(found(&quiet()), []);
    }

    #[test]
    fn each_label_gives_its_row() {
        for (label, observation) in [
            ("state:triage", Observation::TriageApplied),
            ("state:needs-human", Observation::NeedsHumanApplied),
            ("state:ready", Observation::ReadyApplied),
            ("factory:hold", Observation::HoldApplied),
            ("factory:restart", Observation::RestartApplied),
            ("tier:2", Observation::LabelsChanged),
            ("type:ci", Observation::LabelsChanged),
        ] {
            let mut read = quiet();
            read.issue.labels.push(label.to_owned());
            assert_eq!(found(&read), [observation], "{label}");
        }
        // A class label that is gone is a change too; one in another order
        // is not.
        let mut read = quiet();
        read.issue.labels.retain(|label| label != "risk:high");
        assert_eq!(found(&read), [Observation::LabelsChanged]);
        let mut read = quiet();
        read.issue.labels.insert(0, "factory:origin".to_owned());
        assert_eq!(found(&read), []);
    }

    #[test]
    fn a_changed_title_or_body_is_one_row() {
        for change in [
            |read: &mut Read| read.issue.title.push('!'),
            |read: &mut Read| read.issue.body.push('\n'),
        ] {
            let mut read = quiet();
            change(&mut read);
            assert_eq!(found(&read), [Observation::TitleOrBodyChanged]);
        }
    }

    #[test]
    fn a_closed_issue_is_a_cancel_unless_the_pull_request_is_merged() {
        let mut read = quiet();
        read.issue.open = false;
        assert_eq!(found(&read), [Observation::IssueClosed]);
        if let Some(pull) = &mut read.pull {
            pull.open = false;
            pull.merged = true;
        }
        assert_eq!(found(&read), [Observation::Merged]);
        if let Some(pull) = &mut read.pull {
            pull.merged = false;
        }
        assert_eq!(
            found(&read),
            [Observation::IssueClosed, Observation::PullRequestClosed]
        );
    }

    #[test]
    fn a_head_is_the_factory_own_where_it_is_base_the_pushed_head_or_the_candidate() {
        let row = row();
        for own in ["base", "pushed", "candidate"] {
            assert!(own_head(&row, Some(&sha(own))), "{own}");
        }
        assert!(!own_head(&row, Some(&sha("tree"))));
        assert!(!own_head(&row, None));
        let mut read = quiet();
        read.head = Some(sha("someone else's"));
        assert_eq!(found(&read), [Observation::ForeignCommit]);
    }
}
