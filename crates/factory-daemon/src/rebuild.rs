//! `sf rebuild` (8.4, step 4, 17): the store made again from GitHub, for the
//! runs that stood at `ci`, `ready`, `human_review` or `merge`. The other
//! stages, the plan gate and the escalated runs follow with a later build,
//! and the command names each such run that it finds.
//!
//! - **The store.** The command takes the store lock (CLI-3), so it cannot
//!   run beside a daemon or a `sf run`. It writes only into a store that
//!   holds no run: the one that it creates where the data directory holds
//!   none, or an empty one, such as a daemon that started after the loss
//!   created. A store that holds a run, or that cannot be read, is not
//!   touched: the command says so and exits with a failure, and the
//!   operator moves the file aside, which keeps its journal for the audit
//!   (13.8). The rows are committed once every repository has been read, so
//!   a read that fails leaves the store empty and the command can be run
//!   again.
//! - **What it reads** (8.4, step 4). For each repository of
//!   `[[repository]]` (16.4): its work branches (5.6), and for the issue of
//!   each its status comment, as GH-5 finds it. A marker whose stage is
//!   `done` or `cancelled` reconstructs no run (GH-5), and an issue whose
//!   comment holds no marker has no run to rebuild.
//! - **The checks of GH-5b.** `base_sha` and `policy_sha` are each an
//!   ancestor of the head of the default branch. The counters and the spend
//!   of the marker are kept, as lower bounds: the spend on the row with no
//!   `spend` row behind it.
//! - **The head.** A branch head that is the marker's `head_sha` is the
//!   head that the factory last pushed. One that differs is accepted where
//!   it carries a `factory/integrity` check run of the factory App whose
//!   `external_id` is the run id (GH-9), and the run then resumes at `ci`,
//!   since nothing records CI on it. Otherwise the row keeps the marker's
//!   head, and the read of ORCH-9 that the daemon makes at its start finds
//!   the foreign commit (7.7).
//! - **The stage.** The earlier of the marker's and what GitHub supports
//!   (GH-5b): `human_review` and `merge` stand on a pull request that is no
//!   draft, and an open draft takes the run back to `ready`, whose writes
//!   find under their keys what is there already (8.5). A merged or closed
//!   pull request keeps the marker's stage, and the read of ORCH-9 answers
//!   it as the row of 7.7 says.
//! - **The approver** is read again from the latest `labeled` event of
//!   `state:ready`, whose actor SEC-1 authorises (8.4). The snapshot is
//!   taken again from the issue as the claim takes it (8.2, SEC-4), and the
//!   row keeps the two hashes of the marker, so that the read of ORCH-9
//!   finds a title or a body changed since the claim. The enforcement mode
//!   is detected as the claim detects it, with the policy at `policy_sha`;
//!   a run whose policy there is not valid is left, and named.
//! - **The reviews.** The row holds the latest review of the pull request
//!   that was submitted on a head other than the run's, so that a review
//!   that a round already answered starts no second one (ORCH-10).
//! - **The rest of the row.** The run id, the attempt, the branch, the pull
//!   request and the status comment are those of the marker and of the
//!   comment, and the claim time is that at which the comment was created,
//!   since the claim created it (8.2, step 5). The store holds no stage
//!   execution of the run, so its next takes the sequence number 0.
//! - **The report.** Each run that it rebuilt, with its stage and that of
//!   its marker, and each run that it did not, with the stage of its marker
//!   and why. It exits with 0 once it has committed every row, also where
//!   it left a run.

use std::process::ExitCode;
use std::sync::Arc;

