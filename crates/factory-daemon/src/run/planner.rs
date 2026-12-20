//! The stage `plan` (7.3, 10.2, 10.5): one planner session, before
//! `implement`, on the workspace at `base_sha`, as one stage execution.
//!
//! - **Whether it runs** (7.3, CFG-1). The claim decides it, by the tier
//!   that it recorded, the plan gate of 7.4 and `[stages] plan` of the
//!   policy at the policy commit, and the engine keeps it on the run: a
//!   claim that plans leads to `plan`, any other to `implement`.
//! - **The workspace** (10.2). The run's workspace, which this stage creates
//!   where the run has none yet, as `implement` would. The sandbox shows it
//!   read-only, which the mount mode holds and not the tools alone.
//! - **What the planner is given** (10.2, 10.4, AG-23). The role prompt of
//!   the policy commit or the built-in one, with the repository
//!   instructions, in the system prompt file; the snapshot in the task
//!   block; no handoff block, since its view holds no part of the handoff;
//!   and the close-out of a read-only role. No setup command runs, and no
//!   toolchain or check tool is given: the planner has no shell (AG-22).
//!   Its proxy lists the model endpoint alone.
//! - **The model and the limits.** The model of `[models] plan` (16.2),
//!   whose row of the price table the claim looked up (BUD-3), and the
//!   limits of section 14 with `[limits.session] plan_usd` (16.4).
//! - **The result** (10.5). The host holds it to the schema and to the rule
//!   on `issues` for the tier that the claim recorded. A plan is written to
//!   `handoff/plan.md` before the transaction that ends the activity, and
//!   the run goes on at `implement`, whose handoff block gives it first
//!   (AG-23). The result is written to `stages/<seq>-plan.json`. A session
//!   that gave no plan, or one that needs a human, stops the run at `plan`
//!   (ORCH-11), and the next `sf run` starts the stage over.

use std::path::Path;

use factory_agent::claude;
use factory_agent::driver::{Logs, Role, SessionSpec};
use factory_agent::session::{self, SessionId};
use factory_core::engine::{self, ActivityId, Event, Rest, Stage, State, Stop};
use factory_core::input::{Handoff, Input};
use factory_core::issue::{self, Criterion, SectionName};
use factory_core::planner;
use factory_git::Oid;
use factory_sandbox::{Access, Mount};
use factory_store::{
    ActivityEnd, ActivityWrite, NewEvent, RunRow, RunWrite, Store as _, Transition,
};
use serde_json::json;

use super::at_commit::{self, Governing};
use super::implement::{self, Context, Prepared, Ran, RunDir, instructions_json, remove};
use super::reviewer::tier_of;
use super::{Halt, Outcome, SessionReport, status};
use crate::sandbox_exec::{self, AGENT, Given, HOME, Layout};
use crate::session as supervision;

/// How the stage execution ended for the driver.
pub(super) enum Ended {
    /// The planner returned a plan, which the host wrote, and the run stands
    /// at `implement`, which the driver goes on to.
    Planned(SessionReport),
    /// It stopped the run, and this says where the run is.
    Stopped(Box<Outcome>),
}

/// The name of the files of a stage execution of `plan`:
/// `<seq>-plan<suffix>`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-plan{suffix}")
}

/// Runs the stage execution `id` of `plan` for the run of `row`, whose
/// engine is `state`, and says where the run is once it has ended.
///
/// # Errors
///
/// What failed on the host or the store before the activity was live, or in
/// recording its end: the run keeps the stage `plan`. Where it fails after
/// the row is live, the activity is ended as abandoned once its instance is
/// destroyed.
pub(super) async fn run(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Ended, String> {
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    dirs.create()?;
    // Nothing of the stage execution is live yet, so a shutdown leaves what
    // a kill would: each repository is renamed into place once it is whole,
    // and the next start removes what lies at a `<seq>` that no row names.
    let prepared = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => {
            return Ok(stopped(Outcome::Interrupted {
                run: Some(row.id),
                stage: Some(row.stage),
                seq: None,
            }));
        }
        prepared = prepare(context, &row, &dirs, id) => prepared?,
    };
    let (ran, report) =
        implement::run_session(context, &mut row, &state, id, &dirs, &prepared).await?;
    end(context, row, state, id, &dirs, ran, report).await
}

