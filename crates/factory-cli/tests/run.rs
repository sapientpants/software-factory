//! `sf run` as the binary `sf` runs it (CLI-3): the report as data with
//! `--json`, and the exit status of a failure, for a target that is no issue
//! and for a token file whose value is too short (SEC-13), which ends the
//! command before the store lock; and `sf daemon`, which a short token ends
//! the same way.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of a test file, which clippy does not see as test code (19.3)"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use factory_daemon::process::{Command, Line};

/// The binary under test.
const SF: &str = env!("CARGO_BIN_EXE_sf");

/// A home directory for one test, removed when the value is dropped.
struct Home(PathBuf);

impl Home {
    fn new(test: &str) -> Self {
        let path = Path::new("/tmp").join(format!("sf-cli-run-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join(".config/sf")).unwrap();
        Self(path)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `sf` with `args` and `HOME` at `home`, and its exit code and stdout.
fn sf(home: &Path, args: &[&str]) -> (Option<i32>, String) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut command = Command::new(SF);
        command
            .args(args)
            .env("HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let mut process = command.spawn(tokio::io::sink()).await.unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            if let Line::Text(text) = line {
                stdout.push_str(&text);
                stdout.push('\n');
            }
        }
        (process.wait().await.unwrap().code(), stdout)
    })
}

fn report(stdout: &str) -> serde_json::Value {
    serde_json::from_str(stdout.trim()).unwrap_or_else(|error| panic!("{error}: {stdout}"))
}

#[test]
fn a_target_that_is_no_issue_is_refused_as_data() {
    let home = Home::new("target");
    let (code, stdout) = sf(&home.0, &["run", "--json", "sapientpants/sf-scratch"]);
    assert_eq!(code, Some(1));
    let report = report(&stdout);
    assert_eq!(report["ok"], false);
    assert_eq!(report["outcome"], "refused");
    assert!(
        report["error"].as_str().unwrap().contains("owner/repo#n"),
        "{report}"
    );
}

#[test]
fn a_short_token_ends_the_command_before_the_store_lock() {
    let home = Home::new("token");
    let token = home.0.join("token");
    std::fs::write(&token, "q7zXw\n").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let data = home.0.join("data");
    std::fs::write(
        home.0.join(".config/sf/config.toml"),
        format!(
            "schema_version = 1\ndata_dir = {data:?}\n\
             [credentials]\nsubscription_token_file = {token:?}\n\
             [sandbox]\nlevel = \"process\"\n"
        ),
    )
    .unwrap();
    let (code, stdout) = sf(&home.0, &["run", "--json", "sapientpants/sf-scratch#1"]);
    assert_eq!(code, Some(1));
    let report = report(&stdout);
    assert_eq!(report["outcome"], "refused");
    assert_eq!(report["target"], "sapientpants/sf-scratch#1");
    assert!(
        report["error"].as_str().unwrap().contains("5 bytes"),
        "{report}"
    );
    assert!(!stdout.contains("q7zXw"), "{stdout}");
    assert!(!data.exists());
}

/// `sf daemon` as the binary runs it: a token whose value is too short ends
/// it before the store lock, with a failure and the reason on stderr (SEC-13).
#[test]
fn a_daemon_with_a_short_token_fails_before_the_store_lock() {
    let home = Home::new("daemon-token");
    let token = home.0.join("token");
    std::fs::write(&token, "q7zXw\n").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let data = home.0.join("data");
    std::fs::write(
        home.0.join(".config/sf/config.toml"),
        format!(
            "schema_version = 1\ndata_dir = {data:?}\n\
             [credentials]\nsubscription_token_file = {token:?}\n\
             [sandbox]\nlevel = \"process\"\n"
        ),
    )
    .unwrap();
    let (code, stdout) = sf(&home.0, &["daemon"]);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(!data.exists());
}
