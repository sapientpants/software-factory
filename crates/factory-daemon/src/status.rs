//! `sf status` (17, CLI-2, DEP-1): asks the daemon on the socket of the
//! data directory for [`control::STATE`], and prints every non-terminal run
//! of the store with its repository, its issue and its stage, and the
//! enforcement mode of each repository; with `--json`, the answer as data.
//!
//! It reads nothing but the socket: no store, no lock and no GitHub. Where
//! no daemon listens it says so and exits with a failure, and with `--json`
//! it writes that as a JSON object with an `error` (CLI-2).

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use axum::http::Method;
use factory_core::enforcement::Mode;
use serde_json::{Value, json};

use crate::control;
use crate::sandbox_exec;

/// What `sf status` writes to its standard output, where it got an answer;
/// the text that says why it got none otherwise.
///
/// # Errors
///
/// Where no daemon listens on the socket of `data_dir`, the exchange fails,
/// or the daemon answers with an error.
pub async fn status(data_dir: &Path, json: bool) -> Result<String, String> {
    let socket = control::socket(data_dir);
    let (code, body) = control::fetch(&socket, Method::GET, control::STATE)
        .await
        .map_err(|error| match error {
            control::ClientError::NoDaemon { .. } => format!(
                "{error}, so there is no state to show: `sf status` asks the daemon alone (CLI-2)"
            ),
            error => error.to_string(),
        })?;
    let state: Value = serde_json::from_slice(&body)
        .map_err(|error| format!("the daemon's answer is no JSON: {error}"))?;
    if code != 200 {
        let why = state["error"].as_str().unwrap_or("no reason given");
        return Err(format!("the daemon answered {code}: {why}"));
    }
    Ok(if json {
        format!("{state}\n")
    } else {
        text(&state)
    })
}

/// The state `state` of [`control::STATE`] as text.
#[must_use]
pub fn text(state: &Value) -> String {
    let none = Vec::new();
    let runs = state["runs"].as_array().unwrap_or(&none);
    let mut text = String::new();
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
    let fail = |error: &str| {
        if json {
            println!("{}", json!({ "error": error }));
        } else {
            eprintln!("sf status: {error}");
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
    match runtime.block_on(status(config.data_dir.as_path(), json)) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error),
    }
}
