//! `sf doctor` (CLI-1): reports on the installation with the checks of the
//! M0, M1a, M1b and M2 rows of CLI-1.
//!
//! - The operator configuration parses as version 1 (CFG-2, 16.4), and where
//!   it does not, the check names the key and what is wrong with it (CFG-6).
//! - Each credential file that the configuration names exists with mode 0600
//!   (13.5), and the value of the subscription token is as long as the
//!   literal-token scan asks (SEC-13). The value is never reported.
//! - The `git` that the `PATH` finds is of a version that 4.4 accepts.
//! - The `bwrap` that the `PATH` finds is of a version that 4.4 accepts, and
//!   unprivileged user namespaces are enabled (4.4).
//! - A sandbox instance at the configured level starts and runs a command
//!   (13.3), as `sf sandbox exec` creates one (CLI-6).
//! - The agent CLI that the configuration names is present, and its version
//!   is in the tested range (10.3, AG-5).
//! - The agent CLI knows each flag of the driver's invocation, tried one at a
//!   time against the stub model endpoint of AG-1, so that no session reaches
//!   the model and nothing is spent. No help text is read.
//! - The App of `[github]` authenticates, and its permissions, and those of
//!   its installation on each repository of the allowlist, are those of the
//!   table of 5.7 and no other (GH-11, GH-11b). Without `[github]` the check
//!   says that a command which needs GitHub refuses (16.4), and passes: the
//!   server holds no key before M1b (GH-11b).
//! - For each repository of the allowlist, the policy at the head of its
//!   default branch, read as the claim reads it (INV-10, 8.2), held to the
//!   host: the toolchain that the commit names (WS-7), each check tool of
//!   `[tools]` (WS-7a), and a row of the price table for the model of each
//!   stage that this build runs a session of (BUD-3). A policy that is
//!   missing or invalid fails its check, and no other check of the
//!   repository is made. Without `[github]` the checks say that the policy
//!   is not read, and pass, as the App check does.
//! - For each repository whose policy is valid, its enforcement mode (4.1),
//!   with the required checks of VAL-8, and for an enforced mode the state
//!   of the bypass list of each contributing ruleset (DEP-4). Either mode
//!   passes, and a read that fails does not.
//! - For each repository of the allowlist, whatever its policy, the
//!   capability probe (4.3): the labels of 5.2 that it lacks, which fail
//!   the check (GH-3a), and each feature of 4.3, found or not, which fails
//!   none, since each has a fallback. The probe is made as a claim makes
//!   it, and `sf doctor` keeps it nowhere: it opens no store.
//!
//! A check that needs the configuration is not made where the configuration
//! is invalid, and says so. Each program is asked for its version on the
//! host, with this process's `PATH` and no other variable, and is stopped
//! where it does not answer within [`VERSION_TIMEOUT`].

use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use factory_agent::claude::{self, Flag, HostFiles, Version as AgentVersion};
use factory_agent::session::{self, Token};
use factory_core::check_tool::CheckTool;
use factory_core::config::{OperatorConfig, Repository as RepositoryConfig};
use factory_core::ecosystem::{HostTriple, Rust, ToolchainFileError};
use factory_core::engine::Sha;
use factory_core::literal_scan::{MIN_VALUE_BYTES, Scan};
use factory_core::policy::{Policy, SessionStage};
use factory_github::app::{App, Repository};
use factory_github::commit::Governing;
use factory_github::gateway::{self, Backoff, Gateway};
use factory_github::key::AppKey;
use factory_github::permissions;
use factory_github::timer::{SystemTimer, Timer};
use factory_net::proxy::{self, Connect};
use factory_net::stub::Stub;
use factory_proc::{Command, Line, StopTimes};
use tokio_util::sync::CancellationToken;

use crate::host::{self as installed, Directories, Missing};
use crate::sandbox_exec::{self, Form, Host, Interrupts, Request};

/// The oldest `git` that 4.4 accepts.
pub const MIN_GIT: Version = (2, 47, 3);

/// The oldest `bubblewrap` that 4.4 accepts.
pub const MIN_BWRAP: Version = (0, 9, 0);

/// How long a program has to print its version *(tunable)*.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the command of the sandbox check has, from the start of the
/// instance *(tunable)*.
pub const SANDBOX_TIMEOUT: Duration = Duration::from_secs(30);

/// The directory below the data directory that holds the working directory
/// of the sandbox check's instance (16.4).
pub const DIRECTORY: &str = "doctor";

/// The command line that the sandbox check runs in the instance.
const PROBE: &str = "echo ok";

/// What [`PROBE`] prints.
const PROBE_OUTPUT: &str = "ok\n";

/// A version as major, minor and patch.
pub type Version = (u32, u32, u32);

/// One check and how it came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What was checked.
    pub name: String,
    /// Whether it passed.
    pub ok: bool,
    /// What was found, or what is wrong.
    pub text: String,
}

impl Check {
    /// A check that passed.
    pub fn pass(name: impl Into<String>, text: String) -> Self {
        Self {
            name: name.into(),
            ok: true,
            text,
        }
    }

    /// A check that failed.
    pub fn fail(name: impl Into<String>, text: String) -> Self {
        Self {
            name: name.into(),
            ok: false,
            text,
        }
    }

    fn outcome(name: impl Into<String>, outcome: Result<String, String>) -> Self {
        match outcome {
            Ok(text) => Self::pass(name, text),
            Err(text) => Self::fail(name, text),
        }
    }
}

/// What `sf doctor` reports: every check, in the order made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The checks.
    pub checks: Vec<Check>,
}

