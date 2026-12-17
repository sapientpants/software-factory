//! `sf rebuild` as the binary `sf` runs it (8.4, step 4): without
//! `[github]` it reads nothing, says why on stderr and exits with a
//! failure, and creates no store.

use std::path::Path;

use factory_daemon::process::{Command, Line};

/// The binary under test.
const SF: &str = env!("CARGO_BIN_EXE_sf");

#[test]
fn without_github_rebuild_says_why_and_fails_and_creates_no_store() {
    let home = Path::new("/tmp").join(format!("sf-cli-rebuild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".config/sf")).unwrap();
    std::fs::write(
        home.join(".config/sf/config.toml"),
        format!(
            "schema_version = 1\ndata_dir = {:?}\n[sandbox]\nlevel = \"process\"\n",
            home.join("data")
        ),
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (code, stdout, stderr) = runtime.block_on(async {
        let mut command = Command::new(SF);
        command
            .args(["rebuild", "--json"])
            .env("HOME", &home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        let (sink, mut read) = tokio::io::duplex(1 << 16);
        let mut process = command.spawn(sink).await.unwrap();
        let mut stdout = String::new();
        while let Some(line) = process.next_line().await.unwrap() {
            if let Line::Text(text) = line {
                stdout.push_str(&text);
            }
        }
        let code = process.wait().await.unwrap().code();
        drop(process);
        let mut stderr = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut read, &mut stderr)
            .await
            .unwrap();
        (code, stdout, stderr)
    });
    let store = home.join("data").join("store.db");
    let created = store.exists();
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("sf rebuild: ") && stderr.contains("`[github]`"),
        "{stderr}"
    );
    assert!(!created);
}
