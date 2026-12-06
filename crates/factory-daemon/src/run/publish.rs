//! The stage `publish` of `sf run` (9.4, 8.5): the push of the candidate of
//! the `runs` row, the draft pull request and the three factory checks, the
//! writes that [`engine::step`] asks for, each made by `sf run` itself in
//! that order and under its key of 8.5, with the result of each committed
//! with the row in one transaction (ORCH-7). The row leaves `publish` only
//! when all have their results, so a `sf run` that is cut off before that
//! leaves the run at `publish`, and the next one starts the stage over: the
//! key of each write finds what is there already.
//!
//! - **The push.** The remote ref is read first (8.5). A head that is the
//!   candidate counts as pushed; a head that is the one that the factory
//!   last pushed, or `base_sha` before the first push, is pushed over as a
//!   fast-forward; any other head, or none, is a foreign commit, which
//!   stops the run (ORCH-9, ORCH-11). The installation token reaches the
//!   read and the push through the credential helper of `sf` alone (13.5).
//!   A push that GitHub refuses stops the run with the lines that git
//!   printed from it, which name the rule (GH-22).
//! - **The pull request.** It is looked up by its head branch before it is
//!   created (8.5). A new one is a draft into the default branch, with the
//!   title that 9.4 generates from the issue's; one that is there has its
//!   body written again. Its body is the cut of VAL-14a, read from the
//!   results of integrity and verify for the candidate. Both texts take the
//!   way of `factory-github`, so a value of the literal-token scan in
//!   either, from the issue's title or its outcome, stops the run with no
//!   pull request written, after the push (SEC-13). It then carries
//!   `factory:origin` (5.6) and, where the integrity check flagged the
//!   candidate, `factory:protected-change` (VAL-3, VAL-14a).
//!
//! - **The checks.** Then the three factory checks are reported on the head
//!   just pushed, each under its key of 8.5, as its module `checks` says
//!   (5.5, GH-9).
//!
//! The run then stands at `ci`, where `sf run` waits for its checks, as its
//! module `ci` says (ORCH-12).

use std::path::Path;