impl Report {
    /// Whether every check passed.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|check| check.ok)
    }

    /// The report as text, one check to a line.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for check in &self.checks {
            let mark = if check.ok { "ok  " } else { "FAIL" };
            let _ = writeln!(text, "{mark}  {}: {}", check.name, check.text);
        }
        text
    }

    /// The report as one JSON object (17).
    #[must_use]
    pub fn json(&self) -> String {
        let checks: Vec<serde_json::Value> = self
            .checks
            .iter()
            .map(|check| {
                serde_json::json!({ "name": check.name, "ok": check.ok, "text": check.text })
            })
            .collect();
        serde_json::json!({ "ok": self.ok(), "checks": checks }).to_string()
    }
}

/// The name of the configuration check.
const CONFIG: &str = "operator configuration";

/// Reads the operator configuration at `path` (CFG-2, CFG-6): the check,
/// and the configuration where it is valid.
#[must_use]
pub fn config(path: &Path) -> (Check, Option<OperatorConfig>) {
    let parsed = std::fs::read(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))
        .and_then(|bytes| {
            OperatorConfig::parse(&bytes)
                .map_err(|error| format!("{} is invalid: {error}", path.display()))
        });
    match parsed {
        Ok(config) => (
            Check::pass(CONFIG, format!("{} parses as version 1", path.display())),
            Some(config),
        ),
        Err(text) => (Check::fail(CONFIG, text), None),
    }
}

/// The name of the credential check where it is not made.
const CREDENTIALS: &str = "credential files";

/// One check for each credential file that `config` names: it exists, is a
/// regular file and has mode 0600 (13.5).
#[must_use]
pub fn credentials(config: &OperatorConfig) -> Vec<Check> {
    let token = config
        .credentials
        .subscription_token_file
        .as_ref()
        .map(|file| ("[credentials] subscription_token_file", file.as_path()));
    let key = config.github.as_ref().map(|github| {
        (
            "[github] private_key_file",
            github.private_key_file.as_path(),
        )
    });
    token
        .into_iter()
        .chain(key)
        .map(|(key, file)| Check::outcome(format!("credential file `{key}`"), credential(file)))
        .collect()
}

fn credential(file: &Path) -> Result<String, String> {
    let metadata =
        std::fs::metadata(file).map_err(|error| format!("{}: {error}", file.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is no regular file", file.display()));
    }
    let mode = metadata.permissions().mode() & 0o7777;
    if mode == 0o600 {
        Ok(format!("{} has mode 0600", file.display()))
    } else {
        Err(format!("{} has mode {mode:04o}, not 0600", file.display()))
    }
}

/// The first three numbers of the version that follows `prefix` in `text`,
/// with 0 for a number left out.
fn version_after(text: &str, prefix: &str) -> Option<Version> {
    let rest = text.trim().strip_prefix(prefix)?;
    let word = rest.split_whitespace().next()?;
    let mut numbers = word.split('.').map(str::parse::<u32>);
    let major = numbers.next()?.ok()?;
    let minor = numbers.next().unwrap_or(Ok(0)).ok()?;
    let patch = numbers.next().and_then(Result::ok).unwrap_or(0);
    Some((major, minor, patch))
}

/// The version that `git --version` printed.
#[must_use]
pub fn git_version(text: &str) -> Option<Version> {
    version_after(text, "git version ")
}

/// The version that `bwrap --version` printed.
#[must_use]
pub fn bwrap_version(text: &str) -> Option<Version> {
    version_after(text, "bubblewrap ")
}

fn dotted((major, minor, patch): Version) -> String {
    format!("{major}.{minor}.{patch}")
}

/// Runs `program --version` on the host and gives the first line it
/// printed, where it exits with 0 within [`VERSION_TIMEOUT`].
pub(crate) async fn version_line(program: &Path) -> Result<String, String> {
    let shown = program.display();
    let mut command = Command::new(program);
    command.arg("--version");
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let mut process = command
        .spawn(tokio::io::sink())
        .await
        .map_err(|error| format!("{shown} does not start: {error}"))?;
    let read = async {
        let mut first = None;
        while let Some(line) = process.next_line().await? {
            if let (None, Line::Text(text)) = (&first, line)
                && !text.trim().is_empty()
            {
                first = Some(text);
            }
        }
        process.wait().await.map(|status| (first, status))
    };
    let outcome = tokio::time::timeout(VERSION_TIMEOUT, read).await;
    match outcome {
        Err(_) => {
            let _ = process.stop(StopTimes::AG_12, |_| false).await;
            Err(format!(
                "{shown} --version did not end within {} s",
                VERSION_TIMEOUT.as_secs()
            ))
        }
        Ok(Err(error)) => Err(format!("{shown} --version failed: {error}")),
        Ok(Ok((_, status))) if !status.success() => {
            Err(format!("{shown} --version exited with {status}"))
        }
        Ok(Ok((None, _))) => Err(format!("{shown} --version printed nothing")),
        Ok(Ok((Some(line), _))) => Ok(line.trim().to_owned()),
    }
}

/// The version check of a program that 4.4 names a minimum for.
async fn versioned(
    program: Option<&Path>,
    name: &str,
    read: fn(&str) -> Option<Version>,
    min: Version,
) -> Result<String, String> {
    let program =
        program.ok_or_else(|| format!("is not installed: no `{name}` is on the PATH (4.4)"))?;
    let line = version_line(program).await?;
    let version = read(&line).ok_or_else(|| {
        format!(
            "{} printed no version that is read: {line:?}",
            program.display()
        )
    })?;
    if version >= min {
        Ok(format!("{} is {}", program.display(), dotted(version)))
    } else {
        Err(format!(
            "{} is {}, and 4.4 asks for {} or later",
            program.display(),
            dotted(version),
            dotted(min)
        ))
    }
}

/// `git` at `program`, the one that the `PATH` finds, is [`MIN_GIT`] or
/// later (4.4).
pub async fn git(program: Option<&Path>) -> Check {
    Check::outcome("git", versioned(program, "git", git_version, MIN_GIT).await)
}

/// `bubblewrap` at `program`, the one that the `PATH` finds, is
/// [`MIN_BWRAP`] or later (4.4).
pub async fn bubblewrap(program: Option<&Path>) -> Check {
    Check::outcome(
        "bubblewrap",
        versioned(program, "bwrap", bwrap_version, MIN_BWRAP).await,
    )
}

/// Unprivileged user namespaces are enabled, as the sysctls below
/// `proc_sys`, `/proc/sys` on the host, say (4.4): `user.max_user_namespaces`
/// is above 0, and where the kernel has them, Debian's
/// `kernel.unprivileged_userns_clone` is 1 and Ubuntu's
/// `kernel.apparmor_restrict_unprivileged_userns` is 0
/// (`docs/research/14-server-facts.md`).
#[must_use]
pub fn user_namespaces(proc_sys: &Path) -> Check {
    Check::outcome(
        "unprivileged user namespaces",
        read_user_namespaces(proc_sys),
    )
}

fn read_user_namespaces(proc_sys: &Path) -> Result<String, String> {
    let read = |name: &str| -> Result<Option<u64>, String> {
        let path = proc_sys.join(name.replace('.', "/"));
        match std::fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("cannot read `{name}`: {error}")),
            Ok(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| format!("`{name}` holds no number: {:?}", text.trim())),
        }
    };
    let max = "user.max_user_namespaces";
    match read(max)? {
        None => {
            return Err(format!(
                "`{max}` cannot be found, so they cannot be read on this host"
            ));
        }
        Some(0) => return Err(format!("`{max}` is 0")),
        Some(_) => {}
    }
    let clone = "kernel.unprivileged_userns_clone";
    if let Some(value) = read(clone)?
        && value != 1
    {
        return Err(format!("`{clone}` is {value}, not 1"));
    }
    let apparmor = "kernel.apparmor_restrict_unprivileged_userns";
    if let Some(value) = read(apparmor)?
        && value != 0
    {
        return Err(format!("`{apparmor}` is {value}, not 0"));
    }
    Ok("enabled".to_owned())
}

