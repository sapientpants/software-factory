//! The checks of `sf doctor` that start no sandbox instance (CLI-1), in the
//! plain test run (DEV-2a). The check that starts one is a sandbox test, in
//! `tests/sandbox.rs`.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of the tests, which clippy does not see as test code (19.3)"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use factory_daemon::doctor::{self, Check};

/// A fresh directory for one test, removed when the value is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sf-doctor-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, text: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn passed(check: &Check) -> bool {
    check.ok
}

const MINIMAL: &str =
    "schema_version = 1\ndata_dir = \"/srv/sf/data\"\n[sandbox]\nlevel = \"process\"\n";

#[test]
fn a_configuration_of_version_1_passes_and_an_invalid_one_names_the_key() {
    let scratch = Scratch::new("config");
    let good = scratch.write("good.toml", MINIMAL, 0o644);
    let (check, config) = doctor::config(&good);
    assert!(passed(&check), "{check:?}");
    assert!(config.is_some());

    let bad = scratch.write(
        "bad.toml",
        "schema_version = 1\ndata_dir = \"srv\"\n[sandbox]\nlevel = \"process\"\n",
        0o644,
    );
    let (check, config) = doctor::config(&bad);
    assert!(!passed(&check));
    assert!(config.is_none());
    assert!(check.text.contains("`data_dir`"), "{}", check.text);

    let (check, config) = doctor::config(&scratch.0.join("missing.toml"));
    assert!(!passed(&check));
    assert!(config.is_none());
    assert!(check.text.contains("missing.toml"), "{}", check.text);
}

#[test]
fn each_credential_file_that_the_configuration_names_has_mode_0600() {
    let scratch = Scratch::new("credentials");
    let token = scratch.write("token", "t", 0o600);
    let key = scratch.write("key.pem", "k", 0o640);
    let text = format!(
        "{MINIMAL}[credentials]\nsubscription_token_file = {token:?}\n[github]\napp_id = 1\nprivate_key_file = {key:?}\n"
    );
    let file = scratch.write("config.toml", &text, 0o644);
    let config = doctor::config(&file).1.unwrap();

    let checks = doctor::credentials(&config);
    assert_eq!(checks.len(), 2, "{checks:?}");
    assert!(passed(&checks[0]), "{checks:?}");
    assert!(checks[0].name.contains("subscription_token_file"));
    assert!(!passed(&checks[1]));
    assert!(checks[1].name.contains("private_key_file"));
    assert!(checks[1].text.contains("0640"), "{}", checks[1].text);

    std::fs::remove_file(&token).unwrap();
    let checks = doctor::credentials(&config);
    assert!(!passed(&checks[0]), "{checks:?}");

    // A configuration that names no file has nothing to check.
    let none = doctor::config(&scratch.write("none.toml", MINIMAL, 0o644))
        .1
        .unwrap();
    assert!(doctor::credentials(&none).is_empty());
}

#[test]
fn versions_are_read_from_what_git_and_bubblewrap_print() {
    assert_eq!(
        doctor::git_version("git version 2.47.3\n"),
        Some((2, 47, 3))
    );
    assert_eq!(
        doctor::git_version("git version 2.39.5 (Apple Git-154)"),
        Some((2, 39, 5))
    );
    assert_eq!(
        doctor::git_version("git version 2.50.1.windows.1"),
        Some((2, 50, 1))
    );
    assert_eq!(doctor::git_version("git version 2.48"), Some((2, 48, 0)));
    assert_eq!(doctor::git_version("bubblewrap 0.11.0"), None);
    assert_eq!(
        doctor::bwrap_version("bubblewrap 0.11.0\n"),
        Some((0, 11, 0))
    );
    assert_eq!(doctor::bwrap_version("git version 2.47.3"), None);
}

