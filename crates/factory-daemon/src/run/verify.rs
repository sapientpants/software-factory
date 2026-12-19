//! The stage `verify` of `sf run` (11.2): the setup commands and then the
//! verify commands of the policy commit, run on an export of the candidate
//! in a sandbox instance of their own, as one stage execution.
//!
//! - Before anything is live the host reads the policy commit, looks up the
//!   toolchain and the check tools that it names (WS-7, WS-7a), and makes
//!   the export: the candidate of the `runs` row checked out from
//!   `host.git` into `exec/<seq>/export/`, a directory that it creates for
//!   this execution and that is empty (WS-14). A verify that starts again is
//!   a new stage execution with a new `<seq>`, and so a new export (ORCH-8).
//! - The instance is created at the level of the session, with a new home
//!   and a new target directory below `exec/<seq>/`, the export read-write
//!   at the working directory, the toolchain and the check tools read-only,
//!   and no credential (VAL-1, 9.3). Its proxy lists the registry of the
//!   ecosystem and the operator's extra hosts, and no model endpoint.
//! - The `activities` row is committed as live before the first command,
//!   and it takes the first process once that is spawned (ORCH-6, AG-15).
//!   The setup commands run first, under the setup timeout (WS-4), and then
//!   each verify command, each under the command timeout of verify (VAL-1b),
//!   each with its output in `logs/<seq>-verify.<n>.log`.
//! - Every command that passes leaves the run at `publish`, which this build
//!   does not start. The first that fails, or that runs into its timeout,
//!   returns the run to `implement` with the gate feedback of 10.4, in the
//!   form of AG-10, and the verify counter moves once (ORCH-10). A setup
//!   command that fails stops the run (ORCH-11).
//! - The result is written to `stages/<seq>-verify.json` before the
//!   transaction that ends the activity, where the body of the pull request
//!   reads it (VAL-14a), and the check run `factory/verify` that `publish`
//!   reports from it (VAL-2).

use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;

use factory_core::engine::{self, ActivityId, ActivityOutcome, Event, Rest, Return, Stage, State};
use factory_core::implementer::{Exit, Feedback, GateFeedback};
use factory_git::{Git as _, Oid};
use factory_net::proxy::{self, Allowlist, Proxy};
use factory_proc::Process;
use factory_sandbox::{SandboxInstance, SandboxPolicy};
use factory_store::{
    ActivityEnd, ActivityWrite, Candidate, NewActivity, NewEvent, RunRow, RunWrite, Store as _,
    Transition,
};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::command::{self, Ended as CommandEnded, SetupEnded};
use super::implement::{self, Context, DeniedLog, LOGS, RunDir, remove};
use super::{Halt, Outcome, Verified, at_commit, status};
use crate::advisory;
use crate::failpoint;
use crate::logging;
use crate::sandbox_exec::{self, Layout};

/// How the verify ended for `sf run`.
pub(super) enum Ended {
    /// Every command passed, and the run stands at `publish`, which `sf
    /// run` goes on to.
    Passed(Box<Verified>),
    /// It returned or stopped the run, and this says where the run is.
    Stopped(Box<Outcome>),
}

/// The name of the files of a stage execution of `verify`:
/// `<seq>-verify<suffix>`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-verify{suffix}")
}

/// What the stage execution runs with, made before anything is live.
struct Prepared {
    candidate: Candidate,
    /// `exec/<seq>/`, with the new home and target directory.
    layout: Layout,
    /// `exec/<seq>/export/`, the candidate's export (WS-14).
    export: PathBuf,
    policy: SandboxPolicy,
    list: Allowlist,
    setup: Vec<String>,
    setup_timeout: Duration,
    commands: Vec<String>,
    /// The command timeout of verify (8.2).
    timeout: Duration,
    env: Vec<(OsString, OsString)>,
}

