//! The stage `capture` of `sf run` (9.4): the candidate commit built from
//! the workspace, as one stage execution, and journalled before any push
//! (8.5, ORCH-6).
//!
//! - What the commit is made of is read before anything is live: the
//!   subject from the result of the last implementer session that ended with
//!   `success`, which the host wrote to `stages/<seq>-implement.json`; the
//!   App's bot identity from GitHub; the approver from the run row; and the
//!   trees of `base_sha` and of the last capture (5.6, 9.4).
//! - The `activities` row is committed as live before the first command of
//!   the staging git, which runs in a sandbox instance of its own with the
//!   mounts of SEC-6 for capture, under the egress proxy of an empty list:
//!   a capture has no network (9.4, SEC-10b, AG-19).
//! - Once the instance is destroyed and its sweep is empty (AG-18), a tree
//!   that differs from the one that the workspace was last created or
//!   captured from is committed in `host.git`, and the end of the activity is
//!   committed with the `runs` row that holds the candidate, its tree and the
//!   tree that the workspace was captured from. The event holds the parents,
//!   the date and the message (ORCH-6).
//! - A rejection, and a tree that is the one the capture started from,
//!   return the run to `implement` with the feedback of ORCH-10. A staging
//!   step that runs into its timeout is an abandoned activity, which stops
//!   the run, and the next `sf run` starts `capture` over (ORCH-11).

use std::path::PathBuf;
use std::sync::Arc;

use factory_core::engine::{
    self, ActivityId, ActivityOutcome, Event, Rest, Sha, Stage, State, Stop,
};
use factory_core::implementer::Feedback;
use factory_git::{
    Candidate, CaptureDirs, Captured, Error as GitError, Git as _, Identity, Limits, Oid, Trees,
};
use factory_net::proxy::{self, Allowlist, Proxy};
use factory_sandbox::{SandboxInstance, SandboxPolicy};
use factory_store::{
    ActivityEnd, ActivityState, ActivityWrite, NewActivity, NewEvent, RunRow, RunWrite, Store as _,
    Transition,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::implement::{Agent, Context, DeniedLog, RunDir, remove};
use super::{Halt, Outcome, run_id_text, status};
use crate::failpoint;
use crate::logging;
use crate::sandbox_exec;

/// The name of the files of a stage execution of `capture`:
/// `<seq>-capture<suffix>`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-capture{suffix}")
}

/// What the capture is made with, read before anything is live.
struct Prepared {
    /// The subject that the session chose, which capture holds to 9.4.
    subject: String,
    /// The subject, a blank line and the host's trailers (5.6).
    message: String,
    identity: Identity,
    /// The tree that the workspace was last created or captured from.
    previous: Oid,
    /// The tree of `base_sha` (WS-12, WS-13).
    base: Oid,
    /// The previous published head, or `base_sha` (9.4 step 4).
    parents: Vec<Oid>,
    limits: Limits,
    /// `exec/<seq>/`, with the temporary directory and the proxy's socket.
    exec: PathBuf,
    /// The feedback that the last session had been given, for a capture that
    /// finds nothing changed (ORCH-10).
    given: Option<String>,
}

/// How a stage execution of `capture` ended for `sf run`.
pub(super) enum Ended {
    /// It built the candidate, and the run stands at `integrity`, which
    /// `sf run` goes on to: the `<seq>` of the capture.
    Candidate { seq: u64 },
    /// It built none, and this says where the run is.
    Stopped(Box<Outcome>),
}

/// [`Ended::Stopped`] with `outcome`.
fn stopped(outcome: Outcome) -> Ended {
    Ended::Stopped(Box::new(outcome))
}

/// Runs the stage execution `id` of `capture` for the run of `row`, whose
/// engine is `state`, and says how it ended.
///
/// # Errors
///
/// What failed on the host, the store or GitHub before the activity was
/// live, or in recording its end. The run then keeps the stage `capture`.
pub(super) async fn run(
    context: &Context<'_>,
    row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Ended, String> {
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    dirs.create()?;
    let prepared = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => {
            return Ok(stopped(Outcome::Interrupted { run: Some(row.id), stage: Some(row.stage), seq: None }));
        }
        prepared = prepare(context, &row, &dirs, id) => prepared?,
    };
    let ran = in_the_instance(context, &dirs, id, &prepared).await?;
    end(context, row, state, id, &dirs, &prepared, ran).await
}

