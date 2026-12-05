//! The Claude Code driver (10.3): the session of a stage as the CLI runs it,
//! headless and on stream-JSON, with the invocation of AG-1 and AG-3a, and
//! the tested range of AG-5 that the CLI's version is held to.

use std::path::{Path, PathBuf};

use factory_core::config::CredentialMode;
use factory_proc::StopTimes;
use factory_sandbox::{BoxFuture, ExecSpec, SandboxInstance};

use crate::driver::{AgentDriver, Capabilities, Error, Role, SessionHandle, SessionSpec};
use crate::session::{self, Caps, Invocation, SessionId};

/// The tested range of AG-5: the exact versions of the CLI on which the
/// contract test passed whole, in the development VM and inside the sandbox
/// (19.4, CLI-8). A version joins it only in the change that records that
/// pass, and none below [`FLOOR`] does (D-46). 2.1.326 joined it on
/// 2026-12-03, when every case passed on it.
pub const TESTED_RANGE: &[&str] = &["2.1.326"];

/// The lowest version that may join [`TESTED_RANGE`] (AG-5).
pub const FLOOR: &str = "2.1.314";

/// The permission mode of every session. A prompt is denied (AG-7), and
/// each tool of the allowlist is used without one (AG-22). It is the mode
/// that the sessions of probes P-6, P-21 and P-26 ran with.
pub const PERMISSION_MODE: &str = "dontAsk";

/// The efforts that the CLI knows, the values of `--effort` (AG-1). The
/// `--help` of Claude Code 2.1.326 lists them; given another value, the CLI
/// warns on its standard error and runs at its default effort (P-48), so the
/// driver starts no session with one.
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Holds `effort` to [`EFFORTS`] (AG-1).
///
/// # Errors
///
/// Where the CLI does not know it.
pub fn effort(effort: &str) -> Result<(), Error> {
    if EFFORTS.contains(&effort) {
        Ok(())
    } else {
        Err(Error::Effort {
            effort: effort.to_owned(),
            known: EFFORTS,
        })
    }
}

/// The name of the Agent tool on the command line (AG-22). The `system/init`
/// of Claude Code 2.1.311 lists it as [`AGENT_IN_INIT`].
pub const AGENT: &str = "Agent";

/// The name of the Agent tool in the `tools` of `system/init` (AG-22).
pub const AGENT_IN_INIT: &str = "Task";

/// The tool that the CLI adds for a result schema, which is in no role's
/// list (AG-22).
pub const STRUCTURED_OUTPUT: &str = "StructuredOutput";

/// The tools of the implementer and of the test author (10.2, AG-22).
pub const IMPLEMENTER_TOOLS: &[&str] = &["Read", "Edit", "Write", "Glob", "Grep", "Bash", AGENT];

/// The tools of the planner and of the reviewer (10.2, AG-22).
pub const READ_ONLY_TOOLS: &[&str] = &["Read", "Glob", "Grep"];

/// The tools of `role`, as the allowlist of AG-1 names them (AG-22).
#[must_use]
pub const fn tools(role: Role) -> &'static [&'static str] {
    match role {
        Role::Implementer | Role::TestAuthor => IMPLEMENTER_TOOLS,
        Role::Planner | Role::Reviewer => READ_ONLY_TOOLS,
    }
}

/// The name under which `system/init` lists the tool that the allowlist
/// names `tool` (AG-22).
#[must_use]
pub fn in_init(tool: &str) -> &str {
    if tool == AGENT { AGENT_IN_INIT } else { tool }
}

/// A version of the CLI, as `claude --version` prints it: the first word of
/// its first line, `2.1.326` of `2.1.326 (Claude Code)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version(String);

impl Version {
    /// The version of a line that `--version` printed, where its first word
    /// is numbers between dots.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let word = line.split_whitespace().next()?;
        let numbers = word.split('.').collect::<Vec<_>>();
        let valid = numbers.len() >= 2
            && numbers.iter().all(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            });
        valid.then(|| Self(word.to_owned()))
    }

    /// The version as it was printed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `range` holds it, exactly: no version is near enough to
    /// another (AG-5). The tested range is [`TESTED_RANGE`].
    #[must_use]
    pub fn is_in(&self, range: &[&str]) -> bool {
        range.contains(&self.as_str())
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A version outside the tested range, on which no session starts but the
/// contract test's (AG-5, CLI-8).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "the agent CLI is version {version}, which is not in the tested range of this build ({}), so no session starts (AG-5)",
    if .range.is_empty() { "empty".to_owned() } else { .range.join(", ") }
)]
pub struct Untested {
    /// The CLI's version.
    pub version: Version,
    /// The range it is not in.
    pub range: Vec<String>,
}

impl Version {
    /// Holds the version to `range`, which is [`TESTED_RANGE`] but in a test
    /// (AG-5).
    ///
    /// # Errors
    ///
    /// Where `range` does not hold the version.
    pub fn held_to(&self, range: &[&str]) -> Result<(), Untested> {
        if self.is_in(range) {
            Ok(())
        } else {
            Err(Untested {
                version: self.clone(),
                range: range.iter().map(|version| (*version).to_owned()).collect(),
            })
        }
    }
}

/// The host-written files of one session, as the worker sees them: they lie
/// outside every path that a worker can write (AG-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFiles {
    /// The `--settings` file (AG-8).
    pub settings: PathBuf,
    /// The `--mcp-config` file, which names no server (AG-3a).
    pub mcp_config: PathBuf,
    /// The `--append-system-prompt-file` (10.4).
    pub system_prompt: PathBuf,
}

