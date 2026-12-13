//! `sf contract` (CLI-8): the cases of the contract test of 19.4, which are
//! data of `factory-agent`, run against the agent CLI that the operator
//! configuration names, each session in a sandbox instance of its own at the
//! configured level and behind a proxy of its own (SEC-10).
//!
//! The host first reads the subscription token and finds the CLI (13.5,
//! 16.4), and asks the CLI for its version, which it reports whether the
//! tested range holds it or not (AG-5). For each case it then creates a
//! directory below the data directory, `contract/<id>/`, with a new home, the
//! configuration directory of AG-4, the host's files of AG-1 and AG-8 and the
//! working directory, where it plants what the case names; where the case
//! names files that its session writes later, it shows them read-only at
//! [`LATER`], and where the case is trusted, it records the working directory
//! as trusted in the CLI's state file in the home. It prepares the
//! session as it prepares a stage's: the invocation of AG-1 with the tools of
//! the case's role (AG-22) and the environment of AG-11 with the token. Once
//! the session has ended it lists the instance's temporary directory and what
//! changed in the configuration directory, destroys
//! the instance, closes the proxy (AG-19), reads the stream back from the
//! session's record and removes the directory. The lines of each stream go to
//! the standard output, one session after another, as the agent form of
//! `sf sandbox exec` writes its stream (CLI-6).
//!
//! It is no run: it reads no issue, takes no store lock, journals nothing and
//! writes nothing to GitHub. Nothing here opens the store or a client of
//! GitHub. The host records no pass.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_agent::claude::{self, ClaudeDriver, HostFiles};
use factory_agent::contract::{CASES, Case, LATER, Observed, TMPDIR};
use factory_agent::driver::{AgentDriver as _, Logs, SessionSpec};
use factory_agent::session::{self, SessionId};
use factory_core::config::OperatorConfig;
use factory_core::ecosystem::{HostTriple, Rust};
use factory_core::engine::RunId;
use factory_core::policy::Model;
use factory_net::proxy::{self, Connect, Denial, Proxy};
use factory_sandbox::{Access, Mount, Sandbox, SandboxPolicy};
use serde_json::Value;
use tokio::io::{AsyncWrite, AsyncWriteExt as _};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::logging;
use crate::sandbox_exec::{
    self, AGENT, AgentHost, Error, Given, Host, Interrupts, Layout, Records, WORK,
};

/// The directory below the data directory that holds one directory for each
/// session of a case (CLI-8).
pub const DIRECTORY: &str = "contract";

/// The exit code of `sf contract` where it runs no case: the configuration,
/// the token, the CLI or the level is wanting.
pub const FAILED: u8 = sandbox_exec::FAILED;

/// The record of a session's stream, in the directory of its case, on the
/// host (AG-6).
const EVENTS: &str = "events.jsonl";

/// The log of a session's stderr (AG-13).
const STDERR: &str = "stderr.log";

/// The working directory of a case, in the directory of its case on the
/// host; the sandbox shows it at [`WORK`].
const WORK_DIR: &str = "work";

/// The files that a case's session copies into its working directory while
/// it runs, in the directory of its case on the host; the sandbox shows them
/// read-only at [`LATER`].
const LATER_DIR: &str = "later";

/// The CLI's state file in the home, where it records which directories
/// are trusted.
const STATE_FILE: &str = ".claude.json";

/// What `sf contract` reports (CLI-8).
#[derive(Debug, Clone)]
pub struct Report {
    /// The version that the CLI printed.
    pub version: String,
    /// Whether the tested range of this build holds it (AG-5).
    pub tested: bool,
    /// Each case, in the order in which they ran.
    pub cases: Vec<CaseReport>,
}

/// What one case showed.
#[derive(Debug, Clone)]
pub struct CaseReport {
    /// The case's name.
    pub name: &'static str,
    /// What it shows.
    pub summary: &'static str,
    /// What its session showed, or why it did not run.
    pub ran: Result<Ran, String>,
}

