//! The stage `implement` of `sf run` (7.3): one implementer session in a
//! sandbox instance, as one stage execution, with its setup commands as its
//! first step (WS-4).
//!
//! - The run directory is created as 9.1 says, below the data directory:
//!   `host.git` from the mirror (WS-10) and the workspace from `base_sha`
//!   (WS-1), each once. A later session of the run finds the workspace as the
//!   last one left it (INV-11).
//! - The policy, the role prompt and the instruction set are read from the
//!   policy commit in `host.git` (AG-2a, INV-10), and the toolchain and the
//!   check tools that it names are looked up on the host (WS-7, WS-7a).
//! - The `activities` row is committed as live, with the session id in its
//!   event, before anything is started in the instance, and it takes the
//!   first process once that is spawned (AG-15, ORCH-6, 8.5).
//! - The egress proxy listens at `exec/<seq>/proxy.sock` while the activity
//!   lives (SEC-10b, AG-19), and the records of its denied-request log are
//!   kept in `logs/denied.jsonl` of the run directory, a JSON object to a
//!   line.
//! - The session is supervised as ORCH-4 says. Each `UsageBatch` is
//!   journalled with its `spend` rows as it comes, and the end of the
//!   activity is committed with the `runs` row once the instance is
//!   destroyed and its sweep is empty (AG-18).
//! - The host writes the notes of a result to `handoff/progress.md`, and the
//!   feedback of a return to `implement` to a file of `handoff/feedback/`
//!   that the row then names (ORCH-10).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use factory_agent::claude::{self, ClaudeDriver, HostFiles};
use factory_agent::driver::{AgentDriver, Logs, Role, SessionSpec};
use factory_agent::session::{self, SessionId, Token};
use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{AdvisoryDatabase, HostTriple};
use factory_core::engine::{
    self, ActivityId, ActivityOutcome, Clock, Event, Rest, Stage, State, Stop,
};
use factory_core::implementer::{
    self, Feedback, FeedbackFile, Handoff, ImplementerResult, Status, check_result,
};
use factory_core::input::Input;
use factory_core::issue::{self, Criterion, SectionName};
use factory_core::planner::{self, PlannerResult};
use factory_core::readiness::Tier;
use factory_core::reviewer::{self, Gate, ReviewerResult};
use factory_core::usage::{SpendKind, UsageBatch};
use factory_git::{Branch, Git as _, GitCli, Oid, Remote};
use factory_github::app::{App, Repository};
use factory_github::reads::work_branch;
use factory_github::timer::Timer;
use factory_net::proxy::{self, Allowlist, Denial, Failure, Proxy};
use factory_proc::{Process, Signalled};
use factory_sandbox::{Access, BoxFuture, Mount, Sandbox, SandboxInstance};
use factory_store::{
    ActivityEnd, ActivityState, ActivityWrite, NewActivity, NewEvent, ProcessRecord, RunRow,
    RunWrite, SpendRecord, SqliteStore, Store as _, Transition,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::at_commit::{self, Governing};
use super::command::{self, SetupEnded};
use super::{Halt, Outcome, SessionReport, run_id_text};
use crate::advisory;
use crate::failpoint;
use crate::host::{self, Directories};
use crate::logging;
use crate::sandbox_exec::{self, AGENT, Given, HOME, Layout, WORK};
use crate::session::{self as supervision, PlanLimit, Prices, Supervision};

/// How a listed name is reached: [`proxy::resolve`], or a test's own
/// function (SEC-10b).
pub type Connector = fn(String) -> BoxFuture<'static, std::io::Result<tokio::net::TcpStream>>;

/// [`proxy::resolve`] as a [`Connector`].
pub fn resolve(name: String) -> BoxFuture<'static, std::io::Result<tokio::net::TcpStream>> {
    Box::pin(proxy::resolve(name))
}

/// The agent that a session of `implement` runs.
pub enum Agent<'a> {
    /// Claude Code at `[agent] cli`, held to the tested range of AG-5:
    /// [`claude::TESTED_RANGE`], or the range that a test gives.
    Claude { tested: &'a [&'a str] },
    /// Another driver, the fake agent's in a test (13.3), with what the
    /// sandbox shows it besides what every session is shown, and the
    /// `<cli>/<version>` that the trailer `Factory-Agent` names it by (5.6).
    Driver {
        driver: &'a dyn AgentDriver,
        mounts: Vec<Mount>,
        cli: &'a str,
    },
}

/// What `sf run` runs a session of `implement` with.
pub struct Sessions<'a> {
    /// The backend of the configured level, or why this host has none
    /// (SEC-7).
    pub sandbox: Result<&'a dyn Sandbox, &'a str>,
    /// How the proxy reaches a listed name (SEC-10b).
    pub connect: Connector,
    /// The host's git (WS-8).
    pub git: &'a GitCli,
    /// The remote that the mirror of a repository is fetched from: its
    /// address on GitHub, or a repository of a test's own.
    pub remote: &'a (dyn Fn(&Repository) -> Result<Remote, String> + Sync),
    pub agent: Agent<'a>,
    /// The idle deadline of a session (8.2): [`supervision::IDLE`], but in a test.
    pub idle: Duration,
    /// The shortest time between two batches of usage (ORCH-4):
    /// [`supervision::BATCH_INTERVAL`], but in a test.
    pub batch_interval: Duration,
    /// The remote that the advisory database is fetched from (VAL-1a): the
    /// database's address, or a repository of a test's own. `None` in a test
    /// that needs no database, which then fetches nothing.
    pub advisory: Option<&'a AdvisorySource>,
}

/// Where the remote of an advisory database comes from (VAL-1a):
/// [`advisory_remote`], or a test's own.
pub type AdvisorySource = dyn Fn(&AdvisoryDatabase) -> Result<Remote, String> + Sync;

/// The remote of `database`, its address (VAL-1a).
///
/// # Errors
///
/// Where the address is no remote.
pub fn advisory_remote(database: &AdvisoryDatabase) -> Result<Remote, String> {
    Remote::https(database.source).map_err(|error| error.to_string())
}

/// The remote of `repository` on GitHub, over HTTPS. The fetch carries no
/// credential: the scratch repository of M1a is public (BOOT-2), and the
/// installation token reaches git through the credential helper of 9.4,
/// which arrives with the push.
///
/// # Errors
///
/// Where the address is no remote.
pub fn github_remote(repository: &Repository) -> Result<Remote, String> {
    Remote::https(&format!("https://github.com/{repository}.git"))
        .map_err(|error| error.to_string())
}

/// Where the sandbox shows the run's handoff view, read-only (9.1).
pub const HANDOFF: &str = "/handoff";

/// Where the sandbox shows the run's logs to an implementer, read-only, as a
/// part of its handoff view: gate feedback names a full log by its path
/// there (9.1, 10.4).
pub const LOGS: &str = "/logs";

