//! `sf status` (17, CLI-2, DEP-1): asks the daemon on the socket of the
//! data directory for [`control::STATE`], and prints whether its dispatch
//! is stopped and since when (13.7), every non-terminal run of the store
//! with its repository, its issue and its stage, and the enforcement mode
//! of each repository; with `--json`, the answer as data. `sf pause`,
//! `sf drain` and `sf resume` send the request of the kill switch, and
//! print what the daemon's dispatch then is. `sf cancel` and `sf retry`
//! hand their request for one run to the daemon, and print what they
//! handed (CLI-4).
//!
//! Each reads nothing but the socket: no store, no lock and no GitHub.
//! Where no daemon listens it says so and exits with a failure, and with
//! `--json` it writes that as a JSON object with an `error` (CLI-2).

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use axum::http::Method;
use factory_core::enforcement::Mode;
use factory_core::engine::Timestamp;
use serde_json::{Value, json};

use crate::asks::Ask;
use crate::control;
use crate::run::{run_id_text, system_time_of};
use crate::sandbox_exec;

/// What `sf status` writes to its standard output, where it got an answer;
/// the text that says why it got none otherwise.
///
/// # Errors
///
/// Where no daemon listens on the socket of `data_dir`, the exchange fails,
/// or the daemon answers with an error.
pub async fn status(data_dir: &Path, json: bool) -> Result<String, String> {
    let state = request(
        data_dir,
        (Method::GET, control::STATE, 200),
        "there is no state to show: `sf status`",
    )
    .await?;
    Ok(if json {
        format!("{state}\n")
    } else {
        text(&state)
    })
}

/// The answer of the daemon on the socket of `data_dir` to `method` on
/// `path`, where its status is `expected`. Where no daemon listens, the
/// error says that `what` asks the daemon alone.
async fn request(
    data_dir: &Path,
    (method, path, expected): (Method, &str, u16),
    what: &str,
) -> Result<Value, String> {
    let socket = control::socket(data_dir);
    let (code, body) =
        control::fetch(&socket, method, path)
            .await
            .map_err(|error| match error {
                control::ClientError::NoDaemon { .. } => {
                    format!("{error}, so {what} asks the daemon alone (CLI-2)")
                }
                error => error.to_string(),
            })?;
    let answer: Value = serde_json::from_slice(&body)
        .map_err(|error| format!("the daemon's answer is no JSON: {error}"))?;
    if code != expected {
        let why = answer["error"].as_str().unwrap_or("no reason given");
        return Err(format!("the daemon answered {code}: {why}"));
    }
    Ok(answer)
}

/// A command of the kill switch (13.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// `sf pause`.
    Pause,
    /// `sf drain`.
    Drain,
    /// `sf resume`.
    Resume,
}

impl Turn {
    /// The command, as the operator types it.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Pause => "sf pause",
            Self::Drain => "sf drain",
            Self::Resume => "sf resume",
        }
    }

    /// The endpoint that it sends its request to (CLI-2).
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Pause => control::PAUSE,
            Self::Drain => control::DRAIN,
            Self::Resume => control::RESUME,
        }
    }
}

/// What the command `turn` writes to its standard output, where the daemon
/// answered its request: the dispatch as text, or with `json` the answer as
/// data.
///
/// # Errors
///
/// As [`status`].
pub async fn turn(data_dir: &Path, turn: Turn, json: bool) -> Result<String, String> {
    let what = format!("dispatch is not changed: `{}`", turn.command());
    let answer = request(data_dir, (Method::POST, turn.path(), 200), &what).await?;
    Ok(if json {
        format!("{answer}\n")
    } else {
        format!("{}\n", dispatch_text(&answer["dispatch"]))
    })
}

/// What the command of `asked` for the run that `run` names writes to its
/// standard output, where the daemon took the request (CLI-4): what it
/// handed, or with `json` the answer as data.
///
/// # Errors
///
/// Where `run` is no run id, and as [`status`], a refusal of the daemon
/// among them.
pub async fn ask(data_dir: &Path, asked: Ask, run: &str, json: bool) -> Result<String, String> {
    let Some(id) = control::parse_run_id(run) else {
        return Err(format!("`{run}` is no run id (CLI-2)"));
    };
    let id = run_id_text(id);
    let what = format!("the run is not {}: `{}`", asked.done(), asked.command());
    let path = format!("/v1/runs/{id}/{}", asked.name());
    let answer = request(data_dir, (Method::POST, &path, 202), &what).await?;
    if json {
        return Ok(format!("{answer}\n"));
    }
    let run = &answer["run"];
    let repository = run["repository"].as_str().map_or_else(
        || format!("repository {}", run["repository_id"]),
        ToOwned::to_owned,
    );
    let stage = run["stage"].as_str().unwrap_or("unknown");
    let follow = asked.shown();
    Ok(format!(
        "The {} of run {id} of {repository}#{}, at the stage `{stage}`, is handed to the \
         daemon, which makes it on its next turn; {follow} (CLI-4)\n",
        asked.name(),
        run["issue"],
    ))
}

