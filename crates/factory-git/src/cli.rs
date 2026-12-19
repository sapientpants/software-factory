//! The wrapper over the `git` CLI (WS-8): every git command of the host runs
//! here, through `factory-proc`.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use factory_proc::{Command, Line};
use factory_sandbox::{ExecSpec, SandboxInstance};
use std::process::ExitStatus;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};

use crate::capture::{Candidate, CaptureDirs, Captured, LISTING_CAP, Limits, Rejection, Trees};
use crate::credential::{Credential, helper};
use crate::diff::Change;
use crate::names::{Branch, Oid, Remote, absolute};
use crate::tree::Tree as Listing;
use crate::{Error, Git};
use factory_core::integrity::Entry;

/// The empty tree, the attribute source of every command that moves content
/// between a tree and a directory (WS-11).
pub(crate) const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The environment of every git command (AG-11), beside which a command of
/// capture, ingest, the commit or the export sets only the variables of P-7
/// that name its index, object directories and identity: no
/// system or global configuration and no system attributes, no prompt, no
/// optional lock, no replace object and no lazy fetch (P-7).
const ENVIRONMENT: [(&str, &str); 10] = [
    ("PATH", "/usr/bin:/bin"),
    ("HOME", "/nonexistent"),
    ("LC_ALL", "C"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
];

/// The settings that every git command is given on its command line: a bare
/// repository is used only where the command names it (WS-15), and no hook
/// and no fsmonitor runs.
const SETTINGS: [&str; 3] = [
    "safe.bareRepository=explicit",
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
];

/// The most bytes of a command's stderr that an error keeps.
const STDERR_CAP: usize = 16 * 1024;

/// The `git` CLI of the host, at the path of its program.
///
/// Every command names its repository, with `--git-dir` or with the path that
/// `init` and `clone` take, and runs in `/`, so none finds a repository from
/// its working directory (WS-8). Every path it is given is absolute.
///
/// Fetches into a mirror are serialised by the mirror's path as it is given,
/// across this value and its clones: the daemon holds one, and derives each
/// mirror's path from ids (WS-2), so one mirror has one path.
#[derive(Debug, Clone)]
pub struct GitCli {
    program: PathBuf,
    mirrors: Locks,
    /// The binary `sf`, whose hidden subcommand is the credential helper of
    /// a command that is given a credential (13.5).
    helper: Option<PathBuf>,
}

impl GitCli {
    /// The `git` at `program`, an absolute path.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            mirrors: Locks::default(),
            helper: None,
        }
    }

    /// The same `git`, with the binary `sf` at `sf` as the credential helper
    /// of each command that is given a credential ([`crate::credential`]).
    /// Without one, such a command offers git no credential.
    #[must_use]
    pub fn with_credential_helper(mut self, sf: impl Into<PathBuf>) -> Self {
        self.helper = Some(sf.into());
        self
    }

    /// Runs `git` with `args` after the common settings, with `credential`
    /// offered through the helper (13.5), on the host: its output, which the
    /// caller reads. The answer of the helper goes into a pipe whose reading
    /// end the command alone inherits.
    async fn with_credential(
        &self,
        args: &[&OsStr],
        credential: &Credential,
    ) -> Result<Output, Error> {
        let mut command = Command::new(&self.program);
        for setting in SETTINGS {
            command.arg("-c").arg(setting);
        }
        if let Some(sf) = &self.helper {
            let (reader, mut writer) = std::io::pipe()?;
            // A pipe holds far more than an answer before it blocks.
            std::io::Write::write_all(&mut writer, &credential.answer())?;
            drop(writer);
            let fd = command.pass_fd(reader.into());
            // The empty value clears any helper before it (git-config(1)).
            command
                .arg("-c")
                .arg("credential.helper=")
                .arg("-c")
                .arg(option("credential.helper=", helper(sf, fd)));
        }
        command.args(args).current_dir("/");
        for (key, value) in ENVIRONMENT {
            command.env(key, value);
        }
        raw(command, describe(args), None, LISTING_CAP).await
    }

    /// Runs `git` with `args` after the common settings, and returns the
    /// lines of its stdout.
    pub(crate) async fn run(&self, args: &[&OsStr]) -> Result<Vec<String>, Error> {
        let mut command = Command::new(&self.program);
        for setting in SETTINGS {
            command.arg("-c").arg(setting);
        }
        command.args(args).current_dir("/");
        for (key, value) in ENVIRONMENT {
            command.env(key, value);
        }
        let name = describe(args);
        // Stderr is read beside the output, so that a full pipe never holds
        // the process up. The process holds the other end of the pipe, and
        // the read ends when the process is dropped.
        let (reader, writer) = tokio::io::duplex(8192);
        let output = async move {
            let mut process = command.spawn(writer).await?;
            let mut lines = Vec::new();
            let mut unreadable = None;
            while let Some(line) = process.next_line().await? {
                match line {
                    Line::Text(text) => lines.push(text),
                    Line::TooLong => unreadable = Some("a line longer than the cap"),
                    Line::NotUtf8 | Line::Bytes(_) => {
                        unreadable = Some("a line that is no UTF-8");
                    }
                }
            }
            let status = process.wait().await?;
            Ok::<_, Error>((lines, unreadable, status))
        };
        let (output, stderr) = tokio::join!(output, capture(reader));
        let (lines, unreadable, status) = output?;
        if !status.success() {
            return Err(Error::Failed {
                command: name,
                status,
                stderr,
            });
        }
        match unreadable {
            Some(reason) => Err(Error::Output {
                command: name,
                reason: reason.to_owned(),
            }),
            None => Ok(lines),
        }
    }

    /// Runs `git --git-dir=<repository>` with `args`.
    pub(crate) async fn run_in(
        &self,
        repository: &Path,
        args: &[&OsStr],
    ) -> Result<Vec<String>, Error> {
        let dir = option("--git-dir=", absolute(repository)?);
        let mut all = vec![dir.as_os_str()];
        all.extend_from_slice(args);
        self.run(&all).await
    }

    /// Runs `git` with `args` after the common settings, with the variables
    /// of `env` beside those of every command, `stdin` written to its stdin,
    /// and its stdout read as bytes, at most `cap` of them. It fails only
    /// where the process cannot be started or read: the caller reads the
    /// status.
    pub(crate) async fn raw(
        &self,
        args: &[&OsStr],
        env: &[(&str, &OsStr)],
        stdin: Option<&[u8]>,
        cap: usize,
    ) -> Result<Output, Error> {
        let mut command = Command::new(&self.program);
        for setting in SETTINGS {
            command.arg("-c").arg(setting);
        }
        command.args(args).current_dir("/");
        for (key, value) in ENVIRONMENT {
            command.env(key, value);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        raw(command, describe(args), stdin, cap).await
    }

    /// The command of `git` with `args`, run as [`GitCli::raw`] runs it, with
    /// each chunk of its stdout given to `sink` as it is read and none kept.
    ///
    /// # Errors
    ///
    /// Where the process cannot be started or read, or it fails.
    pub(crate) async fn streamed(
        &self,
        args: &[&OsStr],
        sink: impl FnMut(&[u8]),
    ) -> Result<(), Error> {
        let mut command = Command::new(&self.program);
        for setting in SETTINGS {
            command.arg("-c").arg(setting);
        }
        command.args(args).current_dir("/");
        for (key, value) in ENVIRONMENT {
            command.env(key, value);
        }
        let (status, stderr) = streamed(command, None, sink).await?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Failed {
                command: describe(args),
                status,
                stderr,
            })
        }
    }

    /// The command of `git` with `args`, as [`GitCli::raw`] runs it on the
    /// host, for a sandbox instance to run: the program, the common settings
    /// and `args`, the environment of every command, and `/` as its
    /// directory (WS-8).
    pub(crate) fn spec(&self, args: &[&OsStr]) -> ExecSpec {
        let mut all: Vec<OsString> = Vec::with_capacity(SETTINGS.len() * 2 + args.len());
        for setting in SETTINGS {
            all.extend(["-c".into(), setting.into()]);
        }
        all.extend(args.iter().map(|arg| arg.to_os_string()));
        let mut spec = ExecSpec::new(&self.program, all, "/");
        for (key, value) in ENVIRONMENT {
            spec = spec.with_env(key, value);
        }
        spec
    }

    /// Runs `git` with `args` in `instance`, as [`GitCli::raw`] runs it on
    /// the host.
    pub(crate) async fn raw_in(
        &self,
        instance: &dyn SandboxInstance,
        args: &[&OsStr],
        stdin: Option<&[u8]>,
        cap: usize,
    ) -> Result<Output, Error> {
        let command = instance.command(&self.spec(args))?;
        raw(command, describe(args), stdin, cap).await
    }
}