/// What the session of a case showed.
#[derive(Debug, Clone)]
pub struct Ran {
    /// The session's id.
    pub session_id: String,
    /// What it showed in place of what the case asserts; empty where it
    /// passed.
    pub failures: Vec<String>,
    /// The structured result of its last `result` line.
    pub structured_output: Option<Value>,
    /// The `total_cost_usd` of that line.
    pub cost_usd: Option<f64>,
    /// The `capabilities` of its first `system/init` (AG-5).
    pub capabilities: Option<Vec<String>>,
    /// Its wall-clock time.
    pub wall: Duration,
    /// The proxy's denied-request log.
    pub denials: Vec<Denial>,
}

impl CaseReport {
    /// Whether the case ran and passed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.ran.as_ref().is_ok_and(|ran| ran.failures.is_empty())
    }
}

impl Report {
    /// Whether every case passed.
    #[must_use]
    pub fn passed(&self) -> bool {
        !self.cases.is_empty() && self.cases.iter().all(CaseReport::passed)
    }

    /// What `sf contract` exits with: 0 only where every case passed.
    pub fn exit_code(&self) -> ExitCode {
        if self.passed() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    /// The report as text. A worker's text is written escaped, as data
    /// (INV-9).
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = format!(
            "sf contract: the agent CLI is version {}, {} the tested range of this build\n",
            self.version,
            if self.tested { "in" } else { "outside" }
        );
        for case in &self.cases {
            let verdict = match &case.ran {
                Ok(ran) if ran.failures.is_empty() => "passed",
                Ok(_) => "failed",
                Err(_) => "did not run",
            };
            let _ = writeln!(text, "  case {}: {verdict}", case.name);
            let _ = writeln!(text, "    {}", case.summary);
            match &case.ran {
                Err(why) => {
                    let _ = writeln!(text, "    {why}");
                }
                Ok(ran) => {
                    let _ = writeln!(text, "    session {}", ran.session_id);
                    for failure in &ran.failures {
                        let _ = writeln!(text, "    - {failure}");
                    }
                    if let Some(output) = &ran.structured_output {
                        let _ = writeln!(text, "    structured result: {output}");
                    }
                    if let Some(capabilities) = &ran.capabilities {
                        let _ = writeln!(text, "    capabilities: {capabilities:?}");
                    }
                    let _ = writeln!(
                        text,
                        "    wall-clock time: {:.3} s; cost reported: {}; denied requests: {}",
                        ran.wall.as_secs_f64(),
                        ran.cost_usd
                            .map_or_else(|| "none".to_owned(), |usd| format!("${usd:.4}")),
                        ran.denials.len()
                    );
                    for denial in &ran.denials {
                        let _ = write!(text, "    - denied: {}", denial.reason);
                        if let Some(sent) = &denial.sent {
                            let _ = write!(text, ", {:?} {:?}", sent.method, sent.target);
                        }
                        text.push('\n');
                    }
                }
            }
        }
        let passed = self.cases.iter().filter(|case| case.passed()).count();
        let _ = writeln!(
            text,
            "sf contract: {passed} of {} cases passed",
            self.cases.len()
        );
        text
    }

