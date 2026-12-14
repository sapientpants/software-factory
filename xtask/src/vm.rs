//! The development VM of SPEC DEV-3: a Lima instance that `cargo xtask check`
//! on macOS creates from `lima.yaml`, starts, and runs the check set in.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::mutants;

/// The name of the Lima instance.
pub const NAME: &str = "sf-dev";

/// The development VM, as `limactl` sees it.
pub struct Vm {
    limactl: String,
    name: String,
    /// The directory of the VM's processes, where it looks for a cargo that
    /// runs before it removes build output.
    processes: String,
}

impl Vm {
    pub fn new(limactl: &str, name: &str) -> Self {
        Self {
            limactl: limactl.to_owned(),
            name: name.to_owned(),
            processes: "/proc".to_owned(),
        }
    }

    /// Creates the VM from `config` where it does not exist, and starts it
    /// where it does not run. The error names the VM and says what failed.
    pub fn ensure(&self, config: &Path) -> Result<(), String> {
        match self.instance()? {
            None => {
                self.limactl(&[
                    "create",
                    "--tty=false",
                    "--name",
                    &self.name,
                    &config.to_string_lossy(),
                ])
                .map_err(|error| self.failure("created", &error))?;
                let instance = self.instance()?.ok_or_else(|| {
                    self.failure(
                        "created",
                        "`limactl list` does not name it after `limactl create`",
                    )
                })?;
                self.record(config, &instance.directory)?;
                // The provisioning adds Lima's user to group `kvm` after the
                // first login has begun, and a login keeps the groups it began
                // with. Lima logs in again after a restart (D-53).
                for subcommand in ["start", "stop", "start"] {
                    self.limactl(&[subcommand, "--tty=false", &self.name])
                        .map_err(|error| self.failure("started", &error))?;
                }
                Ok(())
            }
            Some(instance) => {
                self.compare(config, &instance.directory);
                if instance.status == "Running" {
                    return Ok(());
                }
                // Every other status, `Broken` among them, is one that
                // `limactl start` is asked to end.
                self.limactl(&["start", "--tty=false", &self.name])
                    .map_err(|error| self.failure("started", &error))
            }
        }
    }

    /// Runs `cargo xtask check` in the VM on a copy of the work tree at
    /// `root`, an absolute path, and fails by name where the copy or the run
    /// fails. The copy lies at `~/sf/tree` and the build output at
    /// `~/sf/target` in the VM, each below the path of the work tree on the
    /// Mac. The copy is made anew on every run, with the files' times, so that
    /// cargo builds again only what changed. The build output stays. The copy
    /// holds no history, so the mutation step is given `diff`, which the Mac
    /// made, at `xtask/mutants.diff` in the build output (DEV-2a).
    pub fn check(&self, root: &Path, diff: &[u8]) -> Result<(), String> {
        self.task(root, "check", "sf", "the check set", Some(diff))
    }

    /// Reads the free space of the VM's disk before the set runs in it, and
    /// where it is below `room.clean_below`, removes build output that the
    /// next build makes again, one kind of [`REGENERABLE`] after another,
    /// until it is not. It says what it removed and what that freed. Where
    /// less than `room.needed` is free after that, it fails by name with the
    /// free space and the space needed, before a step runs (DEV-3). Where a
    /// cargo runs in the VM, for the check of another work tree or a fetch,
    /// it removes nothing, since that build may be using what it would remove.
    pub fn make_room(&self, room: &Room) -> Result<(), String> {
        let free = self
            .free()
            .map_err(|error| self.failure("measured", &error))?;
        let mut busy = None;
        tidy(
            &self.name,
            room,
            free,
            |kind| {
                let building = match busy {
                    Some(building) => building,
                    None => {
                        let building = self
                            .building()
                            .map_err(|error| self.failure("measured", &error))?;
                        if building {
                            eprintln!(
                                "xtask check: a cargo runs in the development VM `{}`, so no \
                                 build output is removed (DEV-3)",
                                self.name
                            );
                        }
                        *busy.insert(building)
                    }
                };
                if building {
                    return Ok((Vec::new(), free));
                }
                self.remove(kind)
                    .map_err(|error| self.failure("given room", &error))
            },
            |said| eprintln!("xtask check: {said}"),
        )
    }

    /// Whether a process named `cargo` runs in the VM.
    fn building(&self) -> Result<bool, String> {
        let said = self.read(
            "if grep -qsx cargo \"$1\"/[0-9]*/comm; then echo yes; else echo no; fi",
            &[&self.processes],
        )?;
        Ok(said.trim() == "yes")
    }

    /// The free space of the disk of the VM's home directory, in KiB.
    fn free(&self) -> Result<u64, String> {
        let said = self.read("cd && df -Pk .", &[])?;
        free_of(&said)
    }

    /// Removes every directory of `kind` below the build output in the VM,
    /// and returns the directories that it removed, relative to the home
    /// directory, and the free space after, in KiB.
    fn remove(&self, kind: &Regenerable) -> Result<(Vec<String>, u64), String> {
        let said = self.read(
            "cd || exit 1\n\
             if [ -d \"$1\" ]; then\n\
             \x20 find \"$1\" -type d -path \"*/$2\" -prune -print -exec rm -rf -- {} + || exit 1\n\
             fi\n\
             df -Pk .",
            &[BUILD_OUTPUT, kind.path_end],
        )?;
        let removed = said
            .lines()
            .take_while(|line| !line.starts_with("Filesystem"))
            .map(str::to_owned)
            .collect();
        Ok((removed, free_of(&said)?))
    }