/// Runs the stage execution `id` of `verify` for the run of `row`, whose
/// engine is `state`, and says where the run is once it has ended.
///
/// # Errors
///
/// What failed on the host or the store before the activity was live, or in
/// recording its end. The run then keeps the stage `verify`.
pub(super) async fn run(
    context: &Context<'_>,
    row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Ended, String> {
    let candidate = row
        .candidate
        .clone()
        .ok_or("the run stands at `verify` with no candidate on its row (ORCH-6)")?;
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    dirs.create()?;
    // Nothing of the stage execution is live yet, so a shutdown leaves what
    // a kill would, and the next `sf run` removes what lies at a `<seq>`
    // that no row names.
    let prepared = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => {
            return Ok(Ended::Stopped(Box::new(Outcome::Interrupted {
                run: Some(row.id),
                stage: Some(row.stage),
                seq: None,
            })));
        }
        prepared = prepare(context, &row, &dirs, id, candidate) => prepared?,
    };
    let ran = in_the_instance(context, &dirs, id, &prepared).await?;
    end(context, row, state, id, &dirs, &prepared, ran).await
}

/// Everything before the instance: the policy commit, the toolchain, the
/// directories of the stage execution and the export.
async fn prepare(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
    id: ActivityId,
    candidate: Candidate,
) -> Result<Prepared, String> {
    let git = context.sessions.git;
    let host_git = dirs.host_git();
    if !host_git.exists() {
        return Err(format!(
            "the run directory {} lacks `host.git`, which holds the candidate",
            dirs.root.display()
        ));
    }
    let oid = |sha: &str| Oid::parse(sha).map_err(|error| error.to_string());
    let governing = at_commit::read(
        git,
        &host_git,
        &oid(&row.policy_sha.0)?,
        factory_core::implementer::PROMPT_PATH,
    )
    .await?;
    let policy = &governing.policy;
    let ecosystem = policy.ecosystem.ecosystem();
    let given = implement::given(context, row, policy, governing.toolchain_file.as_deref())?;
    let seq = id.seq.to_string();
    // No row names this `<seq>` (ORCH-8), so what lies at it was left by a
    // `sf run` that failed before its activity was live.
    remove(&dirs.exec().join(&seq));
    let layout = Layout::create_at(&dirs.exec(), &seq, None).map_err(|error| error.to_string())?;
    // WS-14: a directory of this execution's own, which the export creates
    // and which nothing has used.
    let export = layout.root.join("export");
    git.export(&host_git, &oid(&candidate.sha.0)?, &export)
        .await
        .map_err(|error| {
            format!(
                "the candidate {} cannot be exported: {error}",
                candidate.sha.0
            )
        })?;
    // AG-11: no `SF_BASE_SHA`, since an export holds no repository.
    let env = sandbox_exec::environment(ecosystem, &given).map_err(|error| error.to_string())?;
    let list = sandbox_exec::verify_allowlist(ecosystem, context.config)
        .map_err(|error| error.to_string())?;
    let mut sandbox_policy = sandbox_exec::policy(&export, &layout, &given);
    sandbox_policy.mounts.extend(advisory::mount(
        context.config.data_dir.as_path(),
        &ecosystem.advisory_database(),
        &layout.home,
    )?);
    Ok(Prepared {
        candidate,
        policy: sandbox_policy,
        layout,
        export,
        list,
        setup: policy.setup.commands.clone(),
        setup_timeout: Duration::from_secs(policy.setup.timeout_secs.get()),
        commands: policy.verify.commands.clone(),
        timeout: Duration::from_secs(policy.verify.timeout_secs.get()),
        env,
    })
}

/// A verify command that ran.
struct CommandRan {
    command: String,
    status: ExitStatus,
    /// Whether it ran into the command timeout of verify, and was stopped.
    timed_out: bool,
    /// Its full log.
    log: PathBuf,
}

impl CommandRan {
    fn exit(&self) -> Exit {
        self.status.code().map_or_else(
            || Exit::Signal(self.status.signal().unwrap_or_default()),
            Exit::Code,
        )
    }

