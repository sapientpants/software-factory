//! The stage `review` (7.3, 10.2, 11.5): one reviewer session, with a clean
//! context, on the head that the run pushed and whose required checks are
//! satisfied (VAL-8), as one stage execution. Its module is not `review`,
//! which is the wait in `human_review` (ORCH-12).
//!
//! - **Whether it runs** (VAL-13, CFG-1). [`skip`] reads it from the
//!   repository's entry of the operator configuration, the policy at the
//!   run's policy commit and the tier that the claim recorded. `publish`
//!   reports `factory/review` as `queued` where it runs and `skipped` with
//!   the reason where it does not (5.5, GH-8), and the `ci` wait sends
//!   satisfied checks to `review` or to `ready` by it.
//! - **The export** (WS-14). The candidate is checked out of `host.git`
//!   into `exec/<seq>/export/`, a directory made for this stage execution
//!   alone, and `CLAUDE.md`, `CLAUDE.local.md`, `.claude/` and `.mcp.json`
//!   are removed from it at any depth, as the second layer of AG-3a. The
//!   sandbox shows it read-only (10.2).
//! - **What the reviewer is given** (10.2, 10.4, AG-23). The snapshot, the
//!   repository instructions of the policy commit as data, the plan where
//!   the run has one, and the diff `base_sha..head` as the host computes it
//!   (VAL-5a), which the host writes to `handoff/diff.patch`. Not
//!   `progress.md`, and no gate feedback. No setup command runs: the reviewer
//!   has no shell (AG-22). Its proxy lists the model endpoint alone.
//! - **The model and the limits.** The model of `[models] review` (16.2),
//!   whose row of the price table the claim looked up (BUD-3), and the
//!   limits of section 14 with `[limits.session] review_usd` (16.4).
//! - **The gate** (VAL-11, 11.5). The host holds the result to the ids of
//!   the issue and computes the gate from it. The result and the gate are
//!   written to `stages/<seq>-review.json` before the transaction that ends
//!   the activity, where the check `factory/review` reads them (GH-9). A
//!   gate that passed leaves the run at `ready`, whose first write after
//!   the status comment completes the check as `success`. One that failed
//!   completes it as `failure`, then makes the writes of a return to
//!   `implement`, with the gate feedback of 10.4 and the review counter one
//!   higher (8.6, ORCH-10). A session that gave no result that the gate
//!   reads stops the run at `review` (ORCH-11).

use std::path::{Path, PathBuf};

use factory_agent::claude;
use factory_agent::driver::{Logs, Role, SessionSpec};
use factory_agent::session::{self, SessionId};
use factory_core::engine::{self, ActivityId, Event, Rest, Return, Stage, State, Stop};
use factory_core::input::{Handoff, Input};
use factory_core::issue::{self, Criterion, SectionName};
use factory_core::readiness::Tier;
use factory_core::reviewer::{self, Skip};
use factory_git::{Git as _, Oid};
use factory_sandbox::{Access, Mount};
use factory_store::{
    ActivityEnd, ActivityWrite, Candidate, NewEvent, RunRow, RunWrite, Store as _, Transition,
};
use serde_json::{Value, json};

use super::at_commit::{self, Governing};
use super::implement::{
    self, Context, Prepared, Ran, RunDir, instructions_json, read_if_there, remove, view_mounts,
};
use super::{Halt, Outcome, SessionReport, status};
use crate::failpoint;
use crate::sandbox_exec::{self, AGENT, Given, HOME, Layout};
use crate::session as supervision;

/// The names that the agent CLI loads unasked from its working directory,
/// which the host removes from the reviewer's export (AG-3a).
const LOADED_UNASKED: [&str; 4] = ["CLAUDE.md", "CLAUDE.local.md", ".claude", ".mcp.json"];

/// How the stage execution ended for the driver.
pub(super) enum Ended {
    /// The gate passed, and the run stands at `ready`, which the driver goes
    /// on to.
    Passed(SessionReport),
    /// It returned or stopped the run, and this says where the run is.
    Stopped(Box<Outcome>),
}

/// The name of the files of a stage execution of `review`:
/// `<seq>-review<suffix>`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-review{suffix}")
}