/// An executable shell script in `scratch` that prints `out` and exits
/// with `code`.
fn program(scratch: &Scratch, name: &str, out: &str, code: i32) -> PathBuf {
    scratch.write(
        name,
        &format!("#!/bin/sh\nprintf '%s\\n' '{out}'\nexit {code}\n"),
        0o755,
    )
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn git_passes_from_the_version_that_4_4_names() {
    let scratch = Scratch::new("git");
    let check = |out: &str, code| block_on(doctor::git(Some(&program(&scratch, "git", out, code))));
    assert!(passed(&check("git version 2.47.3", 0)));
    assert!(passed(&check("git version 2.51.0", 0)));
    let old = check("git version 2.47.2", 0);
    assert!(!passed(&old));
    assert!(old.text.contains("2.47.3"), "{}", old.text);
    assert!(!passed(&check("nonsense", 0)));
    assert!(!passed(&check("git version 2.50.0", 1)));
    assert!(!passed(&block_on(doctor::git(None))));
}

#[test]
fn bubblewrap_passes_from_the_version_that_4_4_names() {
    let scratch = Scratch::new("bwrap");
    let check = |out: &str| {
        block_on(doctor::bubblewrap(Some(&program(
            &scratch, "bwrap", out, 0,
        ))))
    };
    assert!(passed(&check("bubblewrap 0.9.0")));
    assert!(passed(&check("bubblewrap 0.11.0")));
    let old = check("bubblewrap 0.8.0");
    assert!(!passed(&old));
    assert!(old.text.contains("0.9.0"), "{}", old.text);
    let missing = block_on(doctor::bubblewrap(None));
    assert!(!passed(&missing));
    assert!(missing.text.contains("bwrap"), "{}", missing.text);
}

/// A stand-in for `/proc/sys` that holds `values`, each a sysctl as a path
/// below it and its value.
fn sysctls(scratch: &Scratch, values: &[(&str, &str)]) -> PathBuf {
    let root = scratch.0.join("sys");
    let _ = std::fs::remove_dir_all(&root);
    for (name, value) in values {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{value}\n")).unwrap();
    }
    root
}

#[test]
fn unprivileged_user_namespaces_are_read_from_the_sysctls() {
    let scratch = Scratch::new("userns");
    let check = |values: &[(&str, &str)]| doctor::user_namespaces(&sysctls(&scratch, values));
    let max = "user/max_user_namespaces";
    let clone = "kernel/unprivileged_userns_clone";
    let apparmor = "kernel/apparmor_restrict_unprivileged_userns";

    // The server's (P-24, docs/research/14-server-facts.md).
    assert!(passed(&check(&[(max, "60236"), (clone, "1")])));
    // A kernel without Debian's switch.
    assert!(passed(&check(&[(max, "60236")])));
    assert!(passed(&check(&[(max, "60236"), (apparmor, "0")])));

    for (values, named) in [
        (&[(max, "0"), (clone, "1")][..], "max_user_namespaces"),
        (&[(max, "60236"), (clone, "0")], "unprivileged_userns_clone"),
        (
            &[(max, "60236"), (apparmor, "1")],
            "apparmor_restrict_unprivileged_userns",
        ),
        (&[], "max_user_namespaces"),
        (&[(max, "many")], "max_user_namespaces"),
    ] {
        let failed = check(values);
        assert!(!passed(&failed), "{values:?}");
        assert!(failed.text.contains(named), "{}", failed.text);
    }

    // A sysctl that is there and cannot be read is no sysctl that is absent.
    let root = sysctls(&scratch, &[(max, "60236")]);
    std::fs::create_dir_all(root.join(clone)).unwrap();
    let unread = doctor::user_namespaces(&root);
    assert!(!passed(&unread));
    assert!(unread.text.contains("cannot read"), "{}", unread.text);
}

/// The tested range that the tests hold a stand-in for the agent CLI to.
const RANGE: &[&str] = &["2.1.326"];

/// A configuration in `scratch` that names `cli` as the agent CLI.
fn with_cli(scratch: &Scratch, cli: &Path) -> factory_core::config::OperatorConfig {
    let text = format!("{MINIMAL}[agent]\ncli = {cli:?}\n");
    doctor::config(&scratch.write("config.toml", &text, 0o644))
        .1
        .unwrap()
}

#[test]
fn the_agent_cli_is_present_and_its_version_is_in_the_tested_range() {
    let scratch = Scratch::new("agent");
    let config = |cli: &Path| with_cli(&scratch, cli);

    let cli = program(&scratch, "claude", "2.1.326 (Claude Code)", 0);
    let check = block_on(doctor::agent_cli(&config(&cli), RANGE));
    assert!(passed(&check), "{check:?}");
    assert!(check.text.contains("2.1.326"), "{}", check.text);
    assert!(check.text.contains("tested range"), "{}", check.text);

    let outside = program(&scratch, "outside", "2.1.300 (Claude Code)", 0);
    let outside = block_on(doctor::agent_cli(&config(&outside), RANGE));
    assert!(!passed(&outside), "{outside:?}");
    assert!(
        outside.text.contains("2.1.300") && outside.text.contains("not in the tested range"),
        "{}",
        outside.text
    );

    let unread = program(&scratch, "unread", "Claude Code", 0);
    let unread = block_on(doctor::agent_cli(&config(&unread), RANGE));
    assert!(!passed(&unread), "{unread:?}");
    assert!(unread.text.contains("no version"), "{}", unread.text);

    let missing = block_on(doctor::agent_cli(&config(&scratch.0.join("absent")), RANGE));
    assert!(!passed(&missing));
    assert!(missing.text.contains("absent"), "{}", missing.text);

    let plain = scratch.write("plain", "#!/bin/sh\necho 1.0\n", 0o644);
    let plain = block_on(doctor::agent_cli(&config(&plain), RANGE));
    assert!(!passed(&plain));
    assert!(plain.text.contains("not executable"), "{}", plain.text);

    let failing = program(&scratch, "broken", "oops", 2);
    assert!(!passed(&block_on(doctor::agent_cli(
        &config(&failing),
        RANGE
    ))));

    let unnamed = doctor::config(&scratch.write("unnamed.toml", MINIMAL, 0o644))
        .1
        .unwrap();
    let unnamed = block_on(doctor::agent_cli(&unnamed, RANGE));
    assert!(!passed(&unnamed));
    assert!(unnamed.text.contains("`[agent] cli`"), "{}", unnamed.text);
}

/// A stand-in for the agent CLI in `scratch` that prints the version of the
/// range, logs each other start to `log` with its arguments, the model host
/// and the home it was given. Where `refused` names a flag and a line, a
/// start with that flag prints the line and fails, as Claude Code refuses an
/// option that it does not know or a value that it does not take. Otherwise
/// it prints its arguments, which name the flag, and a line that holds
/// `unknown option` and names none, so that neither alone reports a flag.
fn stand_in(scratch: &Scratch, name: &str, log: &Path, refused: Option<(&str, &str)>) -> PathBuf {
    let refuse = refused.map_or_else(String::new, |(flag, line)| {
        format!(
            "for arg in \"$@\"; do\n  if [ \"$arg\" = {flag} ]; then\n    echo \"{line}\" >&2\n    exit 1\n  fi\ndone\n"
        )
    });
    scratch.write(
        name,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then\n  echo '2.1.326 (Claude Code)'\n  exit 0\nfi\nprintf '%s|%s|%s\\n' \"$*\" \"$ANTHROPIC_BASE_URL\" \"$HOME\" >> {log:?}\n{refuse}echo \"started with $*\" >&2\necho 'warning: an unknown option in no flag' >&2\necho 'Invalid API key' >&2\nexit 1\n"
        ),
        0o755,
    )
}

#[test]
fn each_flag_of_the_driver_is_tried_alone_against_the_stub_model_endpoint() {
    let scratch = Scratch::new("flags");
    let log = scratch.0.join("starts.log");
    let cli = stand_in(&scratch, "claude", &log, None);
    let work = scratch.0.join("work");

    let check = block_on(doctor::agent_flags(&with_cli(&scratch, &cli), &work));
    assert!(passed(&check), "{check:?}");

    let starts = std::fs::read_to_string(&log).unwrap();
    let starts: Vec<&str> = starts.lines().collect();
    let flags: Vec<String> =
        factory_agent::claude::flags(&factory_agent::claude::HostFiles::in_dir(Path::new("/")))
            .into_iter()
            .map(|flag| flag.name)
            .collect();
    assert_eq!(starts.len(), flags.len(), "{starts:#?}");
    for (start, flag) in starts.iter().zip(&flags) {
        let mut fields = start.split('|');
        let (args, url, home) = (
            fields.next().unwrap(),
            fields.next().unwrap(),
            fields.next().unwrap(),
        );
        // Each start is `-p`, a prompt, the output format of the driver,
        // which three of its flags require, and one flag with its values.
        assert!(
            args.starts_with("-p ok --output-format stream-json --verbose"),
            "{start}"
        );
        let named: Vec<&str> = args
            .split_whitespace()
            .filter(|arg| arg.starts_with("--"))
            .filter(|arg| !["--output-format", "--verbose"].contains(arg))
            .collect();
        let tried: &[&str] = if ["--output-format", "--verbose"].contains(&flag.as_str()) {
            &[]
        } else {
            &[flag.as_str()]
        };
        assert_eq!(named, tried, "{start}");
        assert!(!args.contains("--help"), "{start}");
        assert!(url.starts_with("http://127.0.0.1:"), "{start}");
        assert!(Path::new(home).starts_with(&work), "{start}");
    }
    // What the check made is removed.
    assert!(!work.exists());
}