/// Runs `command`, named `name` in an error, with `stdin` written to its
/// stdin and its stdout read as bytes, at most `cap` of them. It fails only
/// where the process cannot be started or read: the caller reads the status.
async fn raw(
    command: Command,
    name: String,
    stdin: Option<&[u8]>,
    cap: usize,
) -> Result<Output, Error> {
    let mut stdout = Vec::new();
    let mut overflow = false;
    // The first `cap` bytes are kept, and the rest read and discarded.
    let (status, stderr) = streamed(command, stdin, |chunk| {
        let room = cap.saturating_sub(stdout.len());
        if chunk.len() > room {
            overflow = true;
        }
        stdout.extend_from_slice(chunk.get(..room).unwrap_or(chunk));
    })
    .await?;
    Ok(Output {
        command: name,
        status,
        stdout,
        overflow,
        stderr,
    })
}

/// Runs `command` with `stdin` written to its stdin, and gives each chunk
/// of its stdout to `sink` as it is read, so that no output is held whole.
/// It fails only where the process cannot be started or read: the caller
/// reads the status, which it returns with the start of stderr.
async fn streamed(
    mut command: Command,
    stdin: Option<&[u8]>,
    mut sink: impl FnMut(&[u8]),
) -> Result<(ExitStatus, String), Error> {
    command.raw_stdout();
    if stdin.is_some() {
        command.stdin_piped();
    }
    let (reader, writer) = tokio::io::duplex(8192);
    let output = async move {
        let mut process = command.spawn(writer).await?;
        let pipe = process.take_stdin();
        let feed = async move {
            if let (Some(mut pipe), Some(bytes)) = (pipe, stdin) {
                // A command may exit before it reads all of stdin: its
                // status says what came of it.
                let _ = pipe.write_all(bytes).await;
            }
        };
        let read = async {
            while let Some(line) = process.next_line().await? {
                if let Line::Bytes(chunk) = line {
                    sink(&chunk);
                }
            }
            process.wait().await.map_err(Error::from)
        };
        let ((), read) = tokio::join!(feed, read);
        read
    };
    let (status, stderr) = tokio::join!(output, capture(reader));
    Ok((status?, stderr))
}