    fn json(&self) -> Value {
        let exit = match self.exit() {
            Exit::Code(code) => json!({ "code": code }),
            Exit::Signal(signal) => json!({ "signal": signal }),
        };
        json!({
            "command": self.command,
            "exit": exit,
            "timed_out": self.timed_out,
            "log": self.log,
        })
    }
}

/// How the stage execution ran.
enum Ran {
    /// Every command passed, each in its order.
    Passed(Vec<CommandRan>),
    /// The commands before the last passed, and the last failed.
    Failed(Vec<CommandRan>),
    /// A setup command failed: the command, how it failed and the log of
    /// the setup (WS-4).
    SetupFailed((String, String, PathBuf)),
    /// SIGINT or SIGTERM came while the activity ran (19.3).
    Interrupted,
    /// A command could not run, or the host failed meanwhile (8.6).
    CouldNotRun(String),
}

/// Stands the proxy, creates the instance, commits the row as live, runs
/// the commands, and destroys the instance; the proxy is closed once the
/// activity has ended (AG-19).
async fn in_the_instance(
    context: &Context<'_>,
    dirs: &RunDir,
    id: ActivityId,
    prepared: &Prepared,
) -> Result<Ran, String> {
    let sessions = context.sessions;
    let log = Arc::new(DeniedLog::new(id.run, dirs));
    let proxy = Proxy::new(
        prepared.list.clone(),
        sessions.connect,
        log as Arc<dyn proxy::Log>,
    )
    .activity(id);
    let bound = proxy
        .bind(&prepared.layout.proxy)
        .map_err(|error| error.to_string())?;
    let sandbox = sessions
        .sandbox
        .map_err(|why| format!("this host has no sandbox: {why}"))?;
    let instance = sandbox
        .create(id.run, &prepared.policy)
        .await
        .map_err(|error| format!("the sandbox instance cannot be created: {error}"))?;
    let instance = logging::traced(instance, logging::of_stage(id));
    let live = CancellationToken::new();
    let work = async {
        let ran = steps(context, dirs, id, prepared, instance.as_ref()).await;
        // AG-18: the instance is destroyed and swept before anything else.
        let destroyed = instance.destroy().await;
        live.cancel();
        match (ran, destroyed) {
            (_, Err(error)) => Err(format!(
                "the sandbox instance of the verify is not swept: {error}. Its row stays live, \
                 and the next `sf run` reaps it (ORCH-8)"
            )),
            (ran, Ok(())) => ran,
        }
    };
    let ((), ran) = tokio::join!(bound.serve(live.clone()), work);
    let _ = std::fs::remove_file(&prepared.layout.proxy);
    ran
}

/// The row made live, and the commands in the instance.
async fn steps(
    context: &Context<'_>,
    dirs: &RunDir,
    id: ActivityId,
    prepared: &Prepared,
    instance: &dyn SandboxInstance,
) -> Result<Ran, String> {
    let store = context.store;
    let clock = context.clock;
    let record = instance.record();
    // ORCH-6, AG-15: live before the first exec.
    store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at: clock.now(),
                kind: "activity_started".to_owned(),
                detail: json!({
                    "seq": id.seq,
                    "stage": Stage::Verify.name(),
                    "candidate": prepared.candidate.sha.0,
                    "export": prepared.export,
                })
                .to_string(),
            })
            .with_activity(ActivityWrite::Start(NewActivity {
                id,
                kind: Stage::Verify,
                sandbox: json!({
                    "level": record.level.as_str(),
                    "tmp": record.tmp,
                })
                .to_string(),
                process: None,
                model: None,
                started_at: clock.now(),
            })),
        )
        .map_err(|error| error.to_string())?;
    // While the activity is live (19.4).
    failpoint::hit("verify-live");
    let mut spawned = false;
    let mut first = |process: &Process| -> Result<(), String> {
        if std::mem::replace(&mut spawned, true) {
            return Ok(());
        }
        store
            .commit(
                Transition::event(NewEvent {
                    run: id.run,
                    at: clock.now(),
                    kind: "activity_spawned".to_owned(),
                    detail: json!({ "seq": id.seq }).to_string(),
                })
                .with_activity(ActivityWrite::Process {
                    id,
                    process: implement::process_record(process),
                }),
            )
            .map_err(|error| error.to_string())
    };
    Ok(commands(context, dirs, id, prepared, instance, &mut first)
        .await
        .unwrap_or_else(Ran::CouldNotRun))
}

