//! `sf status` as the binary `sf` runs it (CLI-2): where no daemon listens
//! on the socket of the data directory, because there is none or because a
//! killed daemon left it, the command says so and exits with a failure, as
//! text on stderr and with `--json` as a JSON object with an `error` on
//! stdout. It creates nothing in the data directory. So do `sf pause`,
//! `sf drain` and `sf resume` (13.7), and `sf cancel` and `sf retry`
//! (CLI-4).

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of a test file, which clippy does not see as test code (19.3)"
)]

use std::path::{Path, PathBuf};

use factory_daemon::process::{Command, Line};

/// The binary under test.
const SF: &str = env!("CARGO_BIN_EXE_sf");

/// A home directory for one test with an operator configuration whose data
/// directory is `data`, removed when the value is dropped.
struct Home(PathBuf);

impl Home {
    fn new(test: &str) -> Self {
        // Below `/tmp`: the path of a socket is short on every system.
        let path = Path::new("/tmp").join(format!("sf-cli-status-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join(".config/sf")).unwrap();
        std::fs::create_dir_all(path.join("data")).unwrap();
        std::fs::write(
            path.join(".config/sf/config.toml"),
            format!(
                "schema_version = 1\ndata_dir = {:?}\n[sandbox]\nlevel = \"process\"\n",
                path.join("data")
            ),
        )
        .unwrap();
        Self(path)
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `sf` with `args` and `HOME` at `home`: its exit code, stdout and
/// stderr.
fn sf(home: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut command = Command::new(SF);
        command
            .args(args)
            .env("HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let (sink, mut read) = tokio::io::duplex(1 << 16);
        let mut process = command.spawn(sink).await.unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            if let Line::Text(text) = line {
                stdout.push_str(&text);
                stdout.push('\n');
            }
        }
        let code = process.wait().await.unwrap().code();
        drop(process);
        let mut stderr = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut read, &mut stderr)
            .await
            .unwrap();
        (code, stdout, stderr)
    })
}

/// The names in the data directory of `home`.
fn names(home: &Home) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(home.data())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn where_no_daemon_listens_status_says_so_and_fails() {
    let home = Home::new("none");
    let (code, stdout, stderr) = sf(&home.0, &["status"]);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("sf status: no daemon listens on the socket ")
            && stderr.contains("sf.sock")
            && stderr.contains("asks the daemon alone (CLI-2)"),
        "{stderr}"
    );
    assert!(names(&home).is_empty(), "{:?}", names(&home));

    let (code, stdout, _) = sf(&home.0, &["status", "--json"]);
    assert_eq!(code, Some(1));
    let answer: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .starts_with("no daemon listens on the socket "),
        "{answer}"
    );
}

#[test]
fn a_socket_that_a_killed_daemon_left_is_no_daemon() {
    let home = Home::new("left");
    // Bound and closed: the file stays, and nothing listens on it.
    drop(std::os::unix::net::UnixListener::bind(home.data().join("sf.sock")).unwrap());
    let (code, _, stderr) = sf(&home.0, &["status"]);
    assert_eq!(code, Some(1));
    assert!(
        stderr.starts_with("sf status: no daemon listens on the socket "),
        "{stderr}"
    );
    assert_eq!(names(&home), ["sf.sock"]);
}

/// 13.7, CLI-2: `sf pause`, `sf drain` and `sf resume` send their request
/// to the daemon alone. Where none listens, each says so and that dispatch
/// is not changed, and exits with a failure; with `--json` as an object
/// with an `error`. Each creates nothing in the data directory.
#[test]
fn where_no_daemon_listens_the_kill_switch_says_so_and_fails() {
    let home = Home::new("switch");
    for command in ["pause", "drain", "resume"] {
        let (code, stdout, stderr) = sf(&home.0, &[command]);
        assert_eq!(code, Some(1), "{command}");
        assert_eq!(stdout, "", "{command}");
        assert!(
            stderr.starts_with(&format!("sf {command}: no daemon listens on the socket "))
                && stderr.contains(&format!(
                    "so dispatch is not changed: `sf {command}` asks the daemon alone (CLI-2)"
                )),
            "{stderr}"
        );

        let (code, stdout, _) = sf(&home.0, &[command, "--json"]);
        assert_eq!(code, Some(1), "{command}");
        let answer: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .starts_with("no daemon listens on the socket "),
            "{answer}"
        );
    }
    assert!(names(&home).is_empty(), "{:?}", names(&home));
}

/// CLI-4: `sf cancel` and `sf retry` hand their request to the daemon
/// alone. Where none listens, each says so and that the run is not changed,
/// and exits with a failure; with `--json` as an object with an `error`. A
/// run id that is none is refused before the socket is asked. Each creates
/// nothing in the data directory.
#[test]
fn where_no_daemon_listens_cancel_and_retry_say_so_and_fail() {
    let home = Home::new("asks");
    let run = "0193d1c2-0000-7000-8000-000000000001";
    for (command, not) in [("cancel", "cancelled"), ("retry", "retried")] {
        let (code, stdout, stderr) = sf(&home.0, &[command, run]);
        assert_eq!(code, Some(1), "{command}");
        assert_eq!(stdout, "", "{command}");
        assert!(
            stderr.starts_with(&format!("sf {command}: no daemon listens on the socket "))
                && stderr.contains(&format!(
                    "so the run is not {not}: `sf {command}` asks the daemon alone (CLI-2)"
                )),
            "{stderr}"
        );
        let (code, stdout, _) = sf(&home.0, &[command, run, "--json"]);
        assert_eq!(code, Some(1), "{command}");
        let answer: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .starts_with("no daemon listens on the socket "),
            "{answer}"
        );
        let (code, _, stderr) = sf(&home.0, &[command, "nine"]);
        assert_eq!(code, Some(1), "{command}");
        assert_eq!(
            stderr,
            format!("sf {command}: `nine` is no run id (CLI-2)\n")
        );
    }
    assert!(names(&home).is_empty(), "{:?}", names(&home));
}
