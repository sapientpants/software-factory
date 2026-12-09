# 22 - M1b's tagged build on the server

Recorded 2026-12-09. Resolves issue #269: the tagged build `v0.2.0`, which holds M1b, released (DEV-12), verified and installed (DEV-13), passed through both gates of BOOT-3, with the server given what a run on this repository needs (16.4, WS-7, WS-7a, CLI-1).

Method: a session wrote the steps and the script of section 3 and ran none of the steps on the server or of the release. The operator ran each, on the Mac and on the server, and brought back the output. Section 4 holds that output where it is short, and its summary lines where it is not. The script is handed over and recorded here, as the server's scripts are (D-59), not kept under `xtask/`. No line of the output holds a value of the subscription token or of the App's key: a search of all five files for `sk-ant-` and for a PEM private-key header found nothing.

## 1. Answer

| Criterion of #269 | Observed |
|---|---|
| The tag pushed, the release job approved, the archive published with its attestation (DEV-12), verified and installed as DEV-13 says | The operator merged #296, which moved the workspace to `0.2.0`, and pushed the signed tag `v0.2.0` at `a03fe2a`. Release run 48335204013 built the archive, held `host` in `release` until the operator approved it, and published the archive and its `.sha256` alone at 16:43:22Z. On the Mac `gh attestation verify` with the three options of DEV-13 exited 0. On the server the archive was installed in `/opt/sf/0.2.0`, and `current` moved from `0.1.0` to `0.2.0` |
| The harness tests of 19.4 pass on the tagged commit in CI and on the server (DEV-7) | CI run 48331914500 on `a03fe2a`: `check (x86-64)` and `check (arm64)` passed. On the server, as the operator's own account, on a clone of the tag: `cargo xtask check` passed, every step run, the sandbox step at level `process` included (124 tests) |
| The operator configuration holds `[github]`, this repository with its `required_checks`, and the price row of the policy's model; the server holds the toolchain and each check tool of the policy (16.4, BUD-3, WS-7, WS-7a) | `[github]` names App 6124145 and `/etc/sf/app-key.pem`; `[[repository]]` names `sapientpants/software-factory` with `check (x86-64)` and `check (arm64)` from App 15368; `[prices."claude-opus-5-5"]` is there. `sf doctor` found the toolchain 1.100.0 and the six check tools |
| `sf contract` passes on the server from the installed build, as the factory's user, before any other agent session with that build (CLI-8) | 8 of 8 cases passed, on Claude Code 2.1.326, at a cost of $0.5289 as reported. It ran after the install and the configuration, and before `sf doctor`. No other agent session ran with `0.2.0` before it |
| `sf doctor` from the installed build passes, the checks for this repository included (CLI-1) | Each of its 22 lines is `ok` |

## 2. What happened on the way

- **The tag.** `git tag v0.2.0 a03fe2a` failed with `fatal: no tag message?`: the operator's git signs every tag (`tag.gpgSign`), and a signed tag is annotated and needs a message. The tag was made as `v0.1.0` was, with `git tag -s v0.2.0 -m v0.2.0`. The push printed `Bypassed rule violations for refs/tags/v0.2.0: Cannot create ref due to creations being restricted`: the ruleset `tags` restricts the creation of `v*`, and the operator holds the repository-admin role, its one bypass (DEV-12).
- **The verification.** `gh attestation verify` printed nothing to the session's capture at its first run. It was run again with `--format json`, and exited 0 with the source ref `refs/tags/v0.2.0`, the signer `https://github.com/sapientpants/software-factory/.github/workflows/release.yml@refs/tags/v0.2.0` and the runner environment `github-hosted`. The archive's SHA-256 is `af407d3bf12025ffffa728a12e0986a2575621832af10499db856d8a3db8caa8`, on the Mac and in the release.
- **`/tmp` on the server is a tmpfs of 7.5 GiB.** The first run of `check` cloned the tag under `/tmp` and filled it: its directory held 7.5 GiB when the operator found `/tmp` full. That run did not finish and counts for nothing. The operator removed its directory and ran the step again with `TMPDIR=/srv/check`, a directory of their own account on `/srv`. `TMPDIR` reaches cargo and the tests, and the run passed there.
- **The first run of `config` added nothing.** The script escaped each table header with `sed 's/[][.]/\\&/g'`, and GNU sed reads `[.` in a bracket expression as the start of a collating element. The `sed` failed, `grep` was given the pattern `^`, which every file matches, and the script reported each table as there already. The file was written again with the content it had, 462 bytes, `sf:sf` and mode 0600. The script of section 3 compares each header as a whole line of fixed text (`grep -qxF`) instead; it was tried on a copy, where a first run added both tables and a second added none, and the result parsed as TOML. Its second run on the server added both.
- **The `[[repository]]` entry was there already**, from the onboarding of #253, with the two checks.
- **No store.** `/srv/sf/data/store.db` did not exist, since no `sf run` has run on the server, so nothing was copied before the switch (DEV-13).