use factory_core::config::OperatorConfig;
use factory_core::engine::{Clock, FactoryCheck, IssueKey, RepoId, RunId, RunStatus, Sha, Stage};
use factory_core::literal_scan::Scan;
use factory_core::readiness::{Authority, accounts, classes, rebuilt_approval};
use factory_core::snapshot::snapshot;
use factory_github::app::{App, Repository};
use factory_github::gateway::{Budget, Error as GitHubError};
use factory_github::pulls::PullRequestRead;
use factory_github::reads::work_branch;
use factory_github::rebuild::WorkBranch;
use factory_github::timer::{SystemTimer, Timer};
use factory_store::{
    EngineRun, NewEvent, RunRow, RunWrite, SqliteStore, StoreError, StoredSnapshot, Transition,
    Usage,
};
use serde_json::{Value, json};

use crate::control::parse_run_id;
use crate::run::{self, SystemClock, encode_snapshot, run_id_text, timestamp_of};
use crate::sandbox_exec;

/// What `sf rebuild` is given besides the configuration, so that a test
/// gives `fake-github`, a fake timer and its own clock.
pub struct Inputs<'a> {
    /// The REST API.
    pub api: &'a str,
    /// The clocks and the waits of the gateway.
    pub timer: Arc<dyn Timer>,
    /// The time of the events that it commits, and the claim time of a run
    /// whose status comment names none.
    pub clock: &'a dyn Clock,
}

/// A run that `sf rebuild` rebuilt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebuilt {
    /// The repository, as `[[repository]]` names it.
    pub repository: String,
    pub number: u64,
    pub run: RunId,
    /// The stage of its marker.
    pub marked: Stage,
    /// The stage of its row (GH-5b).
    pub stage: Stage,
}

/// A run that `sf rebuild` found and did not rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The repository, as `[[repository]]` names it.
    pub repository: String,
    pub number: u64,
    /// The stage of its marker, where it has one.
    pub marked: Option<String>,
    /// Why it was not rebuilt.
    pub why: String,
}

/// What `sf rebuild` did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub rebuilt: Vec<Rebuilt>,
    pub left: Vec<Left>,
}

impl Report {
    /// The report as text, one line for each run.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = format!(
            "sf rebuild: rebuilt {} run(s), and left {} (8.4)\n",
            self.rebuilt.len(),
            self.left.len()
        );
        for rebuilt in &self.rebuilt {
            text.push_str(&format!(
                "rebuilt: run {} of {}#{} at the stage `{}`, its marker's `{}`\n",
                run_id_text(rebuilt.run),
                rebuilt.repository,
                rebuilt.number,
                rebuilt.stage.name(),
                rebuilt.marked.name(),
            ));
        }
        for left in &self.left {
            let marked = left.marked.as_ref().map_or_else(
                || "no marker".to_owned(),
                |stage| format!("the stage `{stage}`"),
            );
            text.push_str(&format!(
                "not rebuilt: {}#{}, at {marked}: {}\n",
                left.repository, left.number, left.why,
            ));
        }
        text
    }

    /// What `sf rebuild` prints of the report: its text, or its JSON on one
    /// line with `json`.
    #[must_use]
    pub fn printed(&self, json: bool) -> String {
        if json {
            format!("{}\n", self.json())
        } else {
            self.text()
        }
    }

    /// The report as JSON.
    #[must_use]
    pub fn json(&self) -> Value {
        json!({
            "rebuilt": self.rebuilt.iter().map(|rebuilt| json!({
                "repository": rebuilt.repository,
                "issue": rebuilt.number,
                "run": run_id_text(rebuilt.run),
                "stage": rebuilt.stage.name(),
                "marked": rebuilt.marked.name(),
            })).collect::<Vec<_>>(),
            "left": self.left.iter().map(|left| json!({
                "repository": left.repository,
                "issue": left.number,
                "marked": left.marked,
                "why": left.why,
            })).collect::<Vec<_>>(),
        })
    }
}

/// What the branch head says of the marker's `head_sha` (8.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Head {
    /// The branch head is the marker's.
    Marked,
    /// It differs, and carries the run's `factory/integrity` check.
    Accepted,
    /// It differs and carries no such check: a foreign commit, which the
    /// read of ORCH-9 finds.
    Foreign,
}