/// The read-only view of the run's handoff and logs that the sandbox shows a
/// session of `role` (9.1, 10.2). A view that holds the feedback is the whole
/// of `handoff/`, whose `feedback/` gains a file with each return, with the
/// logs that gate feedback names, as M1 showed the implementer. Another view
/// is each file of it that the host has written, at its path below
/// [`HANDOFF`]: the reviewer's holds neither `progress.md` nor feedback.
/// The implementer's mount shows it more than its input gives it: a
/// `diff.patch` of the run's own candidate lies there too (9.1).
#[must_use]
pub fn view_mounts(role: Role, dirs: &RunDir) -> Vec<Mount> {
    let view = role.view();
    let read_only = |host: PathBuf, sandbox: PathBuf| Mount {
        host,
        sandbox,
        access: Access::ReadOnly,
    };
    let mut mounts = Vec::new();
    if view.feedback {
        mounts.push(read_only(dirs.handoff(), HANDOFF.into()));
    } else {
        for (shown, path) in [
            (view.plan, dirs.plan()),
            (view.progress, dirs.progress()),
            (view.diff, dirs.diff()),
        ] {
            if shown && path.is_file() {
                let name = path.file_name().map(PathBuf::from).unwrap_or_default();
                mounts.push(read_only(path, Path::new(HANDOFF).join(name)));
            }
        }
    }
    if view.logs {
        mounts.push(read_only(dirs.logs(), LOGS.into()));
    }
    mounts
}

/// The files of a run directory (9.1).
#[derive(Debug, Clone)]
pub struct RunDir {
    pub root: PathBuf,
}

impl RunDir {
    /// The run directory of `run` below `data_dir`. Its name is the run's
    /// id (WS-2).
    #[must_use]
    pub fn new(data_dir: &Path, run: engine::RunId) -> Self {
        Self {
            root: data_dir.join("runs").join(run_id_text(run)),
        }
    }

    #[must_use]
    pub fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }

    #[must_use]
    pub fn host_git(&self) -> PathBuf {
        self.root.join("host.git")
    }

    #[must_use]
    pub fn handoff(&self) -> PathBuf {
        self.root.join("handoff")
    }

    /// `handoff/progress.md`, from the notes of the last result.
    #[must_use]
    pub fn progress(&self) -> PathBuf {
        self.handoff().join("progress.md")
    }

    /// `handoff/plan.md`, from the planner's result (10.5).
    #[must_use]
    pub fn plan(&self) -> PathBuf {
        self.handoff().join("plan.md")
    }

    /// `handoff/diff.patch`, the diff `base_sha..head` that the reviewer is
    /// given (10.2).
    #[must_use]
    pub fn diff(&self) -> PathBuf {
        self.handoff().join("diff.patch")
    }

    /// `handoff/feedback/`.
    #[must_use]
    pub fn feedback(&self) -> PathBuf {
        self.handoff().join("feedback")
    }

    #[must_use]
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The denied-request log of every stage execution of the run (SEC-10b).
    #[must_use]
    pub fn denied(&self) -> PathBuf {
        self.logs().join("denied.jsonl")
    }

    /// The listed hosts that the proxy could not reach, which are no denial
    /// (SEC-10b).
    #[must_use]
    pub fn unreachable(&self) -> PathBuf {
        self.logs().join("unreachable.jsonl")
    }

    /// The target directory of the implementer's stage executions (9.3).
    #[must_use]
    pub fn target(&self) -> PathBuf {
        self.root.join("target")
    }

    #[must_use]
    pub fn exec(&self) -> PathBuf {
        self.root.join("exec")
    }

    #[must_use]
    pub fn events(&self) -> PathBuf {
        self.root.join("events.jsonl")
    }

    #[must_use]
    pub fn stages(&self) -> PathBuf {
        self.root.join("stages")
    }

    /// Creates what is missing of the directories that the host writes.
    pub(super) fn create(&self) -> Result<(), String> {
        use std::os::unix::fs::DirBuilderExt as _;

        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        for dir in [
            self.root.clone(),
            self.feedback(),
            self.logs(),
            self.target(),
            self.exec(),
            self.stages(),
        ] {
            builder
                .create(&dir)
                .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        }
        Ok(())
    }
}

/// What the stage is run with: what the driver shares between runs, with
/// the repository of the run and what the caller of the driver brings.
pub(super) struct Context<'a> {
    pub(super) app: &'a App,
    pub(super) store: &'a SqliteStore,
    pub(super) config: &'a OperatorConfig,
    /// The repository of the run, found from the run (16.4).
    pub(super) repository: &'a Repository,
    /// Its entry of `[[repository]]` (16.4).
    pub(super) entry: &'a factory_core::config::Repository,
    pub(super) clock: &'a dyn Clock,
    pub(super) triple: Option<HostTriple>,
    pub(super) token: Option<&'a Token>,
    pub(super) sessions: &'a Sessions<'a>,
    /// Cancelled when SIGINT or SIGTERM reaches `sf run` (19.3, ORCH-8), and
    /// in the daemon by `sf pause` too (13.7).
    pub(super) shutdown: &'a CancellationToken,
    /// Cancelled in the daemon by `sf drain` and `sf pause`, which end a
    /// wait at `ci` (13.7), or `None` for `sf run`.
    pub(super) drain: Option<&'a CancellationToken>,
    /// The plan-limit pause that the sessions of `sf daemon` share (8.3),
    /// or `None` for `sf run` (BUD-9).
    pub(super) plan: Option<&'a PlanLimit>,
    /// The clock and the waits of the `ci` wait (ORCH-12), the gateway's.
    pub(super) timer: &'a dyn Timer,
    /// The earliest time from which the `ci` wait is counted, by
    /// [`Self::timer`]: what the caller brings (ORCH-12).
    pub(super) started: SystemTime,
    /// Whether the `ci` wait is counted from [`Self::started`] where the
    /// deadline on the row passes earlier: `sf run` waits once more
    /// (ORCH-12), and the daemon keeps the deadline (8.2, ORCH-3).
    pub(super) once_more: bool,
}

impl Context<'_> {
    /// What the read of ORCH-9 is made with.
    pub(super) fn settling(&self) -> super::observe::Settling<'_> {
        super::observe::Settling {
            app: self.app,
            store: self.store,
            repository: self.repository,
            clock: self.clock,
            reported: None,
        }
    }
}

/// The name of the file of a stage execution: `<seq>-implement`.
fn named(seq: u64, suffix: &str) -> String {
    format!("{seq}-implement{suffix}")
}