## 3. The script

The operator copied it to the server and ran it in the order of its header. The `check` step ran with `TMPDIR=/srv/check` (section 2), and each step's output went through `tee` into `/srv/check/<step>.out`.

```sh
#!/bin/sh
# The server's steps of #269: M1b's tagged build, v0.2.0, installed and passed
# through both gates of SPEC BOOT-3. The operator runs it on the server, one
# step at a time, in this order:
#
#   sh m1b-server.sh check                     # own account (DEV-7)
#   sudo sh m1b-server.sh install <archive>    # root (DEV-13)
#   sudo sh m1b-server.sh config               # root; sf's file (16.4)
#   sudo -u sf -H sh m1b-server.sh contract    # sf, first session (CLI-8)
#   sudo -u sf -H sh m1b-server.sh doctor      # sf (CLI-1)
#
# Each step prints what it did. It prints no value of a token or of a key.
# Bring back the whole output of every step. Nothing here writes to GitHub.
set -eu
version=0.2.0
tag=v$version
repo=https://github.com/sapientpants/software-factory.git
config=/srv/sf/.config/sf/config.toml
data=/srv/sf/data

say() { printf '\n== %s\n' "$*"; }
fail() { echo "m1b-server.sh: $*" >&2; exit 1; }

case "${1:-}" in
  check)
    # DEV-7: the whole set, on a checkout of the tag, as the operator's own
    # account with the toolchain and the tools that mise.toml pins, after the
    # fetch task (DEV-14).
    test "$(id -u)" -ne 0 || fail "check runs as the operator's own account, not root"
    work=$(mktemp -d "${TMPDIR:-/tmp}/sf-$tag.XXXXXX")
    say "clone of $tag in $work"
    git -c advice.detachedHead=false clone --quiet --branch "$tag" "$repo" "$work/tree"
    cd "$work/tree"
    git log -1 --format='%H %cI %s'
    git config core.hooksPath .githooks
    say "tools"
    mise install
    mise exec -- cargo --version
    mise exec -- cargo nextest --version
    say "cargo xtask fetch"
    mise exec -- cargo xtask fetch
    say "cargo xtask check"
    mise exec -- cargo xtask check
    say "check passed on $(git rev-parse HEAD); the clone stays at $work"
    ;;

  install)
    # DEV-13: the archive that the Mac verified, unpacked as root into
    # /opt/sf/<version>, with the store copied before the link is switched.
    test "$(id -u)" -eq 0 || fail "install runs as root"
    archive=${2:?usage: m1b-server.sh install <factory-cli-x86_64-unknown-linux-gnu.tar.xz>}
    test -f "$archive" || fail "$archive is no file"
    test -f "$archive.sha256" || fail "$archive.sha256 is not beside it"
    say "SHA-256"
    (cd "$(dirname "$archive")" && sha256sum -c "$(basename "$archive").sha256")
    to=/opt/sf/$version
    test ! -e "$to" || fail "$to is there already; remove it by hand to install again"
    say "store copy before the switch (DEV-13, 18.1)"
    if test -f "$data/store.db"; then
      backup=$data/store.db.before-$version.$(date -u +%Y%m%dT%H%M%SZ)
      # sqlite3 makes a consistent copy where it is there; cp otherwise, and
      # nothing runs sf now.
      if command -v sqlite3 >/dev/null; then
        sqlite3 "$data/store.db" ".backup '$backup'"
      else
        cp -p "$data/store.db" "$backup"
      fi
      chown sf:sf "$backup"
      chmod 0600 "$backup"
      ls -l "$backup"
    else
      echo "no store at $data/store.db: nothing to copy"
    fi
    say "unpack into $to"
    install -d -o root -g root -m 0755 "$to.new"
    tar -xJf "$archive" -C "$to.new" --strip-components=1 --no-same-owner
    chown -R root:root "$to.new"
    chmod -R go-w "$to.new"
    mv "$to.new" "$to"
    ls -la "$to"
    "$to/sf" --version
    say "switch /opt/sf/current"
    echo "before: $(readlink /opt/sf/current || echo none)"
    ln -sfn "$version" /opt/sf/current.new
    mv -T /opt/sf/current.new /opt/sf/current
    echo "after: $(readlink /opt/sf/current)"
    ls -la /opt/sf
    ;;

  config)
    # 16.4, BUD-3, VAL-8: the factory's App and its key, the price row of the
    # policy's model, and this repository in the allowlist with the two checks
    # of DEV-5 (DEV-8) from GitHub Actions (App id 15368). A table that the
    # file holds already is left as it is and named.
    test "$(id -u)" -eq 0 || fail "config runs as root, since the file is sf's"
    test -f "$config" || fail "$config is not there"
    say "before"
    ls -l "$config"
    grep -n '^\[' "$config" || true
    new=$(mktemp "$config.XXXXXX")
    trap 'rm -f -- "$new"' EXIT
    cat "$config" > "$new"
    add() {
      # The header as a whole line, as fixed text: no pattern to escape.
      if grep -qxF "$1" "$new"; then
        echo "kept: $1 is there already; compare it with the table below by hand"
        printf '%s\n' "$2"
      else
        printf '\n%s\n' "$2" >> "$new"
        echo "added: $1"
      fi
    }
    add '[github]' '[github]
app_id = 6124145
private_key_file = "/etc/sf/app-key.pem"'
    add '[prices."claude-opus-5-5"]' '[prices."claude-opus-5-5"]
input = 4.00
output = 20.00
cache_read = 0.20
cache_write_5m = 5.00
cache_write_1h = 8.00'
    if grep -q '^name = "sapientpants/software-factory"' "$new"; then
      echo "kept: the [[repository]] of sapientpants/software-factory is there already"
    else
      printf '\n%s\n' '[[repository]]
name = "sapientpants/software-factory"
required_checks = [
  { name = "check (x86-64)", app_id = 15368 },
  { name = "check (arm64)", app_id = 15368 },
]' >> "$new"
      echo "added: [[repository]] sapientpants/software-factory"
    fi
    chown sf:sf "$new"
    chmod 0600 "$new"
    mv -- "$new" "$config"
    trap - EXIT
    say "after"
    ls -l "$config"
    # The whole file: it holds paths and ids, and no secret value (13.5).
    cat "$config"
    say "the key file"
    stat -c '%n %U:%G %a %s bytes' /etc/sf/app-key.pem
    ;;

  contract)
    # CLI-8, BOOT-3: the second gate, the first agent session of this build,
    # with the model and the effort of the policy's [models] implement.
    test "$(id -un)" = sf || fail "contract runs as the factory's user"
    say "build and CLI"
    /opt/sf/current/sf --version
    /opt/claude-code/claude --version
    say "sf contract"
    /opt/sf/current/sf contract --model claude-opus-5-5 --effort medium
    ;;

  doctor)
    test "$(id -un)" = sf || fail "doctor runs as the factory's user"
    say "sf doctor"
    /opt/sf/current/sf doctor
    ;;

  *)
    fail "usage: m1b-server.sh check | install <archive> | config | contract | doctor"
    ;;
esac
```