impl Git for GitCli {
    async fn fetch_mirror(&self, mirror: &Path, remote: &Remote) -> Result<(), Error> {
        absolute(mirror)?;
        let lock = self.mirrors.of(mirror);
        let _serialised = lock.lock().await;
        if !mirror.join("HEAD").exists() {
            self.run(&[
                "init".as_ref(),
                "-q".as_ref(),
                "--bare".as_ref(),
                "--template=".as_ref(),
                mirror.as_os_str(),
            ])
            .await?;
        }
        self.run_in(
            mirror,
            &[
                "fetch".as_ref(),
                "-q".as_ref(),
                "--prune".as_ref(),
                "--no-tags".as_ref(),
                "--".as_ref(),
                remote.as_os_str(),
                "+refs/heads/*:refs/heads/*".as_ref(),
            ],
        )
        .await?;
        Ok(())
    }

    async fn fetch_database(&self, clone: &Path, remote: &Remote) -> Result<(), Error> {
        absolute(clone)?;
        let git_dir = clone.join(".git");
        if !git_dir.exists() {
            // The clone is made beside its place and moved there whole, so
            // that one cut off leaves nothing that looks like a clone.
            let mut partial = clone.as_os_str().to_owned();
            partial.push(".partial");
            let partial = PathBuf::from(partial);
            remove_dir(&partial)?;
            // `--no-local`, so that a remote on this host is fetched one
            // commit deep as well.
            let cloned = self
                .run(&[
                    "clone".as_ref(),
                    "-q".as_ref(),
                    "--depth=1".as_ref(),
                    "--no-local".as_ref(),
                    "--no-tags".as_ref(),
                    "--template=".as_ref(),
                    "--".as_ref(),
                    remote.as_os_str(),
                    partial.as_os_str(),
                ])
                .await;
            if let Err(error) = cloned {
                remove_dir(&partial)?;
                return Err(error);
            }
            remove_dir(clone)?;
            std::fs::rename(&partial, clone)?;
            return Ok(());
        }
        self.run_in(
            &git_dir,
            &[
                "fetch".as_ref(),
                "-q".as_ref(),
                "--depth=1".as_ref(),
                "--no-tags".as_ref(),
                "--".as_ref(),
                remote.as_os_str(),
                "HEAD".as_ref(),
            ],
        )
        .await?;
        let work_tree = option("--work-tree=", clone);
        self.run_in(
            &git_dir,
            &[
                work_tree.as_os_str(),
                "reset".as_ref(),
                "-q".as_ref(),
                "--hard".as_ref(),
                "FETCH_HEAD".as_ref(),
            ],
        )
        .await?;
        Ok(())
    }