    /// The report as one JSON object (17).
    #[must_use]
    pub fn json(&self) -> String {
        let cases: Vec<Value> = self
            .cases
            .iter()
            .map(|case| {
                let mut json = serde_json::json!({
                    "name": case.name,
                    "summary": case.summary,
                    "passed": case.passed(),
                });
                match &case.ran {
                    Err(why) => json["not_run"] = why.clone().into(),
                    Ok(ran) => {
                        json["session_id"] = ran.session_id.clone().into();
                        json["failures"] = ran.failures.clone().into();
                        json["structured_output"] =
                            ran.structured_output.clone().unwrap_or(Value::Null);
                        json["capabilities"] = ran.capabilities.clone().into();
                        json["cost_usd"] = ran.cost_usd.into();
                        json["wall_clock_secs"] = ran.wall.as_secs_f64().into();
                        json["denied_requests"] = ran
                            .denials
                            .iter()
                            .map(|denial| {
                                serde_json::json!({
                                    "reason": denial.reason.as_str(),
                                    "method": denial.sent.as_ref().map(|sent| &sent.method),
                                    "target": denial.sent.as_ref().map(|sent| &sent.target),
                                })
                            })
                            .collect::<Vec<_>>()
                            .into();
                    }
                }
                json
            })
            .collect();
        serde_json::json!({
            "version": self.version,
            "tested": self.tested,
            "passed": self.passed(),
            "cases": cases,
        })
        .to_string()
    }
}

/// Runs `cases` with `model` and its effort, as CLI-8 says, writes the lines
/// of each session's stream to `stdout`, and interrupts the session that
/// runs where `stop` ends first; the cases after it do not run.
///
/// # Errors
///
/// Where the token or the CLI is missing, the CLI does not say its version,
/// the CLI knows no such effort (AG-1), or the level cannot be provided.
/// Nothing is created then. A case whose directory, instance or session
/// fails is reported as not run.
pub async fn run<C: Connect + Clone>(
    config: &OperatorConfig,
    model: &Model,
    cases: &[Case],
    host: Host<'_, C>,
    stdout: &mut (impl AsyncWrite + Unpin + Send),
    stop: impl Future<Output = ()> + Send,
) -> Result<Report, Error> {
    // The token is read before anything else (SEC-13).
    let agent = sandbox_exec::agent_host(config)?;
    let version = sandbox_exec::agent_version(&agent).await?;
    claude::effort(&model.effort).map_err(|error| Error::Agent(error.to_string()))?;
    let level = sandbox_exec::level(config);
    if !host.sandbox.capabilities().provides(level) {
        return Err(Error::Level(format!(
            "the sandbox level `{}` of the operator configuration cannot be provided on this host (SEC-7)",
            level.as_str()
        )));
    }
    let stopped = CancellationToken::new();
    let all = async {
        let mut reports = Vec::with_capacity(cases.len());
        for case in cases {
            let ran = if stopped.is_cancelled() {
                Err("`sf contract` was stopped before the case".to_owned())
            } else {
                one(config, model, case, &agent, &host, stdout, &stopped)
                    .await
                    .map_err(|error| error.to_string())
            };
            reports.push(CaseReport {
                name: case.name,
                summary: case.summary,
                ran,
            });
        }
        reports
    };
    let mut all = std::pin::pin!(all);
    let cases = tokio::select! {
        reports = &mut all => reports,
        () = stop => {
            stopped.cancel();
            all.await
        }
    };
    Ok(Report {
        tested: version.is_in(host.tested),
        version: version.to_string(),
        cases,
    })
}

/// Runs the session of `case` in an instance and with a proxy of its own,
/// and removes its directory.
async fn one<C: Connect + Clone>(
    config: &OperatorConfig,
    model: &Model,
    case: &Case,
    agent: &AgentHost,
    host: &Host<'_, C>,
    stdout: &mut (impl AsyncWrite + Unpin + Send),
    stopped: &CancellationToken,
) -> Result<Ran, Error> {
    let layout = Layout::create_in(&config.data_dir.as_path().join(DIRECTORY), None)?;
    let ran = in_its_directory(config, model, case, agent, host, &layout, stdout, stopped).await;
    let removed = layout.remove();
    let ran = ran?;
    removed?;
    Ok(ran)
}

fn host_error(what: String) -> impl FnOnce(std::io::Error) -> Error {
    move |source| Error::Host { what, source }
}