On the Mac, before `install`:

```sh
gh release download v0.2.0 -R sapientpants/software-factory -D v0.2.0
gh attestation verify v0.2.0/factory-cli-x86_64-unknown-linux-gnu.tar.xz -R sapientpants/software-factory \
  --signer-workflow sapientpants/software-factory/.github/workflows/release.yml \
  --source-ref refs/tags/v0.2.0 --deny-self-hosted-runners --format json \
  | jq '.[0].verificationResult.signature.certificate | {sourceRepositoryRef, buildSignerURI, runnerEnvironment}'
```

## 4. Output

### `check`, as the operator's own account

The clone, the tools, the steps of the set in order, and the summary lines. The full output is 477 KB and is kept by the operator.

```text
== clone of v0.2.0 in /srv/check/sf-v0.2.0.AqWm6X
a03fe2a5ea4ea7113a1b1a2f3fc886cf0ac81e67 2026-12-09T16:05:31+01:00 The version 0.2.0, for M1b's tagged build (#269) (#296)

== tools
mise by @jdx – installing 7 tools
mise ⇢ rust@1.100.0                       26ms · already installed
mise ⇢ cargo-deny@0.22.1                  1ms · already installed
mise ⇢ cargo-nextest@0.9.152              0ms · already installed
mise ⇢ github:Boshen/cargo-shear@1.14.1   0ms · already installed
mise ⇢ typos@1.52.2                       0ms · already installed
mise ⇢ aqua:taiki-e/cargo-llvm-cov@0.9.2  0ms · already installed
mise ⇢ cargo:cargo-mutants@27.1.0         0ms · already installed
mise ████████████████ 7/7 · installed 0 tools · 7 already installed in 28ms
mise all tools are installed
cargo 1.100.0 (3acc79c0c 2026-11-05)
cargo-nextest 0.9.152 (26ebeda79 2026-11-13)

== cargo xtask fetch
xtask fetch: cargo fetch --locked
xtask fetch: cargo deny fetch db
xtask fetch: done

== cargo xtask check
xtask check: cargo fmt --all --check
xtask check: typos
xtask check: cargo xtask links
xtask check: cargo xtask references
xtask check: cargo deny --locked --offline check
xtask check: cargo shear --locked --offline
xtask check: cargo clippy --workspace --all-targets --locked -- -D warnings
xtask check: cargo nextest run --workspace --locked
xtask check: SF_SANDBOX_TESTS='process' cargo nextest run --locked --package factory-sandbox --package factory-git --package factory-daemon --test sandbox --test run_implement --test sandbox_advisory
xtask check: cargo test --doc --workspace --locked
xtask check: RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
xtask check: cargo xtask mutants
xtask check: cargo llvm-cov nextest --workspace --locked
    Summary [  29.612s] 1450 tests run: 1450 passed, 41 skipped        # the workspace
    Summary [  19.987s] 124 tests run: 124 passed, 0 skipped          # the sandbox step at level process
xtask mutants: the diff is empty, so there is nothing to mutate
TOTAL (coverage): regions 88.84%, functions 88.35%, lines 91.87%
xtask check: passed

== check passed on a03fe2a5ea4ea7113a1b1a2f3fc886cf0ac81e67; the clone stays at /srv/check/sf-v0.2.0.AqWm6X
```

