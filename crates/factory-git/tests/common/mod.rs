//! What the tests of `factory-git` share: scratch directories, the host's
//! `git`, and an upstream repository that stands in for GitHub.

#![allow(dead_code, reason = "each test file uses a part of it")]

use std::ffi::OsStr;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use factory_git::{Branch, GitCli, Oid};
use factory_proc::{Command, Line};
use factory_sandbox::{BoxFuture, ExecSpec, Level, SandboxInstance, SandboxRecord};

/// The longest that a test may take.
pub const LIMIT: Duration = Duration::from_secs(60);

/// Runs `test` on a runtime of its own, and fails it after [`LIMIT`].
pub fn within(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|error| panic!("{error}"));
    runtime.block_on(async {
        tokio::time::timeout(LIMIT, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {LIMIT:?}"));
    });
}

/// A fresh directory for one test, removed when the value is dropped.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(test: &str) -> Self {
        Self::below(&std::env::temp_dir(), test)
    }

    /// A fresh directory for one test below `dir`.
    pub fn below(dir: &Path, test: &str) -> Self {
        let path = dir.join(format!("sf-git-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap_or_else(|error| panic!("create {path:?}: {error}"));
        Self(
            path.canonicalize()
                .unwrap_or_else(|error| panic!("the scratch directory has a path: {error}")),
        )
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An instance that runs each command on the host as its spec says, with
/// the spec's environment alone: the stand-in for the sandbox instance of a
/// capture in the plain test run. The sandbox tests run the staging step in
/// an instance of the bubblewrap backend (DEV-2a).
#[derive(Default)]
pub struct OnTheHost {
    /// The spec of every command that the instance was asked for.
    pub specs: Mutex<Vec<ExecSpec>>,
    /// How many times every process of the instance was killed.
    pub kills: Mutex<usize>,
}

impl SandboxInstance for OnTheHost {
    fn record(&self) -> SandboxRecord {
        SandboxRecord {
            run: factory_core::engine::RunId(0),
            level: Level::None,
            tmp: PathBuf::from("/nonexistent"),
        }
    }

    fn command(&self, spec: &ExecSpec) -> Result<Command, factory_sandbox::Error> {
        self.specs
            .lock()
            .unwrap_or_else(|error| panic!("{error}"))
            .push(spec.clone());
        let mut command = Command::new(&spec.program);
        command.args(&spec.args).current_dir(&spec.dir);
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        Ok(command)
    }

    fn kill_all(&self) -> BoxFuture<'_, Result<(), factory_sandbox::Error>> {
        *self.kills.lock().unwrap_or_else(|error| panic!("{error}")) += 1;
        Box::pin(async { Ok(()) })
    }

    fn destroy(self: Box<Self>) -> BoxFuture<'static, Result<(), factory_sandbox::Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// The `git` of the test process's `PATH`: the host's.
pub fn program() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap_or_else(|| panic!("no git on PATH"))
}

/// The wrapper over the host's `git`.
pub fn cli() -> GitCli {
    GitCli::new(program())
}

pub fn main() -> Branch {
    Branch::new("main").unwrap_or_else(|error| panic!("{error}"))
}

/// Runs the host's `git` with `args` and an identity, outside the wrapper,
/// for what a test arranges, and returns stdout's lines.
pub async fn git(args: &[&OsStr]) -> Vec<String> {
    let mut command = Command::new(program());
    command
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_AUTHOR_DATE", "2026-11-27T12:00:00Z")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_DATE", "2026-11-27T12:00:00Z");
    let mut process = command
        .spawn(tokio::io::sink())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let mut lines = Vec::new();
    while let Some(line) = process
        .next_line()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
    {
        match line {
            Line::Text(text) => lines.push(text),
            other => panic!("git {args:?}: {other:?}"),
        }
    }
    let status = process
        .wait()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(status.success(), "git {args:?}: {status}");
    lines
}

/// `--git-dir=<dir>`.
pub fn git_dir(dir: &Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from("--git-dir=");
    arg.push(dir);
    arg
}

/// Whether the object `oid` can be read in the repository `dir`.
pub async fn has_object(dir: &Path, oid: &str) -> bool {
    let mut command = Command::new(program());
    command
        .arg(git_dir(dir))
        .args(["cat-file", "-e", oid])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    let mut process = command
        .spawn(tokio::io::sink())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    process
        .wait()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .success()
}

/// A repository that stands in for GitHub: a bare repository, filled from a
/// work tree of its own by [`Upstream::commit`].
pub struct Upstream {
    /// The bare repository that the host fetches from.
    pub bare: PathBuf,
    seed: PathBuf,
}

impl Upstream {
    /// An upstream with no commit, in `scratch`.
    pub async fn new(scratch: &Scratch) -> Self {
        let bare = scratch.join("upstream.git");
        let seed = scratch.join("seed");
        git(&[
            "init".as_ref(),
            "-q".as_ref(),
            "--bare".as_ref(),
            "-b".as_ref(),
            "main".as_ref(),
            bare.as_os_str(),
        ])
        .await;
        git(&[
            "init".as_ref(),
            "-q".as_ref(),
            "-b".as_ref(),
            "main".as_ref(),
            seed.as_os_str(),
        ])
        .await;
        Self { bare, seed }
    }

    /// Runs `git` in the seed, with its directory and work tree named.
    async fn seed(&self, args: &[&OsStr]) -> Vec<String> {
        let dir = git_dir(&self.seed.join(".git"));
        let mut tree = std::ffi::OsString::from("--work-tree=");
        tree.push(&self.seed);
        let mut all: Vec<&OsStr> = vec![dir.as_os_str(), tree.as_os_str()];
        all.extend_from_slice(args);
        git(&all).await
    }

    /// Commits `files` (path, bytes) on `branch` of the seed and pushes the
    /// branch to the upstream, and returns the commit. A file whose name ends
    /// in `.sh` is executable, and an ignore rule
    /// keeps no file out. A branch that the seed
    /// does not hold starts from `main`.
    pub async fn commit(&self, branch: &str, files: &[(&str, &[u8])]) -> String {
        let heads = self.seed.join(".git/refs/heads");
        if heads.join(branch).exists() {
            self.seed(&["checkout".as_ref(), "-q".as_ref(), branch.as_ref()])
                .await;
        } else if heads.join("main").exists() {
            self.seed(&[
                "checkout".as_ref(),
                "-q".as_ref(),
                "-b".as_ref(),
                branch.as_ref(),
                "main".as_ref(),
            ])
            .await;
        } else {
            self.seed(&[
                "checkout".as_ref(),
                "-q".as_ref(),
                "-B".as_ref(),
                branch.as_ref(),
            ])
            .await;
        }
        for (path, bytes) in files {
            let file = self.seed.join(path);
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent).unwrap_or_else(|error| panic!("{error}"));
            }
            fs::write(&file, bytes).unwrap_or_else(|error| panic!("{error}"));
            if path.ends_with(".sh") {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755))
                    .unwrap_or_else(|error| panic!("{error}"));
            }
        }
        self.seed(&[
            "-c".as_ref(),
            "core.autocrlf=false".as_ref(),
            "add".as_ref(),
            "-A".as_ref(),
            "--force".as_ref(),
        ])
        .await;
        self.seed(&[
            "commit".as_ref(),
            "-q".as_ref(),
            "--allow-empty".as_ref(),
            "-m".as_ref(),
            "change".as_ref(),
        ])
        .await;
        let refspec = format!("+refs/heads/{branch}:refs/heads/{branch}");
        self.seed(&[
            "push".as_ref(),
            "-q".as_ref(),
            self.bare.as_os_str(),
            refspec.as_ref(),
        ])
        .await;
        self.seed(&["rev-parse".as_ref(), "HEAD".as_ref()])
            .await
            .remove(0)
    }
}