/// The stage that a run whose marker stands at `marked`, one of the four
/// that this build rebuilds, resumes at, with `head` and its pull request
/// `pull` (GH-5b): the earlier of the marker's and what GitHub supports.
pub(crate) fn resumed(marked: Stage, head: Head, pull: &PullRequestRead) -> Stage {
    let supported = if head == Head::Accepted {
        Stage::Ci
    } else if pull.open && pull.draft {
        Stage::Ready
    } else {
        Stage::Merge
    };
    // `Stage` is ordered as 7.3 runs the pipeline.
    supported.min(marked)
}

/// The stage of 7.3 that `name` names, of those that a rebuild tells apart.
fn stage_of(name: &str) -> Option<Stage> {
    match name {
        "ci" => Some(Stage::Ci),
        // A run cut off in `review` waits on its checks again and is
        // reviewed on a new export (WS-14): the store kept the verdict, if
        // there was one, and a rebuild has no store.
        "review" => Some(Stage::Ci),
        "ready" => Some(Stage::Ready),
        "human_review" => Some(Stage::HumanReview),
        "merge" => Some(Stage::Merge),
        "plan_gate" => Some(Stage::PlanGate),
        _ => None,
    }
}

/// What a rebuild made of one work branch.
enum Kept {
    /// The marker is terminal, or there is none: no run.
    Nothing,
    /// The row, the stage of its marker, and the detail of its event.
    Row(Box<RunRow>, Stage, Value),
    /// A run that it did not rebuild.
    Left { marked: Option<String>, why: String },
}

/// The repository's reads that every issue of it shares.
struct Shared<'a> {
    app: &'a App,
    config: &'a OperatorConfig,
    repository: &'a Repository,
    repo: RepoId,
    /// The head of the default branch (GH-5b).
    head: &'a Sha,
    clock: &'a dyn Clock,
}

/// `sf rebuild` with `config`, as the module says.
///
/// # Errors
///
/// A store that cannot be opened, is locked or holds a run, and a read of
/// GitHub that fails: no row is committed then.
pub async fn rebuild(config: &OperatorConfig, inputs: Inputs<'_>) -> Result<Report, String> {
    let Inputs { api, timer, clock } = inputs;
    let Some(github) = &config.github else {
        return Err(
            "the operator configuration names no `[github]`, and `sf rebuild` reads GitHub (16.4)"
                .to_owned(),
        );
    };
    let data_dir = config.data_dir.as_path();
    std::fs::create_dir_all(data_dir).map_err(|error| {
        format!(
            "cannot create the data directory {}: {error}",
            data_dir.display()
        )
    })?;
    let file = data_dir.join(factory_store::STORE_FILE);
    let store = SqliteStore::open(data_dir).map_err(|error| match error {
        StoreError::Locked { .. } => error.to_string(),
        error => unreadable(&file, &error.to_string()),
    })?;
    if store
        .holds_runs()
        .map_err(|error| unreadable(&file, &error.to_string()))?
    {
        return Err(format!(
            "the store {} holds runs, and `sf rebuild` writes only into a store that holds \
             none: move it aside, which keeps its journal (13.8), and run `sf rebuild` again \
             (8.4)",
            file.display()
        ));
    }
    // Nothing is written to GitHub, so there is nothing to search.
    let app = run::app(
        github.app_id,
        github.private_key_file.as_path(),
        api,
        timer,
        Scan::default(),
        Budget::DEFAULT,
        &store,
    )?;
    let mut report = Report::default();
    let mut rows = Vec::new();
    for configured in &config.repositories {
        let repository = Repository::parse(&configured.name)
            .ok_or_else(|| format!("`{}` is no repository, `owner/repo`", configured.name))?;
        let failed = |what: &str| {
            let what = what.to_owned();
            let name = configured.name.clone();
            move |error: GitHubError| format!("{what} of {name} cannot be read: {error}")
        };
        let repo = app
            .repository_id(&repository)
            .await
            .map_err(failed("the id"))?;
        let head = app
            .default_head(&repository)
            .await
            .map_err(failed("the head of the default branch"))?;
        let branches = app
            .work_branches(&repository)
            .await
            .map_err(failed("the work branches"))?;
        let shared = Shared {
            app: &app,
            config,
            repository: &repository,
            repo,
            head: &head,
            clock,
        };
        for branch in &branches {
            let kept = issue(&shared, branch).await.map_err(|error| {
                format!(
                    "issue #{} of {} cannot be read: {error}",
                    branch.number, configured.name
                )
            })?;
            match kept {
                Kept::Nothing => {}
                Kept::Row(row, marked, detail) => {
                    report.rebuilt.push(Rebuilt {
                        repository: configured.name.clone(),
                        number: branch.number,
                        run: row.id,
                        marked,
                        stage: row.stage,
                    });
                    rows.push((row, detail));
                }
                Kept::Left { marked, why } => report.left.push(Left {
                    repository: configured.name.clone(),
                    number: branch.number,
                    marked,
                    why,
                }),
            }
        }
    }
    let at = clock.now();
    let transitions = rows
        .into_iter()
        .map(|(row, detail)| {
            let event = NewEvent {
                run: row.id,
                at,
                kind: "rebuild".to_owned(),
                detail: detail.to_string(),
            };
            Transition::event(event).with_run(RunWrite::Rebuild(*row))
        })
        .collect();
    store
        .commit_all(transitions)
        .map_err(|error| error.to_string())?;
    Ok(report)
}