impl HostFiles {
    /// The files of [`write_host_files`] in the directory that the worker
    /// sees at `dir`.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            settings: dir.join(session::SETTINGS_FILE),
            mcp_config: dir.join(session::MCP_FILE),
            system_prompt: dir.join(SYSTEM_PROMPT_FILE),
        }
    }
}

/// The name of the system prompt file.
pub const SYSTEM_PROMPT_FILE: &str = "system-prompt.md";

/// Writes the host's files of the session of `spec` into `dir` on the host:
/// the settings file, with the shell-tool timeout of its limits (AG-8), the
/// MCP file and the system prompt file. The worker sees `dir` read-only.
///
/// # Errors
///
/// Where a file cannot be written.
pub fn write_host_files(dir: &Path, spec: &SessionSpec) -> std::io::Result<()> {
    session::write_host_files(dir, Some(spec.limits.tool_call))?;
    std::fs::write(dir.join(SYSTEM_PROMPT_FILE), &spec.system_prompt)
}

/// One flag of the invocation of AG-1, with the values that follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    /// Its name, such as `--model`.
    pub name: String,
    /// Its values, none for a flag that takes none.
    pub values: Vec<std::ffi::OsString>,
}

/// The model of the session that [`flags`] gives the flags of. Any name
/// does: no session of it reaches the model (CLI-1).
const SAMPLE_MODEL: &str = "claude-opus-5-5";

/// The flags of the driver's invocation (AG-1) in their order, each with
/// its values for an implementer's session whose host files are `files`:
/// the list that `sf doctor` starts the CLI with, one flag at a time,
/// against the stub model endpoint (CLI-1). `-p`, which every invocation
/// starts with, is not one of them.
#[must_use]
pub fn flags(files: &HostFiles) -> Vec<Flag> {
    // The implementer's own schema, so that a schema that the CLI refuses
    // is found here and not by a session (10.5).
    let schema = factory_core::implementer::result_schema().to_string();
    let args = Invocation {
        mode: CredentialMode::Subscription,
        session_id: SessionId::from_bytes([0; 16]),
        model: SAMPLE_MODEL,
        effort: EFFORTS.first().copied(),
        permission_mode: PERMISSION_MODE,
        tools: IMPLEMENTER_TOOLS,
        settings: &files.settings,
        mcp_config: &files.mcp_config,
        json_schema: Some(&schema),
        caps: Caps {
            turns: 1,
            usd: 0.01,
        },
        system_prompt_file: Some(&files.system_prompt),
    }
    .args();
    let mut flags: Vec<Flag> = Vec::new();
    for arg in args.into_iter().skip(1) {
        match (arg.to_str(), flags.last_mut()) {
            (Some(name), _) if name.starts_with("--") => flags.push(Flag {
                name: name.to_owned(),
                values: Vec::new(),
            }),
            (_, Some(flag)) => flag.values.push(arg),
            // The invocation has no value before its first flag.
            (_, None) => {}
        }
    }
    flags
}

/// The driver of Claude Code in `subscription` mode (10.3).
#[derive(Debug, Clone)]
pub struct ClaudeDriver {
    cli: PathBuf,
    mode: CredentialMode,
    files: HostFiles,
    times: StopTimes,
}

impl ClaudeDriver {
    /// The driver of the CLI at `cli`, as the worker sees it, whose version
    /// is `version`, with the host's files `files`.
    ///
    /// # Errors
    ///
    /// Where `version` is not in the tested range (AG-5).
    pub fn new(
        cli: PathBuf,
        version: &Version,
        mode: CredentialMode,
        files: HostFiles,
    ) -> Result<Self, Untested> {
        version.held_to(TESTED_RANGE)?;
        Ok(Self::untested(cli, mode, files))
    }

    /// The driver of the CLI at `cli` whatever its version: for `sf contract`
    /// alone, which tries a version before it joins the range (CLI-8).
    #[must_use]
    pub const fn untested(cli: PathBuf, mode: CredentialMode, files: HostFiles) -> Self {
        Self {
            cli,
            mode,
            files,
            times: StopTimes::AG_12,
        }
    }

    /// The arguments of the CLI for the session of `spec` (AG-1).
    #[must_use]
    pub fn args(&self, spec: &SessionSpec) -> Vec<std::ffi::OsString> {
        let tools: Vec<&str> = spec.tools.iter().map(String::as_str).collect();
        let schema = spec.result_schema.to_string();
        Invocation {
            mode: self.mode,
            session_id: spec.session_id,
            model: &spec.model.id,
            effort: Some(&spec.model.effort),
            permission_mode: PERMISSION_MODE,
            tools: &tools,
            settings: &self.files.settings,
            mcp_config: &self.files.mcp_config,
            json_schema: Some(&schema),
            caps: spec.limits.caps(),
            system_prompt_file: Some(&self.files.system_prompt),
        }
        .args()
    }
}

impl AgentDriver for ClaudeDriver {
    /// What Claude Code does: it resumes a session, answers an interrupt
    /// with its result message (AG-12), holds its result to a schema, caps
    /// its dollars and reports them (10.1).
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            structured_output: true,
            budget_cap: true,
            reports_cost: true,
        }
    }

    fn start<'a>(
        &'a self,
        spec: &'a SessionSpec,
        sandbox: &'a dyn SandboxInstance,
    ) -> BoxFuture<'a, Result<SessionHandle<'a>, Error>> {
        Box::pin(async move {
            effort(&spec.model.effort)?;
            let mut exec = ExecSpec::new(&self.cli, self.args(spec), &spec.cwd);
            for (key, value) in &spec.env {
                exec = exec.with_env(key, value);
            }
            SessionHandle::start(&exec, spec, self.times, sandbox).await
        })
    }
}