#[test]
fn a_flag_that_the_cli_does_not_know_is_reported_by_its_name() {
    let scratch = Scratch::new("refused");
    let log = scratch.0.join("starts.log");
    let cli = stand_in(
        &scratch,
        "claude",
        &log,
        Some((
            "--forward-subagent-text",
            "error: unknown option '--forward-subagent-text'",
        )),
    );

    let check = block_on(doctor::agent_flags(
        &with_cli(&scratch, &cli),
        &scratch.0.join("work"),
    ));
    assert!(!passed(&check), "{check:?}");
    assert!(
        check.text.contains("`--forward-subagent-text`"),
        "{}",
        check.text
    );
    assert!(!check.text.contains("`--model`"), "{}", check.text);

    let missing = block_on(doctor::agent_flags(
        &with_cli(&scratch, &scratch.0.join("absent")),
        &scratch.0.join("work"),
    ));
    assert!(!passed(&missing), "{missing:?}");
    assert!(missing.text.contains("not made"), "{}", missing.text);
}

/// The CLI refused the implementer's result schema of draft 2020-12 with
/// this line, before a session started (10.5): a value of a flag that the
/// CLI refuses is reported as an unknown flag is.
#[test]
fn a_value_that_the_cli_refuses_is_reported_by_its_flag() {
    let scratch = Scratch::new("value");
    let log = scratch.0.join("starts.log");
    let cli = stand_in(
        &scratch,
        "claude",
        &log,
        Some((
            "--json-schema",
            "Error: --json-schema is not a valid JSON Schema: no schema with key or ref",
        )),
    );

    let check = block_on(doctor::agent_flags(
        &with_cli(&scratch, &cli),
        &scratch.0.join("work"),
    ));
    assert!(!passed(&check), "{check:?}");
    assert!(check.text.contains("`--json-schema`"), "{}", check.text);
    assert!(!check.text.contains("`--model`"), "{}", check.text);
}

/// A stand-in of Claude Code 2.1.326 for the three flags that require the
/// output format `stream-json` (#268): without it, each draws a line that
/// begins with `Error: ` and the flag, as a refused value does.
fn stand_in_with_requirements(scratch: &Scratch, log: &Path) -> PathBuf {
    scratch.write(
        "claude",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then\n  echo '2.1.326 (Claude Code)'\n  exit 0\nfi\nprintf '%s\\n' \"$*\" >> {log:?}\ncase \" $* \" in\n  *' --output-format stream-json '*) ;;\n  *)\n    for flag in --input-format --include-partial-messages --forward-subagent-text; do\n      case \" $* \" in *\" $flag \"*) echo \"Error: $flag requires --print and --output-format=stream-json.\" >&2; exit 1 ;; esac\n    done ;;\nesac\necho 'Invalid API key' >&2\nexit 1\n"
        ),
        0o755,
    )
}

#[test]
fn a_flag_that_requires_the_output_format_is_tried_with_it_and_passes() {
    let scratch = Scratch::new("requires");
    let log = scratch.0.join("starts.log");
    let cli = stand_in_with_requirements(&scratch, &log);

    let check = block_on(doctor::agent_flags(
        &with_cli(&scratch, &cli),
        &scratch.0.join("work"),
    ));
    assert!(passed(&check), "{check:?}");
}

#[test]
fn a_token_shorter_than_the_scan_asks_is_reported_and_its_value_never() {
    let scratch = Scratch::new("token");
    let config = |value: &str| {
        let token = scratch.write("token", value, 0o600);
        let text = format!("{MINIMAL}[credentials]\nsubscription_token_file = {token:?}\n");
        doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap()
    };

    let long = "sk-ant-oat01-a-made-up-value-of-forty-bytes";
    let check = doctor::subscription_token(&config(&format!("{long}\n"))).unwrap();
    assert!(passed(&check), "{check:?}");
    assert!(!check.text.contains(long), "{}", check.text);
    assert!(
        check.text.contains(&format!("{} bytes", long.len())),
        "{}",
        check.text
    );

    let short = "made-up-short";
    let check = doctor::subscription_token(&config(short)).unwrap();
    assert!(!passed(&check), "{check:?}");
    assert!(!check.text.contains(short), "{}", check.text);
    assert!(check.text.contains("13 bytes"), "{}", check.text);
    assert!(check.text.contains("SEC-13"), "{}", check.text);

    let none = doctor::config(&scratch.write("none.toml", MINIMAL, 0o644))
        .1
        .unwrap();
    assert!(doctor::subscription_token(&none).is_none());
}

#[test]
fn the_report_passes_where_every_check_passes() {
    let pass = Check::pass("a", "fine".to_owned());
    let fail = Check::fail("b", "wrong".to_owned());
    let report = doctor::Report {
        checks: vec![pass.clone(), fail],
    };
    assert!(!report.ok());
    let text = report.text();
    assert!(text.contains("ok    a: fine\n"), "{text}");
    assert!(text.contains("FAIL  b: wrong\n"), "{text}");
    let json: serde_json::Value = serde_json::from_str(&report.json()).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["checks"][1]["name"], "b");
    assert_eq!(json["checks"][1]["ok"], false);
    assert_eq!(json["checks"][1]["text"], "wrong");
    assert!(doctor::Report { checks: vec![pass] }.ok());
}

mod github_app {
    //! The App check of the M1a row of CLI-1 against `fake-github` (GH-11b),
    //! with a made-up key, so that no key is in the repository.

    use std::sync::Arc;

    use factory_daemon::doctor;
    use factory_github::permissions::TABLE;
    use factory_testkit::app_key::MadeUpKey;
    use factory_testkit::fake_github::{FakeGitHub, Refusal};
    use factory_testkit::timer::FakeTimer;

    use super::{MINIMAL, Scratch, block_on};

    const APP: u64 = 5_926_866;
    const SCRATCH: &str = "sapientpants/sf-scratch";

    fn table() -> Vec<(&'static str, &'static str)> {
        TABLE
            .iter()
            .map(|(key, level)| (*key, level.as_str()))
            .collect()
    }