/// Runs the stage execution `id` of `implement` for the run of `row`, whose
/// engine is `state`, and says where the run is once it has ended.
///
/// # Errors
///
/// What failed on the host, the store or GitHub, with no outcome of the
/// session. Where it fails after the row is live, the activity is ended as
/// abandoned once its instance is destroyed, and the run keeps its stage.
pub(super) async fn run(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
) -> Result<Outcome, String> {
    let dirs = RunDir::new(context.config.data_dir.as_path(), row.id);
    dirs.create()?;
    // Nothing of the stage execution is live yet, so a shutdown leaves what
    // a kill would: each repository is renamed into place once it is whole,
    // and the next `sf run` removes what lies at a `<seq>` that no row names.
    let prepared = tokio::select! {
        biased;
        () = context.shutdown.cancelled() => {
            return Ok(Outcome::Interrupted { run: Some(row.id), stage: Some(row.stage), seq: None });
        }
        prepared = prepare(context, &row, &dirs, id) => prepared?,
    };
    let (ran, report) = run_session(context, &mut row, &state, id, &dirs, &prepared).await?;
    end(context, row, state, id, &dirs, ran, report).await
}

/// Runs the session of `prepared` in its sandbox instance, for an agent
/// stage of either role, and returns what it left with its report. Where
/// the instance fails, the activity is ended as abandoned where it was live,
/// and the run keeps its stage (ORCH-8, ORCH-11).
pub(super) async fn run_session(
    context: &Context<'_>,
    row: &mut RunRow,
    state: &State,
    id: ActivityId,
    dirs: &RunDir,
    prepared: &Prepared,
) -> Result<(Ran, SessionReport), String> {
    let stage = prepared.stage.name();
    let report = SessionReport {
        seq: id.seq,
        uuid: prepared.spec.session_id.to_string(),
        events: dirs.events(),
        stderr: prepared.spec.logs.stderr.clone(),
        denied: 0,
        denied_log: dirs.denied(),
    };
    let ran = match in_the_instance(context, dirs, row, id, prepared).await {
        Ok(ran) => ran,
        Err(Failed::Live(error)) => return Err(error),
        Err(Failed::Ended(error)) => {
            let live = context
                .store
                .activity(id)
                .map_err(|error| error.to_string())?
                .is_some();
            if !live {
                return Err(format!(
                    "{error}. No session started, and the run keeps the stage `{stage}` \
                     (ORCH-11)"
                ));
            }
            abandon(context, row, state.clone(), id)?;
            return Err(format!(
                "{error}. The activity is ended as abandoned, the run keeps the stage \
                 `{stage}`, and the next `sf run` starts it over (ORCH-8)"
            ));
        }
    };
    let report = SessionReport {
        denied: ran.denied,
        ..report
    };
    Ok((ran, report))
}

/// What a stage execution of a session is started with: of `implement`,
/// and of `plan` and `review`, whose modules make it with what the planner
/// and the reviewer are given (10.2).
pub(super) struct Prepared {
    /// The stage of the session: `plan`, `implement` or `review`.
    pub(super) stage: Stage,
    /// The tier that the claim recorded (6.1), which a planner's result is
    /// held to (10.5), for a session of `plan`.
    pub(super) tier: Option<Tier>,
    pub(super) spec: SessionSpec,
    pub(super) policy: factory_sandbox::SandboxPolicy,
    pub(super) layout: Layout,
    /// The driver that a Claude session is started by, where the agent is
    /// Claude Code.
    pub(super) claude: Option<ClaudeDriver>,
    /// The Acceptance criteria section of the snapshot, which the result
    /// is checked against (10.5, 11.5).
    pub(super) acceptance: String,
    /// The paths of the instruction files that the session is given, which
    /// a reviewer's finding on the axis `standards` must cite to count
    /// (VAL-11).
    pub(super) standards: Vec<String>,
    pub(super) model: String,
    pub(super) setup: Vec<String>,
    pub(super) setup_timeout: Duration,
    pub(super) setup_env: Vec<(OsString, OsString)>,
    pub(super) list: Allowlist,
    pub(super) limits: factory_agent::driver::Limits,
    /// The instruction set of the policy commit as the journal records it:
    /// each file with its path and blob, and what was left out (AG-2b).
    pub(super) instructions: Value,
}