/// Everything before the instance.
async fn prepare(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
    id: ActivityId,
) -> Result<Prepared, String> {
    let git = context.sessions.git;
    let host_git = dirs.host_git();
    if !host_git.exists() || !dirs.workspace().exists() {
        return Err(format!(
            "the run directory {} lacks `host.git` or the workspace, so there is nothing to \
             capture",
            dirs.root.display()
        ));
    }
    let (subject, model) = session_result(context, row, dirs)?;
    let base_sha = Oid::parse(&row.base_sha.0).map_err(|error| error.to_string())?;
    let base = git
        .tree_of(&host_git, &base_sha)
        .await
        .map_err(|error| format!("the tree of `base_sha` cannot be read: {error}"))?;
    let previous = match &row.captured_tree {
        Some(tree) => Oid::parse(&tree.0).map_err(|error| error.to_string())?,
        None => base.clone(),
    };
    let parent = row.pushed_head.as_ref().unwrap_or(&row.base_sha);
    let parents = vec![Oid::parse(&parent.0).map_err(|error| error.to_string())?];
    let identity = bot_identity(context).await?;
    let approver = super::approver(&row.snapshot)?;
    let agent = agent(context).await?;
    let message = message(&subject, row, &agent, &model, &approver);
    let given = match &row.feedback {
        None => None,
        Some(name) => Some(
            std::fs::read_to_string(dirs.feedback().join(name))
                .map_err(|error| format!("cannot read the feedback file {name}: {error}"))?,
        ),
    };
    let exec = dirs.exec().join(id.seq.to_string());
    // No row names this `<seq>` (ORCH-8), so what lies at it was left by a
    // `sf run` that failed before its activity was live.
    remove(&exec);
    std::fs::create_dir_all(&exec)
        .map_err(|error| format!("cannot create {}: {error}", exec.display()))?;
    Ok(Prepared {
        subject,
        message,
        identity,
        previous,
        base,
        parents,
        limits: Limits::from(&context.config.limits.capture),
        exec,
        given,
    })
}

/// The subject that the last implementer session that ended with `success`
/// chose, and the model of that session, from the result that the host wrote
/// for it (9.1).
fn session_result(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
) -> Result<(String, String), String> {
    let activities = context
        .store
        .activities(row.id)
        .map_err(|error| error.to_string())?;
    // A run enters `capture` only from a session that ended with `success`,
    // and no session starts again before the capture has ended (7.3).
    let session = activities
        .iter()
        .rev()
        .find(|activity| activity.kind == Stage::Implement)
        .filter(|activity| {
            matches!(&activity.state, ActivityState::Ended(end)
                if end.outcome == ActivityOutcome::Succeeded)
        })
        .ok_or("the last implementer session of the run did not end with `success`")?;
    let file = dirs
        .stages()
        .join(format!("{}-implement.json", session.id.seq));
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    let result: Value = serde_json::from_str(&text)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    let subject = result["commit_subject"]
        .as_str()
        .ok_or_else(|| format!("{} holds no `commit_subject`", file.display()))?;
    let model = session
        .model
        .clone()
        .ok_or("the implementer session has no model on its row")?;
    Ok((subject.to_owned(), model))
}

/// The App's bot identity, author and committer of every candidate (5.6):
/// `<slug>[bot]`, at `<id>+<slug>[bot]@users.noreply.github.com`.
async fn bot_identity(context: &Context<'_>) -> Result<Identity, String> {
    let slug = context
        .app
        .info()
        .await
        .map_err(|error| format!("the App cannot be read: {error}"))?
        .slug;
    let id = context
        .app
        .bot_id(context.repository)
        .await
        .map_err(|error| format!("the App's bot account cannot be read: {error}"))?;
    let name = format!("{slug}[bot]");
    Ok(Identity {
        email: format!("{id}+{name}@users.noreply.github.com"),
        name,
    })
}