    async fn branch_head(&self, repository: &Path, branch: &Branch) -> Result<Oid, Error> {
        let revision = format!("{}^{{commit}}", branch.full());
        let lines = self
            .run_in(
                repository,
                &[
                    "rev-parse".as_ref(),
                    "--verify".as_ref(),
                    "--end-of-options".as_ref(),
                    revision.as_ref(),
                ],
            )
            .await?;
        one_oid("git rev-parse", &lines)
    }

    async fn create_host_repository(
        &self,
        mirror: &Path,
        default: &Branch,
        host_git: &Path,
    ) -> Result<(), Error> {
        self.clone_branch("--bare", mirror, default, host_git)
            .await?;
        self.remove_origin(host_git).await
    }

    async fn fetch_into_host(
        &self,
        host_git: &Path,
        mirror: &Path,
        branches: &[Branch],
    ) -> Result<(), Error> {
        let refspecs: Vec<String> = branches
            .iter()
            .map(|branch| format!("+{0}:{0}", branch.full()))
            .collect();
        let mut args: Vec<&OsStr> = vec![
            "fetch".as_ref(),
            "-q".as_ref(),
            "--no-tags".as_ref(),
            "--".as_ref(),
            absolute(mirror)?.as_os_str(),
        ];
        args.extend(refspecs.iter().map(OsStr::new));
        self.run_in(host_git, &args).await?;
        Ok(())
    }

    async fn create_workspace(
        &self,
        source: &Path,
        branch: &Branch,
        base: &Oid,
        workspace: &Path,
    ) -> Result<(), Error> {
        self.clone_branch("--no-checkout", source, branch, workspace)
            .await?;
        let git_dir = option("--git-dir=", workspace.join(".git"));
        let work_tree = option("--work-tree=", workspace);
        let attributes = format!("--attr-source={EMPTY_TREE}");
        self.run(&[
            git_dir.as_os_str(),
            work_tree.as_os_str(),
            attributes.as_ref(),
            "checkout".as_ref(),
            "-q".as_ref(),
            "--detach".as_ref(),
            base.as_str().as_ref(),
        ])
        .await?;
        self.remove_origin(&workspace.join(".git")).await
    }

    async fn create_workspace_at(
        &self,
        host_git: &Path,
        commit: &Oid,
        workspace: &Path,
    ) -> Result<(), Error> {
        absolute(workspace)?;
        let branch = Branch::new(&format!("sf/workspace/{commit}"))?;
        let full = branch.full();
        // A ref of this name that an interrupted creation left behind names
        // the same commit, and is written over.
        self.run_in(
            host_git,
            &[
                "update-ref".as_ref(),
                "--no-deref".as_ref(),
                full.as_ref(),
                commit.as_str().as_ref(),
            ],
        )
        .await?;
        let created = self
            .create_workspace(host_git, &branch, commit, workspace)
            .await;
        let deleted = self.delete_ref(host_git, &full).await;
        created?;
        deleted?;
        self.delete_ref(&workspace.join(".git"), &full).await
    }