/// The name of the token check.
const TOKEN: &str = "subscription token";

/// The value of the subscription token that `config` names is at least
/// [`MIN_VALUE_BYTES`] long, as the literal-token scan asks (SEC-13): read
/// as a command that is allowed the token reads it, by [`Token::read`]. The
/// report gives the length of the value, and never the value. None where
/// the configuration names no token file.
#[must_use]
pub fn subscription_token(config: &OperatorConfig) -> Option<Check> {
    let file = config.credentials.subscription_token_file.as_ref()?;
    Some(match Token::read(file.as_path()) {
        Ok(token) => Check::pass(
            TOKEN,
            format!(
                "the value in {} is {} bytes, at least the {MIN_VALUE_BYTES} that the \
                 literal-token scan asks (SEC-13)",
                file.as_path().display(),
                token.value().len()
            ),
        ),
        Err(error) => Check::fail(TOKEN, error.to_string()),
    })
}

/// The name of the agent CLI check.
const AGENT: &str = "agent CLI";

/// The name of the check of the agent CLI's flags.
const AGENT_FLAGS: &str = "agent CLI flags";

/// The agent CLI that `config` names, `[agent] cli`, is an executable file,
/// and the version it prints is in `range`, the tested range of AG-5,
/// [`claude::TESTED_RANGE`] but in a test (10.3).
pub async fn agent_cli(config: &OperatorConfig, range: &[&str]) -> Check {
    Check::outcome(AGENT, read_agent_cli(config, range).await)
}

/// The agent CLI that `config` names, where it is an executable file.
fn configured_cli(config: &OperatorConfig) -> Result<&Path, String> {
    let cli = config.agent.cli.as_ref().ok_or_else(|| {
        "the operator configuration names no `[agent] cli`, so no agent session starts (16.4)"
            .to_owned()
    })?;
    let path = cli.as_path();
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("{} cannot be found: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is no file", path.display()));
    }
    if metadata.permissions().mode() & 0o111 == 0 {
        return Err(format!("{} is not executable", path.display()));
    }
    Ok(path)
}

async fn read_agent_cli(config: &OperatorConfig, range: &[&str]) -> Result<String, String> {
    let path = configured_cli(config)?;
    let line = version_line(path).await?;
    let version = AgentVersion::parse(&line).ok_or_else(|| {
        format!(
            "{} printed {line:?} for its version, which holds no version",
            path.display()
        )
    })?;
    version
        .held_to(range)
        .map_err(|untested| format!("{}: {untested}", path.display()))?;
    Ok(format!(
        "{} is version {version}, in the tested range of this build (AG-5)",
        path.display()
    ))
}

/// How long the agent CLI has to end, started with one flag *(tunable)*.
/// One that is still running then has reported no unknown option, and is
/// stopped.
pub const FLAG_TIMEOUT: Duration = Duration::from_secs(15);

/// The prompt of each start of the flag check. No session of it reaches the
/// model.
const FLAG_PROMPT: &str = "ok";

/// The API key that the agent CLI is given for the stub model endpoint,
/// which takes none: it is no credential, and only the stub sees it.
const STUB_KEY: &str = "sf-doctor-stub-model-endpoint";

/// What the agent CLI prints for an option that it does not know, in a line
/// that names it: `error: unknown option '<flag>'` (P-49).
const UNKNOWN_OPTION: &str = "unknown option";