/// Why `review` is skipped for the run of `row`, or `None` where it runs
/// (VAL-13): from the repository's entry of the operator configuration, the
/// policy at the run's policy commit and the tier that the claim recorded.
///
/// # Errors
///
/// Where the policy commit or the tier cannot be read.
pub(super) async fn skip(context: &Context<'_>, row: &RunRow) -> Result<Option<Skip>, String> {
    let host_git = RunDir::new(context.config.data_dir.as_path(), row.id).host_git();
    let commit = Oid::parse(&row.policy_sha.0).map_err(|error| error.to_string())?;
    let governing = at_commit::read(
        context.sessions.git,
        &host_git,
        &commit,
        reviewer::PROMPT_PATH,
    )
    .await?;
    let skip = Skip::of(
        tier_of(&row.snapshot.bytes)?,
        governing.policy.stages.review,
        context.entry.review,
    );
    // A run claimed before the claim required the model is not held at a
    // stage that can never start (BUD-3).
    Ok(skip.or_else(|| {
        governing
            .policy
            .models
            .review
            .is_none()
            .then_some(Skip::NoModel)
    }))
}

/// The tier of the issue of the run of `row`, as the claim recorded it in
/// the snapshot of the row (6.1).
pub(super) fn tier_of(snapshot: &[u8]) -> Result<Tier, String> {
    let value: Value = serde_json::from_slice(snapshot)
        .map_err(|error| format!("the snapshot of the run row cannot be read: {error}"))?;
    match value["classes"]["tier"].as_u64() {
        Some(0) => Ok(Tier::Zero),
        Some(1) => Ok(Tier::One),
        Some(2) => Ok(Tier::Two),
        _ => Err("the snapshot of the run row records no tier of 6.1".to_owned()),
    }
}

/// Runs the stage execution `id` of `review` for the run of `row`, whose
/// engine is `state`, and says where the run is once it has ended.
///
/// # Errors
///
/// What failed on the host or the store before the activity was live, or in
/// recording its end: the run keeps the stage `review`. Where it fails after
/// the row is live, the activity is ended as abandoned once its instance is
/// destroyed.
pub(super) async fn run(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Ended, String> {
    let candidate = row
        .candidate
        .clone()
        .ok_or("the run stands at `review` with no candidate on its row (ORCH-6)")?;
    if row.pushed_head.as_ref() != Some(&candidate.sha) {
        return Err(format!(
            "the run stands at `review` with the candidate {}, which is not the head that it \
             pushed: the reviewer reads the head whose checks were satisfied (VAL-8)",
            candidate.sha.0
        ));
    }
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    dirs.create()?;
    // Nothing of the stage execution is live yet, so a shutdown leaves what
    // a kill would, and the next start removes what lies at a `<seq>` that
    // no row names.
    let prepared = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => {
            return Ok(stopped(Outcome::Interrupted {
                run: Some(row.id),
                stage: Some(row.stage),
                seq: None,
            }));
        }
        prepared = prepare(context, &row, &dirs, id, &candidate) => prepared?,
    };
    let (ran, report) =
        implement::run_session(context, &mut row, &state, id, &dirs, &prepared).await?;
    let export = prepared.layout.root.join("export");
    end(
        context,
        row,
        state,
        id,
        &dirs,
        (&candidate, &export),
        ran,
        report,
    )
    .await
}