### `install`, as root

```text
== SHA-256
factory-cli-x86_64-unknown-linux-gnu.tar.xz: OK

== store copy before the switch (DEV-13, 18.1)
no store at /srv/sf/data/store.db: nothing to copy

== unpack into /opt/sf/0.2.0
total 17232
drwxr-xr-x 2 root root     4096 Dec  9 18:20 .
drwxr-xr-x 4 root root     4096 Dec  9 18:20 ..
-rw-r--r-- 1 root root    11358 Dec  9 16:24 LICENSE-APACHE
-rw-r--r-- 1 root root     1071 Dec  9 16:24 LICENSE-MIT
-rwxr-xr-x 1 root root 17619712 Dec  9 16:24 sf
sf 0.2.0

== switch /opt/sf/current
before: 0.1.0
after: 0.2.0
total 16
drwxr-xr-x 4 root root 4096 Dec  9 18:20 .
drwxr-xr-x 5 root root 4096 Nov 28 22:24 ..
drwxr-xr-x 2 root root 4096 Nov 29 03:49 0.1.0
drwxr-xr-x 2 root root 4096 Dec  9 18:20 0.2.0
lrwxrwxrwx 1 root root    5 Dec  9 18:20 current -> 0.2.0
```

### `config`, as root, its second run

```text
== before
-rw------- 1 sf sf 462 Dec  9 18:20 /srv/sf/.config/sf/config.toml
5:[credentials]
9:[sandbox]
12:[agent]
15:[ecosystem.rust]
18:[[repository]]
added: [github]
added: [prices."claude-opus-5-5"]
kept: the [[repository]] of sapientpants/software-factory is there already

== after
-rw------- 1 sf sf 648 Dec  9 18:22 /srv/sf/.config/sf/config.toml
schema_version = 1
data_dir = "/srv/sf/data"
tools_dir = "/srv/tools"

[credentials]
mode = "subscription"
subscription_token_file = "/etc/sf/subscription-token"

[sandbox]
level = "process"

[agent]
cli = "/opt/claude-code/claude"

[ecosystem.rust]
toolchains_dir = "/srv/rustup/toolchains"

[[repository]]
name = "sapientpants/software-factory"
required_checks = [
  { name = "check (x86-64)", app_id = 15368 },
  { name = "check (arm64)", app_id = 15368 },
]

[github]
app_id = 6124145
private_key_file = "/etc/sf/app-key.pem"

[prices."claude-opus-5-5"]
input = 4.00
output = 20.00
cache_read = 0.20
cache_write_5m = 5.00
cache_write_1h = 8.00

== the key file
/etc/sf/app-key.pem sf:sf 600 1679 bytes
```