/// How the agent CLI begins the line that refuses the value of a flag, with
/// the flag after it: `Error: --json-schema is not a valid JSON Schema: …`,
/// which a result schema of draft 2020-12 drew (10.5).
const REFUSED_VALUE: &str = "Error: ";

/// The output format of the driver's invocation (AG-1), which every start
/// carries: Claude Code 2.1.326 refuses `--input-format stream-json`,
/// `--include-partial-messages` and `--forward-subagent-text` without it, in
/// a line that begins with `Error: ` and the flag, as it refuses a value
/// (#268).
const OUTPUT_FORMAT: [&str; 3] = ["--output-format", "stream-json", "--verbose"];

/// The agent CLI that `config` names knows each flag of the driver's
/// invocation, [`claude::flags`] (AG-1). The CLI is started once for each
/// flag, with `-p`, a prompt, the output format of the invocation, which
/// some flags require, and that flag with its values, on the host,
/// with the stub model endpoint of `factory-net` as its model host, a new
/// home and no credential (CLI-1). A flag is reported where the CLI's
/// output holds an unknown-option error that names it, or a line that
/// begins with `Error: ` and the flag, which refuses its value. No help text is
/// read, since it leaves out some supported flags (AG-1). A start that has
/// not ended within [`FLAG_TIMEOUT`] is stopped and reports none. The
/// host's files of the invocation, the home and the CLI's output are
/// written below `work`, which is removed afterwards.
pub async fn agent_flags(config: &OperatorConfig, work: &Path) -> Check {
    Check::outcome(AGENT_FLAGS, read_agent_flags(config, work).await)
}

