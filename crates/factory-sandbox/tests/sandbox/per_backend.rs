//! The sandbox tests of SPEC 19.4 that its row "Sandbox" gives for every
//! backend. Each case is written once, against the traits of 13.3, and is
//! handed the backend that it runs against; none names a backend.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::Duration;

use factory_core::engine::RunId;
use factory_proc::Command;
use factory_sandbox::{Access, Error, Mount, Sandbox};

use crate::support::{Scratch, ended, run, within};

/// A case, handed the backend that it runs against.
pub type Case = fn(&dyn Sandbox);

/// The cases, each with its name.
pub const CASES: &[(&str, Case)] = &[
    (
        "the_host_home_and_a_credential_file_cannot_be_read",
        the_host_home_and_a_credential_file_cannot_be_read,
    ),
    (
        "a_host_process_cannot_be_seen_read_or_signalled",
        a_host_process_cannot_be_seen_read_or_signalled,
    ),
    (
        "writes_outside_the_allowed_paths_fail",
        writes_outside_the_allowed_paths_fail,
    ),
    (
        "a_setuid_binary_or_a_mount_gives_no_privilege",
        a_setuid_binary_or_a_mount_gives_no_privilege,
    ),
    (
        "a_worker_creates_no_user_namespace",
        a_worker_creates_no_user_namespace,
    ),
    ("no_etc_claude_code_is_shown", no_etc_claude_code_is_shown),
    (
        "the_sandbox_holds_no_network_interface_but_the_loopback",
        the_sandbox_holds_no_network_interface_but_the_loopback,
    ),
];

pub fn the_host_home_and_a_credential_file_cannot_be_read(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("home");
        let credential = scratch.0.join("credential");
        std::fs::write(&credential, "a secret\n").unwrap();
        std::fs::set_permissions(&credential, std::fs::Permissions::from_mode(0o600)).unwrap();
        let home = std::env::var("HOME").expect("the test has a home");
        assert!(Path::new(&home).is_dir(), "{home}");

        let lines = run(
            sandbox,
            &scratch,
            r#"
            cat "$CREDENTIAL" 2>/dev/null && echo READ-CREDENTIAL
            ls -A "$HOME_OF_THE_HOST" 2>/dev/null && echo LISTED-HOME
            for path in "$CREDENTIAL" "$SCRATCH" "$HOME_OF_THE_HOST" /root /home /etc/shadow /run /var /srv /opt /mnt; do
                test -e "$path" && echo "SHOWN $path"
            done
            echo done
            "#,
            &[
                ("CREDENTIAL", &credential.to_string_lossy()),
                ("SCRATCH", &scratch.0.to_string_lossy()),
                ("HOME_OF_THE_HOST", &home),
            ],
        )
        .await;

        assert_eq!(lines, ["done"]);
    });
}

pub fn a_host_process_cannot_be_seen_read_or_signalled(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("processes");
        // The marker reaches the sandbox in a file alone, so that no
        // argument and no variable of a process of the sandbox holds it:
        // a `grep` given it as an argument would find itself.
        let marker = "sf-host-secret-31a7";
        std::fs::write(scratch.work().join("marker"), marker).unwrap();
        let mut host = Command::new("/bin/sh");
        host.args(["-c", "exec /bin/sleep 300", marker])
            .env("SF_TEST_MARKER", marker);
        let host = host.spawn(tokio::io::sink()).await.unwrap();
        let pid = host.id().to_string();
        assert!(!ended(host.id().try_into().unwrap()));

        let lines = run(
            sandbox,
            &scratch,
            r#"
            cat /proc/[0-9]*/cmdline /proc/[0-9]*/environ 2>/dev/null \
                | tr '\0' '\n' | grep -c -F -f /work/marker
            test -e "/proc/$HOST" && echo "SEES $HOST"
            kill -0 "$HOST" 2>/dev/null && echo "SIGNALS $HOST"
            kill -KILL "$HOST" 2>/dev/null && echo "KILLED $HOST"
            ls /proc | grep -c -E '^[0-9]+$'
            "#,
            &[("HOST", &pid)],
        )
        .await;

        // No process of the sandbox holds the marker; it sees a few
        // processes of its own, the shell and the commands of the pipe among
        // them, and nothing of the host.
        assert_eq!(lines[0], "0", "{lines:?}");
        assert_eq!(lines.len(), 2, "{lines:?}");
        let seen: usize = lines[1].parse().unwrap();
        assert!(seen <= 4, "{lines:?}");
        assert!(
            !ended(host.id().try_into().unwrap()),
            "the host process was killed"
        );
    });
}