/// `<cli>/<version>` of the trailer `Factory-Agent` (5.6): Claude Code at
/// `[agent] cli`, at the version that it reports now, which is held to the
/// tested range before every session (AG-5); or the name that a test gives
/// its driver.
async fn agent(context: &Context<'_>) -> Result<String, String> {
    match &context.sessions.agent {
        Agent::Claude { .. } => {
            let agent =
                sandbox_exec::agent_host(context.config).map_err(|error| error.to_string())?;
            let version = sandbox_exec::agent_version(&agent)
                .await
                .map_err(|error| error.to_string())?;
            Ok(format!("claude-code/{version}"))
        }
        Agent::Driver { cli, .. } => Ok((*cli).to_owned()),
    }
}

/// The message of a candidate: the subject, a blank line and the trailers
/// that the host writes (5.6).
fn message(
    subject: &str,
    row: &RunRow,
    agent: &str,
    model: &str,
    approver: &super::Approver,
) -> String {
    format!(
        "{subject}\n\nFactory-Issue: {}\nFactory-Run: {}\nFactory-Agent: {agent} {model}\n\
         Co-authored-by: {} <{}+{}@users.noreply.github.com>\n",
        row.issue.number,
        run_id_text(row.id),
        approver.login,
        approver.id,
        approver.login,
    )
}

/// How the stage execution ran.
enum Ran {
    /// The staging step and ingest came to an end.
    Captured(Captured),
    /// The staging step ran into its timeout: the activity is abandoned
    /// (9.4).
    TimedOut,
    /// A git command or the host failed: the capture could not run (8.6).
    Failed(String),
    /// SIGINT or SIGTERM came while the staging step ran (19.3).
    Interrupted,
}

/// Stands the proxy, creates the instance, commits the row as live, runs
/// the capture, and destroys the instance; the proxy is closed once the
/// activity has ended (AG-19).
async fn in_the_instance(
    context: &Context<'_>,
    dirs: &RunDir,
    id: ActivityId,
    prepared: &Prepared,
) -> Result<Ran, String> {
    let sessions = context.sessions;
    let proxy_socket = prepared.exec.join("proxy.sock");
    let log = Arc::new(DeniedLog::new(id.run, dirs));
    let list = Allowlist::new(Vec::<&str>::new()).map_err(|error| error.to_string())?;
    let proxy = Proxy::new(list, sessions.connect, log as Arc<dyn proxy::Log>).activity(id);
    let bound = proxy
        .bind(&proxy_socket)
        .map_err(|error| error.to_string())?;
    let sandbox = sessions
        .sandbox
        .map_err(|why| format!("this host has no sandbox: {why}"))?;
    let workspace = dirs.workspace();
    let host_git = dirs.host_git();
    let quarantine = dirs.root.join("quarantine");
    let ingest = dirs.root.join("ingest");
    let capture_dirs = CaptureDirs {
        workspace: &workspace,
        host_git: &host_git,
        quarantine: &quarantine,
        ingest: &ingest,
    };
    let policy = SandboxPolicy {
        mounts: capture_dirs.mounts(),
        tmp: prepared.exec.join("tmp"),
        proxy: proxy_socket.clone(),
    };
    let instance = sandbox
        .create(id.run, &policy)
        .await
        .map_err(|error| format!("the sandbox instance cannot be created: {error}"))?;
    let instance = logging::traced(instance, logging::of_stage(id));
    let live = CancellationToken::new();
    let work = async {
        let ran = steps(context, id, prepared, capture_dirs, instance.as_ref()).await;
        // AG-18: the instance is destroyed and swept before anything else.
        let destroyed = instance.destroy().await;
        live.cancel();
        match (ran, destroyed) {
            (_, Err(error)) => Err(format!(
                "the sandbox instance of the capture is not swept: {error}. Its row stays \
                 live, and the next `sf run` reaps it (ORCH-8)"
            )),
            (ran, Ok(())) => ran,
        }
    };
    let ((), ran) = tokio::join!(bound.serve(live.clone()), work);
    let _ = std::fs::remove_file(&proxy_socket);
    ran
}