use factory_core::ecosystem::Reason;
use factory_core::engine::{
    self, Effect, Event, Rest, Sha, Stage, State, Stop, Write, WriteOutcome,
};
use factory_core::issue::{SectionName, parse, pull_request_title};
use factory_core::outbound::fence;
use factory_git::{Branch, Credential, Error as GitError, Git as _, Oid};
use factory_github::gateway::Error as GitHubError;
use factory_github::reads::work_branch;
use factory_github::text::{Surface, Text};
use factory_store::{NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::{Context, RunDir};
use super::{
    Halt, Outcome, Published, WriteStop, Written, checks, decode, deterministic, outcome_text,
    run_id_text, status,
};
use crate::failpoint;

/// The user name of an installation token in git's protocol.
const TOKEN_USER: &str = "x-access-token";

/// The labels that every pull request of the factory carries (5.6), and the
/// one that a flag adds (VAL-3).
const ORIGIN: &str = "factory:origin";
const PROTECTED: &str = "factory:protected-change";

/// The cap of the block of the outcome, with its fence: 32 KiB and 64
/// bytes. The body of an issue is at most 32 KiB after sanitisation
/// (SEC-4), so its outcome fits.
const OUTCOME_CAP: usize = 32_832;

/// The cap of the block of the listing of one flagged rule, with its fence
/// *(tunable)*. GitHub takes a body of 65,536 characters, and the outcome
/// and three such blocks fit.
const LISTING_CAP: usize = 8 * 1024;

/// Makes the writes of `publish` that the engine asked for in `effects`,
/// for the run of `row` whose engine is `state`, and says where the run is.
///
/// # Errors
///
/// What failed on the host or the store, or a failure of GitHub or of the
/// push that is no Deterministic one (8.6). The run then keeps the stage
/// `publish`, which the next `sf run` starts over.
pub(super) async fn run(
    context: &Context<'_>,
    mut row: RunRow,
    mut state: State,
    effects: Vec<Effect>,
) -> Result<Outcome, String> {
    let mut pending: std::collections::VecDeque<Effect> = effects.into();
    let mut stop = None;
    let mut created = false;
    while let Some(effect) = pending.pop_front() {
        let Effect::Write { id, write } = effect else {
            continue;
        };
        let written = match &write {
            Write::Push { candidate } => push(context, &mut row, candidate).await?,
            Write::ReportCheck { check, head } => {
                checks::report(context, &mut row, *check, head).await?
            }
            Write::UpsertPullRequest => {
                let (written, made) = pull_request(context, &mut row).await?;
                created = made;
                written
            }
            // The marker of `ci`, with the head and the pull request, or the
            // report of a stop as the last error (5.4, ORCH-11).
            Write::UpdateStatusComment => {
                let run = state
                    .runs
                    .get(&row.id)
                    .cloned()
                    .ok_or("the engine lost the run of the publish")?;
                let last_error = match run.rest {
                    Some(Rest::Stopped(_)) => {
                        let outcome = ended(context, &row, &run, stop.clone(), created)?;
                        let target = format!("{}#{}", context.repository, row.issue.number);
                        Some(outcome_text(&target, &outcome))
                    }
                    _ => None,
                };
                status::make(context, &mut row, &run, &write, last_error.as_deref()).await?
            }
            other => {
                return Err(format!(
                    "the engine asked for {other:?} at `publish`, which this build does not make"
                ));
            }
        };
        let (next, more) = engine::step(
            state,
            Event::WriteCompleted {
                effect: id,
                outcome: written.outcome,
            },
        );
        state = next;
        pending.extend(more);
        let run = state
            .runs
            .get(&row.id)
            .ok_or("the engine lost the run of the publish")?;
        row.stage = run.stage;
        row.status = run.status;
        let mut detail = json!({
            "effect": id.seq,
            "write": write.name(),
            "outcome": written.outcome.name(),
        });
        if let (Value::Object(detail), Value::Object(more)) = (&mut detail, written.detail) {
            detail.extend(more);
        }
        context
            .store
            .commit(
                Transition::event(NewEvent {
                    run: row.id,
                    at: context.clock.now(),
                    kind: "write_completed".to_owned(),
                    detail: detail.to_string(),
                })
                .with_run(RunWrite::Update(row.clone())),
            )
            .map_err(|error| error.to_string())?;
        // The first stop is the one reported: a write of the status comment
        // that fails after it keeps it (ORCH-11).
        if stop.is_none() {
            stop = written.stop;
        }
    }
    let run = state
        .runs
        .get(&row.id)
        .ok_or("the engine lost the run of the publish")?;
    ended(context, &row, run, stop, created)
}

/// Where the run of `row`, whose engine is `run`, stands after the writes of
/// `publish`, with `stop`, what stopped it where a write failed.
fn ended(
    context: &Context<'_>,
    row: &RunRow,
    run: &engine::Run,
    stop: Option<WriteStop>,
    created: bool,
) -> Result<Outcome, String> {
    match (run.rest, stop) {
        // The run waits at `ci` (ORCH-12).
        (None, _) => published(context, row, true, created),
        (Some(Rest::Stopped(Stop::Hit)), _) => Ok(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::Hit {
                places: row
                    .hit
                    .as_deref()
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect(),
            },
        }),
        (Some(Rest::Stopped(_)), Some(stop)) => Ok(Outcome::Stopped {
            run: row.id,
            stage: run.stage,
            status: run.status,
            stop,
        }),
        (rest, _) => Err(format!(
            "the engine left the run of the publish at the stage `{}`, at rest as {rest:?}",
            run.stage.name()
        )),
    }
}

/// The outcome of a run that the row has at `ci` or later, published: by
/// this `sf run` where `now`, and with a pull request that it created where
/// `created`.
pub(super) fn published(
    context: &Context<'_>,
    row: &RunRow,
    now: bool,
    created: bool,
) -> Result<Outcome, String> {
    let number = row
        .pull_request
        .ok_or("the run is published with no pull request on its row (ORCH-6)")?;
    Ok(Outcome::Published {
        run: row.id,
        stage: row.stage,
        published: Published {
            branch: work_branch(row.issue.number),
            pull_request: number,
            url: format!("https://github.com/{}/pull/{number}", context.repository),
            head: row.pushed_head.clone(),
            now,
            created,
        },
        verified: None,
        wait: None,
    })
}