    async fn tree_of(&self, repository: &Path, commit: &Oid) -> Result<Oid, Error> {
        GitCli::tree_of(self, repository, commit).await
    }

    async fn listing(&self, repository: &Path, commit: &Oid) -> Result<Listing, Error> {
        let dir = option("--git-dir=", absolute(repository)?);
        self.entries(&dir, &[], commit).await
    }

    async fn read_blob(&self, repository: &Path, blob: &Oid) -> Result<Vec<u8>, Error> {
        let dir = option("--git-dir=", absolute(repository)?);
        let args: [&OsStr; 4] = [
            dir.as_os_str(),
            "cat-file".as_ref(),
            "blob".as_ref(),
            blob.as_str().as_ref(),
        ];
        Ok(self
            .raw(&args, &[], None, LISTING_CAP)
            .await?
            .checked()?
            .stdout)
    }

    async fn commit_message(&self, repository: &Path, commit: &Oid) -> Result<Vec<u8>, Error> {
        let dir = option("--git-dir=", absolute(repository)?);
        let args: [&OsStr; 4] = [
            dir.as_os_str(),
            "cat-file".as_ref(),
            "commit".as_ref(),
            commit.as_str().as_ref(),
        ];
        let object = self
            .raw(&args, &[], None, LISTING_CAP)
            .await?
            .checked()?
            .stdout;
        // The header ends at the first blank line; a commit without a
        // message has none.
        Ok(object
            .windows(2)
            .position(|pair| pair == b"\n\n")
            .and_then(|at| object.get(at + 2..))
            .map(<[u8]>::to_vec)
            .unwrap_or_default())
    }

    async fn capture(
        &self,
        dirs: CaptureDirs<'_>,
        trees: Trees<'_>,
        subject: &str,
        limits: Limits,
        instance: &dyn SandboxInstance,
    ) -> Result<Captured, Error> {
        GitCli::capture(self, dirs, trees, subject, limits, instance).await
    }

    async fn ingest(
        &self,
        host_git: &Path,
        ingest: &Path,
        trees: Trees<'_>,
        tree: &[u8],
        pack: &[u8],
        limits: Limits,
    ) -> Result<Captured, Error> {
        GitCli::ingest(self, host_git, ingest, trees, tree, pack, limits).await
    }

    async fn commit_candidate(
        &self,
        host_git: &Path,
        candidate: &Candidate<'_>,
    ) -> Result<Oid, Error> {
        GitCli::commit_candidate(self, host_git, candidate).await
    }

    async fn diff(&self, host_git: &Path, from: &Oid, to: &Oid) -> Result<Vec<Change>, Error> {
        GitCli::diff(self, host_git, from, to).await
    }

    async fn patch(&self, host_git: &Path, from: &Oid, to: &Oid) -> Result<Vec<u8>, Error> {
        GitCli::patch(self, host_git, from, to).await
    }

    async fn integrity_entries(
        &self,
        host_git: &Path,
        base: &Oid,
        candidate: &Oid,
    ) -> Result<Vec<Entry>, Error> {
        GitCli::integrity_entries(self, host_git, base, candidate).await
    }

    async fn export(&self, host_git: &Path, candidate: &Oid, export: &Path) -> Result<(), Error> {
        GitCli::export(self, host_git, candidate, export).await
    }

    async fn test_merge(
        &self,
        host_git: &Path,
        head: &Oid,
        onto: &Oid,
    ) -> Result<crate::TestMerge, Error> {
        GitCli::test_merge(self, host_git, head, onto).await
    }

    async fn remote_head(
        &self,
        remote: &Remote,
        branch: &Branch,
        credential: &Credential,
    ) -> Result<Option<Oid>, Error> {
        let full = branch.full();
        let args: [&OsStr; 3] = ["ls-remote".as_ref(), remote.as_os_str(), full.as_ref()];
        let output = self.with_credential(&args, credential).await?.checked()?;
        let text = String::from_utf8(output.stdout).map_err(|_| Error::Output {
            command: "git ls-remote".to_owned(),
            reason: "a line that is no UTF-8".to_owned(),
        })?;
        // A pattern matches the end of a ref's name, so another ref may be
        // listed: the one of exactly this name is read.
        let mut head = None;
        for line in text.lines() {
            match line.split_once('\t') {
                Some((oid, name)) if name == full => head = Some(Oid::parse(oid)?),
                Some(_) => {}
                None => {
                    return Err(Error::Output {
                        command: "git ls-remote".to_owned(),
                        reason: format!("a line that names no ref: {line:?}"),
                    });
                }
            }
        }
        Ok(head)
    }