/// Everything before the instance: the run directory, the policy commit,
/// the toolchain, the agent and the session's input.
async fn prepare(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
    id: ActivityId,
) -> Result<Prepared, String> {
    let sessions = context.sessions;
    let git = sessions.git;
    repositories(context, row, dirs).await?;
    let policy_sha = Oid::parse(&row.policy_sha.0).map_err(|error| error.to_string())?;
    let governing =
        at_commit::read(git, &dirs.host_git(), &policy_sha, implementer::PROMPT_PATH).await?;
    let Governing {
        policy,
        toolchain_file,
        role_prompt,
        instructions,
    } = governing;
    let model = policy.models.implement.clone().ok_or_else(|| {
        format!(
            "the policy at {} names no model for `implement`, so no session starts (BUD-3)",
            row.policy_sha.0
        )
    })?;
    let ecosystem = policy.ecosystem.ecosystem();
    let given = given(context, row, &policy, toolchain_file.as_deref())?;
    let token = context.token.ok_or(
        "the operator configuration names no `[credentials] subscription_token_file`, so no \
         agent session starts (16.4)",
    )?;
    let (claude, cli_mounts) = agent(context).await?;

    let snapshot = super::decode(&row.snapshot)?;
    let sections = issue::parse(&snapshot.body.text)
        .map_err(|_| "the snapshot's body repeats a section name (WI-1a)".to_owned())?;
    let section = sections
        .get(SectionName::AcceptanceCriteria)
        .ok_or("the snapshot's body has no Acceptance criteria section (WI-4)")?;
    let criteria: Vec<Criterion<'_>> = issue::criteria(section.text)
        .map_err(|_| "the Acceptance criteria of the snapshot fail WI-3".to_owned())?;
    // AG-23: the plan that the host wrote from the planner's result, where
    // the run planned (10.5), first in the handoff block.
    let plan = read_if_there(&dirs.plan());
    let progress = read_if_there(&dirs.progress());
    let feedback = match &row.feedback {
        None => None,
        Some(name) => Some((name.clone(), read_text(&dirs.feedback().join(name))?)),
    };
    let handoff = Handoff {
        plan: plan.as_deref(),
        progress: progress.as_deref(),
        feedback: feedback
            .as_ref()
            .map(|(name, text)| FeedbackFile { name, text }),
        diff: None,
        cut_off: cut_off(context, row)?,
    };
    // The role decides what the session is given (10.2, AG-23).
    let role = Role::Implementer;
    let input = Input {
        role,
        role_prompt: implementer::role_prompt(role_prompt.as_deref()),
        instructions: &instructions,
        snapshot: &snapshot,
        criteria: &criteria,
        handoff,
    };
    let prompt = input.prompt();
    let system_prompt = input.system_prompt();

    let seq = id.seq.to_string();
    // No row names this `<seq>` (ORCH-8), so what lies at it was left by a
    // `sf run` that failed before its activity was live.
    remove(&dirs.exec().join(&seq));
    let layout = Layout::create_at(&dirs.exec(), &seq, Some(&dirs.target()))
        .map_err(|error| error.to_string())?;
    let mut setup_env =
        sandbox_exec::environment(ecosystem, &given).map_err(|error| error.to_string())?;
    setup_env.push(("SF_BASE_SHA".into(), row.base_sha.0.clone().into()));
    let mut env = BTreeMap::new();
    for (key, value) in setup_env.iter().cloned().chain(session::environment(token)) {
        env.insert(
            key.to_string_lossy().into_owned(),
            value.to_string_lossy().into_owned(),
        );
    }
    let mut limits = supervision::limits_of(
        Stage::Implement,
        &context.config.limits.session,
        &policy.limits,
    )
    .ok_or("this build knows no session limits of `implement` (BUD-11)")?;
    limits.idle = sessions.idle;
    let session_id =
        SessionId::random().map_err(|error| format!("cannot create a session id: {error}"))?;
    let spec = SessionSpec {
        session_id,
        role,
        cwd: WORK.into(),
        system_prompt,
        prompt,
        result_schema: implementer::result_schema(),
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
    let mut policy_mounts = sandbox_exec::role_policy(role, &dirs.workspace(), &layout, &given);
    // VAL-1a: the check command may run the check tool that reads the
    // advisory database here (DEV-7).
    policy_mounts.mounts.extend(advisory::mount(
        context.config.data_dir.as_path(),
        &ecosystem.advisory_database(),
        &layout.home,
    )?);
    policy_mounts.mounts.push(Mount {
        host: layout.home.join(session::CONFIG_DIR),
        sandbox: Path::new(HOME).join(session::CONFIG_DIR),
        access: Access::ReadWrite,
    });
    policy_mounts
        .mounts
        .extend(configuration.iter().map(|entry| Mount {
            host: layout.home.join(entry),
            sandbox: Path::new(HOME).join(entry),
            access: Access::ReadOnly,
        }));
    policy_mounts.mounts.push(Mount {
        host: layout.agent.clone(),
        sandbox: AGENT.into(),
        access: Access::ReadOnly,
    });
    // The role's handoff view (9.1): for the implementer the handoff, and
    // the logs that gate feedback names (10.4, AG-10).
    policy_mounts.mounts.extend(view_mounts(role, dirs));
    policy_mounts.mounts.extend(cli_mounts);
    let list =
        sandbox_exec::allowlist(ecosystem, context.config).map_err(|error| error.to_string())?;
    Ok(Prepared {
        stage: Stage::Implement,
        tier: None,
        acceptance: section.text.to_owned(),
        standards: Vec::new(),
        spec,
        policy: policy_mounts,
        layout,
        claude,
        model: model.id,
        setup: policy.setup.commands.clone(),
        setup_timeout: Duration::from_secs(policy.setup.timeout_secs.get()),
        setup_env,
        list,
        limits,
        instructions: instructions_json(&instructions),
    })
}

/// The driver of a Claude session, where the agent is Claude Code, and the
/// mounts that show the agent CLI. No session starts on a version outside
/// the tested range (AG-5).
pub(super) async fn agent(
    context: &Context<'_>,
) -> Result<(Option<ClaudeDriver>, Vec<Mount>), String> {
    Ok(match &context.sessions.agent {
        Agent::Claude { tested } => {
            let agent =
                sandbox_exec::agent_host(context.config).map_err(|error| error.to_string())?;
            sandbox_exec::agent_version(&agent)
                .await
                .map_err(|error| error.to_string())?
                .held_to(tested)
                .map_err(|untested| untested.to_string())?;
            let driver = ClaudeDriver::untested(
                agent.cli.path.clone(),
                context.config.credentials.mode,
                HostFiles::in_dir(Path::new(AGENT)),
            );
            let mount = Mount {
                host: agent.cli.file.clone(),
                sandbox: agent.cli.path.clone(),
                access: Access::ReadOnly,
            };
            (Some(driver), vec![mount])
        }
        Agent::Driver { mounts, .. } => (None, mounts.clone()),
    })
}

/// The toolchain that the toolchain file of the policy commit names and the
/// check tools of `policy`, as this host holds them (WS-7, WS-7a).
///
/// # Errors
///
/// Where this build has no host triple, or the host lacks one of them,
/// which went missing after the claim: a Deterministic failure (ORCH-11).
pub(super) fn given(
    context: &Context<'_>,
    row: &RunRow,
    policy: &factory_core::policy::Policy,
    toolchain_file: Option<&[u8]>,
) -> Result<Given, String> {
    let triple = context
        .triple
        .ok_or("this build has no host triple of 4.4, so no toolchain is found")?;
    let paths = host::resolve(
        policy.ecosystem.ecosystem(),
        triple,
        Directories::of(context.config, policy.ecosystem),
        toolchain_file,
        &policy.tools,
    )
    .map_err(|missing| {
        let missing: Vec<String> = missing.iter().map(ToString::to_string).collect();
        format!(
            "this host lacks what the policy at {} names, which went missing after the claim \
             (WS-7a): {}",
            row.policy_sha.0,
            missing.join("; ")
        )
    })?;
    Ok(Given {
        toolchain: Some(paths.toolchain),
        tools: paths.tools,
    })
}

/// Whether the last stage execution of `implement` was cut off: reaped at
/// the start of a `sf run` after a kill, abandoned after a failure of the
/// host, or ended by SIGINT or SIGTERM. It returned no result, and so no
/// notes, and the host says so in the handoff (ORCH-8).
fn cut_off(context: &Context<'_>, row: &RunRow) -> Result<bool, String> {
    let activities = context
        .store
        .activities(row.id)
        .map_err(|error| error.to_string())?;
    Ok(activities
        .iter()
        .rev()
        .find(|activity| activity.kind == Stage::Implement)
        .is_some_and(|activity| match &activity.state {
            ActivityState::Abandoned { .. } => true,
            ActivityState::Ended(end) => end.outcome == ActivityOutcome::Interrupted,
            ActivityState::Live => false,
        }))
}

/// The instruction set as the journal records it (AG-2b).
pub(super) fn instructions_json(set: &factory_core::instructions::InstructionSet) -> Value {
    let path = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    json!({
        "files": set.files.iter().map(|file| json!({
            "path": path(&file.path),
            "blob": file.blob,
        })).collect::<Vec<_>>(),
        "left_out": set.left_out.iter().map(|left| json!({
            "path": path(&left.path),
            "reason": format!("{:?}", left.reason),
        })).collect::<Vec<_>>(),
    })
}

/// Creates the mirror, `host.git` and the workspace where the run directory
/// lacks them (WS-1, WS-10). Each is made under another name and renamed
/// once it is whole, so that one which a killed `sf run` left half made is
/// made again.
pub(super) async fn repositories(
    context: &Context<'_>,
    row: &RunRow,
    dirs: &RunDir,
) -> Result<(), String> {
    let git = context.sessions.git;
    let host_git = dirs.host_git();
    let workspace = dirs.workspace();
    if host_git.exists() && workspace.exists() {
        return Ok(());
    }
    let repository = context.repository;
    let default = context
        .app
        .default_branch(repository)
        .await
        .map_err(|error| format!("the default branch of {repository} cannot be read: {error}"))?;
    let default = Branch::new(&default).map_err(|error| error.to_string())?;
    let mirror = mirror(context);
    let remote = (context.sessions.remote)(repository)?;
    git.fetch_mirror(&mirror, &remote)
        .await
        .map_err(|error| format!("the mirror of {repository} cannot be fetched: {error}"))?;
    let base = Oid::parse(&row.base_sha.0).map_err(|error| error.to_string())?;
    if !host_git.exists() {
        let new = dirs.root.join("host.git.new");
        remove(&new);
        git.create_host_repository(&mirror, &default, &new)
            .await
            .map_err(|error| format!("`host.git` cannot be created: {error}"))?;
        rename(&new, &host_git)?;
    }
    if !workspace.exists() {
        let new = dirs.root.join("workspace.new");
        remove(&new);
        match &row.pushed_head {
            // 8.4: a run that published, whose workspace is gone, as after
            // `sf rebuild`, goes on from the head that the factory pushed,
            // which the work branch holds (WS-10).
            Some(head) => {
                let head = Oid::parse(&head.0).map_err(|error| error.to_string())?;
                let branch = Branch::new(&work_branch(row.issue.number))
                    .map_err(|error| error.to_string())?;
                git.fetch_into_host(&host_git, &mirror, std::slice::from_ref(&branch))
                    .await
                    .map_err(|error| {
                        format!("the work branch cannot be fetched into `host.git`: {error}")
                    })?;
                git.create_workspace_at(&host_git, &head, &new)
                    .await
                    .map_err(|error| {
                        format!("the workspace cannot be created at {head}: {error}")
                    })?;
            }
            None => git
                .create_workspace(&mirror, &default, &base, &new)
                .await
                .map_err(|error| format!("the workspace cannot be created at {}: {error}", base))?,
        }
        rename(&new, &workspace)?;
    }
    Ok(())
}

/// The bare mirror of the repository of `context`, below the data directory
/// (9.1).
pub(super) fn mirror(context: &Context<'_>) -> PathBuf {
    let repository = context.repository;
    context
        .config
        .data_dir
        .as_path()
        .join("mirrors")
        .join(repository.owner())
        .join(format!("{}.git", repository.name()))
}

/// Why `sandbox` cannot provide the level of `config`, where it cannot
/// (SEC-7).
pub(crate) fn level_refused(
    sandbox: Result<&dyn Sandbox, &str>,
    config: &OperatorConfig,
) -> Option<String> {
    let level = sandbox_exec::level(config).as_str();
    match sandbox {
        Err(why) => Some(format!(
            "the sandbox level `{level}` of the operator configuration cannot be provided on \
             this host: {why}"
        )),
        Ok(sandbox) if !sandbox.capabilities().provides(sandbox_exec::level(config)) => {
            Some(format!(
                "the sandbox level `{level}` of the operator configuration cannot be provided \
                 on this host"
            ))
        }
        Ok(_) => None,
    }
}

/// Removes what lies at `path`, where anything does. What is left makes the
/// create that follows fail.
pub(super) fn remove(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|error| {
        format!(
            "cannot rename {} to {}: {error}",
            from.display(),
            to.display()
        )
    })
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// The text of the host-written file at `path`, where it can be read.
pub(super) fn read_if_there(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Why the stage execution failed on the host.
pub(super) enum Failed {
    /// Its instance may hold processes: the row stays live, and the next
    /// `sf run` reaps it (ORCH-8).
    Live(String),
    /// Its instance is destroyed and swept: the row may be ended.
    Ended(String),
}

/// How the stage execution ran.
pub(super) struct Ran {
    pub(super) outcome: ActivityOutcome,
    /// What the next session is told, where the run returns (ORCH-10).
    pub(super) feedback: Option<Feedback>,
    /// The implementer's result, where the session returned one that the
    /// checks admit.
    pub(super) result: Option<ImplementerResult>,
    /// The reviewer's result where the checks admit it, with the gate that
    /// the host computed from it (VAL-11).
    pub(super) review: Option<(ReviewerResult, Gate)>,
    /// The planner's result where the checks admit it (10.5).
    pub(super) plan: Option<PlannerResult>,
    /// The structured result as the session returned it.
    pub(super) output: Option<Value>,
    pub(super) usage: factory_store::Usage,
    pub(super) chain_digest: Option<String>,
    /// The setup command that failed, with how and its log (WS-4).
    pub(super) setup_failed: Option<(String, String, PathBuf)>,
    /// How many requests the proxy refused.
    pub(super) denied: usize,
}

/// The proxy's records, written as they come to the run's logs (SEC-10b).
pub(super) struct DeniedLog {
    run: engine::RunId,
    denied: PathBuf,
    unreachable: PathBuf,
    count: Mutex<usize>,
}

fn unix_millis(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn append(path: &Path, value: &Value) {
    // A record that cannot be written is lost, and the count still holds
    // it: the proxy goes on refusing.
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
    {
        let _ = writeln!(file, "{value}");
    }
}

impl DeniedLog {
    /// The log of the run `run`, in the logs of `dirs`.
    pub(super) fn new(run: engine::RunId, dirs: &RunDir) -> Self {
        Self {
            run,
            denied: dirs.denied(),
            unreachable: dirs.unreachable(),
            count: Mutex::new(0),
        }
    }
}

impl proxy::Log for DeniedLog {
    fn denied(&self, denial: Denial) {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        append(
            &self.denied,
            &json!({
                "at_ms": unix_millis(denial.time),
                "run": run_id_text(self.run),
                "seq": denial.activity.map(|activity| activity.seq),
                "method": denial.sent.as_ref().map(|sent| &sent.method),
                "target": denial.sent.as_ref().map(|sent| &sent.target),
                "reason": denial.reason.as_str(),
            }),
        );
    }

    fn failed(&self, failure: Failure) {
        append(
            &self.unreachable,
            &json!({
                "at_ms": unix_millis(failure.time),
                "run": run_id_text(self.run),
                "seq": failure.activity.map(|activity| activity.seq),
                "name": failure.name,
                "error": failure.error,
            }),
        );
    }
}

/// Stands the proxy, creates the instance, commits the row as live, runs the
/// setup commands and the session, and destroys the instance; the proxy is
/// closed once the activity has ended (AG-19).
pub(super) async fn in_the_instance(
    context: &Context<'_>,
    dirs: &RunDir,
    row: &RunRow,
    id: ActivityId,
    prepared: &Prepared,
) -> Result<Ran, Failed> {
    let sessions = context.sessions;
    let log = Arc::new(DeniedLog::new(row.id, dirs));
    let proxy = Proxy::new(
        prepared.list.clone(),
        sessions.connect,
        Arc::clone(&log) as Arc<dyn proxy::Log>,
    )
    .activity(id);
    let bound = proxy
        .bind(&prepared.layout.proxy)
        .map_err(|error| Failed::Ended(error.to_string()))?;
    let sandbox = sessions
        .sandbox
        .map_err(|why| Failed::Ended(format!("this host has no sandbox: {why}")))?;
    let instance = match sandbox.create(row.id, &prepared.policy).await {
        Ok(instance) => logging::traced(instance, logging::of_stage(id)),
        Err(error) => {
            let _ = prepared.layout.remove();
            return Err(Failed::Ended(format!(
                "the sandbox instance cannot be created: {error}"
            )));
        }
    };
    let live = CancellationToken::new();
    let work = async {
        let ran = steps(context, dirs, id, prepared, instance.as_ref()).await;
        // AG-18: the instance is destroyed and swept before anything else.
        let destroyed = instance.destroy().await;
        live.cancel();
        match (ran, destroyed) {
            (_, Err(error)) => Err(Failed::Live(format!(
                "the sandbox instance of the activity is not swept: {error}. Its row stays \
                 live, and the next `sf run` reaps it (ORCH-8)"
            ))),
            (Ok(ran), Ok(())) => Ok(ran),
            (Err(error), Ok(())) => Err(Failed::Ended(error)),
        }
    };
    let ((), ran) = tokio::join!(bound.serve(live.clone()), work);
    let count = *log.count.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = std::fs::remove_file(&prepared.layout.proxy);
    ran.map(|ran| Ran {
        denied: count,
        ..ran
    })
}

/// The steps of the activity in its instance.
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
    let session_id = prepared.spec.session_id.to_string();
    // ORCH-6, AG-15, 8.5: live before the first exec, with the session id.
    store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at: clock.now(),
                kind: "activity_started".to_owned(),
                detail: json!({
                    "seq": id.seq,
                    "stage": prepared.stage.name(),
                    "session_id": session_id,
                    "model": prepared.model,
                    "instructions": prepared.instructions,
                })
                .to_string(),
            })
            .with_activity(ActivityWrite::Start(NewActivity {
                id,
                kind: prepared.stage,
                sandbox: json!({
                    "level": record.level.as_str(),
                    "tmp": record.tmp,
                })
                .to_string(),
                process: None,
                model: Some(prepared.model.clone()),
                started_at: clock.now(),
            })),
        )
        .map_err(|error| error.to_string())?;
    // While the activity is live (19.4).
    crate::failpoint::hit(&format!("{}-live", prepared.stage.name()));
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
                    process: process_record(process),
                }),
            )
            .map_err(|error| error.to_string())
    };
    let ended = |outcome, setup_failed| Ran {
        outcome,
        feedback: None,
        result: None,
        review: None,
        plan: None,
        output: None,
        usage: factory_store::Usage::default(),
        chain_digest: None,
        setup_failed,
        denied: 0,
    };
    // WS-4: the setup commands are the first step of the activity.
    let setup = command::Setup {
        commands: &prepared.setup,
        timeout: prepared.setup_timeout,
        env: &prepared.setup_env,
        log: dirs
            .logs()
            .join(format!("{}-{}.setup.log", id.seq, prepared.stage.name())),
    };
    match command::setup(&setup, instance, context.shutdown, &mut first).await? {
        SetupEnded::Done => {}
        SetupEnded::Failed(failed) => {
            return Ok(ended(ActivityOutcome::SetupFailed, Some(failed)));
        }
        SetupEnded::Interrupted => return Ok(ended(ActivityOutcome::Interrupted, None)),
    }
    // 8.3: no session starts while the plan-limit pause holds.
    if supervision::interrupts(context.shutdown, context.plan) {
        return Ok(ended(ActivityOutcome::Interrupted, None));
    }
    session(context, id, prepared, instance, &mut first).await
}