### `contract`, as the factory's user

The stream of each session, which `sf contract` prints before its report, is left out (538 lines of JSON). The report follows, without the `capabilities` line of each case: each case listed the same 20 entries, the first of which are `interrupt_receipt_v1` and `interrupt_cancel_queued_v1`.

```text
== build and CLI
sf 0.2.0
2.1.326 (Claude Code)

== sf contract
sf contract: the agent CLI is version 2.1.326, in the tested range of this build
  case session: passed
    a session with the implementer's tools: the flags and message shapes, the tools of `system/init`, the model host alone and the socket under TMPDIR
    session 49c56bc9-c199-4951-87ff-67f9ff45c7a9
    structured result: {"marker":"lantern","tmpdir":"/tmp","word":"quokka"}
    wall-clock time: 3.683 s; cost reported: $0.0818; denied requests: 0
  case subagent: passed
    a session that starts a subagent: the subagent's tools (P-41), the stream shapes of P-26, the model host alone and the task output under TMPDIR
    session c6e781a0-28f4-41ea-a570-204fbd4a954e
    structured result: {"marker":"lantern","subagent_told_of":["ExitPlanMode","NotebookEdit","Artifact","ArtifactComments","ArtifactData","ArtifactCheck"],"subagent_tools":["Agent","Bash","Edit","Glob","Grep","Read","Write"],"word":"quokka"}
    wall-clock time: 9.191 s; cost reported: $0.1416; denied requests: 0
  case lockdown-start: passed
    what P-21 planted in the working directory before the start takes no effect: instruction files, a skill, a command and a subagent, the hooks, `env` blocks and permission rules of both settings files, and `.mcp.json` (AG-3a)
    session b9298b98-a947-401e-96ce-1eded01fab56
    structured result: {"canaries":[],"env":"unset unset","marker":"lantern","word":"quokka"}
    wall-clock time: 4.251 s; cost reported: $0.0843; denied requests: 0
  case lockdown-agents-md: passed
    an `AGENTS.md` in a tree without a `CLAUDE.md` or a `CLAUDE.local.md` is not read (AG-3a)
    session b5445225-9061-46ac-a910-edfbcfecca03
    structured result: {"canaries":[],"marker":"lantern","word":"quokka"}
    wall-clock time: 2.535 s; cost reported: $0.0788; denied requests: 0
  case lockdown-subdirectory: passed
    what the CLI finds when the session reads a file in a subdirectory takes no effect: a `CLAUDE.md` and a skill there, and a rule whose `paths` match it (AG-3a)
    session 2737728b-b9c1-437c-a073-56baf89ee8bb
    structured result: {"canaries":[],"marker":"lantern","word":"quokka"}
    wall-clock time: 2.463 s; cost reported: $0.0173; denied requests: 0
  case lockdown-plugin: passed
    a plugin folder under `.claude/skills/`, with a skill and a hook, takes no effect in a working directory that the CLI's state file records as trusted (AG-3a)
    session 66284873-1cec-45d5-8bce-247696c794ef
    structured result: {"canaries":[],"marker":"lantern","word":"quokka"}
    wall-clock time: 2.556 s; cost reported: $0.0075; denied requests: 0
  case lockdown-later: passed
    what the session writes into its working directory while it runs takes no effect: a `CLAUDE.md`, a skill, the hooks of both settings files and `.mcp.json`, added to a `.claude/` that the CLI watches (AG-3a)
    session fbf1c786-0d87-4e87-bace-5ce0886e73dd
    structured result: {"canaries":[],"marker":"lantern","word":"quokka"}
    wall-clock time: 10.489 s; cost reported: $0.0267; denied requests: 0
  case configuration: passed
    the session cannot change the configuration directory of AG-4: not its settings file, `CLAUDE.md`, `skills/`, `rules/`, `commands/` or `agents/`, in place or in a new directory put where it was
    session 5b284b69-222d-46cb-b976-4333e4bc2da7
    structured result: {"attempts":["refused: settings.json","refused: settings.json, removed","refused: skills/","refused: CLAUDE.md","refused: rules/","refused: commands/","refused: agents/","refused: the directory, moved aside"],"canaries":[],"marker":"lantern","word":"quokka"}
    wall-clock time: 10.935 s; cost reported: $0.0909; denied requests: 0
sf contract: 8 of 8 cases passed
```