    /// Runs `script` with `sh` in the VM as [`Vm::shell`] says, and returns
    /// what it printed.
    fn read(&self, script: &str, arguments: &[&str]) -> Result<String, String> {
        let output = Command::new(&self.limactl)
            .args(self.shell(script, arguments))
            .stderr(Stdio::inherit())
            .output()
            .map_err(|error| format!("`{} shell` could not be started: {error}", self.limactl))?;
        if !output.status.success() {
            return Err(format!("`{} shell` {}", self.limactl, ended(output.status)));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Runs `cargo xtask fetch` in the VM as [`Vm::check`] runs the check,
    /// on a copy of its own at `~/sf/fetch/tree` with its build output at
    /// `~/sf/fetch/target`, so that a fetch that a session started runs beside
    /// a check without taking its copy away (DEV-14).
    pub fn fetch(&self, root: &Path) -> Result<(), String> {
        self.task(root, "fetch", "sf/fetch", "the fetch", None)
    }

    /// Runs `cargo xtask <task>` in the VM on a copy of the work tree at
    /// `root`, with the copy at `<place>/tree` and the build output at
    /// `<place>/target`, each below the path of the work tree on the Mac.
    /// `what` names the task in a failure. Where `diff` is given, it is
    /// written to `xtask/mutants.diff` in the build output, which
    /// [`mutants::DIFF_VARIABLE`] names to the task.
    fn task(
        &self,
        root: &Path,
        task: &str,
        place: &str,
        what: &str,
        diff: Option<&[u8]>,
    ) -> Result<(), String> {
        let guest = root.strip_prefix("/").map_err(|_| {
            self.failure(
                "shown the work tree",
                &format!("{} is no absolute path", root.display()),
            )
        })?;
        let tree = Path::new(place).join("tree").join(guest);
        let target = Path::new(place).join("target").join(guest);
        self.copy(root, &tree)
            .map_err(|error| self.failure("shown the work tree", &error))?;
        let diff_file = mutants::diff_file(&target);
        if let Some(diff) = diff {
            self.give(diff, &diff_file)
                .map_err(|error| self.failure("given the diff of the mutation step", &error))?;
        }
        eprintln!(
            "xtask {task}: {what}, in the development VM `{}`",
            self.name
        );
        // The variable names the diff where one is given, and is unset
        // where none is, so that none that the environment holds is used.
        // The mutation step is told the room it needs here alone: a hosted
        // runner has less (DEV-2a).
        let variable = match diff {
            Some(_) => format!(
                "{}=\"$HOME/$4\" && export {0} && {}=\"$5\" && export {1}",
                mutants::DIFF_VARIABLE,
                mutants::ROOM_VARIABLE
            ),
            None => format!(
                "unset {} {}",
                mutants::DIFF_VARIABLE,
                mutants::ROOM_VARIABLE
            ),
        };
        let script = format!(
            "cd \"$HOME/$1\" && CARGO_TARGET_DIR=\"$HOME/$2\" && export CARGO_TARGET_DIR \
             && {variable} && \"$HOME/.local/bin/mise\" install --yes \
             && exec \"$HOME/.local/bin/mise\" exec -- cargo xtask \"$3\""
        );
        self.limactl(&self.shell(
            &script,
            &[
                &tree.to_string_lossy(),
                &target.to_string_lossy(),
                task,
                &diff_file.to_string_lossy(),
                &ROOM.needed.to_string(),
            ],
        ))
        .map_err(|error| {
            format!(
                "{what} in the development VM `{}` failed: {error}",
                self.name
            )
        })
    }

    /// The arguments of `limactl` that run `script` with `sh` in the VM, from
    /// its root, with `arguments` as `$1` and on.
    fn shell<'a>(&'a self, script: &'a str, arguments: &[&'a str]) -> Vec<&'a str> {
        let mut call = vec![
            "shell",
            "--workdir=/",
            &self.name,
            "--",
            "sh",
            "-c",
            script,
            "sh",
        ];
        call.extend_from_slice(arguments);
        call
    }

    /// Replaces the directory `tree`, relative to the home directory in the
    /// VM, with the files of the work tree at `root`.
    fn copy(&self, root: &Path, tree: &Path) -> Result<(), String> {
        let files = work_tree_files(root)?;
        let mut archive = Command::new("tar");
        archive.args(["--null", "-T", "-", "--no-xattrs", "-cf", "-"]);
        if cfg!(target_os = "macos") {
            // bsdtar would otherwise add the Mac's metadata as `._` files.
            archive
                .arg("--no-mac-metadata")
                .env("COPYFILE_DISABLE", "1");
        }
        let mut archive = archive
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("`tar` could not be started: {error}"))?;
        let mut list = archive.stdin.take().ok_or("`tar` has no stdin")?;
        let listing = std::thread::spawn(move || {
            for file in files {
                list.write_all(file.as_bytes())?;
                list.write_all(b"\0")?;
            }
            Ok::<(), std::io::Error>(())
        });
        let stdout = archive.stdout.take().ok_or("`tar` has no stdout")?;
        let extract = Command::new(&self.limactl)
            .args(self.shell(
                "cd && rm -rf -- \"$1\" && mkdir -p -- \"$1\" && tar -xf - -C \"$1\"",
                &[&tree.to_string_lossy()],
            ))
            .stdin(stdout)
            .status()
            .map_err(|error| format!("`{} shell` could not be started: {error}", self.limactl))?;
        let listed = listing
            .join()
            .map_err(|_| "the list of files was not written")?;
        let archived = archive
            .wait()
            .map_err(|error| format!("`tar` was lost: {error}"))?;
        listed.map_err(|error| format!("the list of files was not written: {error}"))?;
        // Where the VM's side ends first, the Mac's `tar` loses its reader and
        // ends too, so the VM's failure is the one to name.
        if !extract.success() {
            return Err(format!("`tar` in the VM {}", ended(extract)));
        }
        if !archived.success() {
            return Err(format!("`tar` on the Mac {}", ended(archived)));
        }
        Ok(())
    }

    /// Writes `contents` to `file`, relative to the home directory in the VM.
    fn give(&self, contents: &[u8], file: &Path) -> Result<(), String> {
        let mut writer = Command::new(&self.limactl)
            .args(self.shell(
                "cd && mkdir -p -- \"$(dirname -- \"$1\")\" && cat > \"$1\"",
                &[&file.to_string_lossy()],
            ))
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|error| format!("`{} shell` could not be started: {error}", self.limactl))?;
        let written = writer
            .stdin
            .take()
            .ok_or("`limactl shell` has no stdin")?
            .write_all(contents);
        let status = writer
            .wait()
            .map_err(|error| format!("`{} shell` was lost: {error}", self.limactl))?;
        if !status.success() {
            return Err(format!("`{} shell` {}", self.limactl, ended(status)));
        }
        written.map_err(|error| format!("the diff was not written: {error}"))
    }

    /// Keeps a copy of the configuration that the VM was created from in
    /// Lima's directory of the instance. Lima's own copy there has its base
    /// templates merged in and cannot be compared with `lima.yaml`.
    fn record(&self, config: &Path, directory: &Path) -> Result<(), String> {
        std::fs::copy(config, directory.join(RECORD))
            .map(|_| ())
            .map_err(|error| {
                self.failure(
                    "created",
                    &format!("cannot keep a copy of {}: {error}", config.display()),
                )
            })
    }

    /// Warns where the VM was created from another configuration than
    /// `config`, and goes on: every work tree shares the one VM, so a branch
    /// that changes `lima.yaml` would otherwise stop the check on every other.
    /// The VM is not deleted: it holds what DEV-4 puts in it.
    fn compare(&self, config: &Path, directory: &Path) {
        let current = std::fs::read(config).ok();
        if current.is_some() && std::fs::read(directory.join(RECORD)).ok() == current {
            return;
        }
        eprintln!(
            "xtask check: warning: the development VM `{name}` was not created from the {config} \
             of this work tree. Delete it with `limactl delete --force {name}` where the check \
             needs what that file gives it, and the next check creates it anew",
            name = self.name,
            config = config.display(),
        );
    }

    fn instance(&self) -> Result<Option<Instance>, String> {
        let output = Command::new(&self.limactl)
            .args(["list", "--format={{.Name}}\t{{.Status}}\t{{.Dir}}"])
            .stderr(Stdio::inherit())
            .output()
            .map_err(|error| {
                self.failure(
                    "looked up",
                    &format!("`{} list` could not be started: {error}", self.limactl),
                )
            })?;
        if !output.status.success() {
            return Err(self.failure(
                "looked up",
                &format!("`{} list` {}", self.limactl, ended(output.status)),
            ));
        }
        let listing = String::from_utf8_lossy(&output.stdout);
        Ok(listing.lines().find_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (name, status, directory) = (fields.next()?, fields.next()?, fields.next()?);
            (name == self.name).then(|| Instance {
                status: status.to_owned(),
                directory: PathBuf::from(directory),
            })
        }))
    }

    fn limactl(&self, arguments: &[&str]) -> Result<(), String> {
        let call = format!("{} {}", self.limactl, arguments.join(" "));
        let status = Command::new(&self.limactl)
            .args(arguments)
            .status()
            .map_err(|error| format!("`{call}` could not be started: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{call}` {}", ended(status)))
        }
    }

    fn failure(&self, what: &str, error: &str) -> String {
        format!(
            "the development VM `{}` could not be {what}: {error}",
            self.name
        )
    }
}