/// The pid that the stop sequence signals, the group and the start time of
/// a process (AG-15).
pub(super) fn process_record(process: &Process) -> ProcessRecord {
    let pid = match process.signalled() {
        Signalled::Process(pid) => pid,
        Signalled::Group(_) => process.id(),
    };
    ProcessRecord {
        pid,
        pgid: process.group(),
        start_time: factory_proc::sweep::start_time(pid),
    }
}

/// The session, supervised as ORCH-4 says, with its events journalled as
/// they come and the end held for the transaction that ends the activity.
async fn session(
    context: &Context<'_>,
    id: ActivityId,
    prepared: &Prepared,
    instance: &dyn SandboxInstance,
    first: &mut impl FnMut(&Process) -> Result<(), String>,
) -> Result<Ran, String> {
    let sessions = context.sessions;
    let spec = &prepared.spec;
    let driver: &dyn AgentDriver = match (&prepared.claude, &sessions.agent) {
        (Some(claude), _) => claude,
        (None, Agent::Driver { driver, .. }) => *driver,
        (None, Agent::Claude { .. }) => return Err("no driver of Claude Code".to_owned()),
    };
    let started = Instant::now();
    let handle = driver
        .start(spec, instance)
        .await
        .map_err(|error| format!("the session cannot start: {error}"))?;
    first(handle.process())?;
    let table = &context.config.prices;
    let prices = Prices::new(table, &spec.model.id).ok_or_else(|| {
        format!(
            "the price table has no row for `{}`, the model of `{}` (BUD-3)",
            spec.model.id,
            prepared.stage.name()
        )
    })?;
    let supervision = Supervision {
        activity: id,
        started,
        limits: prepared.limits,
        prices,
        batch_interval: sessions.batch_interval,
        shutdown: context.shutdown,
        plan: context.plan,
    };
    // The claim held the section to WI-3, so it parses.
    let criteria = issue::criteria(&prepared.acceptance).unwrap_or_default();
    let mut checked = None;
    let mut reviewed = None;
    let mut planned = None;
    let reviewer = prepared.stage == Stage::Review;
    let judge = |value: &Value| {
        // 10.5: the planner's result is held to the rule on `issues` for
        // the tier that the claim recorded.
        if let (Stage::Plan, Some(tier)) = (prepared.stage, prepared.tier) {
            return match planner::check_result(value, tier) {
                Ok(result) => {
                    let outcome = match result.status {
                        planner::Status::Success => ActivityOutcome::Succeeded,
                        planner::Status::NeedsHuman => ActivityOutcome::NeedsHuman,
                        planner::Status::Failed => ActivityOutcome::Failed,
                    };
                    planned = Some(Ok(result));
                    outcome
                }
                Err(error) => {
                    planned = Some(Err(error));
                    ActivityOutcome::Failed
                }
            };
        }
        // 11.5, VAL-11: the reviewer's result is held to the ids of the
        // issue, and the host computes the gate from it.
        if reviewer {
            return match reviewer::check_result(value, &criteria) {
                Ok(result) => {
                    let gate = Gate::of(&result, &criteria, &prepared.standards);
                    let outcome = if gate.passed() {
                        ActivityOutcome::Succeeded
                    } else {
                        ActivityOutcome::GateFailed
                    };
                    reviewed = Some(Ok((result, gate)));
                    outcome
                }
                Err(error) => {
                    reviewed = Some(Err(error));
                    ActivityOutcome::Failed
                }
            };
        }
        match check_result(value, &criteria) {
            Ok(result) => {
                let outcome = match result.status {
                    Status::Success => ActivityOutcome::Succeeded,
                    Status::NeedsHuman => ActivityOutcome::NeedsHuman,
                    Status::Failed => ActivityOutcome::Failed,
                };
                checked = Some(Ok(result));
                outcome
            }
            Err(error) => {
                checked = Some(Err(error));
                ActivityOutcome::Failed
            }
        }
    };
    let (sender, mut receiver) = unbounded_channel();
    let supervised = async {
        let supervised = supervision.run(handle, &sender, judge).await;
        drop(sender);
        supervised
    };
    let journal = async {
        let mut error = None;
        while let Some(event) = receiver.recv().await {
            if error.is_none()
                && let Err(failed) = journal(context, id, &event)
            {
                error = Some(failed);
            }
        }
        error
    };
    let (supervised, journalled) = tokio::join!(supervised, journal);
    let supervised =
        supervised.map_err(|error| format!("the session failed on the host: {error}"))?;
    if let Some(error) = journalled {
        return Err(error);
    }
    let output = match &supervised.session.outcome {
        factory_agent::driver::Outcome::Completed(output) => Some(output.clone()),
        _ => None,
    };
    // A plan is no gate: what a session that gave none is told is said in
    // the report of the stop (ORCH-11).
    if let Some(planned) = planned {
        let (plan, feedback) = match (supervised.feedback, planned) {
            (feedback, Ok(result)) => (Some(result), feedback),
            (Some(feedback), Err(_)) => (None, Some(feedback)),
            (None, Err(error)) => (
                None,
                Some(Feedback::AgentFailure {
                    summary: error.to_string(),
                }),
            ),
        };
        return Ok(Ran {
            outcome: supervised.outcome,
            feedback,
            result: None,
            review: None,
            plan,
            output,
            usage: supervised.usage,
            chain_digest: Some(supervised.session.chain_digest),
            setup_failed: None,
            denied: 0,
        });
    }
    // A verdict that failed the gate is the feedback of its return (10.4).
    if let Some(reviewed) = reviewed {
        let (review, feedback) = match (supervised.feedback, reviewed) {
            (Some(feedback), reviewed) => (reviewed.ok(), Some(feedback)),
            (None, Err(error)) => (
                None,
                Some(Feedback::AgentFailure {
                    summary: error.to_string(),
                }),
            ),
            (None, Ok((result, gate))) => {
                let feedback = (!gate.passed()).then(|| gate.feedback(&result));
                (Some((result, gate)), feedback)
            }
        };
        return Ok(Ran {
            outcome: supervised.outcome,
            feedback,
            result: None,
            review,
            plan: None,
            output,
            usage: supervised.usage,
            chain_digest: Some(supervised.session.chain_digest),
            setup_failed: None,
            denied: 0,
        });
    }
    // The feedback of a result with the status `failed` is made at its
    // return, from the result (ORCH-10).
    let (result, feedback) = match (supervised.feedback, checked) {
        (Some(feedback), checked) => (checked.and_then(Result::ok), Some(feedback)),
        (None, Some(Err(error))) => (
            None,
            Some(Feedback::AgentFailure {
                summary: error.to_string(),
            }),
        ),
        (None, checked) => (checked.and_then(Result::ok), None),
    };
    Ok(Ran {
        outcome: supervised.outcome,
        feedback,
        result,
        review: None,
        plan: None,
        output,
        usage: supervised.usage,
        chain_digest: Some(supervised.session.chain_digest),
        setup_failed: None,
        denied: 0,
    })
}