/// The credential of git for the installation token of the repository.
async fn credential(context: &Context<'_>) -> Result<Result<Credential, Written>, String> {
    let token = match context.app.token(context.repository).await {
        Ok(token) => token,
        Err(error) => {
            return deterministic("the token of the push", Stage::Publish, &error).map(Err);
        }
    };
    Credential::new(TOKEN_USER, token.secret())
        .map(Ok)
        .map_err(|error| format!("the installation token is no credential of git: {error}"))
}

/// The push of `candidate` under its key of 8.5.
async fn push(context: &Context<'_>, row: &mut RunRow, candidate: &Sha) -> Result<Written, String> {
    let credential = match credential(context).await? {
        Ok(credential) => credential,
        Err(written) => return Ok(written),
    };
    let name = work_branch(row.issue.number);
    let branch = Branch::new(&name).map_err(|error| error.to_string())?;
    let commit = Oid::parse(&candidate.0).map_err(|error| error.to_string())?;
    let remote = (context.sessions.remote)(context.repository)?;
    let git = context.sessions.git;
    let transient = |what: &str, error: &GitError| {
        format!(
            "{what} failed: {error}. The run keeps the stage `publish`, and the next `sf run` \
             starts it over (ORCH-7)"
        )
    };
    let head = git
        .remote_head(&remote, &branch, &credential)
        .await
        .map_err(|error| transient("the read of the remote ref", &error))?;
    let last = row
        .pushed_head
        .clone()
        .unwrap_or_else(|| row.base_sha.clone());
    let foreign = |sha: Option<Sha>| Written {
        outcome: WriteOutcome::ForeignCommit,
        detail: json!({ "branch": name, "head": sha.as_ref().map(|sha| &sha.0) }),
        stop: Some(WriteStop::ForeignCommit {
            branch: name.clone(),
            sha,
        }),
    };
    match head.map(|head| Sha(head.as_str().to_owned())) {
        // 8.5: pushed already, by a `sf run` that was cut off before its
        // result was recorded.
        Some(head) if head == *candidate => {
            row.pushed_head = Some(candidate.clone());
            return Ok(Written::succeeded(
                json!({ "branch": name, "head": candidate.0, "replay": true }),
            ));
        }
        Some(head) if head == last => {}
        other => return Ok(foreign(other)),
    }
    let host_git = RunDir::new(context.config.data_dir.as_path(), row.id).host_git();
    match git
        .push(&host_git, &remote, &commit, &branch, &credential)
        .await
    {
        Ok(()) => {}
        Err(GitError::PushRefused { lines }) => {
            return Ok(Written {
                outcome: WriteOutcome::Failed,
                detail: json!({ "branch": name, "refused": lines }),
                stop: Some(WriteStop::PushRefused {
                    branch: name.clone(),
                    lines,
                }),
            });
        }
        // The head moved between the read and the push.
        Err(GitError::NotFastForward) => return Ok(foreign(None)),
        Err(error) => return Err(transient("the push", &error)),
    }
    failpoint::hit("push");
    row.pushed_head = Some(candidate.clone());
    Ok(Written::succeeded(
        json!({ "branch": name, "head": candidate.0, "from": last.0 }),
    ))
}