/// Everything before the instance: the policy commit, the handoff, the
/// export and the session's input.
async fn prepare(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
    id: ActivityId,
    candidate: &Candidate,
) -> Result<Prepared, String> {
    let git = context.sessions.git;
    let host_git = dirs.host_git();
    let oid = |sha: &str| Oid::parse(sha).map_err(|error| error.to_string());
    let governing = at_commit::read(
        git,
        &host_git,
        &oid(&row.policy_sha.0)?,
        reviewer::PROMPT_PATH,
    )
    .await?;
    let Governing {
        policy,
        role_prompt,
        instructions,
        ..
    } = governing;
    let model = policy.models.review.clone().ok_or_else(|| {
        format!(
            "the policy at {} names no model for `review`, so no session starts (BUD-3)",
            row.policy_sha.0
        )
    })?;
    let token = context.token.ok_or(
        "the operator configuration names no `[credentials] subscription_token_file`, so no \
         agent session starts (16.4)",
    )?;
    let (claude, cli_mounts) = implement::agent(context).await?;

    let snapshot = super::decode(&row.snapshot)?;
    let sections = issue::parse(&snapshot.body.text)
        .map_err(|_| "the snapshot's body repeats a section name (WI-1a)".to_owned())?;
    let section = sections
        .get(SectionName::AcceptanceCriteria)
        .ok_or("the snapshot's body has no Acceptance criteria section (WI-4)")?;
    let criteria: Vec<Criterion<'_>> = issue::criteria(section.text)
        .map_err(|_| "the Acceptance criteria of the snapshot fail WI-3".to_owned())?;
    // 10.2, VAL-5a: the diff `base_sha..head` as the host computes it,
    // which the handoff view shows at its path.
    let patch = git
        .patch(&host_git, &oid(&row.base_sha.0)?, &oid(&candidate.sha.0)?)
        .await
        .map_err(|error| format!("the diff of the head cannot be made: {error}"))?;
    let diff = String::from_utf8_lossy(&patch).into_owned();
    std::fs::write(dirs.diff(), &diff)
        .map_err(|error| format!("cannot write {}: {error}", dirs.diff().display()))?;
    // A diff over the cap is read from its file (VAL-5b).
    let inline = reviewer::prompt_diff(&diff, &format!("{}/diff.patch", implement::HANDOFF));
    let plan = read_if_there(&dirs.plan());
    let role = Role::Reviewer;
    let input = Input {
        role,
        role_prompt: reviewer::role_prompt(role_prompt.as_deref()),
        instructions: &instructions,
        snapshot: &snapshot,
        criteria: &criteria,
        handoff: Handoff {
            plan: plan.as_deref(),
            progress: None,
            feedback: None,
            diff: Some(&inline),
            cut_off: false,
        },
    };

    let seq = id.seq.to_string();
    // No row names this `<seq>` (ORCH-8), so what lies at it was left by a
    // start that failed before its activity was live.
    remove(&dirs.exec().join(&seq));
    let layout = Layout::create_at(&dirs.exec(), &seq, None).map_err(|error| error.to_string())?;
    // WS-14: an export made for this stage execution alone.
    let export = layout.root.join("export");
    git.export(&host_git, &oid(&candidate.sha.0)?, &export)
        .await
        .map_err(|error| format!("the export of the candidate cannot be made: {error}"))?;
    strip(&export)?;
    // The reviewer runs no command, so it is given no toolchain and no
    // check tool.
    let given = Given {
        toolchain: None,
        tools: Vec::new(),
    };
    let ecosystem = policy.ecosystem.ecosystem();
    let setup_env =
        sandbox_exec::environment(ecosystem, &given).map_err(|error| error.to_string())?;
    let env = setup_env
        .iter()
        .cloned()
        .chain(session::environment(token))
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let mut limits = supervision::limits_of(
        Stage::Review,
        &context.config.limits.session,
        &policy.limits,
    )
    .ok_or("this build knows no session limits of `review` (BUD-11)")?;
    limits.idle = context.sessions.idle;
    let session_id =
        SessionId::random().map_err(|error| format!("cannot create a session id: {error}"))?;
    let spec = SessionSpec {
        session_id,
        role,
        cwd: sandbox_exec::WORK.into(),
        system_prompt: input.system_prompt(),
        prompt: input.prompt(),
        result_schema: reviewer::result_schema(),
        tools: claude::tools(role)
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect(),
        model: model.clone(),
        limits,
        env,
        logs: Logs {
            events: dirs.events(),
            stderr: dirs.logs().join(named(id.seq, ".stderr.log")),
        },
    };
    let created = |what: &str, path: &Path| {
        let what = format!("cannot create {what} {}", path.display());
        move |error: std::io::Error| format!("{what}: {error}")
    };
    std::fs::create_dir(&layout.agent).map_err(created("the directory", &layout.agent))?;
    claude::write_host_files(&layout.agent, &spec)
        .map_err(created("the host's files of the session in", &layout.agent))?;
    let configuration = session::create_config_dir(&layout.home)
        .map_err(created("the configuration directory in", &layout.home))?;
    // 10.2: the export read-only, which the mount mode holds and not the
    // tools alone.
    let mut sandbox = sandbox_exec::role_policy(role, &export, &layout, &given);
    sandbox.mounts.push(Mount {
        host: layout.home.join(session::CONFIG_DIR),
        sandbox: Path::new(HOME).join(session::CONFIG_DIR),
        access: Access::ReadWrite,
    });
    sandbox
        .mounts
        .extend(configuration.iter().map(|entry| Mount {
            host: layout.home.join(entry),
            sandbox: Path::new(HOME).join(entry),
            access: Access::ReadOnly,
        }));
    sandbox.mounts.push(Mount {
        host: layout.agent.clone(),
        sandbox: AGENT.into(),
        access: Access::ReadOnly,
    });
    // 9.1: the reviewer's view, `plan.md` and `diff.patch` and no log.
    sandbox.mounts.extend(view_mounts(role, dirs));
    sandbox.mounts.extend(cli_mounts);
    let list =
        sandbox_exec::session_allowlist(context.config).map_err(|error| error.to_string())?;
    Ok(Prepared {
        stage: Stage::Review,
        tier: None,
        acceptance: section.text.to_owned(),
        standards: instructions
            .files
            .iter()
            .map(|file| String::from_utf8_lossy(&file.path).into_owned())
            .collect(),
        spec,
        policy: sandbox,
        layout,
        claude,
        model: model.id,
        setup: Vec::new(),
        setup_timeout: std::time::Duration::ZERO,
        setup_env,
        list,
        limits,
        instructions: instructions_json(&instructions),
    })
}