    async fn push(
        &self,
        host_git: &Path,
        remote: &Remote,
        commit: &Oid,
        branch: &Branch,
        credential: &Credential,
    ) -> Result<(), Error> {
        let dir = option("--git-dir=", absolute(host_git)?);
        let refspec = format!("{commit}:{}", branch.full());
        let args: [&OsStr; 6] = [
            dir.as_os_str(),
            "push".as_ref(),
            "--porcelain".as_ref(),
            "--no-verify".as_ref(),
            remote.as_os_str(),
            refspec.as_ref(),
        ];
        let output = self.with_credential(&args, credential).await?;
        if output.status.success() && !output.overflow {
            return Ok(());
        }
        Err(refused(output))
    }
}

/// The failure of a push that did not succeed: GitHub's refusal, a remote
/// head that is no ancestor of the commit, or a push that did not reach the
/// remote.
fn refused(output: Output) -> Error {
    // `--porcelain` gives the ref a line that starts with `!` where it was
    // not updated, with git's word for why between brackets.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .find(|line| line.starts_with('!'))
        .map(str::to_owned);
    match line {
        // GH-22: a refusal of the remote, which names its rule in the lines
        // that git prints from it.
        Some(line) if line.contains("[remote rejected]") => {
            let mut lines: Vec<String> = output
                .stderr
                .lines()
                .filter_map(|line| line.strip_prefix("remote:"))
                .map(|line| line.trim().to_owned())
                .filter(|line| !line.is_empty())
                .collect();
            lines.push(line.replace('\t', " "));
            Error::PushRefused { lines }
        }
        Some(line) if line.contains("[rejected]") => Error::NotFastForward,
        _ => Error::Failed {
            command: output.command,
            status: output.status,
            stderr: output.stderr,
        },
    }
}

impl GitCli {
    /// Clones `branch` alone of `source` into `target` by git's transport,
    /// with an object store of its own, no tag and no template: as a bare
    /// repository (`--bare`, WS-10) or with no checkout (`--no-checkout`,
    /// WS-1).
    async fn clone_branch(
        &self,
        kind: &str,
        source: &Path,
        branch: &Branch,
        target: &Path,
    ) -> Result<(), Error> {
        self.run(&[
            "clone".as_ref(),
            "-q".as_ref(),
            kind.as_ref(),
            "--no-local".as_ref(),
            "--single-branch".as_ref(),
            "--no-tags".as_ref(),
            "--template=".as_ref(),
            "--branch".as_ref(),
            branch.as_str().as_ref(),
            "--".as_ref(),
            absolute(source)?.as_os_str(),
            absolute(target)?.as_os_str(),
        ])
        .await?;
        Ok(())
    }

    /// Deletes the ref `full` of `repository`.
    async fn delete_ref(&self, repository: &Path, full: &str) -> Result<(), Error> {
        self.run_in(
            repository,
            &[
                "update-ref".as_ref(),
                "--no-deref".as_ref(),
                "-d".as_ref(),
                full.as_ref(),
            ],
        )
        .await?;
        Ok(())
    }

    /// Removes the remote `origin` that a clone left in `repository`.
    async fn remove_origin(&self, repository: &Path) -> Result<(), Error> {
        self.run_in(
            repository,
            &["remote".as_ref(), "remove".as_ref(), "origin".as_ref()],
        )
        .await?;
        Ok(())
    }
}