async fn read_agent_flags(config: &OperatorConfig, work: &Path) -> Result<String, String> {
    let cli = configured_cli(config)
        .map_err(|why| format!("not made, since the agent CLI is not there: {why}"))?;
    let work = Work::at(work.to_owned())?;
    let files = work.0.join("files");
    let home = work.0.join("home");
    for dir in [&files, &home] {
        std::fs::create_dir(dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    }
    let host_files = HostFiles::in_dir(&files);
    session::write_host_files(&files, None)
        .and_then(|()| std::fs::write(&host_files.system_prompt, ""))
        .map_err(|error| format!("cannot write the files of the invocation: {error}"))?;
    let stub = Stub::bind()
        .await
        .map_err(|error| format!("the stub model endpoint does not bind: {error}"))?;
    let url = stub.url();
    let flags = claude::flags(&host_files);
    let stop = CancellationToken::new();
    let each = async {
        let mut refused = Vec::new();
        let mut outcome = Ok(());
        for flag in &flags {
            match try_flag(cli, flag, &url, &home, &work.0).await {
                Ok(true) => refused.push(format!("`{}`", flag.name)),
                Ok(false) => {}
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
        }
        stop.cancel();
        outcome.map(|()| refused)
    };
    let ((), refused) = tokio::join!(stub.serve(stop.clone()), each);
    drop(work);
    let refused = refused?;
    if refused.is_empty() {
        Ok(format!(
            "{} knows each of the {} flags of the driver (AG-1)",
            cli.display(),
            flags.len()
        ))
    } else {
        Err(format!(
            "{} does not know {} of the flags of the driver: {} (AG-1)",
            cli.display(),
            refused.len(),
            refused.join(", ")
        ))
    }
}

/// Starts `cli` with `flag` against the stub at `url`, and says whether its
/// output holds an unknown-option error that names the flag.
async fn try_flag(
    cli: &Path,
    flag: &Flag,
    url: &str,
    home: &Path,
    work: &Path,
) -> Result<bool, String> {
    let shown = cli.display();
    let stderr_file = work.join("stderr");
    let stderr = tokio::fs::File::create(&stderr_file)
        .await
        .map_err(|error| format!("cannot create {}: {error}", stderr_file.display()))?;
    let mut command = Command::new(cli);
    command.args(["-p", FLAG_PROMPT]).args(OUTPUT_FORMAT);
    // The output format is tried as it stands in every start.
    if !OUTPUT_FORMAT.contains(&flag.name.as_str()) {
        command.arg(&flag.name).args(&flag.values);
    }
    command
        .current_dir(work)
        .env("HOME", home)
        .env("ANTHROPIC_BASE_URL", url)
        .env("ANTHROPIC_API_KEY", STUB_KEY)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let mut process = command
        .spawn(stderr)
        .await
        .map_err(|error| format!("{shown} does not start: {error}"))?;
    let mut output = String::new();
    let read = async {
        while let Some(line) = process.next_line().await? {
            if let Line::Text(text) = line {
                output.push_str(&text);
                output.push('\n');
            }
        }
        process.wait().await
    };
    let ended = tokio::time::timeout(FLAG_TIMEOUT, read).await;
    if ended.is_err() {
        let _ = process.stop(StopTimes::AG_12, |_| false).await;
    }
    drop(process);
    let stderr = std::fs::read(&stderr_file)
        .map_err(|error| format!("cannot read {}: {error}", stderr_file.display()))?;
    output.push_str(&String::from_utf8_lossy(&stderr));
    let refused_value = format!("{REFUSED_VALUE}{}", flag.name);
    Ok(output.lines().any(|line| {
        (line.to_lowercase().contains(UNKNOWN_OPTION) && line.contains(flag.name.as_str()))
            || line.trim_start().starts_with(&refused_value)
    }))
}

/// The name of the App check.
const GITHUB: &str = "GitHub App";

/// The name of the checks of each repository where they are not made.
const REPOSITORIES: &str = "repositories";

/// How often the App check sends a request at most: fewer than a run's, so
/// that `sf doctor` answers within minutes where GitHub does not
/// *(tunable)*.
pub const GITHUB_ATTEMPTS: u32 = 3;

/// The longest wait of the App check for a rate limit; a longer one is
/// reported with the time it ends *(tunable)*.
pub const GITHUB_LONGEST_WAIT: Duration = Duration::from_secs(60);

/// The App checks (CLI-1, GH-11b): the App of `[github]` against the table
/// of 5.7, as `GET /app` reports its permissions, and its installation on
/// each repository of the allowlist, as `GET /repos/{o}/{r}/installation`
/// reports them, at the REST API `api`, through a gateway with `timer`.
/// Each permission that is missing and each that is beyond the table is
/// named. Without `[github]` the one check says that a command which needs
/// GitHub refuses (16.4), and passes.
pub async fn github_app(config: &OperatorConfig, api: &str, timer: Arc<dyn Timer>) -> Vec<Check> {
    let Some(github) = &config.github else {
        return vec![Check::pass(
            GITHUB,
            "the operator configuration names no `[github]`, so a command that needs GitHub \
             refuses (16.4)"
                .to_owned(),
        )];
    };
    let app = match read_app(github.app_id, github.private_key_file.as_path(), api, timer) {
        Ok(app) => app,
        Err(text) => return vec![Check::fail(GITHUB, text)],
    };
    let mut checks = vec![Check::outcome(GITHUB, app_permissions(&app).await)];
    for repository in &config.repositories {
        checks.push(Check::outcome(
            format!("{GITHUB} on {}", repository.name),
            installation_permissions(&app, &repository.name).await,
        ));
    }
    checks
}

fn read_app(id: u64, key: &Path, api: &str, timer: Arc<dyn Timer>) -> Result<App, String> {
    let bytes =
        std::fs::read(key).map_err(|error| format!("cannot read {}: {error}", key.display()))?;
    let key = AppKey::from_pem(&bytes)
        .map_err(|error| format!("{} holds no key of an App: {error}", key.display()))?;
    let backoff = Backoff {
        attempts: GITHUB_ATTEMPTS,
        longest_wait: GITHUB_LONGEST_WAIT,
        ..Backoff::DEFAULT
    };
    let gateway = Gateway::new(api, timer, backoff).map_err(|error| error.to_string())?;
    // `sf doctor` writes nothing to GitHub, so it searches for nothing.
    Ok(App::new(id, key, Arc::new(gateway), Scan::default()))
}

async fn app_permissions(app: &App) -> Result<String, String> {
    let info = app
        .info()
        .await
        .map_err(|error| format!("App {} does not authenticate: {error}", app.id()))?;
    if info.id != app.id() {
        return Err(format!(
            "the key authenticates as App {}, not as App {} of `[github] app_id`",
            info.id,
            app.id()
        ));
    }
    let comparison = permissions::compare(&info.permissions);
    against_the_table(&comparison, format!("App {} (`{}`)", info.id, info.slug))
}

/// The outcome of a comparison with the table of 5.7, for `whose`
/// permissions.
fn against_the_table(
    comparison: &permissions::Comparison,
    whose: String,
) -> Result<String, String> {
    let text = format!("{whose}: {comparison}");
    if comparison.is_exact() {
        Ok(text)
    } else {
        Err(text)
    }
}

async fn installation_permissions(app: &App, name: &str) -> Result<String, String> {
    let repository = Repository::parse(name)
        .ok_or_else(|| format!("`{name}` is no repository of the form `owner/repo`"))?;
    let installation = app
        .installation(&repository)
        .await
        .map_err(|error| format!("the installation cannot be read: {error}"))?
        .ok_or_else(|| format!("App {} is not installed on {repository}", app.id()))?;
    let comparison = permissions::compare(&installation.permissions);
    against_the_table(&comparison, format!("installation {}", installation.id))
}

/// The checks of each repository of the allowlist (CLI-1): the policy at
/// the head of its default branch, read with [`App::default_head`] and
/// [`App::policy_at`] as the claim reads it (8.2, INV-10), at the REST API
/// `api` through a gateway with `timer`, and held to this host, whose
/// triple is `triple`:
///
/// - `<repository>: policy`, which fails for a policy that is missing or
///   invalid, with its reason, and for a commit that cannot be read. Where it
///   fails, no other check of the repository is made.
/// - `<repository>: toolchain`, the toolchain that the commit names, found
///   or not (WS-7).
/// - `<repository>: check tool <name> <version>` for each tool of
///   `[tools]`, found or not (WS-7a).
/// - `<repository>: price of <stage>` for each stage that this build runs a
///   session of, [`SessionStage::BUILT`]: the row of the price table for
///   the model that the policy names for it, there or not (BUD-3).
/// - `<repository>: enforcement mode`, the mode of 4.1 with the required
///   checks of VAL-8, which passes in either mode and fails where the rules
///   cannot be read (CLI-1).
///
/// Without `[github]` the one check of each repository says that its
/// policy is not read, and passes, as [`github_app`] does (16.4, GH-11b).
pub async fn repositories(
    config: &OperatorConfig,
    api: &str,
    timer: Arc<dyn Timer>,
    triple: Option<HostTriple>,
) -> Vec<Check> {
    let named = |repository: &str| format!("{repository}: policy");
    let Some(github) = &config.github else {
        return config
            .repositories
            .iter()
            .map(|repository| {
                Check::pass(
                    named(&repository.name),
                    "not read: the operator configuration names no `[github]`, so a command \
                     that needs GitHub refuses (16.4)"
                        .to_owned(),
                )
            })
            .collect();
    };
    if config.repositories.is_empty() {
        return Vec::new();
    }
    let app = match read_app(github.app_id, github.private_key_file.as_path(), api, timer) {
        Ok(app) => app,
        Err(text) => {
            return config
                .repositories
                .iter()
                .map(|repository| Check::fail(named(&repository.name), format!("not read: {text}")))
                .collect();
        }
    };
    let mut checks = Vec::new();
    for repository in &config.repositories {
        let name = &repository.name;
        match read_policy(&app, name).await {
            Err(text) => checks.push(Check::fail(named(name), text)),
            Ok((commit, governing)) => {
                checks.push(Check::pass(
                    named(name),
                    format!("`{}` at {} is valid", factory_core::policy::PATH, commit.0),
                ));
                checks.extend(held_to_the_host(config, name, &governing, triple));
                checks.push(Check::outcome(
                    format!("{name}: enforcement mode"),
                    enforcement(&app, repository, &governing).await,
                ));
            }
        }
    }
    checks
}

/// The enforcement mode of `repository` (4.1, CLI-1), with the required
/// checks of the operator's list and of `governing` (VAL-8). Either mode
/// passes, `factory-enforced` with what of 20.3 is not met; a read that
/// fails does not.
async fn enforcement(
    app: &App,
    repository: &RepositoryConfig,
    governing: &Governing,
) -> Result<String, String> {
    let name = &repository.name;
    let parsed = Repository::parse(name)
        .ok_or_else(|| format!("`{name}` is no repository of the form `owner/repo`"))?;
    let ci = factory_core::ci::required(
        &repository.required_checks,
        &governing.policy.ci.extra_required_checks,
    );
    let detection = app
        .enforcement(&parsed, &ci)
        .await
        .map_err(|error| format!("the rules of the default branch cannot be read: {error}"))?;
    if detection.unmet.is_empty() {
        return Ok(format!(
            "{}: {}",
            detection.mode,
            bypass_list(&detection.rulesets)
        ));
    }
    let unmet: Vec<String> = detection
        .unmet
        .iter()
        .map(|unmet| unmet.describe(app.id(), &ci))
        .collect();
    Ok(format!("{}: {}", detection.mode, unmet.join("; ")))
}

/// The state of the bypass list of each of `rulesets`, the contributing
/// rulesets of an enforced mode (DEP-4): unverified, since no build has
/// `sf repo check`, with when each last changed and its
/// `current_user_can_bypass`, which is `never` in an enforced mode or
/// absent (DEP-4, P-14).
fn bypass_list(rulesets: &[factory_core::enforcement::Ruleset]) -> String {
    let each: Vec<String> = rulesets
        .iter()
        .map(|ruleset| {
            let bypass = ruleset.current_user_can_bypass.as_ref().map_or_else(
                || "no `current_user_can_bypass`".to_owned(),
                |value| format!("`current_user_can_bypass` `{value}`"),
            );
            format!(
                "ruleset {}, updated at {}, {bypass}",
                ruleset.id, ruleset.updated_at
            )
        })
        .collect();
    let unread = "no `sf repo check` has read the bypass list (DEP-4)";
    if each.is_empty() {
        return unread.to_owned();
    }
    format!("{unread}; {}", each.join("; "))
}

/// The capability probe of each repository of the allowlist (CLI-1, 4.3),
/// whatever its policy, at the REST API `api` through a gateway with
/// `timer` and the bounds of the App check on each request:
/// `<repository>: capability probe`, which names the labels of 5.2 that the
/// repository lacks and fails where there is one (GH-3a), and names each
/// feature of 4.3, found or not, which fails nothing (4.3). A probe that
/// cannot be made fails the check. The probe is made at `at`.
///
/// Without `[github]` each check says that the probe is not made, and
/// passes, as [`github_app`] does (16.4, GH-11b).
pub async fn probes(
    config: &OperatorConfig,
    api: &str,
    timer: Arc<dyn Timer>,
    at: factory_core::engine::Timestamp,
) -> Vec<Check> {
    let named = |repository: &str| format!("{repository}: capability probe");
    let Some(github) = &config.github else {
        return config
            .repositories
            .iter()
            .map(|repository| {
                Check::pass(
                    named(&repository.name),
                    "not made: the operator configuration names no `[github]`, so a command \
                     that needs GitHub refuses (16.4)"
                        .to_owned(),
                )
            })
            .collect();
    };
    if config.repositories.is_empty() {
        return Vec::new();
    }
    let app = match read_app(github.app_id, github.private_key_file.as_path(), api, timer) {
        Ok(app) => app,
        Err(text) => {
            return config
                .repositories
                .iter()
                .map(|repository| Check::fail(named(&repository.name), format!("not made: {text}")))
                .collect();
        }
    };
    let mut checks = Vec::new();
    for repository in &config.repositories {
        let name = &repository.name;
        checks.push(Check::outcome(named(name), probe(&app, name, at).await));
    }
    checks
}

/// The probe of `name` as its check reports it: the features, and the
/// labels that are missing, where there is one.
async fn probe(
    app: &App,
    name: &str,
    at: factory_core::engine::Timestamp,
) -> Result<String, String> {
    let repository = Repository::parse(name)
        .ok_or_else(|| format!("`{name}` is no repository of the form `owner/repo`"))?;
    let probe = app
        .probe(&repository, at)
        .await
        .map_err(|error| format!("the probe cannot be made: {error}"))?;
    let features = format!("{} (each has a fallback, 4.3)", probe.features());
    if probe.missing.is_empty() {
        return Ok(format!("every label of 5.2 is there; {features}"));
    }
    let missing: Vec<String> = probe
        .missing
        .iter()
        .map(crate::run::missing_label)
        .collect();
    Err(format!(
        "{}, and the factory claims no issue there (GH-3a); {features}",
        missing.join("; ")
    ))
}

/// The valid policy at the head of the default branch of `name`, with the
/// commit, or what is wrong.
async fn read_policy(app: &App, name: &str) -> Result<(Sha, Governing), String> {
    let repository = Repository::parse(name)
        .ok_or_else(|| format!("`{name}` is no repository of the form `owner/repo`"))?;
    let head = app
        .default_head(&repository)
        .await
        .map_err(|error| format!("the head of the default branch cannot be read: {error}"))?;
    let at = app
        .policy_at(&repository, &head)
        .await
        .map_err(|error| format!("the policy at {} cannot be read: {error}", head.0))?;
    at.read
        .map(|governing| (head.clone(), governing))
        .map_err(|fault| format!("at {}: {fault}", head.0))
}

/// The checks of a valid policy of `name` against this host (WS-7, WS-7a,
/// BUD-3).
fn held_to_the_host(
    config: &OperatorConfig,
    name: &str,
    governing: &Governing,
    triple: Option<HostTriple>,
) -> Vec<Check> {
    let policy = &governing.policy;
    let directories = Directories::of(config, policy.ecosystem);
    let mut checks = vec![Check::outcome(
        format!("{name}: toolchain"),
        toolchain(policy, directories, &governing.toolchain_file, triple),
    )];
    for tool in &policy.tools {
        checks.push(Check::outcome(
            format!("{name}: check tool {tool}"),
            check_tool(directories, tool),
        ));
    }
    for stage in SessionStage::BUILT {
        let outcome = match stage {
            SessionStage::Plan => plan_price(config, policy),
            SessionStage::Review => review_price(config, name, policy),
            SessionStage::Implement => price(config, policy, *stage),
        };
        checks.push(Check::outcome(format!("{name}: price of {stage}"), outcome));
    }
    checks
}

/// Every thing that is missing, one after the other.
fn missing(missing: &[Missing]) -> String {
    missing
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

fn toolchain(
    policy: &Policy,
    directories: Directories<'_>,
    file: &Result<Option<Vec<u8>>, ToolchainFileError>,
    triple: Option<HostTriple>,
) -> Result<String, String> {
    let triple = triple.ok_or("this build has no host triple of 4.4, so no toolchain is found")?;
    let file = file
        .as_ref()
        .map_err(|error| missing(&[Missing::ToolchainFile(error.clone())]))?;
    installed::find_named_toolchain(
        policy.ecosystem.ecosystem(),
        triple,
        directories.toolchains,
        file.as_deref(),
    )
    .map(|toolchain| format!("found at {}", toolchain.directory.display()))
    .map_err(|problems| missing(&problems))
}

fn check_tool(directories: Directories<'_>, tool: &CheckTool) -> Result<String, String> {
    match installed::find_check_tools(directories.tools, std::slice::from_ref(tool)) {
        Ok(found) => Ok(found.first().map_or_else(String::new, |found| {
            format!("found at {}", found.directory.display())
        })),
        Err(problems) => Err(missing(&problems)),
    }
}

/// [`price`] for `plan`, with the claim's rule (8.2, BUD-3): the stage runs
/// for every issue of tier 2 and every issue of tier 1 with the plan gate,
/// whatever `[stages] plan` holds (7.3, CFG-1), so a policy that names no
/// model for it has the claim refuse each such issue.
fn plan_price(config: &OperatorConfig, policy: &Policy) -> Result<String, String> {
    if policy.models.plan.is_none() {
        return Err(
            "the policy names no model for `plan`, which runs for issues of tier 1 and 2 \
             (7.3), so the claim refuses each issue that it runs for (BUD-3)"
                .to_owned(),
        );
    }
    price(config, policy, SessionStage::Plan)
}

/// [`price`] for `review`, with the claim's rule (8.2, BUD-3): where the
/// operator turns the stage off for the repository nothing is needed, and
/// otherwise the stage runs for some issue, so a policy that names no model
/// for it has the claim refuse each such issue (VAL-13).
fn review_price(config: &OperatorConfig, name: &str, policy: &Policy) -> Result<String, String> {
    let operator = config
        .repositories
        .iter()
        .find(|entry| entry.name == name)
        .is_none_or(|entry| entry.review);
    if !operator {
        return Ok(
            "the operator configuration turns `review` off for this repository (VAL-13), so \
             no session of it starts"
                .to_owned(),
        );
    }
    if policy.models.review.is_none() {
        return Err(
            "the policy names no model for `review`, which runs for this repository (VAL-13), \
             so the claim refuses each issue that it runs for (BUD-3)"
                .to_owned(),
        );
    }
    price(config, policy, SessionStage::Review)
}

fn price(config: &OperatorConfig, policy: &Policy, stage: SessionStage) -> Result<String, String> {
    let Some(model) = policy.models.get(stage) else {
        return Ok(format!(
            "the policy names no model for `{stage}`, so no session of it starts (16.2)"
        ));
    };
    if config.prices.contains_key(&model.id) {
        Ok(format!(
            "the price table has a row for `{}`, the model of `{stage}`",
            model.id
        ))
    } else {
        Err(format!(
            "the price table has no row for `{}`, the model of `{stage}`, so no session of it \
             starts (BUD-3)",
            model.id
        ))
    }
}

/// The name of the sandbox check.
const SANDBOX: &str = "sandbox";

/// A sandbox instance at the level that `config` asks for starts on `host`
/// and runs a command (13.3), as `sf sandbox exec` creates one (CLI-6). Its
/// working directory is a new, empty directory below
/// `<data directory>/doctor/`, which is removed afterwards. `stop` stops the
/// command, as does [`SANDBOX_TIMEOUT`].
pub async fn sandbox<C: Connect>(
    config: &OperatorConfig,
    host: Host<'_, C>,
    stop: impl Future<Output = ()> + Send,
) -> Check {
    Check::outcome(SANDBOX, run_sandbox(config, host, stop).await)
}

async fn run_sandbox<C: Connect>(
    config: &OperatorConfig,
    host: Host<'_, C>,
    stop: impl Future<Output = ()> + Send,
) -> Result<String, String> {
    let level = sandbox_exec::level(config).as_str();
    let work = Work::create(config.data_dir.as_path())?;
    let request = Request {
        dir: work.0.clone(),
        target: None,
        tools: Vec::new(),
        form: Form::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), PROBE.into()],
        },
    };
    let mut stdout = Vec::new();
    let stop = async {
        tokio::select! {
            () = stop => {}
            () = tokio::time::sleep(SANDBOX_TIMEOUT) => {}
        }
    };
    let report = sandbox_exec::run(config, &request, host, &mut stdout, tokio::io::sink(), stop)
        .await
        .map_err(|error| format!("no instance at level `{level}` ran a command: {error}"))?;
    drop(work);
    let code = report.code();
    if code != 0 {
        return Err(format!(
            "the command `{}` in an instance at level `{level}` exited with {code}",
            PROBE
        ));
    }
    if stdout != PROBE_OUTPUT.as_bytes() {
        return Err(format!(
            "the command `{}` in an instance at level `{level}` printed {:?}",
            PROBE,
            String::from_utf8_lossy(&stdout)
        ));
    }
    Ok(format!(
        "an instance at level `{level}` started and ran `{}`",
        PROBE
    ))
}