/// The refusal of a store that cannot be read.
fn unreadable(file: &std::path::Path, error: &str) -> String {
    format!(
        "the store {} cannot be read: {error}; move it aside, which keeps what of its journal \
         can be read (13.8), and run `sf rebuild` again (8.4)",
        file.display()
    )
}

/// What a rebuild makes of the work branch `branch` and its issue.
async fn issue(shared: &Shared<'_>, branch: &WorkBranch) -> Result<Kept, GitHubError> {
    let (app, repository) = (shared.app, shared.repository);
    let number = branch.number;
    let Some(found) = app.find_status_comment(repository, number).await? else {
        return Ok(Kept::Left {
            marked: None,
            why: "the issue has a work branch and no status comment of the App (GH-5)".to_owned(),
        });
    };
    let Some(marker) = found.marker else {
        return Ok(Kept::Left {
            marked: None,
            why: "its status comment holds no marker that reads as one of `v1` (GH-5)".to_owned(),
        });
    };
    if marker.is_terminal() {
        return Ok(Kept::Nothing);
    }
    let marked = marker.stage.clone();
    let left = |why: String| {
        Ok(Kept::Left {
            marked: Some(marked.clone()),
            why,
        })
    };
    if marker.escalation.is_some() {
        return left(
            "its marker carries an escalation, and this build rebuilds no run in `needs-human` \
             (8.4)"
                .to_owned(),
        );
    }
    let stage = match stage_of(&marked) {
        Some(Stage::PlanGate) => {
            return left(
                "it waits at the plan gate, and this build rebuilds no such run (8.4)".to_owned(),
            );
        }
        Some(stage) => stage,
        None => {
            return left(format!(
                "this build rebuilds a run at `ci`, `ready`, `human_review` or `merge`, and \
                 none at `{marked}` (8.4)"
            ));
        }
    };
    let Some(run) = parse_run_id(&marker.run_id) else {
        return left(format!("its marker's run id `{}` is none", marker.run_id));
    };
    let (Some(base_sha), Some(policy_sha), Some(marked_head), Some(pr)) = (
        marker.base_sha.clone().map(Sha),
        marker.policy_sha.clone().map(Sha),
        marker.head_sha.clone().map(Sha),
        marker.pr,
    ) else {
        return left(
            "its marker lacks one of `base_sha`, `policy_sha`, `head_sha` and `pr` (5.4)"
                .to_owned(),
        );
    };
    for (name, sha) in [("base_sha", &base_sha), ("policy_sha", &policy_sha)] {
        if !app.is_ancestor(repository, sha, shared.head).await? {
            return left(format!(
                "its `{name}` {} is no ancestor of {}, the head of the default branch (GH-5b)",
                sha.0, shared.head.0
            ));
        }
    }
    let pull = match app.pull_request(repository, pr).await {
        Ok(pull) => pull,
        Err(error) if error.is_not_found() => {
            return left(format!("its pull request #{pr} is not there"));
        }
        Err(error) => return Err(error),
    };
    // The head of the row: the branch's where the factory pushed it, the
    // marker's otherwise, which the ORCH-9 read then finds a foreign commit
    // on.
    let (head, pushed) = if branch.head == marked_head {
        (Head::Marked, marked_head)
    } else if app
        .carries_check_of(
            repository,
            &branch.head,
            FactoryCheck::Integrity,
            &marker.run_id,
        )
        .await?
    {
        (Head::Accepted, branch.head.clone())
    } else {
        (Head::Foreign, marked_head)
    };
    // 8.4: the approver, the classes and the snapshot, as the claim reads
    // them.
    let mut read = app.read_issue(repository, number).await?;
    let mut authority = Authority::default();
    app.read_authority(repository, accounts(&read.issue), &mut authority)
        .await?;
    app.read_comments(&mut read, &mut authority).await?;
    let Some(approval) = rebuilt_approval(&read.issue, &authority) else {
        return left(
            "no authorised actor applied `state:ready` in its latest `labeled` event (8.4)"
                .to_owned(),
        );
    };
    let (approver, approved_at) = (approval.approver.clone(), approval.at.to_string());
    if approver.id.is_none() {
        return left(format!("its approver {} has no id (SEC-1)", approver.login));
    }
    // PLAN-6: a label that the App applied when it created the issue.
    let bot = app.bot_id(repository).await?;
    let classes = classes(&read.issue, &authority, bot);
    let admitted = read.comments.admitted(&authority);
    let Ok(snapshot) = snapshot(&read.comments.texts(&read.issue, &admitted)) else {
        return left("its body is over the cap of SEC-4".to_owned());
    };
    let governing = match app.policy_at(repository, &policy_sha).await?.read {
        Ok(governing) => governing,
        Err(fault) => {
            return left(format!(
                "the policy at its `policy_sha` {} is not valid: {fault} (16.3)",
                policy_sha.0
            ));
        }
    };
    let ci = factory_core::ci::of_repository(
        shared.config,
        &repository.to_string(),
        &governing.policy.ci.extra_required_checks,
    );
    let enforcement_mode = Some(app.enforcement(repository, &ci).await?.mode);
    // ORCH-10: a review on an earlier head was answered by the round that
    // the later head came from.
    let reviews = app.reviews(repository, pr).await?;
    let review = reviews
        .iter()
        .rev()
        .find(|review| review.commit.as_ref() != Some(&pushed))
        .map(|review| factory_core::engine::ReviewId(review.id));
    let mut resumed = resumed(stage, head, &pull);
    // 5.5, D-68: a run whose verdict passed but whose `ready` did not yet
    // complete `factory/review` is reviewed anew from `ci`: a rebuild holds
    // no verdict, and `ready` would otherwise leave the check queued.
    if resumed == Stage::Ready
        && app
            .awaits_check_of(repository, &pushed, FactoryCheck::Review, &marker.run_id)
            .await?
    {
        resumed = Stage::Ci;
    }
    let claimed_at = found
        .created_at
        .as_deref()
        .and_then(factory_github::app::timestamp)
        .map_or_else(|| shared.clock.now(), timestamp_of);
    let rounds = &marker.rounds;
    let row = RunRow {
        id: run,
        issue: IssueKey {
            repo: shared.repo,
            number,
        },
        claimed_at,
        stage: resumed,
        status: RunStatus::Active,
        attempt: marker.attempt,
        rounds: factory_core::engine::Rounds {
            plan: rounds.plan,
            verify: rounds.verify,
            ci: rounds.ci,
            review: rounds.review,
            human: rounds.human,
            merge_conflict: rounds.merge_conflict,
        },
        deadline: None,
        branch: Some(work_branch(number)),
        pull_request: Some(pr),
        status_comment: Some(found.id),
        snapshot: StoredSnapshot {
            bytes: encode_snapshot(&snapshot, &classes, &approver)
                .to_string()
                .into_bytes(),
            snapshot_sha256: marker
                .snapshot_sha256
                .clone()
                .unwrap_or_else(|| snapshot.snapshot_sha256.clone()),
            title_body_sha256: marker
                .title_body_sha256
                .clone()
                .unwrap_or_else(|| snapshot.title_body_sha256.clone()),
        },
        base_sha: base_sha.clone(),
        policy_sha: policy_sha.clone(),
        ref_attempted: true,
        candidate: None,
        captured_tree: None,
        pushed_head: Some(pushed.clone()),
        feedback: None,
        hit: None,
        enforcement_mode,
        size_strikes: marker.size_strikes,
        review,
        engine: EngineRun {
            head: Some(pushed.clone()),
            pushed: std::iter::once(pushed.clone()).collect(),
            pull_request: true,
            status_comment: true,
            reviews: review.into_iter().collect(),
            ..EngineRun::default()
        },
        spend: Usage {
            micro_usd: micro_usd(marker.spend_usd),
            ..Usage::default()
        },
    };
    let detail = json!({
        "marked": marked,
        "stage": resumed.name(),
        "status_comment": found.id,
        "pull_request": pr,
        "head": pushed.0,
        "branch_head": branch.head.0,
        "head_accepted": head == Head::Accepted,
        "foreign_head": head == Head::Foreign,
        "base_sha": base_sha.0,
        "policy_sha": policy_sha.0,
        "approver": approver.login,
        "approved_at": approved_at,
        "spend_usd": marker.spend_usd,
        "review": review.map(|review| review.0),
        "enforcement_mode": enforcement_mode.map(|mode| mode.name()),
        "marker": serde_json::to_value(&marker).unwrap_or(Value::Null),
    });
    Ok(Kept::Row(Box::new(row), stage, detail))
}