/// The upsert of the pull request under its key of 8.5, with its labels,
/// and whether it created the pull request.
async fn pull_request(context: &Context<'_>, row: &mut RunRow) -> Result<(Written, bool), String> {
    let app = context.app;
    let repository = context.repository;
    let candidate = row
        .candidate
        .clone()
        .ok_or("the run stands at `publish` with no candidate on its row (ORCH-6)")?;
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    let body = Body::read(&dirs.stages(), &candidate.sha)?;
    let flagged = !body.flags.is_empty();
    let text = body.text(row)?;
    let name = work_branch(row.issue.number);
    let open = match app.open_pull_request(repository, &name).await {
        Ok(open) => open,
        Err(error) => {
            return deterministic("the read of the pull request", Stage::Publish, &error)
                .map(|written| (written, false));
        }
    };
    let created = open.is_none();
    let written = match open {
        Some(open) => {
            let updated = app
                .update_pull_request_body(repository, open.number, &text)
                .await;
            if updated.is_ok() {
                failpoint::hit("update-pull-request");
            }
            updated
        }
        None => {
            let base = match app.default_branch(repository).await {
                Ok(base) => base,
                Err(error) => {
                    return deterministic("the read of the default branch", Stage::Publish, &error)
                        .map(|written| (written, false));
                }
            };
            let snapshot = decode(&row.snapshot)?;
            let title = Text::new(pull_request_title(&snapshot.title.text));
            let made = app
                .create_pull_request(repository, &name, &base, &title, &text)
                .await;
            if made.is_ok() {
                failpoint::hit("create-pull-request");
            }
            made
        }
    };
    let pull = match written {
        Ok(pull) => pull,
        Err(GitHubError::Credential { surface }) => return Ok((hit(row, surface), false)),
        Err(error) => {
            return deterministic("the write of the pull request", Stage::Publish, &error)
                .map(|written| (written, false));
        }
    };
    row.pull_request = Some(pull.number);
    // 8.5: the labels are read before they change.
    let carried = match app.issue_labels(repository, pull.number).await {
        Ok(carried) => carried,
        Err(error) => {
            return deterministic(
                "the read of the pull request's labels",
                Stage::Publish,
                &error,
            )
            .map(|written| (written, created));
        }
    };
    let wanted: &[&str] = if flagged {
        &[ORIGIN, PROTECTED]
    } else {
        &[ORIGIN]
    };
    let added: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|label| !carried.iter().any(|carried| carried == label))
        .collect();
    if !added.is_empty() {
        if let Err(error) = app.add_labels(repository, pull.number, &added).await {
            return deterministic(
                "the add of the pull request's labels",
                Stage::Publish,
                &error,
            )
            .map(|written| (written, created));
        }
        failpoint::hit("add-pull-request-labels");
    }
    Ok((
        Written::succeeded(json!({
            "pull_request": pull.number,
            "created": created,
            "labels": added,
        })),
        created,
    ))
}

/// The result of a write whose text held a value of the literal-token scan
/// for `surface` (SEC-13): the write is not made, and the run never goes
/// on. The row records the place, never the value.
pub(super) fn hit(row: &mut RunRow, surface: Surface) -> Written {
    let place = surface.to_string();
    row.hit = Some(place.clone());
    Written {
        outcome: WriteOutcome::Hit,
        detail: json!({ "hits": [place] }),
        stop: None,
    }
}

/// A rule that flagged the candidate, with its listing, as the result of
/// integrity holds it.
pub(super) struct FlagListing {
    rule: String,
    /// The summary of the protected-path rule (VAL-3b), empty for another.
    summary: Vec<String>,
    paths: Vec<String>,
    /// The groups of the dependency rule, each reason with its lines
    /// (VAL-5g), empty for another.
    reasons: Vec<(String, Vec<String>)>,
    left_out: u64,
}