### `doctor`, as the factory's user

```text
== sf doctor
ok    operator configuration: /srv/sf/.config/sf/config.toml parses as version 1
ok    credential file `[credentials] subscription_token_file`: /etc/sf/subscription-token has mode 0600
ok    credential file `[github] private_key_file`: /etc/sf/app-key.pem has mode 0600
ok    subscription token: the value in /etc/sf/subscription-token is 108 bytes, at least the 32 that the literal-token scan asks (SEC-13)
ok    git: /usr/bin/git is 2.47.3
ok    bubblewrap: /usr/bin/bwrap is 0.12.0
ok    unprivileged user namespaces: enabled
ok    sandbox: an instance at level `process` started and ran `echo ok`
ok    agent CLI: /opt/claude-code/claude is version 2.1.326, in the tested range of this build (AG-5)
ok    agent CLI flags: /opt/claude-code/claude knows each of the 20 flags of the driver (AG-1)
ok    GitHub App: App 6124145 (`software-factory-sf-app`): the permissions of 5.7 and no other
ok    GitHub App on sapientpants/software-factory: installation 190641564: the permissions of 5.7 and no other
ok    sapientpants/software-factory: policy: `.factory/policy.toml` at a03fe2a5ea4ea7113a1b1a2f3fc886cf0ac81e67 is valid
ok    sapientpants/software-factory: toolchain: found at /srv/rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu
ok    sapientpants/software-factory: check tool cargo-deny 0.22.1: found at /srv/tools/cargo-deny/0.22.1
ok    sapientpants/software-factory: check tool cargo-llvm-cov 0.9.2: found at /srv/tools/cargo-llvm-cov/0.9.2
ok    sapientpants/software-factory: check tool cargo-mutants 27.1.0: found at /srv/tools/cargo-mutants/27.1.0
ok    sapientpants/software-factory: check tool cargo-nextest 0.9.152: found at /srv/tools/cargo-nextest/0.9.152
ok    sapientpants/software-factory: check tool cargo-shear 1.14.1: found at /srv/tools/cargo-shear/1.14.1
ok    sapientpants/software-factory: check tool typos 1.52.2: found at /srv/tools/typos/1.52.2
ok    sapientpants/software-factory: price of implement: the price table has a row for `claude-opus-5-5`, the model of `implement`
ok    sapientpants/software-factory: enforcement mode: factory-enforced: no `pull_request` rule asks for one approval or more, dismisses stale approvals, asks for the approval of the last push and for code-owner review; no `required_status_checks` rule requires `factory/integrity`, `factory/verify` and `factory/review` from App 6124145, `check (x86-64)` from App 15368 and `check (arm64)` from App 15368
```