/// The setup commands, then each verify command until one fails.
async fn commands(
    context: &Context<'_>,
    dirs: &RunDir,
    id: ActivityId,
    prepared: &Prepared,
    instance: &dyn SandboxInstance,
    first: &mut impl FnMut(&Process) -> Result<(), String>,
) -> Result<Ran, String> {
    let shutdown = context.shutdown;
    // WS-4: the setup commands are the first step of the activity.
    let setup = command::Setup {
        commands: &prepared.setup,
        timeout: prepared.setup_timeout,
        env: &prepared.env,
        log: dirs.logs().join(named(id.seq, ".setup.log")),
    };
    match command::setup(&setup, instance, shutdown, first).await? {
        SetupEnded::Done => {}
        SetupEnded::Failed(failed) => return Ok(Ran::SetupFailed(failed)),
        SetupEnded::Interrupted => return Ok(Ran::Interrupted),
    }
    let mut ran = Vec::new();
    for (index, command) in prepared.commands.iter().enumerate() {
        if shutdown.is_cancelled() {
            return Ok(Ran::Interrupted);
        }
        let log = dirs
            .logs()
            .join(named(id.seq, &format!(".{}.log", index + 1)));
        let mut file = tokio::fs::File::create(&log)
            .await
            .map_err(|error| format!("cannot create {}: {error}", log.display()))?;
        // VAL-1b: the command timeout of 8.2, for each command.
        let deadline = Instant::now() + prepared.timeout;
        let ended = command::run(
            instance,
            (command, &prepared.env),
            (&mut file, &log),
            deadline,
            shutdown,
            first,
        )
        .await?;
        let (status, timed_out) = match ended {
            CommandEnded::Interrupted => return Ok(Ran::Interrupted),
            CommandEnded::Exited(status) => (status, false),
            CommandEnded::TimedOut(status) => (status, true),
        };
        let passed = status.success() && !timed_out;
        ran.push(CommandRan {
            command: command.clone(),
            status,
            timed_out,
            log,
        });
        if !passed {
            return Ok(Ran::Failed(ran));
        }
    }
    Ok(Ran::Passed(ran))
}

/// The gate feedback of the command that failed (10.4, AG-10): its tail,
/// with the path of its full log as the implementer sees it.
fn gate_feedback(failed: &CommandRan, timeout: Duration) -> Result<Feedback, String> {
    let bytes = std::fs::read(&failed.log)
        .map_err(|error| format!("cannot read {}: {error}", failed.log.display()))?;
    let output = String::from_utf8_lossy(&bytes);
    let hint = failed.timed_out.then(|| {
        format!(
            "It ran into the command timeout of verify, {} s, and was stopped. A test that \
             hangs or a build that is slower than before is the usual cause.",
            timeout.as_secs()
        )
    });
    let name = failed.log.file_name().ok_or("a log without a name")?;
    let shown = Path::new(LOGS).join(name);
    Ok(Feedback::Gate(GateFeedback::new(
        &failed.command,
        failed.exit(),
        &output,
        hint.as_deref(),
        &shown.to_string_lossy(),
    )))
}