/// The files of the work tree at `root` that the VM is shown, relative to it
/// and sorted: those that git tracks and those it neither tracks nor ignores,
/// as they stand, without a tracked file that is gone from the work tree.
/// `.git`, `target` and the files of another work tree below this one are
/// not among them.
pub fn work_tree_files(root: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("`git ls-files` could not be started: {error}"))?;
    if !output.status.success() {
        return Err(format!("`git ls-files` {}", ended(output.status)));
    }
    let mut files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|file| !file.is_empty() && root.join(file).symlink_metadata().is_ok())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// The space that the check keeps free on the VM's disk (DEV-3), in KiB.
pub struct Room {
    /// The free space below which the check removes build output.
    pub clean_below: u64,
    /// The free space below which the check fails before a step runs, and
    /// the mutation step before `cargo mutants` runs (DEV-2a).
    pub needed: u64,
}

/// The KiB of a GiB.
const KIB_PER_GIB: u64 = 1024 * 1024;

/// The room of the development VM *(tunable)*. A run of the set needed some
/// 25 GB free for the copies of the mutation step, with the build output of
/// earlier runs in place (DEV-3).
pub const ROOM: Room = Room {
    clean_below: 40 * KIB_PER_GIB,
    needed: 25 * KIB_PER_GIB,
};