    /// The checks for an App that asks for `app` and whose installation on
    /// the scratch repository grants `installed`, with `repositories` in the
    /// allowlist.
    fn checks(
        test: &str,
        app: &[(&str, &str)],
        installed: &[(&str, &str)],
        repositories: &[&str],
    ) -> Vec<doctor::Check> {
        let scratch = Scratch::new(test);
        let key = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &key.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, app);
        fake.install(APP, &[SCRATCH], installed);
        let mut text = format!("{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n");
        for repository in repositories {
            text.push_str(&format!("[[repository]]\nname = \"{repository}\"\n"));
        }
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        block_on(doctor::github_app(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
        ))
    }

    #[test]
    fn the_permissions_of_the_table_and_no_other_pass() {
        let checks = checks("app-exact", &table(), &table(), &[SCRATCH]);
        assert_eq!(checks.len(), 2, "{checks:?}");
        assert!(checks.iter().all(|check| check.ok), "{checks:?}");
        assert_eq!(checks[0].name, "GitHub App");
        assert_eq!(
            checks[0].text,
            "App 5926866 (`sf-scratch-app`): the permissions of 5.7 and no other"
        );
        assert_eq!(checks[1].name, "GitHub App on sapientpants/sf-scratch");
    }

    #[test]
    fn a_permission_that_is_missing_and_one_beyond_the_table_fail() {
        let mut app = table();
        app.retain(|(key, _)| *key != "statuses");
        app.push(("workflows", "write"));
        let checks = checks("app-wrong", &app, &table(), &[]);
        assert_eq!(checks.len(), 1);
        assert!(!checks[0].ok);
        assert_eq!(
            checks[0].text,
            "App 5926866 (`sf-scratch-app`): `statuses: read` is missing; \
             `workflows: write` is beyond 5.7, and GH-11 forbids it"
        );
    }

    #[test]
    fn an_installation_that_grants_other_permissions_fails() {
        let mut installed = table();
        installed.retain(|(key, _)| *key != "checks");
        let checks = checks("app-installation", &table(), &installed, &[SCRATCH]);
        assert!(checks[0].ok, "{checks:?}");
        assert!(!checks[1].ok);
        assert!(
            checks[1].text.ends_with(": `checks: write` is missing"),
            "{}",
            checks[1].text
        );
    }

    #[test]
    fn a_repository_that_the_app_is_not_installed_on_fails() {
        let checks = checks(
            "app-not-installed",
            &table(),
            &table(),
            &["sapientpants/software-factory"],
        );
        assert!(!checks[1].ok);
        assert_eq!(
            checks[1].text,
            "App 5926866 is not installed on sapientpants/software-factory"
        );
    }

    #[test]
    fn a_key_of_another_app_does_not_authenticate() {
        let scratch = Scratch::new("app-other-key");
        let other = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &other.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &MadeUpKey::generate(), &table());
        let text = format!("{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n");
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::github_app(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
        ));
        assert!(!checks[0].ok);
        assert!(
            checks[0].text.contains("401") && checks[0].text.contains("could not be decoded"),
            "{}",
            checks[0].text
        );
        // A 401 is retried by nothing (8.6).
        assert_eq!(fake.requests().len(), 1);
    }

    #[test]
    fn a_file_that_holds_no_key_fails_and_names_the_file() {
        let scratch = Scratch::new("app-no-key");
        let file = scratch.write("app-key.pem", "no key", 0o600);
        let text = format!("{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n");
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::github_app(
            &config,
            "http://127.0.0.1:9",
            Arc::new(FakeTimer::new(0.5)),
        ));
        assert!(!checks[0].ok);
        assert!(checks[0].text.contains("app-key.pem"), "{}", checks[0].text);
    }

    #[test]
    fn without_github_a_command_that_needs_github_refuses() {
        let scratch = Scratch::new("app-none");
        let config = doctor::config(&scratch.write("config.toml", MINIMAL, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::github_app(
            &config,
            "http://127.0.0.1:9",
            Arc::new(FakeTimer::new(0.5)),
        ));
        assert_eq!(checks.len(), 1);
        assert!(checks[0].ok);
        assert_eq!(
            checks[0].text,
            "the operator configuration names no `[github]`, so a command that needs GitHub \
             refuses (16.4)"
        );
    }

    /// The checks of an App whose files and permissions are in order, with
    /// the fake's next `times` requests refused with `refusal`, and the
    /// number of requests that the fake received.
    fn refused(test: &str, times: usize, refusal: &Refusal) -> (Vec<doctor::Check>, usize) {
        let scratch = Scratch::new(test);
        let key = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &key.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, &table());
        fake.refuse_next(times, refusal);
        let text = format!("{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n");
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::github_app(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
        ));
        (checks, fake.requests().len())
    }

    #[test]
    fn a_5xx_is_sent_three_times_at_most() {
        let (checks, sent) = refused("app-5xx", 10, &Refusal::new(502, &[], "Bad Gateway"));
        assert!(!checks[0].ok);
        assert!(checks[0].text.contains("3 times"), "{}", checks[0].text);
        assert_eq!(sent, doctor::GITHUB_ATTEMPTS as usize);

        // Two refusals leave the third attempt its own answer.
        let (checks, sent) = refused("app-5xx-twice", 2, &Refusal::new(502, &[], "Bad Gateway"));
        assert!(checks[0].ok, "{checks:?}");
        assert_eq!(sent, 3);
    }

    #[test]
    fn a_rate_limit_longer_than_a_minute_is_reported_and_not_waited_for() {
        let limit = Refusal::new(
            403,
            &[("retry-after", "3600")],
            "You have exceeded a secondary rate limit.",
        );
        let (checks, sent) = refused("app-limit-long", 1, &limit);
        assert!(!checks[0].ok);
        assert_eq!(sent, 1);

        let short = Refusal::new(
            403,
            &[("retry-after", "60")],
            "You have exceeded a secondary rate limit.",
        );
        let (checks, sent) = refused("app-limit-short", 1, &short);
        assert!(checks[0].ok, "{checks:?}");
        assert_eq!(sent, 2);
    }
}

mod repositories {
    //! The checks of each repository of the M1a row of CLI-1 against
    //! `fake-github`: the policy at the head of the default branch, held to
    //! a host that holds everything, one that lacks the toolchain, one that
    //! lacks a check tool, and a price table that lacks the row (WS-7,
    //! WS-7a, BUD-3).

    use std::path::Path;
    use std::sync::Arc;

    use factory_core::ecosystem::{Ecosystem as _, HostTriple, Rust};
    use factory_daemon::doctor::{self, Check};
    use factory_testkit::app_key::MadeUpKey;
    use factory_testkit::fake_github::{Entry, FakeGitHub, Refusal};
    use factory_testkit::timer::FakeTimer;

    use super::{MINIMAL, Scratch, block_on};