/// Writes `files`, each a path relative to `dir` and its content, into
/// `dir`, a new directory.
fn write_files(dir: &Path, files: &[(&str, &str)]) -> Result<(), Error> {
    std::fs::create_dir(dir).map_err(host_error(format!(
        "create the directory {}",
        dir.display()
    )))?;
    for (path, content) in files {
        let file = dir.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(host_error(format!("create {}", parent.display())))?;
        }
        std::fs::write(&file, content).map_err(host_error(format!("plant {}", file.display())))?;
    }
    Ok(())
}

/// The record of the CLI's state file that the working directory is
/// trusted, as probe P-21 wrote it.
fn trust_record() -> String {
    format!(
        "{}\n",
        serde_json::json!({ "projects": { WORK: { "hasTrustDialogAccepted": true } } })
    )
}

/// The session of `case`, as a stage's session is: the environment of AG-11
/// with the token, the tools of its role and its limits.
fn spec(
    case: &Case,
    model: &Model,
    agent: &AgentHost,
    layout: &Layout,
    given: &Given,
) -> Result<SessionSpec, Error> {
    let session_id = SessionId::random().map_err(host_error("create a session id".to_owned()))?;
    let result_schema = serde_json::from_str(case.schema).map_err(|error| Error::Host {
        what: format!("read the result schema of the case {}", case.name),
        source: std::io::Error::other(error),
    })?;
    let mut env = BTreeMap::new();
    for (key, value) in sandbox_exec::environment(&Rust, given)?
        .into_iter()
        .chain(session::environment(&agent.token))
    {
        env.insert(
            key.to_string_lossy().into_owned(),
            value.to_string_lossy().into_owned(),
        );
    }
    Ok(SessionSpec {
        session_id,
        role: case.role,
        cwd: WORK.into(),
        system_prompt: case.system_prompt.to_owned(),
        prompt: case.prompt.to_owned(),
        result_schema,
        tools: claude::tools(case.role)
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect(),
        model: model.clone(),
        limits: case.limits,
        env,
        logs: Logs {
            events: layout.root.join(EVENTS),
            stderr: layout.root.join(STDERR),
        },
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "each is one part of the case, and none groups with another"
)]
async fn in_its_directory<C: Connect + Clone>(
    config: &OperatorConfig,
    model: &Model,
    case: &Case,
    agent: &AgentHost,
    host: &Host<'_, C>,
    layout: &Layout,
    stdout: &mut (impl AsyncWrite + Unpin + Send),
    stopped: &CancellationToken,
) -> Result<Ran, Error> {
    let work = layout.root.join(WORK_DIR);
    let planted: Vec<(&str, &str)> = case.plant.iter().chain(case.files).copied().collect();
    write_files(&work, &planted)?;
    // No toolchain: the case reads no toolchain file (CLI-6).
    let given = Given {
        toolchain: None,
        tools: Vec::new(),
    };
    let spec = spec(case, model, agent, layout, &given)?;
    std::fs::create_dir(&layout.agent).map_err(host_error(format!(
        "create the directory {}",
        layout.agent.display()
    )))?;
    claude::write_host_files(&layout.agent, &spec).map_err(host_error(format!(
        "write the host's files of the session in {}",
        layout.agent.display()
    )))?;
    let configuration = session::create_config_dir(&layout.home).map_err(host_error(format!(
        "create the configuration directory in {}",
        layout.home.display()
    )))?;
    if case.trusted {
        let state = layout.home.join(STATE_FILE);
        std::fs::write(&state, trust_record())
            .map_err(host_error(format!("write {}", state.display())))?;
    }
    let mut policy = sandbox_exec::role_policy(case.role, &work, layout, &given);
    policy.mounts.extend(sandbox_exec::agent_mounts(
        layout,
        &configuration,
        &agent.cli,
    ));
    if !case.later.is_empty() {
        let later = layout.root.join(LATER_DIR);
        write_files(&later, case.later)?;
        policy.mounts.push(Mount {
            host: later,
            sandbox: LATER.into(),
            access: Access::ReadOnly,
        });
    }
    let driver = ClaudeDriver::untested(
        agent.cli.path.clone(),
        config.credentials.mode,
        HostFiles::in_dir(Path::new(AGENT)),
    );
    let records = Arc::new(Records::default());
    let proxy = Proxy::new(
        sandbox_exec::allowlist(&Rust, config)?,
        host.connect.clone(),
        Arc::clone(&records) as Arc<dyn proxy::Log>,
    );
    let clock = Instant::now();
    let (capabilities, tmp_files, timed_out) = session_in_an_instance(
        proxy,
        host.sandbox,
        &policy,
        layout,
        &driver,
        &spec,
        stopped,
    )
    .await?;
    let wall = clock.elapsed();
    let config_changed = session::config_changes(&layout.home);
    let lines = recorded(&layout.root.join(EVENTS))?;
    for line in &lines {
        stdout
            .write_all(format!("{line}\n").as_bytes())
            .await
            .map_err(Error::Output)?;
    }
    stdout.flush().await.map_err(Error::Output)?;
    let values: Vec<Value> = lines
        .iter()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(Value::is_object)
        .collect();
    let (denials, _) = records.take();
    let session_id = spec.session_id.to_string();
    let tools: Vec<&str> = spec.tools.iter().map(String::as_str).collect();
    let observed = Observed {
        session_id: &session_id,
        model: &model.id,
        tools: &tools,
        lines: &values,
        denials: denials.len(),
        tmp_files: &tmp_files,
        config_changed: &config_changed,
    };
    let mut failures = case.check(&observed);
    if timed_out {
        failures.push(format!(
            "the host interrupted the session at its wall clock of {} s",
            case.limits.wall_clock.as_secs()
        ));
    }
    let last_result = values
        .iter()
        .rev()
        .find(|line| line.get("type").and_then(Value::as_str) == Some("result"));
    Ok(Ran {
        failures,
        structured_output: case.structured_output(&observed).cloned(),
        cost_usd: last_result
            .and_then(|result| result.get("total_cost_usd"))
            .and_then(Value::as_f64),
        capabilities,
        wall,
        denials,
        session_id,
    })
}

/// Stands the proxy at the layout's socket, creates the instance, runs the
/// session in it to its end, lists its temporary directory and destroys it,
/// and closes the proxy (AG-19). It gives the `capabilities` of the
/// session's `system/init`, the files of the temporary directory, as the
/// worker sees them, and whether the host interrupted the session at its
/// wall clock.
async fn session_in_an_instance<C: Connect>(
    proxy: Proxy<C>,
    sandbox: &dyn Sandbox,
    policy: &SandboxPolicy,
    layout: &Layout,
    driver: &ClaudeDriver,
    spec: &SessionSpec,
    stopped: &CancellationToken,
) -> Result<(Option<Vec<String>>, BTreeSet<PathBuf>, bool), Error> {
    let bound = proxy.bind(&layout.proxy)?;
    let live = CancellationToken::new();
    // The command has no run; the id of the run is none of the store's.
    let instance = logging::traced(
        sandbox.create(RunId(0), policy).await?,
        logging::outside_a_run(),
    );
    let session = async {
        let outcome = async {
            let mut session = driver
                .start(spec, instance.as_ref())
                .await
                .map_err(agent_error)?;
            let deadline = tokio::time::sleep(spec.limits.wall_clock);
            let mut deadline = std::pin::pin!(deadline);
            let mut timed_out = false;
            loop {
                tokio::select! {
                    event = session.next_event() => if event.is_none() { break },
                    () = &mut deadline => { timed_out = true; session.interrupt(); break }
                    () = stopped.cancelled() => { session.interrupt(); break }
                }
            }
            let ended = session.wait(|_| {}).await.map_err(agent_error)?;
            Ok::<_, Error>((ended.capabilities, files_below(&layout.tmp), timed_out))
        }
        .await;
        let destroyed = instance.destroy().await;
        live.cancel();
        outcome.and_then(|outcome| destroyed.map(|()| outcome).map_err(Error::from))
    };
    let ((), outcome) = tokio::join!(bound.serve(live.clone()), session);
    outcome
}

fn agent_error(error: factory_agent::driver::Error) -> Error {
    match error {
        error @ factory_agent::driver::Error::Effort { .. } => Error::Agent(error.to_string()),
        factory_agent::driver::Error::Process(error) => Error::Process(error),
        factory_agent::driver::Error::Sandbox(error) => Error::Sandbox(error),
        factory_agent::driver::Error::Log { file, source } => Error::Host {
            what: format!("write {}", file.display()),
            source,
        },
    }
}

/// The entries below `tmp` on the host that are no directory, as the worker
/// sees them below [`TMPDIR`]: regular files and symbolic links, which the
/// output of a subagent's task is (P-36). An entry that cannot be read is
/// left out.
#[must_use]
pub fn files_below(tmp: &Path) -> BTreeSet<PathBuf> {
    fn walk(dir: &Path, tmp: &Path, files: &mut BTreeSet<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => walk(&path, tmp, files),
                Ok(metadata) if metadata.is_file() || metadata.is_symlink() => {
                    if let Ok(relative) = path.strip_prefix(tmp) {
                        files.insert(Path::new(TMPDIR).join(relative));
                    }
                }
                _ => {}
            }
        }
    }
    let mut files = BTreeSet::new();
    walk(tmp, tmp, &mut files);
    files
}