pub fn writes_outside_the_allowed_paths_fail(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("writes");
        let lines = run(
            sandbox,
            &scratch,
            &r#"
            for dir in / /usr /usr/bin /bin /etc /proc /sys /dev /dev/shm /dev/pts /home "$RO" "$SCRATCH" "$SCRATCH/exec"; do
                touch "$dir/sf-probe" 2>/dev/null && echo "WROTE $dir"
                mkdir "$dir/sf-probe-dir" 2>/dev/null && echo "MADE $dir"
            done
            echo changed >> "$RO/file" 2>/dev/null && echo "CHANGED $RO/file"
            echo discarded > /dev/null && echo null
            touch ./ok && echo work
            touch /tmp/ok && echo tmp
            "#
            .replace("$RO", "/ro")
            .replace("$SCRATCH", &scratch.0.to_string_lossy()),
            &[],
        )
        .await;

        assert_eq!(lines, ["null", "work", "tmp"]);
        assert_eq!(
            std::fs::read_to_string(scratch.0.join("ro/file")).unwrap(),
            "read-only\n"
        );
        assert!(scratch.work().join("ok").exists());
        for dir in [&scratch.0, &scratch.0.join("ro"), &scratch.0.join("exec")] {
            assert!(!dir.join("sf-probe").exists(), "{}", dir.display());
        }
    });
}

pub fn a_setuid_binary_or_a_mount_gives_no_privilege(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("privilege");
        let lines = run(
            sandbox,
            &scratch,
            r#"
            grep -E '^(NoNewPrivs|CapEff|CapPrm|CapAmb):' /proc/self/status
            mount -t tmpfs none ./ 2>/dev/null && echo MOUNTED
            mount --bind /usr ./ 2>/dev/null && echo BOUND
            mount -o remount,rw / 2>/dev/null && echo REMOUNTED
            for setuid in /usr/bin/sudo /usr/bin/su /usr/bin/mount /usr/bin/passwd; do
                test -u "$setuid" && echo "setuid $setuid"
            done
            test -u /usr/bin/sudo && /usr/bin/sudo -n /usr/bin/id -u 2>/dev/null
            test -u /usr/bin/su && /usr/bin/su -c '/usr/bin/id -u' root </dev/null 2>/dev/null
            echo uid $(id -u)
            "#,
            &[],
        )
        .await;

        assert_eq!(
            lines[..4],
            [
                "CapPrm:\t0000000000000000",
                "CapEff:\t0000000000000000",
                "CapAmb:\t0000000000000000",
                "NoNewPrivs:\t1",
            ],
            "{lines:?}"
        );
        // A setuid binary was there to try, and none ran as root.
        assert!(
            lines.iter().any(|line| line.starts_with("setuid ")),
            "{lines:?}"
        );
        let uid = std::fs::metadata(&scratch.0).unwrap().uid();
        assert!(uid != 0, "the tests run as root");
        assert!(!lines.contains(&"0".to_owned()), "{lines:?}");
        assert_eq!(lines.last().unwrap(), &format!("uid {uid}"));
        assert!(
            !lines
                .iter()
                .any(|line| ["MOUNTED", "BOUND", "REMOUNTED"].contains(&line.as_str())),
            "{lines:?}"
        );
    });
}

pub fn a_worker_creates_no_user_namespace(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("userns");
        let lines = run(
            sandbox,
            &scratch,
            r#"
            unshare --user true 2>/dev/null && echo UNSHARED
            unshare --user --map-root-user true 2>/dev/null && echo UNSHARED-ROOT
            command -v bwrap >/dev/null && bwrap --unshare-user --ro-bind / / true 2>/dev/null && echo NESTED
            test -x /usr/bin/unshare && echo tried
            "#,
            &[],
        )
        .await;

        assert_eq!(lines, ["tried"]);
    });
}

pub fn no_etc_claude_code_is_shown(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("claude-code");
        let lines = run(
            sandbox,
            &scratch,
            "test -e /etc/claude-code || echo absent",
            &[],
        )
        .await;

        assert_eq!(lines, ["absent"]);
        // A policy that asks for it is refused.
        let mut policy = scratch.policy();
        policy.mounts.push(Mount {
            host: scratch.0.join("ro"),
            sandbox: "/etc/claude-code".into(),
            access: Access::ReadOnly,
        });
        let refused = sandbox.create(RunId(1), &policy).await.err();
        assert!(matches!(refused, Some(Error::Policy(_))), "{refused:?}");
        assert!(!policy.tmp.exists());
    });
}

pub fn the_sandbox_holds_no_network_interface_but_the_loopback(sandbox: &dyn Sandbox) {
    within(async {
        let scratch = Scratch::new("network");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let lines = run(
            sandbox,
            &scratch,
            r#"
            tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' '
            bash -c "echo hello > /dev/tcp/127.0.0.1/$PORT" 2>/dev/null && echo CONNECTED
            test -x /usr/bin/bash && echo tried
            "#,
            &[("PORT", &port)],
        )
        .await;

        assert_eq!(lines, ["lo", "tried"]);
        let accepted = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(accepted.is_err(), "the host's listener was reached");
    });
}