/// The row made live, and the capture in the instance.
async fn steps(
    context: &Context<'_>,
    id: ActivityId,
    prepared: &Prepared,
    dirs: CaptureDirs<'_>,
    instance: &dyn SandboxInstance,
) -> Result<Ran, String> {
    let clock = context.clock;
    let record = instance.record();
    // ORCH-6, AG-15: live before the first exec.
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at: clock.now(),
                kind: "activity_started".to_owned(),
                detail: json!({ "seq": id.seq, "stage": Stage::Capture.name() }).to_string(),
            })
            .with_activity(ActivityWrite::Start(NewActivity {
                id,
                kind: Stage::Capture,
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
    failpoint::hit("capture-live");
    let trees = Trees {
        previous: &prepared.previous,
        base: &prepared.base,
    };
    let captured = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => None,
        captured = context.sessions.git.capture(
            dirs,
            trees,
            &prepared.subject,
            prepared.limits,
            instance,
        ) => Some(captured),
    };
    Ok(match captured {
        None => {
            // The command that was cut off is dropped with its process;
            // whatever it started in the instance is killed here.
            instance
                .kill_all()
                .await
                .map_err(|error| error.to_string())?;
            Ran::Interrupted
        }
        Some(Ok(captured)) => Ran::Captured(captured),
        Some(Err(GitError::TimedOut(_))) => Ran::TimedOut,
        Some(Err(error)) => Ran::Failed(error.to_string()),
    })
}

/// What the end of the activity commits beside the row and its event.
struct Ending {
    outcome: ActivityOutcome,
    feedback: Option<Feedback>,
    detail: Value,
    /// What failed, where the capture could not run.
    error: Option<String>,
}

/// Commits the candidate where there is one, steps the engine on the end of
/// the activity, and commits the end with the run row (ORCH-3, ORCH-6,
/// ORCH-10).
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    dirs: &RunDir,
    prepared: &Prepared,
    ran: Ran,
) -> Result<Ended, String> {
    let mut detail = json!({ "seq": id.seq, "stage": Stage::Capture.name() });
    let mut candidate = None;
    let ending = match ran {
        Ran::TimedOut => {
            return abandon(context, row, state, id, prepared)
                .await
                .map(stopped);
        }
        Ran::Interrupted => Ending {
            error: None,
            outcome: ActivityOutcome::Interrupted,
            feedback: None,
            detail,
        },
        Ran::Failed(error) => {
            detail["error"] = json!(error);
            Ending {
                error: Some(error),
                outcome: ActivityOutcome::Failed,
                feedback: None,
                detail,
            }
        }
        Ran::Captured(Captured::Rejected(rejections)) => {
            let rejections: Vec<String> = rejections.iter().map(ToString::to_string).collect();
            detail["rejections"] = json!(rejections);
            Ending {
                error: None,
                outcome: ActivityOutcome::GateFailed,
                feedback: Some(Feedback::CaptureRejected { rejections }),
                detail,
            }
        }
        // 8.5, ORCH-6: the tree that the capture started from makes no
        // commit.
        Ran::Captured(Captured::Tree(tree)) if tree == prepared.previous => {
            detail["tree"] = json!(tree.as_str());
            Ending {
                error: None,
                outcome: ActivityOutcome::Unchanged,
                feedback: Some(Feedback::Unchanged {
                    given: prepared.given.clone(),
                }),
                detail,
            }
        }
        Ran::Captured(Captured::Tree(tree)) => {
            let at = context.clock.now();
            let seconds = i64::try_from(at.0 / 1000).map_err(|error| error.to_string())?;
            let commit = Candidate {
                tree: &tree,
                parents: &prepared.parents,
                message: &prepared.message,
                identity: &prepared.identity,
                seconds,
            };
            let sha = context
                .sessions
                .git
                .commit_candidate(&dirs.host_git(), &commit)
                .await
                .map_err(|error| {
                    format!(
                        "the candidate cannot be committed: {error}. The activity stays \
                         live, and the next `sf run` reaps it and captures again (ORCH-8)"
                    )
                })?;
            // 8.5: tree, parents, dates and message with the SHA, before any
            // push.
            detail["candidate"] = json!({
                "sha": sha.as_str(),
                "tree": tree.as_str(),
                "parents": prepared.parents.iter().map(Oid::as_str).collect::<Vec<_>>(),
                "author": { "name": prepared.identity.name, "email": prepared.identity.email },
                "committer": { "name": prepared.identity.name, "email": prepared.identity.email },
                "author_date": seconds,
                "committer_date": seconds,
                "message": prepared.message,
            });
            candidate = Some(factory_store::Candidate {
                sha: Sha(sha.as_str().to_owned()),
                tree: Sha(tree.as_str().to_owned()),
            });
            Ending {
                error: None,
                outcome: ActivityOutcome::Captured(Sha(sha.as_str().to_owned())),
                feedback: None,
                detail,
            }
        }
    };
    let (state, effects) = engine::step(
        state,
        Event::ActivityEnded {
            activity: id,
            outcome: ending.outcome.clone(),
            chain_digest: None,
        },
    );
    let run = state
        .runs
        .get(&row.id)
        .cloned()
        .ok_or("the engine lost the run of the capture")?;
    let kept = status::Kept::of(&row);
    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let mut feedback_file = None;
    if run.rest == Some(Rest::Returned)
        && let Some(feedback) = &ending.feedback
    {
        let name = named(id.seq, ".md");
        let path = dirs.feedback().join(&name);
        std::fs::write(&path, feedback.render())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        failpoint::hit("capture-return-feedback");
        row.feedback = Some(name);
        feedback_file = Some(path);
    }
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    // ORCH-6: the candidate of the current round, and the tree that the
    // workspace was captured from, which stays through a return.
    if let Some(candidate) = &candidate {
        row.captured_tree = Some(candidate.tree.clone());
    }
    row.candidate = candidate.clone();
    let mut detail = ending.detail;
    detail["outcome"] = json!(super::implement::outcome_name(&ending.outcome));
    detail["next"] = json!(run.stage.name());
    if feedback_file.is_some() {
        detail["feedback"] = json!(row.feedback);
    }
    let ended = match (run.rest, candidate) {
        (Some(Rest::Returned), _) => {
            let cause = match ending.outcome {
                ActivityOutcome::Unchanged => engine::Return::Unchanged,
                _ => engine::Return::CaptureRejected,
            };
            Ok(stopped(Outcome::Returned {
                run: row.id,
                cause,
                feedback: feedback_file.ok_or("a return without its feedback")?,
                session: None,
                wait: None,
            }))
        }
        (Some(Rest::Stopped(Stop::Interrupted)), _) => Ok(stopped(Outcome::Interrupted {
            run: Some(row.id),
            stage: Some(run.stage),
            seq: Some(id.seq),
        })),
        (Some(Rest::Stopped(Stop::CouldNotRun)), _) => Ok(stopped(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::CouldNotRun {
                error: ending.error.clone().unwrap_or_default(),
            },
        })),
        // The run stands at `integrity`, which `sf run` goes on to.
        (None, Some(_)) => Ok(Ended::Candidate { seq: id.seq }),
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
                    outcome: ending.outcome.clone(),
                    usage: factory_store::Usage::default(),
                    chain_digest: None,
                },
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    Ok(ended)
}