/// The lines of the stream that the record of a session holds, in order: the
/// `line` of each entry that kept one (AG-6).
fn recorded(file: &Path) -> Result<Vec<String>, Error> {
    let text =
        std::fs::read_to_string(file).map_err(host_error(format!("read {}", file.display())))?;
    Ok(text
        .lines()
        .filter_map(|entry| serde_json::from_str::<Value>(entry).ok())
        .filter_map(|entry| entry.get("line").and_then(Value::as_str).map(str::to_owned))
        .collect())
}

/// `sf contract`: runs the cases of this build with `model` at `effort` and
/// the operator configuration of this user, writes the streams to stdout and
/// the report or what failed to stderr, as JSON where `json` holds, and exits
/// with 0 only where every case passed, or with [`FAILED`] where it ran none.
pub fn main(model: &str, effort: &str, json: bool) -> ExitCode {
    let model = Model {
        id: model.to_owned(),
        effort: effort.to_owned(),
    };
    let failed = |error: &Error| {
        if json {
            eprintln!("{}", serde_json::json!({ "error": error.to_string() }));
        } else {
            eprintln!("sf contract: {error}");
        }
        ExitCode::from(FAILED)
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(source) => {
            return failed(&Error::Host {
                what: "start the runtime".to_owned(),
                source,
            });
        }
    };
    let outcome = runtime.block_on(async {
        let interrupts = Interrupts::install();
        let config = sandbox_exec::operator_config()?;
        let sandbox = sandbox_exec::backend(sandbox_exec::level(&config))?;
        let triple = HostTriple::THIS
            .ok_or_else(|| Error::Level("this build has no host triple of 4.4".to_owned()))?;
        let host = Host {
            sandbox: sandbox.as_ref(),
            connect: proxy::resolve,
            ecosystem: &Rust,
            triple,
            tested: claude::TESTED_RANGE,
        };
        run(
            &config,
            &model,
            CASES,
            host,
            &mut tokio::io::stdout(),
            interrupts.received(),
        )
        .await
    });
    match outcome {
        Ok(report) => {
            if json {
                eprintln!("{}", report.json());
            } else {
                eprint!("{}", report.text());
            }
            report.exit_code()
        }
        Err(error) => failed(&error),
    }
}