/// Removes the directory `dir` and what it holds, where it exists.
fn remove_dir(dir: &Path) -> Result<(), Error> {
    if std::fs::symlink_metadata(dir).is_ok() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// What a command of [`GitCli::raw`] left.
#[derive(Debug)]
pub(crate) struct Output {
    /// The command, by its subcommand.
    pub(crate) command: String,
    pub(crate) status: ExitStatus,
    /// Its stdout, up to the cap.
    pub(crate) stdout: Vec<u8>,
    /// Whether stdout held more than the cap, of which it keeps the first.
    pub(crate) overflow: bool,
    /// The start of its stderr.
    pub(crate) stderr: String,
}

impl Output {
    /// The output of a command that succeeded, or its failure as an error.
    pub(crate) fn checked(self) -> Result<Self, Error> {
        if self.overflow {
            Err(Error::Output {
                command: self.command,
                reason: "more than the cap".to_owned(),
            })
        } else {
            self.succeeded()
        }
    }

    /// The output of a command that succeeded, its stdout cut at the cap
    /// where it held more, or its failure as an error.
    pub(crate) fn succeeded(self) -> Result<Self, Error> {
        if self.status.success() {
            Ok(self)
        } else {
            Err(Error::Failed {
                command: self.command,
                status: self.status,
                stderr: self.stderr,
            })
        }
    }

    /// The output of a command of the staging git that succeeded, or its
    /// failure as a rejection (9.4 step 2).
    pub(crate) fn staged(self) -> Result<Self, Rejection> {
        if self.status.success() && !self.overflow {
            Ok(self)
        } else {
            Err(Rejection::Staging {
                command: self.command,
                stderr: if self.overflow {
                    "more than the cap".to_owned()
                } else {
                    self.stderr
                },
            })
        }
    }
}

/// The one object name of a command's output.
pub(crate) fn one_oid(command: &str, lines: &[String]) -> Result<Oid, Error> {
    match lines {
        [line] => Oid::parse(line),
        _ => Err(Error::Output {
            command: command.to_owned(),
            reason: format!("{} lines where one object name was expected", lines.len()),
        }),
    }
}

/// `<name><value>`, as one argument.
pub(crate) fn option(name: &str, value: impl AsRef<OsStr>) -> OsString {
    let mut arg = OsString::from(name);
    arg.push(value);
    arg
}

/// `git <subcommand>`, the name of a command in an error: its first argument
/// that is no option. A URL or a path is never in it.
fn describe(args: &[&OsStr]) -> String {
    let subcommand = args
        .iter()
        .find(|arg| !arg.to_string_lossy().starts_with('-'))
        .map(|arg| arg.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("git {subcommand}")
}

/// One lock for each mirror, by its path, so that fetches into one mirror
/// run one at a time and fetches into two run side by side (WS-8).
#[derive(Debug, Clone, Default)]
struct Locks(Arc<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>>);

impl Locks {
    fn of(&self, path: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(path.to_owned()).or_default())
    }
}

/// The first [`STDERR_CAP`] bytes that `reader` gives, as text without the
/// white space at its end. What comes after them is read and discarded, and
/// a failed read ends the text where it failed.
async fn capture(reader: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut limited = reader.take(STDERR_CAP as u64);
    let _ = limited.read_to_end(&mut kept).await;
    let _ = tokio::io::copy(&mut limited.into_inner(), &mut tokio::io::sink()).await;
    String::from_utf8_lossy(&kept).trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::PathBuf;

    use super::{GitCli, Output, describe, refused};
    use crate::Error;

    fn cli() -> GitCli {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let program: PathBuf = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|git| git.is_file())
            .unwrap();
        GitCli::new(program)
    }

    /// Runs `test` on a runtime of its own, and fails it after 30 s.
    fn within(test: impl Future<Output = ()>) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(30), test)
                .await
                .unwrap();
        });
    }

    #[test]
    fn every_command_uses_a_bare_repository_only_where_it_names_it() {
        within(async {
            for (key, value) in [
                ("safe.bareRepository", "explicit"),
                ("core.hooksPath", "/dev/null"),
                ("core.fsmonitor", "false"),
            ] {
                let lines = cli()
                    .run(&["config".as_ref(), "--get".as_ref(), key.as_ref()])
                    .await
                    .unwrap();
                assert_eq!(lines, [value], "{key}");
            }
        });
    }

    #[test]
    fn a_command_reads_no_configuration_of_the_host_and_finds_no_repository() {
        within(async {
            // No system or global file: `--show-origin` lists only the
            // command line.
            let lines = cli()
                .run(&[
                    "config".as_ref(),
                    "--list".as_ref(),
                    "--show-origin".as_ref(),
                ])
                .await
                .unwrap();
            assert!(
                lines.iter().all(|line| line.starts_with("command line:")),
                "{lines:?}"
            );
            let error = cli()
                .run(&["rev-parse".as_ref(), "--git-dir".as_ref()])
                .await;
            assert!(error.is_err());
        });
    }

    #[test]
    fn a_failed_command_carries_the_start_of_its_stderr() {
        within(async {
            let error = cli()
                .run(&["rev-parse".as_ref(), "--git-dir".as_ref()])
                .await
                .unwrap_err();
            let Error::Failed { stderr, .. } = error else {
                panic!("{error}");
            };
            assert!(
                stderr.starts_with("fatal: not a git repository"),
                "{stderr}"
            );

            // git names an unknown command in its message, so a long name
            // makes a long stderr.
            let name = "x".repeat(40_000);
            let error = cli().run(&[name.as_ref()]).await.unwrap_err();
            let Error::Failed { stderr, .. } = error else {
                panic!("{error}");
            };
            // The cap is 16 KiB.
            assert_eq!(stderr.len(), 16_384);
            assert!(stderr.ends_with("xxxx"), "{}", &stderr[..80]);
        });
    }

    #[test]
    fn raw_output_keeps_the_bytes_up_to_its_cap() {
        within(async {
            let args: [&OsStr; 4] = [
                "-c".as_ref(),
                "x.y=abc".as_ref(),
                "config".as_ref(),
                "x.y".as_ref(),
            ];
            let at_cap = cli().raw(&args, &[], None, 4).await.unwrap();
            assert_eq!(at_cap.stdout, b"abc\n");
            assert!(!at_cap.overflow);
            assert!(at_cap.checked().is_ok());
            let over = cli().raw(&args, &[], None, 3).await.unwrap();
            assert_eq!(over.stdout, b"abc");
            assert!(over.overflow);
            // A command that succeeded with more than the cap is no output to
            // read.
            assert!(over.status.success());
            assert!(matches!(over.checked(), Err(Error::Output { .. })));
        });
    }

    #[test]
    fn a_failed_command_is_named_by_its_subcommand_and_nothing_else() {
        let args: Vec<&OsStr> = vec![
            "--git-dir=/srv/mirrors/o/r.git".as_ref(),
            "fetch".as_ref(),
            "https://x-access-token:secret@github.com/o/r".as_ref(),
        ];
        assert_eq!(describe(&args), "git fetch");
    }

    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        use std::os::unix::process::ExitStatusExt as _;
        Output {
            command: "git push".to_owned(),
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            overflow: false,
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn a_refusal_of_the_remote_carries_its_lines_and_that_of_the_ref() {
        let error = refused(output(
            1,
            "To https://github.com/o/r.git\n!\tabc:refs/heads/f\t[remote rejected] (pre-receive hook declined)\nDone\n",
            "remote: GH013: Repository rule violations found for refs/heads/f.\nremote:\nremote: - Cannot update this protected ref.\nerror: failed to push some refs",
        ));
        let Error::PushRefused { lines } = error else {
            panic!("{error}");
        };
        assert_eq!(
            lines,
            [
                "GH013: Repository rule violations found for refs/heads/f.",
                "- Cannot update this protected ref.",
                "! abc:refs/heads/f [remote rejected] (pre-receive hook declined)",
            ]
        );
    }

    #[test]
    fn a_push_that_git_did_not_send_or_that_failed_is_told_apart() {
        let behind = refused(output(
            1,
            "!\tabc:refs/heads/f\t[rejected] (non-fast-forward)\n",
            "",
        ));
        assert!(matches!(behind, Error::NotFastForward), "{behind}");
        let other = refused(output(
            1,
            "!\tabc:refs/heads/f\t[remote failure] (remote failed to report status)\n",
            "",
        ));
        assert!(matches!(other, Error::Failed { .. }), "{other}");
        let unreached = refused(output(128, "", "fatal: unable to access"));
        assert!(
            matches!(&unreached, Error::Failed { stderr, .. } if stderr == "fatal: unable to access"),
            "{unreached}"
        );
    }
}
