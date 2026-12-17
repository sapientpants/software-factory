//! The `sf` binary (SPEC 17, 19.1).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use factory_daemon::asks::Ask;
use factory_daemon::sandbox_exec::{self, Form, Request};
use factory_daemon::status::Turn;

#[derive(Debug, Parser)]
#[command(name = "sf", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Reports on the installation: the operator configuration, the
    /// credential files it names and the length of the subscription token,
    /// the git and bubblewrap versions, unprivileged user namespaces, a
    /// sandbox instance at the configured level, the agent CLI, its version
    /// in the tested range and its flags, the App's permissions and those of
    /// its installation, and for each repository the policy, the toolchain,
    /// the check tools, the row of the price table and the enforcement mode.
    /// Exits with 0 where every check passes (CLI-1).
    Doctor {
        /// The report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Runs the contract test against the agent CLI that the operator
    /// configuration names, each session in a sandbox instance of its own at
    /// the configured level. Writes each session's stream to stdout and the
    /// report to stderr: the CLI's version, whether the tested range holds
    /// it, and each case. Exits with 0 only where every case passed (CLI-8).
    Contract {
        /// The model of the sessions.
        #[arg(long, value_name = "id")]
        model: String,
        /// The effort of the sessions, as the agent CLI is given it (AG-1).
        #[arg(long, value_name = "level")]
        effort: String,
        /// The report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Runs one issue in the foreground (CLI-3): takes the store lock, reaps
    /// what an `sf run` that was killed left (ORCH-8), names every other
    /// non-terminal run of the store, claims the issue where the store holds
    /// no run of it, or reads GitHub for the run that it holds (ORCH-9), and
    /// goes on from the run's stage. Once the head is published it waits in
    /// the foreground at `ci` for the head's required checks (ORCH-12). It
    /// exits with 0 where the run enters `human_review`, where the run waits
    /// in `human_review` for the human's merge (ORCH-12), and where it
    /// finishes or cancels the run (ORCH-9); every other outcome exits with
    /// a failure and a report of where the run stopped. The report goes to
    /// stdout; its log goes to stderr and, as JSON lines, to
    /// `logs/sf.jsonl` of the data directory (15.1).
    Run {
        /// The issue, `owner/repo#n`.
        #[arg(value_name = "owner/repo#n")]
        issue: String,
        /// The report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Runs the daemon in the foreground until SIGINT or SIGTERM (CLI-3):
    /// takes the store lock, reaps every activity that the store records as
    /// live (8.4), and then every 30 s reads GitHub for each non-terminal
    /// run of the store and answers what it finds as ORCH-9 says: a merged
    /// pull request finishes the run, a closed issue or `state:triage`
    /// cancels it, and a run that a row stops keeps its stage. It then claims
    /// the issues that carry `state:ready` and drives each run under the
    /// limits of 8.3, unless `sf pause` or `sf drain` stopped its dispatch
    /// (13.7). It serves the control API on the socket `sf.sock` of the data
    /// directory, which `sf status`, `sf pause`, `sf drain`, `sf resume`,
    /// `sf cancel` and `sf retry` ask (CLI-2, CLI-4). Its log goes to stderr. It exits with 0 after a shutdown and with a
    /// failure where it cannot start.
    Daemon,
    /// Asks the daemon on the socket of the data directory what the factory
    /// is doing, and prints whether its dispatch is paused or draining and
    /// since when (13.7), every non-terminal run of the store with its
    /// repository, its issue and its stage, and the enforcement mode of each
    /// repository (CLI-2, DEP-1). Where no daemon listens it says so and
    /// exits with a failure.
    Status {
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Stops the daemon's dispatch at once (13.7): it claims no issue and
    /// starts no stage, each stage execution under way is interrupted, and
    /// each run keeps its stage until `sf resume`. The reconcile goes on,
    /// and the stop outlasts a restart of the daemon.
    Pause {
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Stops the daemon's dispatch and lets each stage execution under way
    /// reach its checkpoint (13.7): no next stage starts. `sf status` says
    /// when the drain is complete, and the stop holds until `sf resume`.
    Drain {
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Lets the daemon dispatch again after `sf pause` or `sf drain` (13.7):
    /// each run goes on from its stage.
    Resume {
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Hands the daemon the cancel of a run (CLI-4), as a human applying
    /// `state:triage`: the daemon interrupts the stage execution under way,
    /// applies the label, closes the pull request and takes the state label
    /// that the run set, and the issue stays open.
    Cancel {
        /// The run, as `sf status` names it.
        run: String,
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Hands the daemon the retry of a run (CLI-4): its recorded stage
    /// starts again as a new stage execution, with its stall and poison
    /// counters cleared.
    Retry {
        /// The run, as `sf status` names it.
        run: String,
        /// The answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Makes the store again from GitHub after it was lost (8.4, step 4):
    /// takes the store lock, reads the status-comment markers, the work
    /// branches and the pull requests of each repository of the allowlist,
    /// and writes a run for each marker at `ci`, `ready`, `human_review` or
    /// `merge`. Names each run that it does not rebuild, with the stage of
    /// its marker. Writes only into a store that holds no run, and exits
    /// with a failure where the store holds one or cannot be read.
    Rebuild {
        /// The report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Sandbox instances outside any run (CLI-6).
    Sandbox {
        #[command(subcommand)]
        command: SandboxCommand,
    },
    /// The supervisor shim (AG-16), which the daemon starts every sandboxed
    /// command through.
    #[command(name = "__supervise", hide = true, disable_help_flag = true)]
    Supervise {
        /// `--pipe-fd <fd> -- <program> [<arg>...]`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<OsString>,
    },
    /// The first process of a sandbox at level `process` (SEC-10a), which
    /// bubblewrap starts as PID 1 of the sandbox.
    #[command(name = "__sandbox-init", hide = true, disable_help_flag = true)]
    SandboxInit {
        /// `<program> [<arg>...]`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<OsString>,
    },
    /// The credential helper of `git push` (13.5), which git starts with the
    /// number of the pipe that holds its answer.
    #[command(name = "__credential", hide = true, disable_help_flag = true)]
    Credential {
        /// `<fd> <action>`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<OsString>,
    },
}

#[derive(Debug, Subcommand)]
enum SandboxCommand {
    /// Runs one command line in one sandbox instance at the configured level,
    /// as a setup or a verify command is run, and reports the wall-clock
    /// time, the size of the target directory, the proxy's denied-request log
    /// and the exit status, with which it exits. With `--model` and
    /// `--agent` it runs one agent session instead, given the prompt as its
    /// one message, and reports the subtype and the `is_error` of the
    /// stream's `result` line and the uses of the Bash tool; it exits with 0
    /// only where that subtype is `success` and `is_error` is false (CLI-6).
    Exec(Exec),
}

#[derive(Debug, Args)]
struct Exec {
    /// The directory that the instance shows read-write as the working
    /// directory.
    #[arg(long, value_name = "path")]
    dir: PathBuf,
    /// A target directory to use in place of a new, empty one; it is left as
    /// it is.
    #[arg(long, value_name = "dir", conflicts_with = "agent")]
    target: Option<PathBuf>,
    /// A check tool to put on the PATH, found in the tools directory (WS-7a).
    #[arg(
        long = "tool",
        value_name = "name>=<version",
        value_parser = sandbox_exec::parse_tool,
        conflicts_with = "agent"
    )]
    tools: Vec<sandbox_exec::CheckTool>,
    /// The model of the agent session.
    #[arg(long, value_name = "id", requires = "agent")]
    model: Option<String>,
    /// Runs one agent session, given this prompt as its one message, in
    /// place of a command line.
    #[arg(
        long,
        value_name = "prompt",
        requires = "model",
        conflicts_with = "command"
    )]
    agent: Option<String>,
    /// The report as JSON.
    #[arg(long)]
    json: bool,
    /// The command line: the program and its arguments.
    #[arg(last = true, required_unless_present = "agent", value_name = "command")]
    command: Vec<OsString>,
}

impl Exec {
    fn request(self) -> Request {
        let form = match (self.model, self.agent) {
            (Some(model), Some(prompt)) => Form::Agent { model, prompt },
            _ => {
                let mut command = self.command.into_iter();
                Form::Command {
                    program: command.next().unwrap_or_default(),
                    args: command.collect(),
                }
            }
        };
        Request {
            dir: self.dir,
            target: self.target,
            tools: self.tools,
            form,
        }
    }
}

fn main() -> ExitCode {
    match Cli::parse().command {
        None => {
            println!("sf {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(Command::Doctor { json }) => factory_daemon::doctor::main(json),
        Some(Command::Contract {
            model,
            effort,
            json,
        }) => factory_daemon::contract::main(&model, &effort, json),
        Some(Command::Run { issue, json }) => factory_daemon::run::main(&issue, json),
        Some(Command::Daemon) => factory_daemon::daemon::main(),
        Some(Command::Status { json }) => factory_daemon::status::main(json),
        Some(Command::Pause { json }) => factory_daemon::status::turn_main(Turn::Pause, json),
        Some(Command::Drain { json }) => factory_daemon::status::turn_main(Turn::Drain, json),
        Some(Command::Resume { json }) => factory_daemon::status::turn_main(Turn::Resume, json),
        Some(Command::Cancel { run, json }) => {
            factory_daemon::status::ask_main(Ask::Cancel, &run, json)
        }
        Some(Command::Retry { run, json }) => {
            factory_daemon::status::ask_main(Ask::Retry, &run, json)
        }
        Some(Command::Rebuild { json }) => factory_daemon::rebuild::main(json),
        Some(Command::Sandbox {
            command: SandboxCommand::Exec(exec),
        }) => {
            let json = exec.json;
            sandbox_exec::main(&exec.request(), json)
        }
        Some(Command::Supervise { args }) => factory_daemon::supervise::run(args),
        Some(Command::SandboxInit { args }) => factory_daemon::sandbox_init::run(args),
        Some(Command::Credential { args }) => factory_daemon::credential::run(args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(words: &[&str]) -> Option<Command> {
        Cli::try_parse_from(words).ok().and_then(|cli| cli.command)
    }

    fn request(words: &[&str]) -> Option<Request> {
        match parsed(&[&["sf", "sandbox", "exec", "--dir", "/w"][..], words].concat()) {
            Some(Command::Sandbox {
                command: SandboxCommand::Exec(exec),
            }) => Some(exec.request()),
            _ => None,
        }
    }

    #[test]
    fn the_agent_form_takes_a_model_and_a_prompt_and_no_command_line() {
        let agent = request(&["--model", "claude-opus-5-5", "--agent", "run uname"]).unwrap();
        assert_eq!(
            agent.form,
            Form::Agent {
                model: "claude-opus-5-5".to_owned(),
                prompt: "run uname".to_owned()
            }
        );
        assert_eq!(agent.dir, PathBuf::from("/w"));

        let command = request(&["--", "make", "all"]).unwrap();
        assert_eq!(
            command.form,
            Form::Command {
                program: "make".into(),
                args: vec!["all".into()]
            }
        );

        for refused in [
            &["--agent", "p"][..],
            &["--model", "m"],
            &["--model", "m", "--agent", "p", "--", "true"],
            &["--model", "m", "--agent", "p", "--target", "/t"],
            &["--model", "m", "--agent", "p", "--tool", "deny=0.22.1"],
            &[],
        ] {
            assert!(request(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn doctor_takes_json_and_no_command() {
        assert!(matches!(
            parsed(&["sf", "doctor"]),
            Some(Command::Doctor { json: false })
        ));
        assert!(matches!(
            parsed(&["sf", "doctor", "--json"]),
            Some(Command::Doctor { json: true })
        ));
        assert!(parsed(&["sf", "doctor", "--", "true"]).is_none());
        assert!(parsed(&["sf", "doctor", "--probe"]).is_none());
    }

    #[test]
    fn contract_takes_a_model_an_effort_and_json_and_nothing_else() {
        assert!(matches!(
            parsed(&["sf", "contract", "--model", "claude-opus-5-5", "--effort", "medium"]),
            Some(Command::Contract { model, effort, json: false })
                if model == "claude-opus-5-5" && effort == "medium"
        ));
        assert!(matches!(
            parsed(&[
                "sf", "contract", "--json", "--effort", "low", "--model", "m"
            ]),
            Some(Command::Contract { json: true, .. })
        ));
        for refused in [
            &["sf", "contract"][..],
            &["sf", "contract", "--model", "m"],
            &["sf", "contract", "--effort", "low"],
            &[
                "sf", "contract", "--model", "m", "--effort", "low", "--", "true",
            ],
            &[
                "sf", "contract", "--model", "m", "--effort", "low", "--dir", "/w",
            ],
        ] {
            assert!(parsed(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn run_takes_one_issue_and_json() {
        assert!(matches!(
            parsed(&["sf", "run", "sapientpants/sf-scratch#7"]),
            Some(Command::Run { issue, json: false }) if issue == "sapientpants/sf-scratch#7"
        ));
        assert!(matches!(
            parsed(&["sf", "run", "--json", "o/r#1"]),
            Some(Command::Run { json: true, .. })
        ));
        for refused in [
            &["sf", "run"][..],
            &["sf", "run", "o/r#1", "o/r#2"],
            &["sf", "run", "o/r#1", "--", "true"],
        ] {
            assert!(parsed(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn daemon_takes_no_argument() {
        assert!(matches!(parsed(&["sf", "daemon"]), Some(Command::Daemon)));
        for refused in [
            &["sf", "daemon", "o/r#1"][..],
            &["sf", "daemon", "--json"],
            &["sf", "daemon", "--", "true"],
        ] {
            assert!(parsed(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn rebuild_takes_json_and_no_argument() {
        assert!(matches!(
            parsed(&["sf", "rebuild"]),
            Some(Command::Rebuild { json: false })
        ));
        assert!(matches!(
            parsed(&["sf", "rebuild", "--json"]),
            Some(Command::Rebuild { json: true })
        ));
        for refused in [
            &["sf", "rebuild", "o/r#1"][..],
            &["sf", "rebuild", "--", "true"],
        ] {
            assert!(parsed(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn status_takes_json_and_no_argument() {
        assert!(matches!(
            parsed(&["sf", "status"]),
            Some(Command::Status { json: false })
        ));
        assert!(matches!(
            parsed(&["sf", "status", "--json"]),
            Some(Command::Status { json: true })
        ));
        for refused in [
            &["sf", "status", "o/r#1"][..],
            &["sf", "status", "--", "true"],
        ] {
            assert!(parsed(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn the_kill_switch_takes_json_and_no_argument() {
        for (word, turn) in [
            ("pause", Turn::Pause),
            ("drain", Turn::Drain),
            ("resume", Turn::Resume),
        ] {
            for json in [false, true] {
                let words: &[&str] = if json {
                    &["sf", word, "--json"]
                } else {
                    &["sf", word]
                };
                let found = match parsed(words) {
                    Some(Command::Pause { json }) => Some((Turn::Pause, json)),
                    Some(Command::Drain { json }) => Some((Turn::Drain, json)),
                    Some(Command::Resume { json }) => Some((Turn::Resume, json)),
                    _ => None,
                };
                assert_eq!(found, Some((turn, json)), "{words:?}");
            }
            for refused in [&["sf", word, "o/r#1"][..], &["sf", word, "--", "true"]] {
                assert!(parsed(refused).is_none(), "{refused:?}");
            }
        }
    }

    #[test]
    fn cancel_and_retry_take_one_run_and_json() {
        const RUN: &str = "0193d1c2-0000-7000-8000-000000000001";
        for (word, ask) in [("cancel", Ask::Cancel), ("retry", Ask::Retry)] {
            for json in [false, true] {
                let words: &[&str] = if json {
                    &["sf", word, RUN, "--json"]
                } else {
                    &["sf", word, RUN]
                };
                let found = match parsed(words) {
                    Some(Command::Cancel { run, json }) => Some((Ask::Cancel, run, json)),
                    Some(Command::Retry { run, json }) => Some((Ask::Retry, run, json)),
                    _ => None,
                };
                assert_eq!(found, Some((ask, RUN.to_owned(), json)), "{words:?}");
            }
            for refused in [&["sf", word][..], &["sf", word, RUN, RUN]] {
                assert!(parsed(refused).is_none(), "{refused:?}");
            }
        }
    }

    #[test]
    fn the_hidden_subcommands_get_their_arguments_whole() {
        let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        let init = ["/bin/sh", "-c", "exit 3", "--", "--help", "-V"];
        let supervise = ["--pipe-fd", "3", "--report-fd", "4", "--", "/bin/sh"];

        match parsed(&[&["sf", "__sandbox-init"][..], &init].concat()) {
            Some(Command::SandboxInit { args }) => assert_eq!(args, words(&init)),
            other => panic!("{other:?}"),
        }
        match parsed(&[&["sf", "__supervise"][..], &supervise].concat()) {
            Some(Command::Supervise { args }) => assert_eq!(args, words(&supervise)),
            other => panic!("{other:?}"),
        }
        let credential = ["9", "get"];
        match parsed(&[&["sf", "__credential"][..], &credential].concat()) {
            Some(Command::Credential { args }) => assert_eq!(args, words(&credential)),
            other => panic!("{other:?}"),
        }
    }
}