impl FlagListing {
    /// The listings of the rules that flagged the candidate in `integrity`,
    /// a result of the integrity stage.
    pub(super) fn of(integrity: &Value) -> Vec<Self> {
        integrity["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|rule| rule["outcome"] == "flag")
            .map(|rule| {
                let listing = &rule["listing"];
                let strings = |value: &Value| -> Vec<String> {
                    value
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                };
                Self {
                    rule: rule["rule"].as_str().unwrap_or_default().to_owned(),
                    summary: strings(&listing["summary"]),
                    paths: strings(&listing["paths"]),
                    reasons: listing["reasons"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|group| {
                            (
                                group["reason"].as_str().unwrap_or_default().to_owned(),
                                strings(&group["paths"]),
                            )
                        })
                        .collect(),
                    left_out: listing["left_out"].as_u64().unwrap_or_default(),
                }
            })
            .collect()
    }

    /// `text` with each of `flags` after it: the rule, its listing fenced
    /// as GH-5c writes its paths, and how many lines the block does not
    /// name (VAL-3). The listing of the protected-path rule is two blocks,
    /// each under a caption of the host's: the summary, and the paths
    /// (VAL-3b). That of the dependency rule is one block for each reason,
    /// under the reason in the host's words (VAL-5g).
    pub(super) fn listed(mut text: Text, flags: &[Self]) -> Text {
        for flag in flags {
            let more = flag.not_named();
            text = text.host(format!("\nThe rule `{}`:\n\n", flag.rule));
            if !flag.summary.is_empty() {
                text = text
                    .host("Each pattern, with the number of paths that it matched:\n\n")
                    .fenced(flag.summary.join("\n"), LISTING_CAP)
                    .host("\nEach path, with the pattern that it matched:\n\n");
            }
            if flag.reasons.is_empty() {
                text = text.fenced(flag.paths.join("\n"), LISTING_CAP);
            }
            for (i, (reason, lines)) in flag.reasons.iter().enumerate() {
                let gap = if i == 0 { "" } else { "\n" };
                text = text
                    .host(format!("{gap}{}:\n\n", caption(reason)))
                    .fenced(lines.join("\n"), LISTING_CAP);
            }
            if more > 0 {
                text = text.host(format!("\nand {more} more, which the journal holds.\n"));
            }
        }
        text
    }

    /// How many lines of the listing its block does not name: those that
    /// the listing left out and those that the cap of the block leaves out
    /// (VAL-3).
    fn not_named(&self) -> u64 {
        let dropped = std::iter::once(&self.paths)
            .chain(self.reasons.iter().map(|(_, lines)| lines))
            .map(|lines| fence(&lines.join("\n"), LISTING_CAP).dropped_lines)
            .sum::<usize>();
        self.left_out + u64::try_from(dropped).unwrap_or(u64::MAX)
    }
}

/// The caption of a reason of the dependency rule, in the host's words
/// (VAL-5g): the reason, and for one that counts, what the number counts.
/// A reason that this build does not know is written as the result holds
/// it, since the host wrote that result.
fn caption(reason: &str) -> String {
    let counted = Reason::ALL
        .iter()
        .find(|known| known.name() == reason)
        .is_some_and(|known| known.counted());
    let mut caption = String::new();
    let mut chars = reason.chars();
    if let Some(first) = chars.next() {
        caption.extend(first.to_uppercase());
        caption.push_str(chars.as_str());
    }
    if counted {
        caption.push_str(", with the number of entries or packages that drew it");
    }
    caption
}

/// What the body of the pull request reads of the results of the candidate
/// that it publishes (VAL-14a).
struct Body {
    integrity_seq: u64,
    integrity_outcome: String,
    flags: Vec<FlagListing>,
    verify_seq: u64,
    verify_outcome: String,
}

impl Body {
    /// The latest result of integrity and of verify in `stages` for
    /// `candidate`.
    fn read(stages: &Path, candidate: &Sha) -> Result<Self, String> {
        let (integrity_seq, integrity) = latest(stages, "integrity", candidate)?;
        let (verify_seq, verify) = latest(stages, "verify", candidate)?;
        let flags = FlagListing::of(&integrity);
        Ok(Self {
            integrity_seq,
            integrity_outcome: integrity["outcome"].as_str().unwrap_or_default().to_owned(),
            flags,
            verify_seq,
            verify_outcome: verify["outcome"].as_str().unwrap_or_default().to_owned(),
        })
    }