/// The working directory below `<data directory>/doctor/` of a check of
/// this process, named by its pid and `suffix`.
fn work_dir(data_dir: &Path, suffix: &str) -> PathBuf {
    data_dir
        .join(DIRECTORY)
        .join(format!("{}{suffix}", std::process::id()))
}

/// The working directory of a check, removed when dropped.
struct Work(PathBuf);

impl Work {
    /// The working directory of the sandbox check.
    fn create(data_dir: &Path) -> Result<Self, String> {
        Self::at(work_dir(data_dir, ""))
    }

    /// A new, empty directory at `path`, where whatever was there is
    /// removed.
    fn at(path: PathBuf) -> Result<Self, String> {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every check of the M0, M1a, M1b and M2 rows of CLI-1, with the operator
/// configuration of this user, the programs that the `PATH` finds and
/// GitHub's REST API.
async fn checks() -> Report {
    let interrupts = Interrupts::install();
    let mut checks = Vec::new();
    let config = match sandbox_exec::config_path() {
        Ok(path) => {
            let (check, config) = config(&path);
            checks.push(check);
            config
        }
        Err(error) => {
            checks.push(Check::fail(CONFIG, error.to_string()));
            None
        }
    };
    let not_made = "not made, since no valid operator configuration was read";
    match &config {
        Some(config) => {
            checks.extend(credentials(config));
            checks.extend(subscription_token(config));
        }
        None => checks.push(Check::fail(CREDENTIALS, not_made.to_owned())),
    }
    checks.push(git(sandbox_exec::on_the_path("git").as_deref()).await);
    checks.push(bubblewrap(sandbox_exec::on_the_path("bwrap").as_deref()).await);
    checks.push(user_namespaces(Path::new("/proc/sys")));
    let Some(config) = config else {
        checks.push(Check::fail(SANDBOX, not_made.to_owned()));
        checks.push(Check::fail(AGENT, not_made.to_owned()));
        checks.push(Check::fail(AGENT_FLAGS, not_made.to_owned()));
        checks.push(Check::fail(GITHUB, not_made.to_owned()));
        checks.push(Check::fail(REPOSITORIES, not_made.to_owned()));
        return Report { checks };
    };
    checks.push(configured_sandbox(&config, interrupts).await);
    checks.push(agent_cli(&config, claude::TESTED_RANGE).await);
    let flags_work = work_dir(config.data_dir.as_path(), "-agent");
    checks.push(agent_flags(&config, &flags_work).await);
    let timer: Arc<dyn Timer> = Arc::new(SystemTimer::default());
    checks.extend(github_app(&config, gateway::API, Arc::clone(&timer)).await);
    checks.extend(repositories(&config, gateway::API, Arc::clone(&timer), HostTriple::THIS).await);
    let now = crate::run::timestamp_of(timer.wall());
    checks.extend(probes(&config, gateway::API, timer, now).await);
    Report { checks }
}

/// The sandbox check with the backend of the configured level on this host.
async fn configured_sandbox(config: &OperatorConfig, interrupts: Interrupts) -> Check {
    let level = sandbox_exec::level(config);
    let backend = match sandbox_exec::backend(level) {
        Ok(backend) => backend,
        Err(error) => return Check::fail(SANDBOX, error.to_string()),
    };
    let Some(triple) = HostTriple::THIS else {
        return Check::fail(SANDBOX, "this build has no host triple of 4.4".to_owned());
    };
    let host = Host {
        sandbox: backend.as_ref(),
        connect: proxy::resolve,
        ecosystem: &Rust,
        triple,
        tested: claude::TESTED_RANGE,
    };
    sandbox(config, host, interrupts.received()).await
}

/// `sf doctor`: makes every check, writes the report to stdout, as JSON
/// where `json` holds, and exits with 0 where every check passed and 1
/// otherwise.
pub fn main(json: bool) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let error = format!("cannot start the runtime: {error}");
            if json {
                eprintln!("{}", serde_json::json!({ "error": error }));
            } else {
                eprintln!("sf doctor: {error}");
            }
            return ExitCode::FAILURE;
        }
    };
    let report = runtime.block_on(checks());
    if json {
        println!("{}", report.json());
    } else {
        print!("{}", report.text());
    }
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