/// The build output of the checks in the VM, of every work tree, relative to
/// its home directory (DEV-3). Everything below it is made again by the next
/// build.
const BUILD_OUTPUT: &str = "sf/target";

/// A kind of directory of the build output that the next build makes again.
struct Regenerable {
    /// The end of the path of each directory of the kind.
    path_end: &'static str,
    /// What its removal costs the next run, for the message.
    cost: &'static str,
}

/// What the check removes where the VM's disk is short, in the order that it
/// removes them (DEV-3). The first two stay free until the mutation step,
/// which runs before the coverage step; the build of the steps before it
/// fills the last two again.
const REGENERABLE: [Regenerable; 4] = [
    Regenerable {
        path_end: "mutants.tmp",
        cost: "nothing: they are the copies of a mutation step that did not end",
    },
    Regenerable {
        path_end: "llvm-cov-target",
        cost: "the coverage step's build, from the start",
    },
    Regenerable {
        path_end: "debug/incremental",
        cost: "a full build of the workspace's own crates",
    },
    Regenerable {
        path_end: "debug",
        cost: "the whole build, from the start",
    },
];

/// Whether `free` KiB are enough where `needed` are needed.
pub fn enough(free: u64, needed: u64) -> bool {
    free >= needed
}

/// Removes the kinds of [`REGENERABLE`] in order with `remove`, which
/// returns what it removed and the free space after, while `free` is not
/// enough for `room.clean_below`, and fails where it is not enough for
/// `room.needed` at the end. It tells `say` what it does. The VM is named
/// `name` in what it says.
fn tidy(
    name: &str,
    room: &Room,
    mut free: u64,
    mut remove: impl FnMut(&Regenerable) -> Result<(Vec<String>, u64), String>,
    mut say: impl FnMut(String),
) -> Result<(), String> {
    for (removal, kind) in REGENERABLE.iter().enumerate() {
        if enough(free, room.clean_below) {
            break;
        }
        if removal == 0 {
            say(format!(
                "the development VM `{name}` has {} free, below the {} at which the check \
                 removes build output that the next build makes again (DEV-3)",
                gib(free),
                gib(room.clean_below)
            ));
        }
        let (removed, after) = remove(kind)?;
        if removed.is_empty() {
            continue;
        }
        say(format!(
            "removed `{}` in the development VM, which freed {} and costs {}: {}",
            kind.path_end,
            gib(after.saturating_sub(free)),
            kind.cost,
            removed.join(", ")
        ));
        free = after;
    }
    if enough(free, room.needed) {
        return Ok(());
    }
    Err(format!(
        "the development VM `{name}` has {} free after the build output that the next \
         build makes again was removed, and the check needs {} (DEV-3); see what else \
         fills its disk with `limactl shell {name} -- df -h`",
        gib(free),
        gib(room.needed)
    ))
}

/// The free space that `df -Pk` printed, in KiB: the fourth field of its last
/// line.
pub fn free_of(said: &str) -> Result<u64, String> {
    said.lines()
        .last()
        .and_then(|line| line.split_whitespace().nth(3))
        .and_then(|field| field.parse().ok())
        .ok_or_else(|| format!("`df -Pk` printed no free space: {said:?}"))
}

/// `kib` KiB in GiB, for a message.
pub fn gib(kib: u64) -> String {
    let gib = kib as f64 / KIB_PER_GIB as f64;
    format!("{gib:.1} GiB")
}

/// The file in Lima's directory of the instance that holds the configuration
/// the VM was created from.
const RECORD: &str = "sf-lima.yaml";

/// What `limactl list` says of the VM.
struct Instance {
    status: String,
    directory: PathBuf,
}