/// Journals an event of the session as it comes (ORCH-3, ORCH-6). The end of
/// the activity is committed with the run row, after the sweep.
fn journal(context: &Context<'_>, id: ActivityId, event: &Event) -> Result<(), String> {
    let at = context.clock.now();
    let (kind, detail, spend) = match event {
        Event::UsageBatch { batch, .. } => usage_batch(id, at, batch),
        Event::LimitReached { limit, .. } => (
            "limit_reached",
            json!({ "seq": id.seq, "limit": format!("{limit:?}") }),
            Vec::new(),
        ),
        Event::LoopDetected { .. } => ("loop_detected", json!({ "seq": id.seq }), Vec::new()),
        Event::Stalled { .. } => ("stalled", json!({ "seq": id.seq }), Vec::new()),
        _ => return Ok(()),
    };
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at,
                kind: kind.to_owned(),
                detail: detail.to_string(),
            })
            .with_spend(spend),
        )
        .map_err(|error| error.to_string())
}

/// The event of a batch, with what it carries of the plan's window (BUD-9),
/// and its `spend` rows (ORCH-6).
fn usage_batch(
    id: ActivityId,
    at: engine::Timestamp,
    batch: &UsageBatch,
) -> (&'static str, Value, Vec<SpendRecord>) {
    let spend = batch
        .records
        .iter()
        .map(|record| SpendRecord {
            activity: id,
            at,
            model: record.model.clone(),
            kind: record.kind,
            usage: record.usage,
        })
        .collect();
    let windows: Vec<Value> = batch
        .rate_limits
        .iter()
        .map(|limit| {
            json!({
                "status": limit.status,
                "window": limit.window,
                "resets_at": limit.resets_at,
                "credits": limit.credits,
                "credits_in_use": limit.credits_in_use,
                "windows": limit.windows.iter().map(|window| json!({
                    "name": window.name,
                    "utilisation_millionths": window.utilisation_millionths,
                    "resets_at": window.resets_at,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let calls = batch
        .records
        .iter()
        .filter(|record| record.kind == SpendKind::Call)
        .count();
    (
        "usage_batch",
        json!({ "seq": id.seq, "records": batch.records.len(), "calls": calls, "rate_limits": windows }),
        spend,
    )
}

/// The end of an activity that failed on the host after its instance was
/// destroyed: the row is abandoned, and the run stops in its stage (ORCH-8).
pub(super) fn abandon(
    context: &Context<'_>,
    row: &mut RunRow,
    state: State,
    id: ActivityId,
) -> Result<(), String> {
    let (state, _) = engine::step(state, Event::ActivityAbandoned { activity: id });
    if let Some(run) = state.runs.get(&row.id) {
        row.stage = run.stage;
        row.status = run.status;
        row.engine = factory_store::EngineRun::of(run);
    }
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: id.run,
                at: context.clock.now(),
                kind: "activity_abandoned".to_owned(),
                detail: json!({ "seq": id.seq }).to_string(),
            })
            .with_activity(ActivityWrite::Abandon {
                id,
                at: context.clock.now(),
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())
}

/// Writes what the host keeps of the session, steps the engine on the end
/// of the activity, writes the report of a return or a stop into the status
/// comment, and commits the end with the run row (ORCH-3, ORCH-10,
/// ORCH-11).
async fn end(
    context: &Context<'_>,
    mut row: RunRow,
    state: State,
    id: ActivityId,
    dirs: &RunDir,
    ran: Ran,
    report: SessionReport,
) -> Result<Outcome, String> {
    let write = |path: &Path, text: &str| {
        std::fs::write(path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))
    };
    if let Some(output) = &ran.output {
        let stage = dirs.stages().join(named(id.seq, ".json"));
        write(&stage, &format!("{output:#}\n"))?;
    }
    // 9.1: the host writes `progress.md` from the notes of each result.
    if let Some(result) = &ran.result {
        write(&dirs.progress(), &result.notes)?;
    }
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
        .ok_or("the engine lost the run of the session")?;
    let kept = super::status::Kept::of(&row);
    // ORCH-10, step 1: the feedback, before the transaction that names it.
    let mut feedback_file = None;
    // A return with no feedback of the supervisor's or of the checks is that
    // of a result with the status `failed` (8.6).
    let feedback = ran.feedback.clone().or_else(|| {
        ran.result.as_ref().map(|result| Feedback::AgentFailure {
            summary: format!(
                "it returned the status `failed`, with the summary: {}",
                result.summary
            ),
        })
    });
    if run.rest == Some(Rest::Returned)
        && let Some(feedback) = &feedback
    {
        let name = named(id.seq, ".md");
        let path = dirs.feedback().join(&name);
        write(&path, &feedback.render())?;
        // Between step 1 and step 3 of ORCH-10 (19.4).
        failpoint::hit("return-feedback");
        row.feedback = Some(name);
        feedback_file = Some(path);
    }
    row.stage = run.stage;
    row.status = run.status;
    row.engine = factory_store::EngineRun::of(&run);
    row.attempt = run.attempt;
    row.rounds = run.rounds;
    let outcome_name = outcome_name(&ran.outcome);
    let mut detail = json!({
        "seq": id.seq,
        "session_id": report.uuid,
        "outcome": outcome_name,
        "chain_digest": ran.chain_digest,
        "denied": ran.denied,
        "stage": run.stage.name(),
    });
    if let Some(name) = &row.feedback
        && feedback_file.is_some()
    {
        detail["feedback"] = json!(name);
    }
    if let Some((command, how, log)) = &ran.setup_failed {
        // WS-4: a setup failure fails the activity with `infrastructure`.
        detail["setup"] = json!({
            "command": command,
            "failed": how,
            "log": log,
            "category": "infrastructure",
        });
    }
    // The next stage, which `go_on` starts: a run at rest stays in
    // `implement`.
    let next = run.rest.is_none().then_some(run.stage);
    let outcome = match (run.rest, next) {
        (Some(Rest::Returned), _) => {
            let cause = engine::session_return(&ran.outcome)
                .ok_or("the engine returned the run for no cause")?;
            Ok(Outcome::Returned {
                run: row.id,
                cause,
                feedback: feedback_file.ok_or("a return without its feedback")?,
                session: Some(report),
                wait: None,
            })
        }
        (Some(Rest::Stopped(Stop::NeedsHuman)), _) => Ok(Outcome::Halted {
            run: row.id,
            stage: run.stage,
            halt: Halt::NeedsHuman {
                questions: ran
                    .result
                    .map(|result| result.questions)
                    .unwrap_or_default(),
                session: report,
            },
        }),
        (Some(Rest::Stopped(Stop::Interrupted)), _) => Ok(Outcome::Interrupted {
            run: Some(row.id),
            stage: Some(run.stage),
            seq: Some(id.seq),
        }),
        (Some(Rest::Stopped(Stop::SetupFailed)), _) => {
            let (command, how, log) = ran
                .setup_failed
                .ok_or("a setup that failed without its command")?;
            Ok(Outcome::Halted {
                run: row.id,
                stage: run.stage,
                halt: Halt::SetupFailed { command, how, log },
            })
        }
        (_, Some(stage)) => Ok(Outcome::Implemented {
            run: row.id,
            stage,
            summary: ran.result.map(|result| result.summary).unwrap_or_default(),
            session: report,
        }),
        (rest, None) => Err(format!(
            "the engine left the run at the stage `{}`, at rest as {rest:?}",
            run.stage.name()
        )),
    }?;
    // ORCH-10, step 2, and ORCH-11: the report, before the transaction.
    let outcome = if matches!(run.rest, Some(Rest::Returned | Rest::Stopped(_))) {
        let reported =
            super::status::reported(context, &mut row, kept, state, effects, outcome).await?;
        if let Some(written) = reported.written {
            detail["status_comment"] = written;
        }
        reported.outcome
    } else {
        outcome
    };
    context
        .store
        .commit(
            Transition::event(NewEvent {
                run: row.id,
                at: context.clock.now(),
                kind: "activity_ended".to_owned(),
                detail: detail.to_string(),
            })
            .with_activity(ActivityWrite::End {
                id,
                end: ActivityEnd {
                    at: context.clock.now(),
                    outcome: ran.outcome.clone(),
                    usage: ran.usage,
                    chain_digest: ran.chain_digest.clone(),
                },
            })
            .with_run(RunWrite::Update(row.clone())),
        )
        .map_err(|error| error.to_string())?;
    Ok(outcome)
}

/// The name of an outcome, as the journal records it.
pub(super) fn outcome_name(outcome: &ActivityOutcome) -> &'static str {
    match outcome {
        ActivityOutcome::Succeeded => "succeeded",
        ActivityOutcome::Captured(_) => "captured",
        ActivityOutcome::Unchanged => "unchanged",
        ActivityOutcome::Flagged => "flagged",
        ActivityOutcome::GateFailed => "gate_failed",
        ActivityOutcome::Hit => "hit",
        ActivityOutcome::WorkflowChange => "workflow_change",
        ActivityOutcome::NeedsHuman => "needs_human",
        ActivityOutcome::Failed => "failed",
        ActivityOutcome::Stalled => "stalled",
        ActivityOutcome::Looped => "looped",
        ActivityOutcome::LimitReached => "limit_reached",
        ActivityOutcome::SetupFailed => "setup_failed",
        ActivityOutcome::Interrupted => "interrupted",
    }
}
