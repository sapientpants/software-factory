//! The stage `integrity` of `sf run` (11.3): the path rules, the build
//! script and dependency rules and the literal-token scan (SEC-13), run by
//! the host on the candidate of the `runs` row.
//!
//! - The diff of `base_sha..candidate` is made in `host.git` as VAL-5a says,
//!   and the rules read its entries with the built-in lists, the lists of the
//!   policy commit and its instruction set (VAL-5b, VAL-5e). The manifests
//!   and lockfiles of both trees are read from the object database as data,
//!   each regular file that a pattern of the ecosystem names (VAL-5e,
//!   VAL-5g).
//! - The scan reads every blob that the candidate's tree holds where it
//!   differs from the base tree, whole, every path of the diff and the commit
//!   message (SEC-13). A hit stops the run and is recorded on the row: no
//!   feedback is written and nothing is pushed (ORCH-11). The report names
//!   the place, never the value, with `[credential]` in a path that holds it.
//! - The size budget counts the changed lines of the host's diff, without
//!   the lockfiles and generated files that the policy commit names (VAL-5).
//!   It fails while `size_strikes` of the row is 0, and flags after (11.3).
//! - A `fail` returns the run to `implement` with the rules that failed and
//!   their paths, and the verify counter moves (VAL-4, ORCH-10); where the
//!   size budget failed, the feedback asks for a smaller change and
//!   `size_strikes` moves in the same transaction (ORCH-10); a workflow
//!   change in a `type:ci` issue stops the run instead (11.3, ORCH-11). A
//!   `flag` goes into the journal with its listing, and the run goes on to
//!   `verify` (VAL-3), which `sf run` goes on to.
//! - The result, with every rule and its findings, is written to
//!   `stages/<seq>-integrity.json` before the transaction that moves the
//!   row, where the body of the pull request reads it (VAL-14a).
//!
//! The stage runs on the host and starts no process of a worker, so it has
//! no `activities` row (ORCH-6): nothing of it is live for a reap to find. A
//! `sf run` that is cut off during it leaves the row at `integrity`, and the
//! next one makes the check again from the start, which gives the same
//! answer on the same candidate.

use std::collections::BTreeMap;
use std::path::Path;

use factory_core::ecosystem::Ecosystem;
use factory_core::engine::{
    self, ActivityId, ActivityOutcome, Event, Rest, Return, Sha, Stage, State, Stop,
};
use factory_core::implementer::{Feedback, Split};
use factory_core::integrity::{self, Contents, Finding, Lists, Matched, Outcome as RuleOutcome};
use factory_core::literal_scan::Scan;
use factory_core::path_form::{Note, listing_line};
use factory_git::{Git as _, Mode, Oid};
use factory_store::{Candidate, NewEvent, RunRow, RunWrite, Store as _, Transition};
use serde_json::{Value, json};

use super::implement::{Context, RunDir};
use super::{Flag, Halt, Outcome, at_commit, status};
use crate::failpoint;

/// The name of the files of a stage execution of `integrity`:
/// `<seq>-integrity<suffix>`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-integrity{suffix}")
}

/// How the check ended for `sf run`.
pub(super) enum Ended {
    /// It passed or flagged the candidate, and the run stands at `verify`,
    /// which `sf run` goes on to: each rule that flagged it (VAL-3).
    ToVerify(Vec<Flag>),
    /// It returned or stopped the run, and this says where the run is.
    Stopped(Box<Outcome>),
}

/// [`Ended::Stopped`] with `outcome`.
fn stopped(outcome: Outcome) -> Ended {
    Ended::Stopped(Box::new(outcome))
}

/// What the check found.
struct Checked {
    report: integrity::Report,
    /// The places of the hits of the scan, as the report writes them.
    hits: Vec<String>,
}