    const APP: u64 = 5_926_866;
    const SCRATCH: &str = "sapientpants/sf-scratch";
    const HOST: HostTriple = HostTriple::X86_64UnknownLinuxGnu;
    const MODEL: &str = "claude-opus-5-5";

    const POLICY: &str = "schema_version = 1\necosystem = \"rust\"\n\
        [models]\nplan = { id = \"claude-opus-5-5\", effort = \"high\" }\n\
        implement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
        [verify]\ncommands = [\"make test\"]\n\
        [tools]\nnextest = \"0.9.105\"\ntypos = \"1.40.0\"\n";

    const TOOLCHAIN: &str = "[toolchain]\nchannel = \"1.100.0\"\ncomponents = [\"clippy\"]\n";

    const PRICE: &str = "[prices.\"claude-opus-5-5\"]\ninput = 4.0\noutput = 20.0\n\
        cache_read = 0.2\ncache_write_5m = 5.0\ncache_write_1h = 8.0\n";

    /// The toolchain file of the policy's ecosystem.
    fn toolchain_file() -> &'static str {
        Rust.toolchain_file()
    }

    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the host holds.
    #[derive(Clone, Copy)]
    struct Host {
        toolchain: bool,
        tools: &'static [(&'static str, &'static str)],
        price: bool,
        /// `[[repository]] review` of the configuration (VAL-13).
        review: bool,
    }

    const EVERYTHING: Host = Host {
        toolchain: true,
        tools: &[("nextest", "0.9.105"), ("typos", "1.40.0")],
        price: true,
        review: false,
    };