/// The object `dispatch` of the control API as one line of text (13.7):
/// whether the daemon dispatches, and where it is stopped, how and since
/// when, and how many drives are under way.
#[must_use]
pub fn dispatch_text(dispatch: &Value) -> String {
    let state = dispatch["state"].as_str().unwrap_or("unknown");
    let Some(since) = dispatch["since"].as_u64() else {
        return format!("Dispatch: {state}");
    };
    let since = factory_github::app::iso(system_time_of(Timestamp(since)));
    let drives = dispatch["drives"].as_u64().unwrap_or_default();
    let under_way = match (state, drives) {
        ("draining", 0) => "the drain is complete: no stage execution is under way".to_owned(),
        (_, 0) => "no stage execution is under way".to_owned(),
        (_, drives) => format!("{drives} drive(s) still under way"),
    };
    format!("Dispatch: {state} since {since}, until `sf resume`; {under_way} (13.7)")
}

/// The state `state` of [`control::STATE`] as text.
#[must_use]
pub fn text(state: &Value) -> String {
    let none = Vec::new();
    let runs = state["runs"].as_array().unwrap_or(&none);
    let mut text = String::new();
    if state.get("dispatch").is_some() {
        let _ = writeln!(text, "{}", dispatch_text(&state["dispatch"]));
    }
    if runs.is_empty() {
        text.push_str("Runs that are not terminal: none\n");
    } else {
        let _ = writeln!(text, "Runs that are not terminal: {}", runs.len());
        for run in runs {
            let repository = run["repository"].as_str().map_or_else(
                || format!("repository {}", run["repository_id"]),
                ToOwned::to_owned,
            );
            let stage = run["stage"].as_str().map_or_else(
                || {
                    format!(
                        "a row of the state_version {}, which this build does not know (18.1)",
                        run["unknown_state_version"]
                    )
                },
                |stage| format!("stage {stage}"),
            );
            let _ = writeln!(
                text,
                "  {repository}#{}  {stage}  run {}",
                run["issue"],
                run["run"].as_str().unwrap_or_default(),
            );
        }
    }
    text.push_str("Enforcement mode of each repository (DEP-1):\n");
    let repositories = state["repositories"].as_array().unwrap_or(&none);
    if repositories.is_empty() {
        text.push_str("  none is configured\n");
    }
    for repository in repositories {
        let mode = repository["enforcement_mode"]
            .as_str()
            .and_then(Mode::from_key)
            .map_or("not detected", Mode::name);
        let _ = writeln!(
            text,
            "  {}  {mode}",
            repository["repository"].as_str().unwrap_or_default()
        );
    }
    text
}

/// `sf status`: prints the answer and exits with 0, or says why there is
/// none and exits with a failure.
pub fn main(json: bool) -> ExitCode {
    client("sf status", json, async |data_dir| {
        status(data_dir, json).await
    })
}

/// The command `which` of the kill switch: sends its request, prints what
/// the dispatch then is and exits with 0, or says why the daemon did not
/// answer and exits with a failure (13.7).
pub fn turn_main(which: Turn, json: bool) -> ExitCode {
    client(which.command(), json, async |data_dir| {
        turn(data_dir, which, json).await
    })
}

/// The command of `asked` for the run that `run` names: hands its request
/// to the daemon, prints what it handed and exits with 0, or says why the
/// daemon did not take it and exits with a failure (CLI-4).
pub fn ask_main(asked: Ask, run: &str, json: bool) -> ExitCode {
    client(asked.command(), json, async |data_dir| {
        ask(data_dir, asked, run, json).await
    })
}

/// The command `command` of the control API, which `ask` makes of the data
/// directory, with what it prints where it is answered.
fn client(
    command: &str,
    json: bool,
    ask: impl AsyncFnOnce(&Path) -> Result<String, String>,
) -> ExitCode {
    let fail = |error: &str| {
        if json {
            println!("{}", json!({ "error": error }));
        } else {
            eprintln!("{command}: {error}");
        }
        ExitCode::FAILURE
    };
    let config = match sandbox_exec::operator_config() {
        Ok(config) => config,
        Err(error) => return fail(&error.to_string()),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(&format!("cannot start the runtime: {error}")),
    };
    match runtime.block_on(ask(config.data_dir.as_path())) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error),
    }
}