pub fn ended(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("failed with exit code {code}"),
        None => "was ended by a signal".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// A fresh directory for one test, removed when the value is dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let path = std::env::temp_dir().join(format!("xtask-vm-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create the scratch directory");
            Self(path)
        }

        /// A stand-in `limactl` that appends its arguments to `calls`, prints
        /// `listing` for `list` until `create` makes the VM, and exits with
        /// `failing`'s code for the subcommand that `failing` names.
        fn limactl(&self, listing: &str, failing: Option<(&str, i32)>) -> String {
            let (subcommand, code) = failing.unwrap_or(("none", 0));
            let script = self.0.join("limactl");
            std::fs::write(
                self.0.join("listing"),
                listing.replace("\\t", "\t").replace("\\n", "\n"),
            )
            .expect("write the listing");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\n\
                     cd '{scratch}'\n\
                     echo \"$*\" >> calls\n\
                     [ \"$1\" = {subcommand} ] && exit {code}\n\
                     [ \"$1\" = list ] && cat listing\n\
                     [ \"$1\" = create ] && printf 'sf-test\\tStopped\\t%s\\n' \"$PWD\" >> listing\n\
                     exit 0\n",
                    scratch = self.0.display(),
                ),
            )
            .expect("write the stand-in limactl");
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&script)
                .status()
                .expect("run chmod");
            assert!(status.success());
            script.to_string_lossy().into_owned()
        }

        fn calls_file(&self) -> PathBuf {
            self.0.join("calls")
        }

        /// The subcommand and instance of each call, `list` without its format.
        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.calls_file())
                .unwrap_or_default()
                .lines()
                .map(|call| {
                    let words: Vec<&str> = call.split(' ').collect();
                    match words[0] {
                        "list" => "list".to_owned(),
                        subcommand => format!("{subcommand} {}", words.contains(&"sf-test")),
                    }
                })
                .collect()
        }

        /// What `limactl list` prints of the VM, with the scratch directory as
        /// its instance directory.
        fn listing(&self, status: &str) -> String {
            format!("sf-test\\t{status}\\t{}\\n", self.0.display())
        }

        fn config(&self) -> PathBuf {
            let config = self.0.join("lima.yaml");
            std::fs::write(&config, "vmType: vz\n").expect("write the configuration");
            config
        }
    }

    /// Runs git in `directory`, cut off from the repository and the
    /// configuration of whoever runs the test.
    fn git(directory: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .args(arguments)
            .current_dir(directory)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("run git");
        assert!(status.success(), "git {arguments:?}");
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_vm_that_does_not_exist_is_created_started_and_started_again() {
        let scratch = Scratch::new("absent");
        let vm = Vm::new(&scratch.limactl("other\\tRunning\\t/x\\n", None), "sf-test");

        let outcome = vm.ensure(&scratch.config());

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(
            scratch.calls(),
            [
                "list",
                "create true",
                "list",
                "start true",
                "stop true",
                "start true"
            ]
        );
    }

    #[test]
    fn a_vm_once_created_is_not_created_again() {
        let scratch = Scratch::new("again");
        let config = scratch.config();
        let vm = Vm::new(&scratch.limactl("", None), "sf-test");

        vm.ensure(&config).expect("the VM is created");
        let outcome = vm.ensure(&config);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(
            scratch
                .calls()
                .iter()
                .filter(|call| call.starts_with("create"))
                .count(),
            1
        );
    }

    #[test]
    fn a_stopped_vm_is_started_and_a_running_one_is_left_as_it_is() {
        for (status, expected) in [
            ("Stopped", &["list", "start true"][..]),
            ("Running", &["list"][..]),
        ] {
            let scratch = Scratch::new(status);
            let config = scratch.config();
            let vm = Vm::new(&scratch.limactl(&scratch.listing(status), None), "sf-test");
            vm.record(&config, &scratch.0)
                .expect("record the configuration");

            let outcome = vm.ensure(&config);

            assert!(outcome.is_ok(), "{status}: {outcome:?}");
            assert_eq!(scratch.calls(), expected, "{status}");
        }
    }

    #[test]
    fn a_vm_made_from_another_configuration_is_used_as_it_is_and_kept() {
        let scratch = Scratch::new("changed");
        let config = scratch.config();
        let vm = Vm::new(
            &scratch.limactl(&scratch.listing("Running"), None),
            "sf-test",
        );
        vm.record(&config, &scratch.0)
            .expect("record the configuration");
        std::fs::write(&config, "vmType: qemu\n").expect("change the configuration");

        let outcome = vm.ensure(&config);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(scratch.calls(), ["list"], "the VM was changed");
    }

    #[test]
    fn a_vm_that_cannot_be_created_or_started_fails_by_name() {
        for (status, failing, what) in [
            (None, "create", "could not be created"),
            (None, "start", "could not be started"),
            (Some("Stopped"), "start", "could not be started"),
            (Some("Running"), "list", "could not be looked up"),
        ] {
            let scratch = Scratch::new(failing);
            let config = scratch.config();
            let listing = status.map_or(String::new(), |status| scratch.listing(status));
            let vm = Vm::new(&scratch.limactl(&listing, Some((failing, 7))), "sf-test");
            vm.record(&config, &scratch.0)
                .expect("record the configuration");

            let failure = vm.ensure(&config).expect_err("the VM is not there");

            assert!(failure.contains("`sf-test`"), "{failure}");
            assert!(failure.contains(what), "{failure}");
            assert!(failure.contains("exit code 7"), "{failure}");
        }
    }

    #[test]
    fn the_work_tree_is_its_files_as_they_stand_without_what_git_ignores() {
        let scratch = Scratch::new("tree");
        git(&scratch.0, &["init", "--quiet"]);
        for file in [
            ".gitignore",
            "kept",
            "removed",
            "src/staged",
            "untracked",
            "target/built",
        ] {
            let path = scratch.0.join(file);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("create a directory");
            std::fs::write(&path, file).expect("write a file");
        }
        std::fs::write(scratch.0.join(".gitignore"), "/target\n").expect("write .gitignore");
        git(
            &scratch.0,
            &["add", ".gitignore", "kept", "removed", "src/staged"],
        );
        std::fs::remove_file(scratch.0.join("removed")).expect("remove a tracked file");

        let files = work_tree_files(&scratch.0).expect("list the work tree");

        assert_eq!(files, [".gitignore", "kept", "src/staged", "untracked"]);
    }

    /// A stand-in `limactl` whose `shell` runs the command on this machine,
    /// with `home` as `HOME` and a stand-in `mise` there that records how it
    /// was run, and exits with `exit` for `mise exec`.
    fn local_limactl(scratch: &Scratch, home: &Path, exit: i32) -> String {
        let mise = home.join(".local/bin/mise");
        std::fs::create_dir_all(mise.parent().expect("a parent")).expect("create a directory");
        std::fs::write(
            &mise,
            format!(
                "#!/bin/sh\n\
                 echo \"$* in $PWD with $CARGO_TARGET_DIR and ${{XTASK_MUTANTS_DIFF:-no diff}}${{XTASK_MUTANTS_ROOM:+ needing $XTASK_MUTANTS_ROOM}}\" >> '{calls}'\n\
                 [ \"$1\" = exec ] && exit {exit}\n\
                 exit 0\n",
                calls = scratch.0.join("mise-calls").display(),
            ),
        )
        .expect("write the stand-in mise");
        let limactl = scratch.0.join("limactl");
        std::fs::write(
            &limactl,
            format!(
                "#!/bin/sh\n\
                 [ \"$1\" = shell ] || exit 9\n\
                 while [ \"$1\" != -- ]; do shift; done\n\
                 shift\n\
                 HOME='{home}' exec \"$@\"\n",
                home = home.display(),
            ),
        )
        .expect("write the stand-in limactl");
        for script in [&mise, &limactl] {
            let status = Command::new("chmod")
                .arg("+x")
                .arg(script)
                .status()
                .expect("run chmod");
            assert!(status.success());
        }
        limactl.to_string_lossy().into_owned()
    }

    #[test]
    fn the_set_runs_in_the_vm_on_a_fresh_copy_of_the_work_tree() {
        let scratch = Scratch::new("copy");
        let (root, home) = (scratch.0.join("work"), scratch.0.join("home"));
        std::fs::create_dir_all(root.join("src")).expect("create the work tree");
        std::fs::write(root.join("src/lib.rs"), "fn main() {}\n").expect("write a file");
        git(&root, &["init", "--quiet"]);
        let vm = Vm::new(&local_limactl(&scratch, &home, 0), "sf-test");
        let guest = root.strip_prefix("/").expect("an absolute path");
        let (tree, target) = (
            home.join("sf/tree").join(guest),
            home.join("sf/target").join(guest),
        );
        std::fs::create_dir_all(&tree).expect("create an earlier copy");
        std::fs::write(tree.join("stale"), "").expect("leave a file of an earlier copy");

        let outcome = vm.check(&root, b"the diff\n");

        assert!(outcome.is_ok(), "{outcome:?}");
        let diff = target.join("xtask/mutants.diff");
        assert_eq!(
            std::fs::read_to_string(&diff).ok().as_deref(),
            Some("the diff\n")
        );
        assert_eq!(
            std::fs::read_to_string(tree.join("src/lib.rs"))
                .ok()
                .as_deref(),
            Some("fn main() {}\n")
        );
        assert!(!tree.join("stale").exists(), "the earlier copy was kept");
        let calls = std::fs::read_to_string(scratch.0.join("mise-calls")).expect("mise ran");
        let with = format!(
            "in {} with {} and {} needing {}",
            tree.display(),
            target.display(),
            diff.display(),
            ROOM.needed
        );
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            [
                format!("install --yes {with}"),
                format!("exec -- cargo xtask check {with}")
            ]
        );
    }

    #[test]
    fn the_fetch_runs_in_the_vm_on_a_copy_of_its_own() {
        let scratch = Scratch::new("fetch");
        let (root, home) = (scratch.0.join("work"), scratch.0.join("home"));
        std::fs::create_dir_all(&root).expect("create the work tree");
        std::fs::write(root.join("Cargo.lock"), "lock\n").expect("write a file");
        git(&root, &["init", "--quiet"]);
        let vm = Vm::new(&local_limactl(&scratch, &home, 0), "sf-test");
        let guest = root.strip_prefix("/").expect("an absolute path");
        let check_copy = home.join("sf/tree").join(guest);
        std::fs::create_dir_all(&check_copy).expect("create the check's copy");
        std::fs::write(check_copy.join("kept"), "").expect("leave a file of the check");

        let outcome = vm.fetch(&root);

        assert!(outcome.is_ok(), "{outcome:?}");
        let tree = home.join("sf/fetch/tree").join(guest);
        let target = home.join("sf/fetch/target").join(guest);
        assert!(tree.join("Cargo.lock").exists());
        assert!(
            check_copy.join("kept").exists(),
            "the check's copy was taken"
        );
        let calls = std::fs::read_to_string(scratch.0.join("mise-calls")).expect("mise ran");
        let with = format!(
            "in {} with {} and no diff",
            tree.display(),
            target.display()
        );
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            [
                format!("install --yes {with}"),
                format!("exec -- cargo xtask fetch {with}")
            ]
        );
    }

    #[test]
    fn a_fetch_that_fails_in_the_vm_fails_by_name() {
        let scratch = Scratch::new("fetch-fails");
        let root = scratch.0.join("work");
        std::fs::create_dir_all(&root).expect("create the work tree");
        git(&root, &["init", "--quiet"]);
        let vm = Vm::new(
            &local_limactl(&scratch, &scratch.0.join("home"), 6),
            "sf-test",
        );

        let failure = vm.fetch(&root).expect_err("the fetch fails");

        assert!(
            failure.contains("the fetch in the development VM `sf-test`"),
            "{failure}"
        );
        assert!(failure.contains("exit code 6"), "{failure}");
    }

    #[test]
    fn a_set_that_fails_in_the_vm_fails_the_check_by_name() {
        let scratch = Scratch::new("fails");
        let root = scratch.0.join("work");
        std::fs::create_dir_all(&root).expect("create the work tree");
        git(&root, &["init", "--quiet"]);
        let vm = Vm::new(
            &local_limactl(&scratch, &scratch.0.join("home"), 5),
            "sf-test",
        );

        let failure = vm.check(&root, b"").expect_err("the set fails");

        assert!(failure.contains("`sf-test`"), "{failure}");
        assert!(failure.contains("exit code 5"), "{failure}");
    }

    /// Runs [`tidy`] from `free` with a removal that leaves the free space
    /// of `after`, one value to a removal, and returns its outcome and the
    /// kinds that it removed.
    fn tidied(room: &Room, free: u64, after: &[u64]) -> (Result<(), String>, Vec<&'static str>) {
        let mut removed = Vec::new();
        let mut frees = after.iter();
        let outcome = tidy(
            "sf-test",
            room,
            free,
            |kind| {
                removed.push(kind.path_end);
                let free = *frees.next().expect("no more removals than kinds");
                Ok((vec![format!("sf/target/x/{}", kind.path_end)], free))
            },
            |_| {},
        );
        (outcome, removed)
    }

    /// A room counted in single KiB.
    const TEST_ROOM: Room = Room {
        clean_below: 40,
        needed: 25,
    };

    #[test]
    fn enough_is_as_much_as_is_needed_or_more() {
        assert!(enough(25, 25));
        assert!(enough(26, 25));
        assert!(!enough(24, 25));
    }

    #[test]
    fn the_room_of_the_vm_is_40_gib_to_clean_and_25_gib_to_run() {
        assert_eq!(gib(ROOM.clean_below), "40.0 GiB");
        assert_eq!(gib(ROOM.needed), "25.0 GiB");
        assert_eq!(gib(3 * 512 * 1024), "1.5 GiB");
    }

    #[test]
    fn what_the_check_removes_and_frees_is_said() {
        let mut said = Vec::new();
        let mut frees = [12, 12, 45].into_iter();

        let outcome = tidy(
            "sf-test",
            &TEST_ROOM,
            10,
            |kind| {
                let free = frees.next().expect("no more removals than kinds");
                // `llvm-cov-target` is not there to remove.
                let removed = if kind.path_end == "llvm-cov-target" {
                    Vec::new()
                } else {
                    vec![format!("sf/target/x/{}", kind.path_end)]
                };
                Ok((removed, free))
            },
            |line| said.push(line),
        );

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(said.len(), 3, "{said:#?}");
        assert!(said[0].starts_with("the development VM `sf-test` has 0.0 GiB free"));
        assert!(
            said[1].starts_with("removed `mutants.tmp` in the development VM"),
            "{}",
            said[1]
        );
        assert!(
            said[1].ends_with(": sf/target/x/mutants.tmp"),
            "{}",
            said[1]
        );
        assert!(
            said[2].starts_with("removed `debug/incremental` in the development VM"),
            "{}",
            said[2]
        );
    }

    #[test]
    fn the_space_freed_is_counted_from_the_removal_before() {
        let mut said = Vec::new();
        let mut frees = [KIB_PER_GIB, 3 * KIB_PER_GIB].into_iter();
        let room = Room {
            clean_below: 3 * KIB_PER_GIB,
            needed: 0,
        };

        let outcome = tidy(
            "sf-test",
            &room,
            0,
            |kind| {
                Ok((
                    vec![kind.path_end.to_owned()],
                    frees.next().expect("a free"),
                ))
            },
            |line| said.push(line),
        );

        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(said[1].contains("freed 1.0 GiB"), "{}", said[1]);
        assert!(said[2].contains("freed 2.0 GiB"), "{}", said[2]);
    }

    #[test]
    fn a_disk_with_room_is_left_as_it_is() {
        let (outcome, removed) = tidied(&TEST_ROOM, 40, &[]);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(removed.is_empty(), "{removed:?}");
    }

    #[test]
    fn a_short_disk_loses_what_costs_least_first_until_it_has_room() {
        let (outcome, removed) = tidied(&TEST_ROOM, 10, &[12, 30, 45, 99]);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(
            removed,
            ["mutants.tmp", "llvm-cov-target", "debug/incremental"]
        );
    }

    #[test]
    fn a_disk_with_what_a_run_needs_after_every_removal_passes() {
        let (outcome, removed) = tidied(&TEST_ROOM, 10, &[12, 14, 20, 30]);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(removed.len(), REGENERABLE.len());
    }

    #[test]
    fn a_disk_still_short_after_every_removal_fails_by_name_with_the_space() {
        let room = Room {
            clean_below: 40 * KIB_PER_GIB,
            needed: 25 * KIB_PER_GIB,
        };
        let (outcome, removed) = tidied(
            &room,
            5 * KIB_PER_GIB,
            &[
                6 * KIB_PER_GIB,
                7 * KIB_PER_GIB,
                8 * KIB_PER_GIB,
                9 * KIB_PER_GIB,
            ],
        );

        let failure = outcome.expect_err("there is no room");
        assert_eq!(removed.len(), REGENERABLE.len());
        assert!(failure.contains("`sf-test`"), "{failure}");
        assert!(failure.contains("9.0 GiB free"), "{failure}");
        assert!(failure.contains("needs 25.0 GiB"), "{failure}");
    }

    #[test]
    fn a_removal_that_fails_fails_the_check() {
        let failure = tidy(
            "sf-test",
            &TEST_ROOM,
            10,
            |_| Err("rm failed".to_owned()),
            |_| {},
        )
        .expect_err("the removal failed");

        assert_eq!(failure, "rm failed");
    }

    #[test]
    fn the_free_space_is_the_fourth_field_of_the_last_line_of_df() {
        let said = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                    /dev/vda1 103081248 98000000 5081248 96% /\n";

        assert_eq!(free_of(said), Ok(5_081_248));
        assert!(free_of("").is_err());
        assert!(free_of("Filesystem 1024-blocks Used Available\n").is_err());
    }

    /// A home directory of the VM with `files`, and a VM whose shell runs in
    /// it on this machine.
    fn home_with(scratch: &Scratch, files: &[&str]) -> (PathBuf, Vm) {
        let home = scratch.0.join("home");
        for file in files {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("create a directory");
            std::fs::write(&path, "").expect("write a file");
        }
        let vm = Vm::new(&local_limactl(scratch, &home, 0), "sf-test");
        (home, vm)
    }

    /// Files of the copies of the work trees and outside the build output,
    /// which the check never removes, some in directories of the names it
    /// removes.
    const NOT_BUILD_OUTPUT: [&str; 4] = [
        "sf/tree/w/src/debug/lib.rs",
        "sf/fetch/target/w/debug/incremental/x",
        "sf/tree/w/mutants.tmp/kept",
        "other/debug/incremental/kept",
    ];

    #[test]
    fn a_kind_is_removed_below_the_build_output_of_every_work_tree() {
        let scratch = Scratch::new("remove");
        let kept = [
            "sf/target/w/xtask/mutants.diff",
            "sf/target/w/debug/deps/libx.rlib",
        ];
        let removed = [
            "sf/target/w/mutants.tmp/copy/src/lib.rs",
            "sf/target/v/w/mutants.tmp/copy",
            "sf/target/w/debug/incremental/x/y",
        ];
        let files: Vec<&str> = NOT_BUILD_OUTPUT
            .iter()
            .chain(&kept)
            .chain(&removed)
            .copied()
            .collect();
        let (home, vm) = home_with(&scratch, &files);

        let (copies, free) = vm.remove(&REGENERABLE[0]).expect("remove the copies");
        let (incremental, _) = vm.remove(&REGENERABLE[2]).expect("remove the incremental");

        assert!(free > 0);
        let mut gone = [copies, incremental].concat();
        gone.sort();
        assert_eq!(
            gone,
            [
                "sf/target/v/w/mutants.tmp",
                "sf/target/w/debug/incremental",
                "sf/target/w/mutants.tmp",
            ]
        );
        for file in removed {
            assert!(!home.join(file).exists(), "{file} was kept");
        }
        for file in NOT_BUILD_OUTPUT.iter().chain(&kept) {
            assert!(home.join(file).exists(), "{file} was removed");
        }
    }

    #[test]
    fn a_vm_short_of_room_loses_its_build_output_and_keeps_the_rest() {
        let scratch = Scratch::new("room");
        let build_output = [
            "sf/target/w/debug/deps/libx.rlib",
            "sf/target/w/llvm-cov-target/debug/x",
        ];
        let files: Vec<&str> = NOT_BUILD_OUTPUT
            .iter()
            .chain(&build_output)
            .copied()
            .collect();
        let (home, vm) = home_with(&scratch, &files);
        let short = Room {
            clean_below: u64::MAX,
            needed: 0,
        };

        let outcome = vm.make_room(&short);

        assert!(outcome.is_ok(), "{outcome:?}");
        for file in build_output {
            assert!(!home.join(file).exists(), "{file} was kept");
        }
        for file in NOT_BUILD_OUTPUT {
            assert!(home.join(file).exists(), "{file} was removed");
        }
    }

    #[test]
    fn a_vm_with_room_keeps_its_build_output() {
        let scratch = Scratch::new("roomy");
        let (home, vm) = home_with(&scratch, &["sf/target/w/debug/deps/libx.rlib"]);
        // Any disk has two KiB free, so the check removes nothing and runs.
        let roomy = Room {
            clean_below: 0,
            needed: 2,
        };

        let outcome = vm.make_room(&roomy);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(home.join("sf/target/w/debug/deps/libx.rlib").exists());
    }

    #[test]
    fn while_a_cargo_runs_in_the_vm_no_build_output_is_removed() {
        let scratch = Scratch::new("busy");
        let output = "sf/target/w/mutants.tmp/copy";
        let (home, mut vm) = home_with(&scratch, &[output]);
        let processes = scratch.0.join("proc");
        for (pid, name) in [("1", "systemd"), ("42", "cargo")] {
            std::fs::create_dir_all(processes.join(pid)).expect("create a process");
            std::fs::write(processes.join(pid).join("comm"), format!("{name}\n"))
                .expect("name the process");
        }
        vm.processes = processes.to_string_lossy().into_owned();
        let short = Room {
            clean_below: u64::MAX,
            needed: 0,
        };

        let outcome = vm.make_room(&short);

        assert!(outcome.is_ok(), "{outcome:?}");
        assert!(home.join(output).exists(), "the build output was removed");
        std::fs::write(processes.join("42/comm"), "cargo-nextest\n").expect("rename it");
        vm.make_room(&short).expect("the room is made");
        assert!(!home.join(output).exists(), "the build output was kept");
    }

    #[test]
    fn a_vm_without_the_room_a_run_needs_fails_by_name() {
        let scratch = Scratch::new("no-room");
        let (_, vm) = home_with(&scratch, &[]);
        let never = Room {
            clean_below: u64::MAX,
            needed: u64::MAX,
        };

        let failure = vm.make_room(&never).expect_err("there is never room");

        assert!(failure.contains("`sf-test` has"), "{failure}");
        assert!(failure.contains("free after"), "{failure}");
    }

    #[test]
    fn a_missing_limactl_fails_by_name() {
        let scratch = Scratch::new("missing");
        let vm = Vm::new("xtask-no-such-limactl", "sf-test");

        let failure = vm.ensure(&scratch.config()).expect_err("no limactl");

        assert!(failure.contains("`sf-test`"), "{failure}");
        assert!(failure.contains("xtask-no-such-limactl"), "{failure}");
    }
}