    /// The cut of the template of 11.6 that VAL-14a gives the draft: the
    /// outcome and `Closes #n`, the flags with their listings, the risk and
    /// the tier, the results of integrity and verify, the run id and the
    /// factory version. The outcome and every listing pass through the
    /// encoder (GH-5a, GH-5c). The enforcement mode is shown where the run
    /// holds it (DEP-1): a run claimed by a build that detected none holds
    /// none.
    fn text(&self, row: &RunRow) -> Result<Text, String> {
        let snapshot = decode(&row.snapshot)?;
        let classes: Value = serde_json::from_slice(&row.snapshot.bytes)
            .map(|value: Value| value["classes"].clone())
            .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
        let body = &snapshot.body.text;
        let outcome = parse(body)
            .ok()
            .and_then(|sections| {
                sections
                    .get(SectionName::Outcome)
                    .map(|section| section.text.to_owned())
            })
            .unwrap_or_default();
        // VAL-3: the flagged rules stand at the top of the body, each with
        // its listing; the host's text starts it (GH-5a).
        let mut text = if self.flags.is_empty() {
            Text::new("## Outcome\n\n")
        } else {
            let text = Text::new(
                "## Integrity flags\n\nThe integrity check flagged the candidate, and a human \
                 decides the merge (VAL-3).\n",
            );
            FlagListing::listed(text, &self.flags).host("\n## Outcome\n\n")
        };
        text = text
            .fenced(outcome.trim(), OUTCOME_CAP)
            .host(format!("\nCloses #{}\n", row.issue.number));
        let tier = classes["tier"]
            .as_u64()
            .map_or_else(String::new, |tier| format!("| Tier | {tier} |\n"));
        let risk = classes["risk"]
            .as_str()
            .map_or_else(String::new, |risk| format!("| Risk | {risk} |\n"));
        let mode = row.enforcement_mode.map_or_else(String::new, |mode| {
            format!("| Enforcement mode | {mode} |\n")
        });
        Ok(text.host(format!(
            "\n## Run\n\n| | |\n|---|---|\n{risk}{tier}\
             | Integrity | {}, stage execution {} |\n\
             | Verify | {}, stage execution {} |\n\
             {mode}\
             | Run | `{}` |\n\
             | Factory version | {} |\n",
            result_word(&self.integrity_outcome),
            self.integrity_seq,
            result_word(&self.verify_outcome),
            self.verify_seq,
            run_id_text(row.id),
            env!("CARGO_PKG_VERSION"),
        )))
    }
}

/// The word of the body for the outcome of a stage execution, as its
/// result names it: `passed` for one that succeeded.
fn result_word(outcome: &str) -> &str {
    if outcome == "succeeded" {
        "passed"
    } else {
        outcome
    }
}

/// The result `stages/<seq>-<stage>.json` of the highest `<seq>` that ran on
/// `candidate`, with its `<seq>`.
pub(super) fn latest(stages: &Path, stage: &str, candidate: &Sha) -> Result<(u64, Value), String> {
    let suffix = format!("-{stage}.json");
    let entries = std::fs::read_dir(stages)
        .map_err(|error| format!("cannot read {}: {error}", stages.display()))?;
    let mut found: Option<(u64, Value)> = None;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {error}", stages.display()))?;
        let name = entry.file_name();
        let Some(seq) = name
            .to_str()
            .and_then(|name| name.strip_suffix(&suffix))
            .and_then(|seq| seq.parse::<u64>().ok())
        else {
            continue;
        };
        if found.as_ref().is_some_and(|(best, _)| *best >= seq) {
            continue;
        }
        let path = entry.path();
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} holds no result: {error}", path.display()))?;
        if value["candidate"] == candidate.0 {
            found = Some((seq, value));
        }
    }
    found.ok_or_else(|| {
        format!(
            "{} holds no result of `{stage}` for the candidate {}, which the body of the pull \
             request and the check runs read (VAL-14a, 5.5)",
            stages.display(),
            candidate.0
        )
    })
}

#[cfg(test)]
mod tests {
    use factory_core::engine::Sha;
    use serde_json::json;

    use factory_github::text::Text;

    use super::{FlagListing, LISTING_CAP, caption, latest};