/// Micro-dollars from the dollars of a marker, rounded to the nearest; a
/// value that is no amount counts as none.
fn micro_usd(dollars: f64) -> u64 {
    // A negative amount, `NaN` and an infinity are no `u64` as text.
    format!("{:.0}", dollars * 1_000_000.0).parse().unwrap_or(0)
}

/// `sf rebuild`: the report on stdout, as JSON with `--json`, and 0 once
/// the rows are committed; a failure, with its reason on stderr, otherwise.
pub fn main(json: bool) -> ExitCode {
    let fail = |error: &str| {
        eprintln!("sf rebuild: {error}");
        ExitCode::FAILURE
    };
    let config = match sandbox_exec::operator_config() {
        Ok(config) => config,
        Err(error) => return fail(&error.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(&format!("cannot start the runtime: {error}")),
    };
    let rebuilt = runtime.block_on(rebuild(
        &config,
        Inputs {
            api: factory_github::gateway::API,
            timer: Arc::new(SystemTimer::default()),
            clock: &SystemClock,
        },
    ));
    match rebuilt {
        Ok(report) => {
            print!("{}", report.printed(json));
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(open: bool, draft: bool) -> PullRequestRead {
        PullRequestRead {
            number: 2,
            open,
            merged: !open,
            draft,
            head: None,
        }
    }

    #[test]
    fn a_marked_stage_is_kept_where_github_supports_it() {
        for stage in [Stage::Ci, Stage::Ready, Stage::HumanReview, Stage::Merge] {
            assert_eq!(resumed(stage, Head::Marked, &pull(true, false)), stage);
            assert_eq!(resumed(stage, Head::Foreign, &pull(true, false)), stage);
            // ORCH-9 answers a merged pull request.
            assert_eq!(resumed(stage, Head::Marked, &pull(false, false)), stage);
        }
    }

    #[test]
    fn an_open_draft_takes_a_run_after_ready_back_to_ready() {
        let draft = pull(true, true);
        assert_eq!(resumed(Stage::Ci, Head::Marked, &draft), Stage::Ci);
        assert_eq!(resumed(Stage::Ready, Head::Marked, &draft), Stage::Ready);
        assert_eq!(
            resumed(Stage::HumanReview, Head::Marked, &draft),
            Stage::Ready
        );
        assert_eq!(resumed(Stage::Merge, Head::Marked, &draft), Stage::Ready);
    }

    #[test]
    fn an_accepted_head_resumes_at_ci() {
        for stage in [Stage::Ci, Stage::Ready, Stage::HumanReview, Stage::Merge] {
            assert_eq!(
                resumed(stage, Head::Accepted, &pull(true, false)),
                Stage::Ci
            );
        }
    }

    #[test]
    fn the_report_names_each_run_as_text_and_as_json() {
        let report = Report {
            rebuilt: vec![Rebuilt {
                repository: "o/r".to_owned(),
                number: 7,
                run: RunId(1),
                marked: Stage::HumanReview,
                stage: Stage::Ready,
            }],
            left: vec![Left {
                repository: "o/r".to_owned(),
                number: 9,
                marked: Some("implement".to_owned()),
                why: "a reason".to_owned(),
            }],
        };
        let text = report.printed(false);
        assert_eq!(text, report.text());
        assert!(text.starts_with("sf rebuild: rebuilt 1 run(s), and left 1 (8.4)\n"));
        assert!(text.contains(&format!(
            "rebuilt: run {} of o/r#7 at the stage `ready`, its marker's `human_review`",
            run_id_text(RunId(1))
        )));
        assert!(text.contains("not rebuilt: o/r#9, at the stage `implement`: a reason"));
        let json: Value = serde_json::from_str(&report.printed(true)).unwrap();
        assert_eq!(
            json,
            json!({
                "rebuilt": [{
                    "repository": "o/r",
                    "issue": 7,
                    "run": run_id_text(RunId(1)),
                    "stage": "ready",
                    "marked": "human_review",
                }],
                "left": [{
                    "repository": "o/r",
                    "issue": 9,
                    "marked": "implement",
                    "why": "a reason",
                }],
            })
        );
        let none = Report {
            rebuilt: Vec::new(),
            left: vec![Left {
                marked: None,
                ..report.left[0].clone()
            }],
        };
        assert!(
            none.text().contains("o/r#9, at no marker: a reason"),
            "{}",
            none.text()
        );
    }

    #[test]
    fn the_spend_of_a_marker_is_taken_in_micro_dollars() {
        assert_eq!(micro_usd(3.41), 3_410_000);
        assert_eq!(micro_usd(0.0), 0);
        assert_eq!(micro_usd(-1.0), 0);
        assert_eq!(micro_usd(f64::NAN), 0);
        assert_eq!(micro_usd(f64::INFINITY), 0);
        assert_eq!(micro_usd(0.000_000_4), 0);
    }

    #[test]
    fn the_stages_that_a_rebuild_tells_apart_are_named_as_7_3_writes_them() {
        for stage in [
            Stage::Ci,
            Stage::Ready,
            Stage::HumanReview,
            Stage::Merge,
            Stage::PlanGate,
        ] {
            assert_eq!(stage_of(stage.name()), Some(stage));
        }
        // A run cut off in `review` resumes at `ci`, and is reviewed anew.
        assert_eq!(stage_of(Stage::Review.name()), Some(Stage::Ci));
        assert_eq!(stage_of("implement"), None);
    }
}