    /// The checks of the scratch repository, whose default branch holds
    /// `files`, on a host that holds what `host` says, and the paths that the
    /// fake was asked for with an installation token.
    fn held(test: &str, files: &[(&str, Entry<'_>)], host: &Host) -> (Vec<Check>, Vec<String>) {
        held_with(test, files, host, |_| {})
    }

    /// As [`held`], with `setup` made on the fake before the checks.
    fn held_with(
        test: &str,
        files: &[(&str, Entry<'_>)],
        host: &Host,
        setup: impl Fn(&FakeGitHub),
    ) -> (Vec<Check>, Vec<String>) {
        let scratch = Scratch::new(test);
        let toolchains = scratch.0.join("toolchains");
        let tools = scratch.0.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        if host.toolchain {
            let directory = toolchains.join("1.100.0-x86_64-unknown-linux-gnu");
            let lookup = Rust.toolchain(TOOLCHAIN.as_bytes(), HOST).unwrap();
            for program in &lookup.programs {
                executable(&directory.join(program));
            }
            std::fs::create_dir_all(directory.join("lib/rustlib")).unwrap();
            std::fs::write(
                directory.join("lib/rustlib/components"),
                "rust-std-x86_64-unknown-linux-gnu\nclippy-preview-x86_64-unknown-linux-gnu\n",
            )
            .unwrap();
        } else {
            std::fs::create_dir_all(&toolchains).unwrap();
        }
        for (name, version) in host.tools {
            executable(&tools.join(name).join(version).join("bin").join(name));
        }

        let key = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &key.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, &[]);
        fake.install(APP, &[SCRATCH], &[]);
        fake.commit(SCRATCH, files);
        setup(&fake);

        let mut text = format!(
            "schema_version = 1\ndata_dir = \"/srv/sf/data\"\ntools_dir = {tools:?}\n\
             [sandbox]\nlevel = \"process\"\n"
        );
        text.push_str(&format!(
            "[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n\
             [ecosystem.rust]\ntoolchains_dir = {toolchains:?}\n"
        ));
        if host.price {
            text.push_str(PRICE);
        }
        text.push_str(&format!(
            "[[repository]]\nname = \"{SCRATCH}\"\nreview = {}\n",
            host.review
        ));
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644));
        let config = config.1.unwrap_or_else(|| panic!("{:?}", config.0));
        let checks = block_on(doctor::repositories(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
            Some(HOST),
        ));
        let reads = fake
            .requests()
            .into_iter()
            .filter(|request| request.method == "GET" && request.path.starts_with("/repos/"))
            .map(|request| request.path)
            .collect();
        (checks, reads)
    }

    fn committed() -> Vec<(&'static str, Entry<'static>)> {
        vec![
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ]
    }

    fn names(checks: &[Check]) -> Vec<&str> {
        checks.iter().map(|check| check.name.as_str()).collect()
    }

    fn failed(checks: &[Check]) -> Vec<&str> {
        checks
            .iter()
            .filter(|check| !check.ok)
            .map(|check| check.name.as_str())
            .collect()
    }

    #[test]
    fn a_host_that_holds_everything_passes_each_check() {
        let (checks, reads) = held("repo-everything", &committed(), &EVERYTHING);
        assert_eq!(
            names(&checks),
            [
                "sapientpants/sf-scratch: policy",
                "sapientpants/sf-scratch: toolchain",
                "sapientpants/sf-scratch: check tool nextest 0.9.105",
                "sapientpants/sf-scratch: check tool typos 1.40.0",
                "sapientpants/sf-scratch: price of plan",
                "sapientpants/sf-scratch: price of implement",
                "sapientpants/sf-scratch: price of review",
                "sapientpants/sf-scratch: enforcement mode",
            ]
        );
        assert!(failed(&checks).is_empty(), "{checks:#?}");
        // The configuration of the test turns `review` off, so it needs no
        // model and no row (VAL-13).
        assert!(
            checks[6]
                .text
                .starts_with("the operator configuration turns `review` off"),
            "{}",
            checks[6].text
        );
        assert!(
            checks[0].text.starts_with("`.factory/policy.toml` at ")
                && checks[0].text.ends_with(" is valid"),
            "{}",
            checks[0].text
        );
        assert!(
            checks[1].text.contains("1.100.0-x86_64-unknown-linux-gnu"),
            "{}",
            checks[1].text
        );
        assert_eq!(
            checks[4].text,
            format!("the price table has a row for `{MODEL}`, the model of `plan`")
        );
        assert_eq!(
            checks[5].text,
            format!("the price table has a row for `{MODEL}`, the model of `implement`")
        );
        // The head is read once, and nothing is read from a work tree.
        let heads = reads
            .iter()
            .filter(|path| path.contains("/git/ref/"))
            .count();
        assert_eq!(heads, 1, "{reads:?}");
    }

    /// The rules of the ruleset of 20.3 on `main`, with no CI check, as
    /// GitHub lists them (P-38).
    fn recommended(fake: &FakeGitHub) {
        let checks: Vec<serde_json::Value> = factory_core::enforcement::FACTORY_CHECKS
            .iter()
            .map(|context| serde_json::json!({ "context": context, "integration_id": APP }))
            .collect();
        for rule in [
            serde_json::json!({ "type": "pull_request", "ruleset_id": 1, "parameters": {
                "required_approving_review_count": 1,
                "dismiss_stale_reviews_on_push": true,
                "require_code_owner_review": true,
                "require_last_push_approval": true,
            } }),
            serde_json::json!({ "type": "required_status_checks", "ruleset_id": 1, "parameters": {
                "strict_required_status_checks_policy": false,
                "required_status_checks": checks,
            } }),
            serde_json::json!({ "type": "non_fast_forward", "ruleset_id": 1 }),
            serde_json::json!({ "type": "deletion", "ruleset_id": 1 }),
        ] {
            fake.add_rule(SCRATCH, "main", rule);
        }
    }

    /// The check of the mode, the last of the repository's.
    fn mode(checks: &[Check]) -> &Check {
        let check = checks.last().unwrap();
        assert_eq!(check.name, "sapientpants/sf-scratch: enforcement mode");
        check
    }

    #[test]
    fn the_mode_of_the_rules_of_20_3_is_enforced_with_its_bypass_list_unverified() {
        let (checks, reads) = held_with("mode-enforced", &committed(), &EVERYTHING, recommended);
        assert!(mode(&checks).ok);
        // DEP-4: with the state of the bypass list of each contributing
        // ruleset, which its own read gives.
        assert_eq!(
            mode(&checks).text,
            "enforced (bypass list unverified): no `sf repo check` has read the bypass list \
             (DEP-4); ruleset 1, updated at 2026-11-19T10:00:00Z, \
             `current_user_can_bypass` `never`"
        );
        for read in [
            format!("/repos/{SCRATCH}/rules/branches/main?per_page=100&page=1"),
            format!("/repos/{SCRATCH}/rulesets/1"),
        ] {
            assert!(reads.contains(&read), "{reads:?}");
        }
    }

    #[test]
    fn a_factory_enforced_mode_passes_and_names_what_is_unmet() {
        let (checks, _) = held("mode-none", &committed(), &EVERYTHING);
        assert!(mode(&checks).ok);
        assert_eq!(
            mode(&checks).text,
            format!(
                "factory-enforced: no `pull_request` rule asks for one approval or more, \
                 dismisses stale approvals, asks for the approval of the last push and for \
                 code-owner review; no `required_status_checks` rule requires \
                 `factory/integrity`, `factory/verify` and `factory/review` from App {APP}; \
                 no `non_fast_forward` rule; no `deletion` rule"
            )
        );
        let (checks, _) = held_with("mode-403", &committed(), &EVERYTHING, |fake| {
            fake.without_rulesets(SCRATCH);
        });
        assert!(mode(&checks).ok);
        assert_eq!(
            mode(&checks).text,
            "factory-enforced: GitHub refused the read of the rules with a 403"
        );
    }

    #[test]
    fn a_ruleset_that_the_app_may_bypass_makes_the_mode_factory_enforced() {
        // DEP-4, P-14: the App's token reads its own entry on the list.
        let (checks, _) = held_with("mode-bypass", &committed(), &EVERYTHING, |fake| {
            recommended(fake);
            fake.bypass_ruleset(SCRATCH, 1, "pull_requests_only");
        });
        assert!(mode(&checks).ok);
        assert_eq!(
            mode(&checks).text,
            "factory-enforced: the factory App may bypass ruleset 1: its \
             `current_user_can_bypass` is not `never`"
        );
    }

    #[test]
    fn a_rules_read_that_fails_fails_the_check_with_the_bounds_of_the_app_check() {
        let path = format!("/repos/{SCRATCH}/rules/branches/main");
        let (checks, reads) = held_with("mode-5xx", &committed(), &EVERYTHING, |fake| {
            for _ in 0..3 {
                fake.refuse_once("GET", &path, &Refusal::new(502, &[], "Bad Gateway"));
            }
        });
        assert!(!mode(&checks).ok);
        assert!(
            mode(&checks)
                .text
                .starts_with("the rules of the default branch cannot be read: "),
            "{}",
            mode(&checks).text
        );
        let sent = reads.iter().filter(|read| read.starts_with(&path)).count();
        assert_eq!(sent, 3, "{reads:?}");
    }

    #[test]
    fn a_host_that_lacks_the_toolchain_fails_that_check_alone() {
        let host = Host {
            toolchain: false,
            ..EVERYTHING
        };
        let (checks, _) = held("repo-no-toolchain", &committed(), &host);
        assert_eq!(failed(&checks), ["sapientpants/sf-scratch: toolchain"]);
        assert!(
            checks[1]
                .text
                .starts_with("the toolchain 1.100.0 is missing: "),
            "{}",
            checks[1].text
        );

        // A tree without the file names no toolchain, which is missing.
        let files = [
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
        ];
        let (checks, _) = held("repo-no-file", &files, &EVERYTHING);
        assert_eq!(failed(&checks), ["sapientpants/sf-scratch: toolchain"]);
        assert_eq!(
            checks[1].text,
            format!(
                "the toolchain is missing: the tree holds no `{}`, so it names none",
                toolchain_file()
            )
        );
    }

    #[test]
    fn a_host_that_lacks_a_check_tool_fails_the_check_of_that_tool() {
        let host = Host {
            tools: &[("typos", "1.40.0"), ("nextest", "0.9.104")],
            ..EVERYTHING
        };
        let (checks, _) = held("repo-no-tool", &committed(), &host);
        assert_eq!(
            failed(&checks),
            ["sapientpants/sf-scratch: check tool nextest 0.9.105"]
        );
        assert!(
            checks[2]
                .text
                .starts_with("the check tool nextest 0.9.105 is missing: "),
            "{}",
            checks[2].text
        );
    }

    #[test]
    fn a_price_table_that_lacks_the_row_fails_the_check_of_the_price() {
        let host = Host {
            price: false,
            ..EVERYTHING
        };
        let (checks, _) = held("repo-no-price", &committed(), &host);
        assert_eq!(
            failed(&checks),
            [
                "sapientpants/sf-scratch: price of plan",
                "sapientpants/sf-scratch: price of implement"
            ]
        );
        assert_eq!(
            checks[5].text,
            format!(
                "the price table has no row for `{MODEL}`, the model of `implement`, so no \
                 session of it starts (BUD-3)"
            )
        );

        // A policy that names no model for `implement` needs no row.
        let policy = POLICY.replace(
            "implement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n",
            "",
        );
        let files = [
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(policy.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ];
        let (checks, _) = held("repo-no-model", &files, &host);
        assert_eq!(failed(&checks), ["sapientpants/sf-scratch: price of plan"]);
        assert_eq!(
            checks[5].text,
            "the policy names no model for `implement`, so no session of it starts (16.2)"
        );
    }

    /// Where `review` runs, `sf doctor` answers as the claim does (BUD-3,
    /// VAL-13): a policy that names no model for it fails the check, and one
    /// that does needs its row.
    #[test]
    fn where_review_runs_its_model_and_its_row_are_checked() {
        let host = Host {
            review: true,
            ..EVERYTHING
        };
        let (checks, _) = held("repo-review-no-model", &committed(), &host);
        assert_eq!(
            failed(&checks),
            ["sapientpants/sf-scratch: price of review"]
        );
        assert!(
            checks[6]
                .text
                .starts_with("the policy names no model for `review`, which runs"),
            "{}",
            checks[6].text
        );

        let policy = POLICY.replace(
            "implement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n",
            "implement = { id = \"claude-opus-5-5\", effort = \"medium\" }\n\
             review = { id = \"claude-opus-5-5\", effort = \"high\" }\n",
        );
        let files = [
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(policy.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ];
        let (checks, _) = held("repo-review-model", &files, &host);
        assert!(failed(&checks).is_empty(), "{checks:#?}");
        let (checks, _) = held(
            "repo-review-no-row",
            &files,
            &Host {
                price: false,
                ..host
            },
        );
        assert_eq!(
            failed(&checks),
            [
                "sapientpants/sf-scratch: price of plan",
                "sapientpants/sf-scratch: price of implement",
                "sapientpants/sf-scratch: price of review"
            ]
        );
    }

    /// `plan` runs for issues of tier 1 and 2 whatever the policy holds
    /// (7.3, CFG-1), so `sf doctor` answers as the claim does (BUD-3): a
    /// policy that names no model for it fails the check, and one that
    /// does needs its row.
    #[test]
    fn the_model_of_plan_and_its_row_are_checked() {
        let policy = POLICY.replace(
            "plan = { id = \"claude-opus-5-5\", effort = \"high\" }\n",
            "",
        );
        let files = [
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(policy.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ];
        let (checks, _) = held("repo-plan-no-model", &files, &EVERYTHING);
        assert_eq!(failed(&checks), ["sapientpants/sf-scratch: price of plan"]);
        assert!(
            checks[4]
                .text
                .starts_with("the policy names no model for `plan`, which runs"),
            "{}",
            checks[4].text
        );
        let policy = POLICY.replace(
            "plan = { id = \"claude-opus-5-5\", effort = \"high\" }\n",
            "plan = { id = \"claude-fable-5-2\", effort = \"high\" }\n",
        );
        let files = [
            ("AGENTS.md", Entry::File(b"# Agents\n")),
            (".factory/policy.toml", Entry::File(policy.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ];
        let (checks, _) = held("repo-plan-no-row", &files, &EVERYTHING);
        assert_eq!(failed(&checks), ["sapientpants/sf-scratch: price of plan"]);
        assert_eq!(
            checks[4].text,
            "the price table has no row for `claude-fable-5-2`, the model of `plan`, so no \
             session of it starts (BUD-3)"
        );
    }

    #[test]
    fn a_repository_without_a_policy_fails_this_check_and_no_other() {
        let files = [(toolchain_file(), Entry::File(TOOLCHAIN.as_bytes()))];
        let (checks, _) = held("repo-no-policy", &files, &EVERYTHING);
        assert_eq!(names(&checks), ["sapientpants/sf-scratch: policy"]);
        assert!(!checks[0].ok);
        assert!(
            checks[0]
                .text
                .ends_with(": the commit holds no `.factory/policy.toml`"),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn an_invalid_policy_fails_with_its_reason() {
        let policy = POLICY.replace("typos = \"1.40.0\"", "Typos = \"1.40.0\"");
        let files = [(".factory/policy.toml", Entry::File(policy.as_bytes()))];
        let (checks, _) = held("repo-invalid", &files, &EVERYTHING);
        assert_eq!(names(&checks), ["sapientpants/sf-scratch: policy"]);
        assert!(!checks[0].ok);
        assert!(
            checks[0]
                .text
                .contains("`.factory/policy.toml` is invalid: `tools.Typos`"),
            "{}",
            checks[0].text
        );
    }

    /// AG-2b, 16.3: a valid policy beside an `AGENTS.md` that the
    /// instruction set cannot start from fails the policy check.
    #[test]
    fn a_policy_without_an_agents_md_fails_with_its_reason() {
        let files = [
            (".factory/policy.toml", Entry::File(POLICY.as_bytes())),
            (toolchain_file(), Entry::File(TOOLCHAIN.as_bytes())),
        ];
        let (checks, _) = held("repo-no-agents", &files, &EVERYTHING);
        assert_eq!(names(&checks), ["sapientpants/sf-scratch: policy"]);
        assert!(!checks[0].ok);
        assert!(
            checks[0]
                .text
                .ends_with("the tree holds no `AGENTS.md` at its root (AG-2b)"),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn without_github_the_policy_is_not_read_and_the_check_passes() {
        let scratch = Scratch::new("repo-no-github");
        let text = format!("{MINIMAL}[[repository]]\nname = \"{SCRATCH}\"\n");
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::repositories(
            &config,
            "http://127.0.0.1:9",
            Arc::new(FakeTimer::new(0.5)),
            Some(HOST),
        ));
        assert_eq!(names(&checks), ["sapientpants/sf-scratch: policy"]);
        assert!(checks[0].ok);
        assert!(
            checks[0].text.starts_with("not read: "),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn without_a_host_triple_no_toolchain_is_found() {
        // The same as the host that holds everything, but for a build of no
        // triple of 4.4: only the toolchain fails.
        let scratch = Scratch::new("repo-no-triple");
        let key = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &key.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, &[]);
        fake.install(APP, &[SCRATCH], &[]);
        fake.commit(SCRATCH, &committed());
        let text = format!(
            "{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n{PRICE}\
             [[repository]]\nname = \"{SCRATCH}\"\n"
        );
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644))
            .1
            .unwrap();
        let checks = block_on(doctor::repositories(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
            None,
        ));
        assert!(failed(&checks).contains(&"sapientpants/sf-scratch: toolchain"));
        assert_eq!(
            checks[1].text,
            "this build has no host triple of 4.4, so no toolchain is found"
        );
    }
}

mod probes {
    //! The capability probe of each repository of the M2 row of CLI-1
    //! against `fake-github` (4.3, GH-3a): a missing label fails the check,
    //! a feature that is not found fails none, and a read that fails is
    //! sent with the bounds of the App check.

    use std::sync::Arc;

    use factory_core::engine::Timestamp;
    use factory_core::labels::LABELS;
    use factory_daemon::doctor::{self, Check};
    use factory_testkit::app_key::MadeUpKey;
    use factory_testkit::fake_github::{FakeGitHub, Refusal};
    use factory_testkit::timer::FakeTimer;

    use super::{MINIMAL, Scratch, block_on};

    const APP: u64 = 5_926_866;
    const SCRATCH: &str = "sapientpants/sf-scratch";
    const OTHER: &str = "sapientpants/sf-other";

    /// The checks of the scratch repository and of another, each holding
    /// `labels`, with `setup` made on the fake first, and the count of the
    /// queries that the fake was sent.
    fn probed(test: &str, labels: &[&str], setup: impl Fn(&FakeGitHub)) -> (Vec<Check>, usize) {
        let scratch = Scratch::new(test);
        let key = MadeUpKey::generate();
        let file = scratch.write("app-key.pem", &key.private_pem, 0o600);
        let fake = FakeGitHub::start().unwrap();
        fake.add_app(APP, "sf-scratch-app", &key, &[]);
        fake.install(APP, &[SCRATCH, OTHER], &[]);
        for repository in [SCRATCH, OTHER] {
            for label in labels {
                fake.add_label(repository, label);
            }
        }
        setup(&fake);
        let text = format!(
            "{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {file:?}\n\
             [[repository]]\nname = \"{SCRATCH}\"\n[[repository]]\nname = \"{OTHER}\"\n"
        );
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644));
        let config = config.1.unwrap_or_else(|| panic!("{:?}", config.0));
        let checks = block_on(doctor::probes(
            &config,
            fake.url(),
            Arc::new(FakeTimer::new(0.5)),
            Timestamp(0),
        ));
        let queries = fake
            .requests()
            .iter()
            .filter(|request| request.path == "/graphql")
            .count();
        (checks, queries)
    }

    #[test]
    fn each_repository_is_reported_with_each_feature_found_or_not() {
        let (checks, queries) = probed("every", &LABELS, |fake| {
            fake.offer_every_feature(OTHER);
        });
        let names: Vec<&str> = checks.iter().map(|check| check.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "sapientpants/sf-scratch: capability probe",
                "sapientpants/sf-other: capability probe",
            ]
        );
        assert!(checks.iter().all(|check| check.ok), "{checks:#?}");
        assert_eq!(
            checks[0].text,
            "every label of 5.2 is there; found: rulesets, issue types, sub-issues, issue \
             dependencies; not found: native merge queue, issue fields (each has a fallback, 4.3)"
        );
        assert_eq!(
            checks[1].text,
            "every label of 5.2 is there; found: rulesets, native merge queue, issue types, \
             issue fields, sub-issues, issue dependencies; not found: none (each has a \
             fallback, 4.3)"
        );
        assert_eq!(queries, 2);
    }

    #[test]
    fn a_feature_that_is_not_found_fails_no_check() {
        let (checks, _) = probed("none", &LABELS, |fake| fake.offer_no_feature(SCRATCH));
        assert!(checks[0].ok, "{checks:#?}");
        assert!(
            checks[0].text.ends_with(
                "found: none; not found: rulesets, native merge queue, issue types, \
                            issue fields, sub-issues, issue dependencies (each has a fallback, 4.3)"
            ),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn a_missing_label_fails_the_check_with_both_spellings_of_one_in_another_case() {
        let labels: Vec<&str> = LABELS
            .into_iter()
            .filter(|label| *label != "risk:low" && *label != "state:ready")
            .chain(["State:Ready"])
            .collect();
        let (checks, _) = probed("labels", &labels, |_| {});
        assert!(!checks[0].ok);
        assert!(
            checks[0].text.starts_with(
                "`state:ready` is missing: the repository has `State:Ready`, which differs \
                 only in letter case; `risk:low` is missing, and the factory claims no issue \
                 there (GH-3a); found: rulesets, "
            ),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn a_query_that_fails_fails_the_check_with_the_bounds_of_the_app_check() {
        let (checks, queries) = probed("fails", &LABELS, |fake| {
            for _ in 0..3 {
                fake.refuse_once("POST", "/graphql", &Refusal::new(502, &[], "Bad Gateway"));
            }
        });
        assert!(!checks[0].ok);
        assert!(
            checks[0].text.starts_with("the probe cannot be made: "),
            "{}",
            checks[0].text
        );
        // Three to the first repository, and one to the second.
        assert_eq!(queries, 4);
        assert!(checks[1].ok, "{checks:#?}");
    }

    #[test]
    fn without_github_the_probe_is_not_made_and_the_check_passes() {
        let scratch = Scratch::new("probe-without-github");
        let text = format!("{MINIMAL}[[repository]]\nname = \"{SCRATCH}\"\n");
        let config = doctor::config(&scratch.write("config.toml", &text, 0o644));
        let config = config.1.unwrap();
        let checks = block_on(doctor::probes(
            &config,
            "http://127.0.0.1:9",
            Arc::new(FakeTimer::new(0.5)),
            Timestamp(0),
        ));
        assert_eq!(checks.len(), 1);
        assert!(checks[0].ok);
        assert!(
            checks[0].text.starts_with("not made: "),
            "{}",
            checks[0].text
        );
    }

    #[test]
    fn a_key_that_cannot_be_read_fails_each_check_and_no_repository_makes_none() {
        let scratch = Scratch::new("probe-no-key");
        let missing = scratch.0.join("no-key.pem");
        let github = format!("{MINIMAL}[github]\napp_id = {APP}\nprivate_key_file = {missing:?}\n");
        let probes = |text: &str| {
            let config = doctor::config(&scratch.write("config.toml", text, 0o644));
            block_on(doctor::probes(
                &config.1.unwrap(),
                "http://127.0.0.1:9",
                Arc::new(FakeTimer::new(0.5)),
                Timestamp(0),
            ))
        };
        let checks = probes(&format!(
            "{github}[[repository]]\nname = \"{SCRATCH}\"\n[[repository]]\nname = \"{OTHER}\"\n"
        ));
        assert_eq!(checks.len(), 2);
        for check in &checks {
            assert!(!check.ok);
            assert!(
                check.text.starts_with("not made: cannot read "),
                "{}",
                check.text
            );
        }
        assert_eq!(probes(&github), []);
    }
}