    #[test]
    fn the_lines_that_the_cap_leaves_out_are_counted_with_those_the_listing_left_out() {
        let short = FlagListing {
            rule: "protected path".to_owned(),
            summary: vec!["a (1)".to_owned()],
            paths: vec!["a (a)".to_owned()],
            reasons: Vec::new(),
            left_out: 2,
        };
        assert_eq!(short.not_named(), 2);
        // Lines of 100 bytes, more than the cap holds.
        let line = "x".repeat(99);
        let long = FlagListing {
            rule: "protected path".to_owned(),
            summary: Vec::new(),
            paths: vec![line.clone(); LISTING_CAP / 100 + 10],
            reasons: Vec::new(),
            left_out: 1,
        };
        let fits = (LISTING_CAP - 20) / 100;
        assert_eq!(long.not_named(), 1 + (LISTING_CAP / 100 + 10 - fits) as u64);
        // The block of each reason of the dependency rule has its own cap.
        let by_reason = FlagListing {
            rule: "dependency".to_owned(),
            summary: Vec::new(),
            paths: Vec::new(),
            reasons: vec![
                (
                    "new dependency".to_owned(),
                    vec![line.clone(); LISTING_CAP / 100 + 10],
                ),
                (
                    "cannot be read".to_owned(),
                    vec![line; LISTING_CAP / 100 + 12],
                ),
            ],
            left_out: 3,
        };
        let lines = 2 * (LISTING_CAP / 100) + 10 + 12;
        assert_eq!(by_reason.not_named(), 3 + (lines - 2 * fits) as u64);
    }

    #[test]
    fn the_dependency_rule_is_listed_under_each_reason() {
        let integrity = json!({
            "rules": [
                { "rule": "workflow", "outcome": "pass" },
                {
                    "rule": "dependency",
                    "outcome": "flag",
                    "listing": {
                        "summary": [],
                        "paths": [],
                        "reasons": [
                            { "reason": "new dependency", "paths": ["deps.toml (2)", "a/deps.lock (1)"] },
                            { "reason": "lockfile removed", "paths": ["b/deps.lock"] },
                        ],
                        "left_out": 0,
                    },
                },
            ],
        });
        let flags = FlagListing::of(&integrity);
        assert_eq!(flags.len(), 1);
        assert_eq!(
            flags[0].reasons,
            [
                (
                    "new dependency".to_owned(),
                    vec!["deps.toml (2)".to_owned(), "a/deps.lock (1)".to_owned()]
                ),
                (
                    "lockfile removed".to_owned(),
                    vec!["b/deps.lock".to_owned()]
                ),
            ]
        );
        assert_eq!(
            FlagListing::listed(Text::new(""), &flags),
            Text::new("")
                .host("\nThe rule `dependency`:\n\n")
                .host("New dependency, with the number of entries or packages that drew it:\n\n")
                .fenced("deps.toml (2)\na/deps.lock (1)".to_owned(), LISTING_CAP)
                .host("\nLockfile removed:\n\n")
                .fenced("b/deps.lock".to_owned(), LISTING_CAP)
        );
    }

    #[test]
    fn a_caption_says_what_a_reason_counts() {
        assert_eq!(
            caption("checksum changed"),
            "Checksum changed, with the number of entries or packages that drew it"
        );
        assert_eq!(caption("cannot be read"), "Cannot be read");
        assert_eq!(caption("unknown"), "Unknown");
        assert_eq!(caption(""), "");
    }

    #[test]
    fn the_latest_result_of_the_candidate_is_read() {
        let dir = std::env::temp_dir().join(format!("sf-latest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (seq, candidate) in [(1, "a"), (3, "a"), (2, "a"), (5, "b")] {
            std::fs::write(
                dir.join(format!("{seq}-verify.json")),
                json!({ "candidate": candidate, "seq": seq }).to_string(),
            )
            .unwrap();
        }
        std::fs::write(
            dir.join("4-integrity.json"),
            json!({ "candidate": "a" }).to_string(),
        )
        .unwrap();

        let (seq, value) = latest(&dir, "verify", &Sha("a".to_owned())).unwrap();
        assert_eq!((seq, value["seq"].as_u64()), (3, Some(3)));
        assert_eq!(latest(&dir, "verify", &Sha("b".to_owned())).unwrap().0, 5);
        assert!(latest(&dir, "verify", &Sha("c".to_owned())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