/// The commit `oid` as an [`Oid`].
pub fn oid(oid: &str) -> Oid {
    Oid::parse(oid).unwrap_or_else(|error| panic!("{error}"))
}

/// Runs `script` with `/bin/sh -c`, with `args` as `$0` and on, and the
/// environment of [`git`], and returns stdout's lines: for a command that
/// reads a file on its stdin.
pub async fn sh(script: &str, args: &[&OsStr]) -> Vec<String> {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(script)
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    let mut process = command
        .spawn(tokio::io::sink())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let mut lines = Vec::new();
    while let Some(line) = process
        .next_line()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
    {
        match line {
            Line::Text(text) => lines.push(text),
            other => panic!("{script}: {other:?}"),
        }
    }
    let status = process
        .wait()
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(status.success(), "{script}: {status}");
    lines
}

/// Writes trees with real `git` into a bare repository, straight from their
/// entries, so that no file system has to hold their paths: two paths of
/// one fold, or a layout of a repository, on the Mac as on Linux. The index
/// it builds them in compares no letter case and composes nothing.
pub struct Forge {
    dir: PathBuf,
}

impl Forge {
    /// The forge of the bare repository `dir`, which exists.
    pub fn of(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
        }
    }

    /// A forge with a bare repository of its own at `dir`, with the objects
    /// of `host_git` behind it: what a staging git hands back is made there.
    pub async fn beside(dir: &Path, host_git: &Path) -> Self {
        git(&[
            "init".as_ref(),
            "-q".as_ref(),
            "--bare".as_ref(),
            "--template=".as_ref(),
            dir.as_os_str(),
        ])
        .await;
        fs::write(
            dir.join("objects/info/alternates"),
            format!("{}\n", host_git.join("objects").display()),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        Self::of(dir)
    }

    /// The blob of `bytes`, written to the repository.
    pub async fn blob(&self, bytes: &[u8]) -> String {
        let file = self.dir.join("forge-blob");
        fs::write(&file, bytes).unwrap_or_else(|error| panic!("{error}"));
        git(&[
            git_dir(&self.dir).as_os_str(),
            "hash-object".as_ref(),
            "-w".as_ref(),
            "--no-filters".as_ref(),
            file.as_os_str(),
        ])
        .await
        .remove(0)
    }

    /// The tree of `entries`, each a mode, a path and the bytes of its blob,
    /// with the trees that hold them.
    pub async fn tree(&self, entries: &[(&str, &str, &[u8])]) -> Oid {
        let mut info = String::new();
        for (mode, path, bytes) in entries {
            let blob = self.blob(bytes).await;
            info.push_str(&format!("{mode} {blob}\t{path}\n"));
        }
        let input = self.dir.join("forge-index-info");
        fs::write(&input, info).unwrap_or_else(|error| panic!("{error}"));
        let index = self.dir.join("forge-index");
        let _ = fs::remove_file(&index);
        let tree = sh(
            "GIT_INDEX_FILE=\"$2\" && export GIT_INDEX_FILE && \
             \"$0\" --git-dir=\"$1\" -c core.ignoreCase=false -c core.precomposeUnicode=false \
             update-index --add --index-info < \"$3\" && \
             \"$0\" --git-dir=\"$1\" write-tree",
            &[
                program().as_os_str(),
                self.dir.as_os_str(),
                index.as_os_str(),
                input.as_os_str(),
            ],
        )
        .await
        .remove(0);
        oid(&tree)
    }

    /// A pack of every object that `tree` reaches and the repository holds
    /// of its own, not through its alternate: what the staging git emits.
    pub async fn pack(&self, tree: &Oid) -> Vec<u8> {
        let input = self.dir.join("forge-revs");
        fs::write(&input, format!("{tree}\n")).unwrap_or_else(|error| panic!("{error}"));
        let base = self.dir.join("forge-pack");
        let name = sh(
            "\"$0\" --git-dir=\"$1\" pack-objects -q --revs --local \"$2\" < \"$3\"",
            &[
                program().as_os_str(),
                self.dir.as_os_str(),
                base.as_os_str(),
                input.as_os_str(),
            ],
        )
        .await
        .remove(0);
        fs::read(self.dir.join(format!("forge-pack-{name}.pack")))
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// The commit of `tree` with `parents`, as the upstream's identity.
    pub async fn commit(&self, tree: &Oid, parents: &[&Oid]) -> Oid {
        let mut args: Vec<std::ffi::OsString> = vec![
            git_dir(&self.dir),
            "commit-tree".into(),
            tree.as_str().into(),
        ];
        for parent in parents {
            args.extend(["-p".into(), parent.as_str().into()]);
        }
        args.extend(["-m".into(), "forged".into()]);
        let args: Vec<&OsStr> = args.iter().map(std::ffi::OsString::as_os_str).collect();
        oid(&git(&args).await.remove(0))
    }
}