/// Removes from `export` every file or directory that the agent CLI loads
/// unasked, at any depth (AG-3a). A link of such a name is removed as the
/// link, and nothing is followed.
fn strip(export: &Path) -> Result<(), String> {
    let mut dirs: Vec<PathBuf> = vec![export.to_owned()];
    while let Some(dir) = dirs.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            let loaded = entry
                .file_name()
                .to_str()
                .is_some_and(|name| LOADED_UNASKED.contains(&name));
            let removed = if !loaded {
                Ok(())
            } else if kind.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            removed.map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
            if !loaded && kind.is_dir() {
                dirs.push(path);
            }
        }
    }
    Ok(())
}

/// Writes the result and the gate, steps the engine on the end of the
/// activity, makes the writes of a return or the report of a stop, and
/// commits the end with the run row (ORCH-3, ORCH-10, ORCH-11).
#[allow(clippy::too_many_arguments)]
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    dirs: &RunDir,
    (candidate, export): (&Candidate, &Path),
    ran: Ran,
    report: SessionReport,
) -> Result<Ended, String> {
    let (state, effects) = engine::step(
        state,
        Event::ActivityEnded {
            activity: id,
            outcome: ran.outcome.clone(),
            chain_digest: ran.chain_digest.clone(),
        },
    );
    let run = state
        .runs
        .get(&row.id)
        .cloned()
        .ok_or("the engine lost the run of the review")?;
    let kept = status::Kept::of(&row);
    let mut detail = json!({
        "seq": id.seq,
        "stage": Stage::Review.name(),
        "session_id": report.uuid,
        "candidate": candidate.sha.0,
        "tree": candidate.tree.0,
        "export": export,
        "outcome": implement::outcome_name(&ran.outcome),
        "chain_digest": ran.chain_digest,
        "denied": ran.denied,
        "next": run.stage.name(),
    });
    if let Some((result, gate)) = &ran.review {
        detail["result"] = serde_json::to_value(result).map_err(|error| error.to_string())?;
        detail["gate"] = json!({
            "passed": gate.passed(),
            "unsatisfied": gate.unsatisfied,
            "blocking": gate.blocking,
            "discounted": gate.discounted,
        });
    } else if let Some(output) = &ran.output {
        // A result that the checks refused, as the session returned it.
        detail["output"] = output.clone();
    }
    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let mut feedback_file = None;
    if run.rest == Some(Rest::Returned)
        && let Some(feedback) = &ran.feedback
    {
        let name = named(id.seq, ".md");
        let path = dirs.feedback().join(&name);
        std::fs::write(&path, feedback.render())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        failpoint::hit("review-return-feedback");
        detail["feedback"] = json!(name);
        row.feedback = Some(name);
        feedback_file = Some(path);
    }
    // GH-9: the result, before the row leaves the stage and before the check
    // that reads it.
    let result = dirs.stages().join(named(id.seq, ".json"));
    std::fs::write(&result, format!("{detail:#}\n"))
        .map_err(|error| format!("cannot write {}: {error}", result.display()))?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    let ended = match (run.rest, run.stage) {
        (Some(Rest::Returned), _) => stopped(Outcome::Returned {
            run: row.id,
            cause: Return::ReviewFailed,
            feedback: feedback_file.ok_or("a return without its feedback")?,
            session: Some(report),
            wait: None,
        }),
        (Some(Rest::Stopped(Stop::Interrupted)), _) => stopped(Outcome::Interrupted {
            run: Some(row.id),
            stage: Some(run.stage),
            seq: Some(id.seq),
        }),
        (Some(Rest::Stopped(Stop::Reviewer(cause))), _) => stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::Reviewer {
                cause,
                session: report,
            },
        }),
        // The engine leaves a run whose gate passed at `ready`.
        (None, Stage::Ready) => Ended::Passed(report),
        (rest, stage) => {
            return Err(format!(
                "the engine left the run at the stage `{}`, at rest as {rest:?}",
                stage.name()
            ));
        }
    };
    // ORCH-10, step 2, and ORCH-11: the check, the label and the report,
    // before the transaction; the check of a return reads the candidate,
    // which the row holds until then.
    let ended = match ended {
        Ended::Stopped(outcome) => {
            let reported =
                status::reported(context, &mut row, kept, state, effects, *outcome).await?;
            if let Some(written) = reported.written {
                detail["writes"] = written;
            }
            stopped(reported.outcome)
        }
        ended => ended,
    };
    // ORCH-6, ORCH-10: the row holds no candidate after a return.
    if matches!(&ended, Ended::Stopped(outcome) if matches!(**outcome, Outcome::Returned { .. })) {
        row.candidate = None;
    }
    let at = context.clock.now();
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at,
                kind: "activity_ended".to_owned(),
                detail: detail.to_string(),
            })
            .with_activity(ActivityWrite::End {
                id,
                end: ActivityEnd {
                    at,
                    outcome: ran.outcome.clone(),
                    usage: ran.usage,
                    chain_digest: ran.chain_digest.clone(),
                },
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    failpoint::hit("review-ended");
    Ok(ended)
}

/// [`Ended::Stopped`] with `outcome`.
fn stopped(outcome: Outcome) -> Ended {
    Ended::Stopped(Box::new(outcome))
}

#[cfg(test)]
mod tests {
    use super::{strip, tier_of};
    use factory_core::readiness::Tier;

    /// 6.1: the tier as the claim recorded it in the snapshot, each of the
    /// three, and none where the snapshot records none.
    #[test]
    fn the_tier_is_read_from_the_snapshot_of_the_row() {
        for (tier, expected) in [(0, Tier::Zero), (1, Tier::One), (2, Tier::Two)] {
            let snapshot = format!("{{\"classes\":{{\"tier\":{tier}}}}}");
            assert_eq!(tier_of(snapshot.as_bytes()), Ok(expected));
        }
        for snapshot in ["{\"classes\":{\"tier\":3}}", "{\"classes\":{}}", "not json"] {
            assert!(tier_of(snapshot.as_bytes()).is_err(), "{snapshot}");
        }
    }

    /// AG-3a: the files that the CLI loads unasked are removed at any depth,
    /// and nothing else.
    #[test]
    fn the_export_loses_what_the_cli_loads_unasked_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("sf-strip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in [".claude/rules", "src/.claude", "docs"] {
            std::fs::create_dir_all(root.join(dir)).unwrap_or_else(|error| panic!("{error}"));
        }
        for file in [
            "CLAUDE.md",
            "CLAUDE.local.md",
            ".mcp.json",
            "AGENTS.md",
            "src/CLAUDE.md",
            "src/lib.rs",
            "docs/CLAUDE.md.txt",
            ".claude/rules/a.md",
        ] {
            std::fs::write(root.join(file), "x").unwrap_or_else(|error| panic!("{error}"));
        }
        strip(&root).unwrap_or_else(|error| panic!("{error}"));
        let mut left = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap_or_else(|error| panic!("{error}")) {
                let path = entry.unwrap_or_else(|error| panic!("{error}")).path();
                if path.is_dir() {
                    dirs.push(path.clone());
                }
                left.push(
                    path.strip_prefix(&root)
                        .unwrap_or_else(|error| panic!("{error}"))
                        .display()
                        .to_string(),
                );
            }
        }
        left.sort();
        assert_eq!(
            left,
            [
                "AGENTS.md",
                "docs",
                "docs/CLAUDE.md.txt",
                "src",
                "src/lib.rs"
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