/// A staging step over its timeout: the activity is abandoned, and the run
/// stops in `capture`, which the next `sf run` starts over (9.4, ORCH-11).
async fn abandon(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    prepared: &Prepared,
) -> Result<Outcome, String> {
    let (state, effects) = engine::step(state, Event::ActivityAbandoned { activity: id });
    let run = state
        .runs
        .get(&row.id)
        .cloned()
        .ok_or("the engine lost the run of the capture")?;
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    let seconds = prepared.limits.staging.as_secs();
    let halted = Outcome::Halted {
        run: row.id,
        stage: run.stage,
        halt: Halt::CaptureTimedOut { seconds },
    };
    // ORCH-11: the report, before the transaction.
    let kept = status::Kept::of(&row);
    let reported = status::reported(context, &mut row, kept, state, effects, halted).await?;
    let outcome = reported.outcome;
    let mut detail =
        json!({ "seq": id.seq, "stage": Stage::Capture.name(), "timeout_secs": seconds });
    if let Some(written) = reported.written {
        detail["status_comment"] = written;
    }
    let at = context.clock.now();
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at,
                kind: "activity_abandoned".to_owned(),
                detail: detail.to_string(),
            })
            .with_activity(ActivityWrite::Abandon { id, at })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    Ok(outcome)
}