/// Steps the engine on the end of the activity, writes its result and the
/// feedback of a return, and commits the end with the run row (ORCH-3,
/// ORCH-6, ORCH-10, VAL-14a).
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    dirs: &RunDir,
    prepared: &Prepared,
    ran: Ran,
) -> Result<Ended, String> {
    let candidate = &prepared.candidate;
    let outcome = match &ran {
        Ran::Passed(_) => ActivityOutcome::Succeeded,
        Ran::Failed(_) => ActivityOutcome::GateFailed,
        Ran::SetupFailed(_) => ActivityOutcome::SetupFailed,
        Ran::Interrupted => ActivityOutcome::Interrupted,
        Ran::CouldNotRun(_) => ActivityOutcome::Failed,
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
        .ok_or("the engine lost the run of the verify")?;
    let kept = status::Kept::of(&row);
    let mut detail = json!({
        "seq": id.seq,
        "stage": Stage::Verify.name(),
        "candidate": candidate.sha.0,
        "tree": candidate.tree.0,
        "export": prepared.export,
        "outcome": implement::outcome_name(&outcome),
        "next": run.stage.name(),
    });
    match &ran {
        Ran::Passed(commands) | Ran::Failed(commands) => {
            detail["commands"] = json!(commands.iter().map(CommandRan::json).collect::<Vec<_>>());
        }
        Ran::SetupFailed((command, how, log)) => {
            // WS-4: a setup failure fails the activity with `infrastructure`.
            detail["setup"] = json!({
                "command": command,
                "failed": how,
                "log": log,
                "category": "infrastructure",
            });
        }
        Ran::CouldNotRun(error) => detail["error"] = json!(error),
        Ran::Interrupted => {}
    }
    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let mut feedback_file = None;
    if run.rest == Some(Rest::Returned)
        && let Ran::Failed(commands) = &ran
        && let Some(failed) = commands.last()
    {
        let feedback = gate_feedback(failed, prepared.timeout)?;
        let name = named(id.seq, ".md");
        let path = dirs.feedback().join(&name);
        std::fs::write(&path, feedback.render())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        failpoint::hit("verify-return-feedback");
        detail["feedback"] = json!(name);
        row.feedback = Some(name);
        // ORCH-6, ORCH-10: the row holds no candidate after a return.
        row.candidate = None;
        feedback_file = Some(path);
    }
    // VAL-14a: the result, before the row leaves the stage.
    let result = dirs.stages().join(named(id.seq, ".json"));
    std::fs::write(&result, format!("{detail:#}\n"))
        .map_err(|error| format!("cannot write {}: {error}", result.display()))?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    let ended = match (run.rest, ran) {
        (Some(Rest::Returned), _) => Ok(stopped(Outcome::Returned {
            run: row.id,
            cause: Return::VerifyFailed,
            feedback: feedback_file.ok_or("a return without its feedback")?,
            session: None,
            wait: None,
        })),
        (Some(Rest::Stopped(engine::Stop::Interrupted)), _) => Ok(stopped(Outcome::Interrupted {
            run: Some(row.id),
            stage: Some(run.stage),
            seq: Some(id.seq),
        })),
        (Some(Rest::Stopped(engine::Stop::SetupFailed)), Ran::SetupFailed((command, how, log))) => {
            Ok(stopped(Outcome::Halted {
                run: row.id,
                stage: run.stage,
                halt: Halt::SetupFailed { command, how, log },
            }))
        }
        (Some(Rest::Stopped(engine::Stop::CouldNotRun)), Ran::CouldNotRun(error)) => {
            Ok(stopped(Outcome::Halted {
                run: row.id,
                stage: run.stage,
                halt: Halt::CouldNotRun { error },
            }))
        }
        // The engine leaves a run that passed at `publish`.
        (None, Ran::Passed(commands)) => Ok(Ended::Passed(Box::new(Verified {
            candidate: candidate.sha.clone(),
            tree: candidate.tree.clone(),
            seq: id.seq,
            export: prepared.export.clone(),
            commands: commands.into_iter().map(|ran| ran.command).collect(),
            flags: None,
            captured: None,
        }))),
        (rest, _) => Err(format!(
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
                    outcome: outcome.clone(),
                    usage: factory_store::Usage::default(),
                    chain_digest: None,
                },
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    failpoint::hit("verify-ended");
    Ok(ended)
}

/// [`Ended::Stopped`] with `outcome`.
fn stopped(outcome: Outcome) -> Ended {
    Ended::Stopped(Box::new(outcome))
}