/// Runs the stage execution `id` of `integrity` for the run of `row`, whose
/// engine is `state`, and says how it ended.
///
/// # Errors
///
/// What failed on the host or the store. The run then keeps the stage
/// `integrity`, which the next `sf run` starts over.
pub(super) async fn run(
    context: &Context<'_>,
    row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Ended, String> {
    let candidate = row
        .candidate
        .clone()
        .ok_or("the run stands at `integrity` with no candidate on its row (ORCH-6)")?;
    // SEC-13: the value that this command read when it started. The
    // candidate is a session's work, and a session was given a value, so
    // the stage does not run without one to search for.
    let token = context.token.ok_or(
        "the operator configuration names no `[credentials] subscription_token_file`, so the \
         literal-token scan has no value to search for, and the integrity check of the \
         candidate does not run (SEC-13)",
    )?;
    let scan = Scan::new([token.value()]).map_err(|error| error.to_string())?;
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    let checked = tokio::select! {
        biased;
        // Nothing of the stage is live, so a shutdown drops it as a kill
        // would (ORCH-8).
        () = context.shutdown.cancelled() => {
            return Ok(stopped(Outcome::Interrupted { run: Some(row.id), stage: Some(row.stage), seq: None }));
        }
        checked = check(context, &row, &candidate, &dirs, &scan) => checked?,
    };
    end(context, row, state, id, (&candidate, &dirs), checked).await
}

/// The rules and the scan on `candidate`, the candidate of `row`.
async fn check(
    context: &Context<'_>,
    row: &RunRow,
    candidate: &Candidate,
    dirs: &RunDir,
    scan: &Scan,
) -> Result<Checked, String> {
    let git = context.sessions.git;
    let host_git = dirs.host_git();
    let oid = |sha: &Sha| Oid::parse(&sha.0).map_err(|error| error.to_string());
    let base = oid(&row.base_sha)?;
    let commit = oid(&candidate.sha)?;
    let governing = at_commit::read(
        git,
        &host_git,
        &oid(&row.policy_sha)?,
        factory_core::implementer::PROMPT_PATH,
    )
    .await?;
    let issue_type = super::issue_type(&row.snapshot)?;
    let instruction_set: Vec<Vec<u8>> = governing
        .instructions
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect();
    let failed = |error: factory_git::Error| format!("the candidate cannot be read: {error}");
    let entries = git
        .integrity_entries(&host_git, &base, &commit)
        .await
        .map_err(failed)?;
    let ecosystem = governing.policy.ecosystem.ecosystem();
    let contents = Contents {
        base: read_contents(git, &host_git, &base, ecosystem)
            .await
            .map_err(failed)?,
        candidate: read_contents(git, &host_git, &commit, ecosystem)
            .await
            .map_err(failed)?,
    };
    let mut report = integrity::check(
        &entries,
        &Lists {
            ecosystem,
            policy: &governing.policy,
            instruction_set: &instruction_set,
            spec_delta: issue_type.spec_delta,
            size_strikes: row.size_strikes,
        },
        &contents,
    );

    let mut hits = Vec::new();
    let written = |path: &[u8]| listing_line(&scan.redact(path), None, None);
    for change in git.diff(&host_git, &base, &commit).await.map_err(failed)? {
        let path = change.path.as_bytes();
        if !scan.search(path).is_empty() {
            hits.push(format!("the path {}", written(path)));
        }
        // A blob of the candidate, whole: a file, or the target of a link.
        if let Some(side) = change.new.filter(|side| side.mode != Mode::Gitlink) {
            let bytes = git
                .read_blob(&host_git, &side.object)
                .await
                .map_err(failed)?;
            if !scan.search(&bytes).is_empty() {
                hits.push(format!("the blob at {}", written(path)));
            }
        }
    }
    let message = git
        .commit_message(&host_git, &commit)
        .await
        .map_err(failed)?;
    if !scan.search(&message).is_empty() {
        hits.push("the commit message".to_owned());
    }
    // SEC-13: nothing that the stage writes, the journal and the feedback
    // among it, holds the value, in a path or in the target of a link, nor
    // among the large files (VAL-14c).
    for rule in report.rules_mut() {
        for finding in &mut rule.findings {
            finding.path = scan.redact(&finding.path);
            match &mut finding.matched {
                Matched::Link { target } => *target = scan.redact(target),
                Matched::NamedBy { manifest } => *manifest = scan.redact(manifest),
                Matched::Reason { names, .. } => {
                    for name in names {
                        *name = String::from_utf8_lossy(&scan.redact(name.as_bytes())).into_owned();
                    }
                }
                Matched::Pattern(_)
                | Matched::BuildKey
                | Matched::Attribute { .. }
                | Matched::Binary
                | Matched::Lines(_) => {}
            }
        }
    }
    for path in &mut report.large.paths {
        *path = scan.redact(path);
    }
    Ok(Checked { report, hits })
}

/// The bytes of each regular file of the tree of `commit` whose content the
/// rules read: the manifests and lockfiles of `ecosystem`, at any depth,
/// read from the object database as data (VAL-5e, INV-2). A symbolic link
/// is not read: the rules read its mode (VAL-5f).
async fn read_contents(
    git: &impl factory_git::Git,
    host_git: &Path,
    commit: &Oid,
    ecosystem: &dyn Ecosystem,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, factory_git::Error> {
    let mut files = BTreeMap::new();
    for (path, entry) in git.listing(host_git, commit).await? {
        if matches!(entry.mode.as_str(), "100644" | "100755")
            && integrity::reads_content(ecosystem, &path)
        {
            let oid = Oid::parse(&entry.oid).map_err(|error| factory_git::Error::Output {
                command: "git ls-tree".to_owned(),
                reason: error.to_string(),
            })?;
            files.insert(path, git.read_blob(host_git, &oid).await?);
        }
    }
    Ok(files)
}

/// The line of a finding (GH-5c): the path, a link's target, the pattern,
/// the manifest that names a build script, or the reason of the dependency
/// rule with the entries or packages that drew it, or the changed lines
/// that the size budget counted. The journal holds their names beside the
/// line (VAL-5g), and the attributes that drew the attribute rule beside
/// its lines (11.3). A binary file is its path alone (VAL-5i).
fn finding_line(finding: &Finding) -> String {
    match &finding.matched {
        Matched::Pattern(pattern) => {
            listing_line(&finding.path, None, Some(Note::Pattern(pattern.as_bytes())))
        }
        Matched::Link { target } => listing_line(&finding.path, Some(target), None),
        Matched::NamedBy { manifest } => {
            listing_line(&finding.path, None, Some(Note::Pattern(manifest)))
        }
        Matched::BuildKey => listing_line(&finding.path, None, Some(Note::Pattern(b"[build-key]"))),
        Matched::Attribute { .. } | Matched::Binary => listing_line(&finding.path, None, None),
        Matched::Lines(lines) => listing_line(
            &finding.path,
            None,
            Some(Note::Count(usize::try_from(*lines).unwrap_or(usize::MAX))),
        ),
        Matched::Reason { reason, names } => {
            let count = reason.counted().then_some(Note::Count(names.len()));
            format!(
                "{}: {}",
                reason.name(),
                listing_line(&finding.path, None, count)
            )
        }
    }
}

/// The names of the entries and packages that drew the dependency rule,
/// for the journal (VAL-5g): one object for each file and reason.
fn dependency_names(rule: &integrity::RuleReport) -> Vec<Value> {
    rule.findings
        .iter()
        .filter_map(|finding| match &finding.matched {
            Matched::Reason { reason, names } => Some(json!({
                "path": listing_line(&finding.path, None, None),
                "reason": reason.name(),
                "names": names,
            })),
            _ => None,
        })
        .collect()
}

/// The attributes that drew the attribute rule, for the journal (11.3):
/// one object for each path, with whether the diff added or changed one.
fn attribute_names(rule: &integrity::RuleReport) -> Vec<Value> {
    rule.findings
        .iter()
        .filter_map(|finding| match &finding.matched {
            Matched::Attribute { names, changed } => Some(json!({
                "path": listing_line(&finding.path, None, None),
                "names": names,
                "changed": changed,
            })),
            _ => None,
        })
        .collect()
}

/// The groups of the listing of the dependency rule, as the result of
/// integrity holds them: each reason with its lines (VAL-5g).
pub(super) fn reasons_json(reasons: &[(String, Vec<String>)]) -> Value {
    reasons
        .iter()
        .map(|(reason, lines)| json!({ "reason": reason, "paths": lines }))
        .collect()
}

/// Steps the engine on the end of the check, writes its result and the
/// feedback of a return, writes the report of a return or a stop into the
/// status comment, and commits the row with its event (ORCH-3, ORCH-6,
/// ORCH-10, ORCH-11, VAL-14a).
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    (candidate, dirs): (&Candidate, &RunDir),
    checked: Checked,
) -> Result<Ended, String> {
    let Checked { report, hits } = checked;
    let issue_type = super::issue_type(&row.snapshot)?;
    let drew = |outcome| -> Vec<&integrity::RuleReport> {
        report
            .rules()
            .into_iter()
            .filter(|rule| rule.outcome == outcome)
            .collect()
    };
    let failed = drew(RuleOutcome::Fail);
    let flagged = drew(RuleOutcome::Flag);
    let workflow = report.workflow.outcome == RuleOutcome::Fail;
    let outcome = if !hits.is_empty() {
        ActivityOutcome::Hit
    } else if workflow && issue_type.ci {
        ActivityOutcome::WorkflowChange
    } else if !failed.is_empty() {
        ActivityOutcome::GateFailed
    } else if !flagged.is_empty() {
        ActivityOutcome::Flagged
    } else {
        ActivityOutcome::Succeeded
    };
    let (state, effects) = engine::step(
        state,
        Event::ActivityEnded {
            activity: id,
            outcome: outcome.clone(),
            chain_digest: None,
        },
    );
    let run = state
        .runs
        .get(&row.id)
        .cloned()
        .ok_or("the engine lost the run of the integrity check")?;
    let kept = status::Kept::of(&row);

    let rules: Vec<Value> = report
        .rules()
        .into_iter()
        .map(|rule| {
            let mut value = json!({
                "rule": rule.rule.name(),
                "outcome": rule.outcome.name(),
                // VAL-3: the journal holds every path.
                "findings": rule.findings.iter().map(finding_line).collect::<Vec<_>>(),
            });
            if rule.rule == integrity::Rule::Dependency {
                value["dependencies"] = json!(dependency_names(rule));
            }
            if rule.rule == integrity::Rule::Attribute {
                value["attributes"] = json!(attribute_names(rule));
            }
            if rule.outcome == RuleOutcome::Flag {
                let listing = rule.listing();
                value["listing"] = json!({
                    "summary": listing.summary,
                    "paths": listing.paths,
                    "reasons": reasons_json(&listing.reasons),
                    "left_out": listing.left_out,
                });
            }
            value
        })
        .collect();
    let mut detail = json!({
        "seq": id.seq,
        "stage": Stage::Integrity.name(),
        "candidate": candidate.sha.0,
        "tree": candidate.tree.0,
        "rules": rules,
        "outcome": super::implement::outcome_name(&outcome),
        "next": run.stage.name(),
    });

    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let mut feedback_file = None;
    if run.rest == Some(Rest::Returned) {
        let split = (report.size_budget.outcome == RuleOutcome::Fail).then_some(Split {
            changed_lines: report.changed_lines,
            max_changed_lines: report.max_changed_lines,
        });
        // ORCH-10: the count moves with the return, in its transaction, and
        // the status comment of step 2 shows it.
        if split.is_some() {
            row.size_strikes = row.size_strikes.saturating_add(1);
        }
        let feedback = Feedback::IntegrityFailed {
            split,
            rules: failed
                .iter()
                .map(|rule| {
                    (
                        rule.rule.name().to_owned(),
                        rule.offending().map(finding_line).collect(),
                    )
                })
                .collect(),
        };
        let name = named(id.seq, ".md");
        let path = dirs.feedback().join(&name);
        std::fs::write(&path, feedback.render())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        failpoint::hit("integrity-return-feedback");
        detail["feedback"] = json!(name);
        row.feedback = Some(name);
        row.candidate = None;
        feedback_file = Some(path);
    }
    // VAL-14c: the large files, each path in the form of GH-5c and every
    // one of them, and the size of the whole diff, which the body names.
    detail["large"] = json!({
        "paths": report
            .large
            .paths
            .iter()
            .map(|path| listing_line(path, None, None))
            .collect::<Vec<_>>(),
        "lines": report.large.lines,
        "bytes": report.large.bytes,
        "collapses": report.large.collapses(),
    });
    // 11.3: what the size budget counted, against which budget, and the
    // count of its `fail`s that the row holds with this check.
    detail["size"] = json!({
        "changed_lines": report.changed_lines,
        "max_changed_lines": report.max_changed_lines,
        "size_strikes": row.size_strikes,
    });
    // SEC-13, ORCH-6: the hit is on the row, by its places alone.
    if !hits.is_empty() {
        detail["hits"] = json!(hits);
        row.hit = Some(hits.join("\n"));
    }
    // VAL-14a: the result, before the row leaves the stage. A check that
    // is made again on the same candidate writes the same file.
    let result = dirs.stages().join(named(id.seq, ".json"));
    std::fs::write(&result, format!("{detail:#}\n"))
        .map_err(|error| format!("cannot write {}: {error}", result.display()))?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    let ended = match run.rest {
        Some(Rest::Returned) => Ok(stopped(Outcome::Returned {
            run: row.id,
            cause: Return::IntegrityFailed,
            feedback: feedback_file.ok_or("a return without its feedback")?,
            session: None,
            wait: None,
        })),
        Some(Rest::Stopped(Stop::Hit)) => Ok(stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::Hit { places: hits },
        })),
        Some(Rest::Stopped(Stop::WorkflowChange)) => Ok(stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::WorkflowChange {
                candidate: candidate.sha.clone(),
                host_git: dirs.host_git(),
                paths: report.workflow.findings.iter().map(finding_line).collect(),
            },
        })),
        // The engine leaves a run that passed or was flagged at `verify`.
        None => Ok(Ended::ToVerify(
            flagged
                .iter()
                .map(|rule| Flag {
                    rule: rule.rule.name(),
                    listing: rule.listing(),
                })
                .collect(),
        )),
        rest => Err(format!(
            "the engine left the run at the stage `{}`, at rest as {rest:?}",
            run.stage.name()
        )),
    }?;
    // ORCH-10, step 2, and ORCH-11: the report, before the transaction.
    let ended = match ended {
        Ended::Stopped(outcome) => {
            let reported =
                status::reported(context, &mut row, kept, state, effects, *outcome).await?;
            if let Some(written) = reported.written {
                detail["status_comment"] = written;
            }
            stopped(reported.outcome)
        }
        ended => ended,
    };
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at: context.clock.now(),
                kind: "integrity_checked".to_owned(),
                detail: detail.to_string(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    Ok(ended)
}
