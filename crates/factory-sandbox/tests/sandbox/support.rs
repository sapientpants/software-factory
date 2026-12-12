//! What the cases of every backend and those of one backend share: the
//! scratch directory that an instance is made from, and the commands that run
//! in one. Nothing here names a backend.

use std::path::PathBuf;
use std::time::Duration;

use factory_core::engine::RunId;
use factory_proc::{Line, Process};
use factory_sandbox::{Access, ExecSpec, Mount, Sandbox, SandboxInstance, SandboxPolicy};

/// Where the sandbox shows the work directory.
pub const WORK: &str = "/work";

/// The longest that a test may take.
pub const LIMIT: Duration = Duration::from_secs(30);

/// Runs `test` on a runtime of its own, and fails it after [`LIMIT`].
pub fn within(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        tokio::time::timeout(LIMIT, test)
            .await
            .unwrap_or_else(|_| panic!("the test took more than {LIMIT:?}"));
    });
}

/// A fresh directory for one test, with a read-write `work` and a
/// read-only `ro`, which the sandbox shows as `/work` and `/ro`, and the
/// socket that stands in for the proxy's, removed when the value is
/// dropped. The host's paths are not shown: they lie below `/tmp`, where
/// no mount is shown (SEC-6c), and wherever the copies of the mutation
/// step lie.
pub struct Scratch(pub PathBuf, Option<std::os::unix::net::UnixListener>);

impl Scratch {
    pub fn new(test: &str) -> Self {
        // `/tmp` and not `TMPDIR`, which the mutation step points at a
        // path too long for the socket (DEV-2a).
        let path =
            std::path::Path::new("/tmp").join(format!("sf-sandbox-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        for dir in ["work", "ro", "exec"] {
            std::fs::create_dir_all(path.join(dir)).unwrap();
        }
        std::fs::write(path.join("ro/file"), "read-only\n").unwrap();
        let proxy = std::os::unix::net::UnixListener::bind(path.join("exec/proxy.sock")).unwrap();
        Self(path, Some(proxy))
    }

    /// The stand-in for the proxy's listener, which no connection
    /// reaches until it is taken.
    pub fn proxy(&mut self) -> tokio::net::UnixListener {
        let listener = self.1.take().expect("the stand-in is taken once");
        listener.set_nonblocking(true).unwrap();
        tokio::net::UnixListener::from_std(listener).unwrap()
    }

    pub fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    pub fn tmp(&self) -> PathBuf {
        self.0.join("exec/tmp")
    }

    pub fn policy(&self) -> SandboxPolicy {
        SandboxPolicy {
            mounts: vec![
                Mount {
                    host: self.work(),
                    sandbox: WORK.into(),
                    access: Access::ReadWrite,
                },
                Mount {
                    host: self.0.join("ro"),
                    sandbox: "/ro".into(),
                    access: Access::ReadOnly,
                },
            ],
            tmp: self.tmp(),
            proxy: self.0.join("exec/proxy.sock"),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `/bin/sh -c script` in the work directory, with `env` and a `PATH`.
pub fn sh(script: &str, env: &[(&str, &str)]) -> ExecSpec {
    let mut spec = ExecSpec::new("/bin/sh", ["-c", script], WORK).with_env("PATH", "/usr/bin:/bin");
    for (key, value) in env {
        spec = spec.with_env(*key, *value);
    }
    spec
}

pub async fn spawn(instance: &dyn SandboxInstance, spec: &ExecSpec) -> Process {
    instance
        .command(spec)
        .unwrap()
        .spawn(tokio::io::stderr())
        .await
        .unwrap()
}

/// The lines of `process` to its end, and its exit code.
pub async fn output(mut process: Process) -> (Option<i32>, Vec<String>) {
    let mut lines = Vec::new();
    while let Some(line) = process.next_line().await.unwrap() {
        match line {
            Line::Text(text) => lines.push(text),
            other => panic!("not a line of text: {other:?}"),
        }
    }
    (process.wait().await.unwrap().code(), lines)
}

/// Runs `script` in a new instance of the scratch's policy, and destroys
/// the instance.
pub async fn run(
    sandbox: &dyn Sandbox,
    scratch: &Scratch,
    script: &str,
    env: &[(&str, &str)],
) -> Vec<String> {
    let policy = scratch.policy();
    let instance = sandbox.create(RunId(1), &policy).await.unwrap();
    let process = spawn(instance.as_ref(), &sh(script, env)).await;
    let (code, lines) = output(process).await;
    instance.destroy().await.unwrap();
    assert_eq!(code, Some(0), "{lines:?}");
    lines
}

/// Whether the process `pid` has ended: gone, or a zombie.
pub fn ended(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            // The state is the first field after the name, which may hold `)`.
            let (_, rest) = stat.rsplit_once(") ")?;
            Some(rest.starts_with('Z'))
        })
        .is_none_or(|zombie| zombie)
}