/// Everything before the instance: the workspace, the policy commit and the
/// session's input.
async fn prepare(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
    id: ActivityId,
) -> Result<Prepared, String> {
    let git = context.sessions.git;
    implement::repositories(context, row, dirs).await?;
    let policy_sha = Oid::parse(&row.policy_sha.0).map_err(|error| error.to_string())?;
    let governing =
        at_commit::read(git, &dirs.host_git(), &policy_sha, planner::PROMPT_PATH).await?;
    let Governing {
        policy,
        role_prompt,
        instructions,
        ..
    } = governing;
    let model = policy.models.plan.clone().ok_or_else(|| {
        format!(
            "the policy at {} names no model for `plan`, so no session starts (BUD-3)",
            row.policy_sha.0
        )
    })?;
    let token = context.token.ok_or(
        "the operator configuration names no `[credentials] subscription_token_file`, so no \
         agent session starts (16.4)",
    )?;
    let (claude, cli_mounts) = implement::agent(context).await?;

    let tier = tier_of(&row.snapshot.bytes)?;
    let snapshot = super::decode(&row.snapshot)?;
    let sections = issue::parse(&snapshot.body.text)
        .map_err(|_| "the snapshot's body repeats a section name (WI-1a)".to_owned())?;
    let section = sections
        .get(SectionName::AcceptanceCriteria)
        .ok_or("the snapshot's body has no Acceptance criteria section (WI-4)")?;
    let criteria: Vec<Criterion<'_>> = issue::criteria(section.text)
        .map_err(|_| "the Acceptance criteria of the snapshot fail WI-3".to_owned())?;
    let role = Role::Planner;
    // AG-23: the planner's view holds no part of the handoff, so it is
    // given no handoff block.
    let input = Input {
        role,
        role_prompt: planner::role_prompt(role_prompt.as_deref()),
        instructions: &instructions,
        snapshot: &snapshot,
        criteria: &criteria,
        handoff: Handoff::default(),
    };

    let seq = id.seq.to_string();
    // No row names this `<seq>` (ORCH-8), so what lies at it was left by a
    // start that failed before its activity was live.
    remove(&dirs.exec().join(&seq));
    let layout = Layout::create_at(&dirs.exec(), &seq, None).map_err(|error| error.to_string())?;
    // The planner runs no command, so it is given no toolchain and no check
    // tool.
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
    let mut limits =
        supervision::limits_of(Stage::Plan, &context.config.limits.session, &policy.limits)
            .ok_or("this build knows no session limits of `plan` (BUD-11)")?;
    limits.idle = context.sessions.idle;
    let session_id =
        SessionId::random().map_err(|error| format!("cannot create a session id: {error}"))?;
    let spec = SessionSpec {
        session_id,
        role,
        cwd: sandbox_exec::WORK.into(),
        system_prompt: input.system_prompt(),
        prompt: input.prompt(),
        result_schema: planner::result_schema(),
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
    // 10.2: the workspace read-only, which the mount mode holds and not the
    // tools alone.
    let mut sandbox = sandbox_exec::role_policy(role, &dirs.workspace(), &layout, &given);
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
    // 9.1: the planner's view holds nothing of the handoff and no log.
    sandbox.mounts.extend(implement::view_mounts(role, dirs));
    sandbox.mounts.extend(cli_mounts);
    let list =
        sandbox_exec::session_allowlist(context.config).map_err(|error| error.to_string())?;
    Ok(Prepared {
        stage: Stage::Plan,
        tier: Some(tier),
        acceptance: section.text.to_owned(),
        standards: Vec::new(),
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

/// Writes the plan and the result, steps the engine on the end of the
/// activity, makes the report of a stop, and commits the end with the run
/// row (ORCH-3, ORCH-11).
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    dirs: &RunDir,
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
        .ok_or("the engine lost the run of the plan")?;
    let kept = status::Kept::of(&row);
    let mut detail = json!({
        "seq": id.seq,
        "stage": Stage::Plan.name(),
        "session_id": report.uuid,
        "outcome": implement::outcome_name(&ran.outcome),
        "chain_digest": ran.chain_digest,
        "denied": ran.denied,
        "next": run.stage.name(),
    });
    if let Some(result) = &ran.plan {
        detail["result"] = serde_json::to_value(result).map_err(|error| error.to_string())?;
    } else if let Some(output) = &ran.output {
        // A result that the checks refused, as the session returned it.
        detail["output"] = output.clone();
    }
    if let Some(feedback) = &ran.feedback {
        detail["failure"] = json!(feedback.render());
    }
    let write = |path: &Path, text: &str| {
        std::fs::write(path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    };
    // 10.5: the host writes the plan from the result, before the row leaves
    // the stage, so that the implementer's handoff holds it (AG-23). A
    // session of `plan` leaves the run at `plan` or moves it on to
    // `implement`, so the stage alone says whether it planned.
    if run.stage == Stage::Implement {
        let result = ran
            .plan
            .as_ref()
            .ok_or("the engine left `plan` for `implement` with no plan")?;
        write(&dirs.plan(), &result.plan_markdown)?;
        detail["plan"] = json!(dirs.plan());
    }
    write(
        &dirs.stages().join(named(id.seq, ".json")),
        &format!("{detail:#}\n"),
    )?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    let ended = match (run.rest, run.stage) {
        (Some(Rest::Stopped(Stop::Interrupted)), _) => stopped(Outcome::Interrupted {
            run: Some(row.id),
            stage: Some(run.stage),
            seq: Some(id.seq),
        }),
        (Some(Rest::Stopped(Stop::NeedsHuman)), _) => stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::NeedsHuman {
                questions: ran
                    .plan
                    .as_ref()
                    .map(|result| result.questions.clone())
                    .unwrap_or_default(),
                session: report,
            },
        }),
        (Some(Rest::Stopped(Stop::Planner(cause))), _) => stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::Planner {
                cause,
                failure: ran.feedback.as_ref().map(|feedback| feedback.render()),
                session: report,
            },
        }),
        (None, Stage::Implement) => Ended::Planned(report),
        (rest, stage) => {
            return Err(format!(
                "the engine left the run at the stage `{}`, at rest as {rest:?}",
                stage.name()
            ));
        }
    };
    // ORCH-11: the report, before the transaction.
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
    Ok(ended)
}

/// [`Ended::Stopped`] with `outcome`.
fn stopped(outcome: Outcome) -> Ended {
    Ended::Stopped(Box::new(outcome))
}
