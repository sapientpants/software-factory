# Probe answers

The answers to the probes of SPEC 23.2, one section per probe, added when the probe is answered. Each section says when and how the answer was observed, what was observed, and what is still open.

## P-16: bubblewrap and `/dev/kvm` on GitHub-hosted runners

Answered 2026-11-19 for #18, by workflow runs on `sapientpants/sf-scratch`. The documentary research behind the question is [13-github-runner-sandboxing](https://github.com/sapientpants/software-factory/blob/b6b9e0da7d2c7733a85045d395a849ca19b38a98/docs/research/13-github-runner-sandboxing.md) (#10); "report 13" below.

**Answer.** Hosted Linux runners of both architectures run bubblewrap with user namespaces once a setup step lifts Ubuntu's AppArmor restriction. On the 24.04 images they also do so in a network namespace without egress, but not inside a container under Docker's default confinement. `/dev/kvm` is present on x86-64 runners, on Azure and on AWS, and absent on arm64 runners. No guest was booted.

### Method

Two workflows on the branch `probe/p-16` of the scratch repository, at commit [`1f934b9`](https://github.com/sapientpants/sf-scratch/tree/1f934b934c5d073f7953b596f3beeec04c25ffaf/.github/workflows). They use no actions and `permissions: {}`; each is one shell step that prints a result line per test. `probe-p16.yml` did not change after the branch's first commit, `50e15d3`.

| Workflow | Labels | Runs |
|---|---|---|
| `probe-p16.yml` | `ubuntu-24.04`, `ubuntu-26.04`, `ubuntu-24.04-arm`, `ubuntu-26.04-arm` | [44474409661](https://github.com/sapientpants/sf-scratch/actions/runs/44474409661) (attempts 1 and 2), [44474946848](https://github.com/sapientpants/sf-scratch/actions/runs/44474946848), [44598159862](https://github.com/sapientpants/sf-scratch/actions/runs/44598159862), [44600448388](https://github.com/sapientpants/sf-scratch/actions/runs/44600448388): 20 jobs |
| `probe-p16-offline.yml` | `ubuntu-24.04`, `ubuntu-24.04-arm` | [44598159752](https://github.com/sapientpants/sf-scratch/actions/runs/44598159752), before the by-address egress test was added, and [44600448415](https://github.com/sapientpants/sf-scratch/actions/runs/44600448415) (attempts 1 and 2): 6 jobs. A first run, [44474947402](https://github.com/sapientpants/sf-scratch/actions/runs/44474947402), had defects in the probe script and is used only where stated. |

Of the 10 x86-64 jobs of `probe-p16.yml`, 3 ran on AWS (`ubuntu-26.04` once, `ubuntu-24.04` twice; instance type `m8id.xlarge`) and 7 on Azure. All 10 arm64 jobs ran on Azure. Of the 6 jobs of `probe-p16-offline.yml`, one x86-64 job ran on AWS and the rest on Azure. Every test below had the same outcome in every job that ran it. Actions logs expire, so the results are copied here.

### The images

| | `ubuntu-24.04`, `ubuntu-24.04-arm` | `ubuntu-26.04`, `ubuntu-26.04-arm` |
|---|---|---|
| OS | Ubuntu 24.04.5 LTS | Ubuntu 26.04.1 LTS |
| Kernels seen | `7.0.0-1017-azure`, `7.0.0-1014-aws` | `7.0.0-1019-azure`, `7.0.0-1020-azure`, `7.0.0-1016-aws` |
| `bubblewrap` | Not installed; `apt-get install` gives 0.9.0 | Installed, 0.11.1 |
| AppArmor profile for `bwrap` | None | `/etc/apparmor.d/bwrap-userns-restrict`, loaded as `bwrap` and `unpriv_bwrap` |
| `kernel.apparmor_restrict_unprivileged_userns` | 1 | 1 |

### bubblewrap

The tests, each as the runner's unprivileged user:

- **basic:** `bwrap --unshare-all --die-with-parent --ro-bind / / --proc /proc --dev /dev --tmpfs /tmp -- true`
- **caps:** the same with `--uid 0 --gid 0 --cap-add ALL`, running `mount -t tmpfs tmpfs /mnt` inside
- **nested:** basic, running a second `bwrap --unshare-all` inside
- **copy:** basic, with a copy of the `bwrap` binary at another path
- **unshare:** `unshare --user --map-root-user --mount -- mount -t tmpfs tmpfs /mnt`, without bubblewrap

| Image | State | basic | caps | nested | copy | unshare |
|---|---|---|---|---|---|---|
| 24.04 | As provisioned | fail | fail | fail | fail | fail |
| 24.04 | sysctl set to 0 | ok | ok | ok | ok | ok |
| 26.04 | As provisioned | ok | fail | fail | fail | fail |
| 26.04 | sysctl set to 0 | ok | fail | fail | ok | ok |
| 26.04 | Profile unloaded, sysctl 1 | fail | fail | fail | fail | fail |
| 26.04 | Profile unloaded, sysctl set to 0 | ok | ok | ok | ok | ok |

On 24.04 the failure is `bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted`, with `apparmor="DENIED" operation="capable" profile="unprivileged_userns"` in the kernel log. On 26.04 with the profile loaded, AppArmor denies capabilities to a process inside the sandbox, whatever the sysctl says; the kernel log shows `profile="unpriv_bwrap"` denying `sys_admin` and `dac_override`. So on 26.04 an escape test could pass because of AppArmor and not because of the factory's sandbox policy, unless the profile is unloaded.

The setup that made every test pass:

```yaml
# ubuntu-24.04, ubuntu-24.04-arm
- run: sudo apt-get update && sudo apt-get install -y bubblewrap
- run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
```

```yaml
# ubuntu-26.04, ubuntu-26.04-arm
- run: |
    sudo apparmor_parser -R /etc/apparmor.d/bwrap-userns-restrict
    sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
```

### bubblewrap without network access

VAL-6 asks CI to build and test without network access, in a container. Observed on `ubuntu-24.04` and `ubuntu-24.04-arm` (Docker 28.0.4), after the setup above. **loopback** binds and connects on `127.0.0.1`. **egress** is `curl https://github.com` and, in the four later jobs, also `curl https://1.1.1.1`; both succeeded on the runner itself. "none" means the first failed to resolve the name and the second failed to connect.

| Where the tests ran | basic | nested | loopback | egress |
|---|---|---|---|---|
| A network namespace on the runner holding only `lo` (`ip netns`), as the runner's user | ok | ok | ok | none |
| `docker run --network none`, default confinement | fail | fail | ok | none |
| … with `--security-opt seccomp=unconfined` | fail | fail | ok | none |
| … with `--security-opt apparmor=unconfined` | fail | fail | ok | none |
| … with both | fail | fail | ok | none |
| … with both and `--security-opt systempaths=unconfined` | ok | ok | ok | none |
| … with `--privileged` | ok | ok | ok | none |

The container was `ubuntu:24.04` with `bubblewrap` installed, running as an unprivileged user. Under default confinement the failure is `bwrap: No permissions to create new namespace`; with seccomp and AppArmor both lifted it is `bwrap: Can't mount proc on /newroot/proc: Operation not permitted`. Of the option sets tried, bubblewrap ran only in the two that remove the seccomp filter, the AppArmor profile and the masked system paths together. The arm64 job of the first run gave the same container results.

The network-namespace row was observed in all 6 jobs, the AWS-hosted one included. The command that entered the namespace as the runner's user:

```sh
sudo ip netns add offline
sudo ip netns exec offline ip link set lo up
sudo ip netns exec offline setpriv --reuid="$(id -u)" --regid="$(id -g)" --init-groups -- <command>
```

In the first run, `sudo -u "$USER"` in place of `setpriv` printed `sudo: unable to resolve host` on an AWS-hosted job, where the host name does not resolve without DNS.

A test that expects an internet host to be unreachable passes in such a namespace whatever the sandbox does (DEV-6).

### `/dev/kvm`

| Runners | Observed |
|---|---|
| x86-64, both images, Azure (7 jobs) and AWS (3 jobs) | `/dev/kvm` exists as `crw-rw---- root kvm`, and the runner's user cannot open it. After the udev rule from GitHub's changelog (report 13, section 3) it is `crw-rw-rw-`, and `KVM_GET_API_VERSION` and `KVM_CREATE_VM` succeed. No guest was booted. |
| arm64, both images, Azure (10 jobs) | No `/dev/kvm`. |

### Against report 13

- Its inference about 26.04 (unload the profile, then set the sysctl) is confirmed, as is the single sysctl on 24.04.
- `bubblewrap` is preinstalled on the 26.04 images and not on the 24.04 images; the report found no statement either way.
- `/dev/kvm` exists on AWS-hosted x86-64 runners; no source said so.
- `ubuntu-24.04-arm` has no `/dev/kvm`, as the maintainer said and against the user report in finding 30.

### Still open

- Whether a Firecracker or Cloud Hypervisor guest boots on a hosted runner. Not tried. GitHub does not support nested virtual machines there (report 13, finding 21), so the design does not depend on it (DEV-7).
- The network namespace and the container on the 26.04 images. Not tried; the workflow pins 24.04 (DEV-5).
- The factory's own sandbox, with its seccomp filter, in place of these stand-in commands, and a whole `cargo xtask check` inside the network namespace. The first CI run is that observation.

## P-7: capture from a hostile work tree

Answered 2026-11-19 for #6, by a prototype of the git commands of SPEC 9.4 run against a hostile-tree suite. The prototype and the output of its three runs are on the branch `prototype/capture-hostile-tree`, at commit [`97c07f3`](https://github.com/sapientpants/software-factory/tree/97c07f35141201fd02ae4edddfba315ffc08ddd5/crates/factory-git/prototype/capture). It is throwaway code and not the implementation.

**Answer.** The design of 9.4 holds. Scan, sandboxed staging into a quarantine, host-side ingest, `commit-tree` and `checkout-index` gave the right candidate or the right rejection in every case, and nothing from a workspace executed. The ignore rules are the `.gitignore` files of the workspace as they stand at capture, read by `git ls-files --others --exclude-standard`, and no other source. Seven points of 9.4 had to be made exact or changed; they are listed under "What changed in the spec".

### Method

`capture_proto.py` builds a mirror that also holds an unmerged branch of another run. For each case it makes a `host.git` (WS-10) and a workspace (WS-1), makes the workspace hostile in one way, and runs capture as four layers:

1. the scan, by `lstat` only;
2. the listing of the change set by the staging git, checked by the host against the scan's inventory;
3. staging, the tree and the pack;
4. ingest into `host.git`.

It carries on past the first rejection, so the verdict of every layer on every case is seen. Hostile git configuration and hooks name a canary script that leaves a file behind when it runs.

| Run | git | The staging git ran |
|---|---|---|
| macOS 27.0.1, APFS (not case-sensitive) | 2.56.1 | without a sandbox |
| Debian 13.7 in Docker on arm64, as an unprivileged user | 2.47.3 | without a sandbox |
| The same | 2.47.3 | under bubblewrap 0.12.0 with `--unshare-all`: the workspace read-only, `quarantine/` writable except for its `config`, `host.git/objects` read-only, and nothing else of the run directory |

The bubblewrap arguments were written by hand for the prototype, which started one instance per git command. It is not the factory's sandbox and has no seccomp filter. The three runs agree except where a difference is stated. In the bubblewrap run the canary script is outside the sandbox and could not have run, so "nothing executed" rests on the two runs without a sandbox. Four single observations cited below are not in those runs; `extra_checks.sh` shows them, on git 2.56.1, 2.47.3 and 2.39.5 (Debian 12).

### The commands

Every git process gets an environment of exactly these variables: `PATH`, `HOME=/nonexistent`, `LC_ALL=C`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_ATTR_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GIT_NO_REPLACE_OBJECTS=1`, `GIT_NO_LAZY_FETCH=1`. Every command also carries `--attr-source=4b825dc642cb6eb9a060e54bf8d69288fbee4904`, the empty tree. Below, `git` stands for git with both.

```sh
# Host, before the sandbox starts. quarantine/ is a scratch repository.
git init -q --bare --template= quarantine
#   write quarantine/config (below)
#   write quarantine/objects/info/alternates: one line, the path of host.git/objects

# Sandbox. S is git --git-dir=quarantine --work-tree=workspace, with GIT_INDEX_FILE=quarantine/index
S read-tree <previous tree>
S update-index -q --refresh
S diff-files -z --raw --no-renames --ignore-submodules=all   # tracked paths: M, D or T
S ls-files -z --others --exclude-standard                    # untracked paths, ignore rules applied
#   host: check both lists against the scan's inventory, and stop here on a rejection
S update-index -z --force-remove --stdin                     # stdin: the D paths
S update-index -z --add --stdin                              # stdin: every other listed path
S diff-files ...; S ls-files ...                             # the two listings again: both must be empty now
S write-tree                                                 # stdout: the tree name
S pack-objects --revs --stdout --local -q                    # stdin: the tree name; stdout: a pack

# Host. ingest/ is a new, empty object directory (incoming/ in the prototype). H is git --git-dir=host.git,
# I is H with GIT_OBJECT_DIRECTORY=ingest GIT_ALTERNATE_OBJECT_DIRECTORIES=host.git/objects
I index-pack --stdin --strict --max-input-size=<cap>         # stdin: the pack
I cat-file -t <tree>                                         # must print "tree"
I ls-tree -r -t -z -l --full-tree <tree>                     # modes, sizes and names
I diff-tree -r -z --raw --no-renames --no-abbrev <previous tree> <tree>
#   host: move ingest/pack/* into host.git/objects/pack/, the .idx file last; delete ingest/
H commit-tree --no-gpg-sign <tree> -p <parent> -F -          # identity and dates in GIT_AUTHOR_* and GIT_COMMITTER_*

# Export, into a new and empty export/<sha>
GIT_INDEX_FILE=<temporary index> H read-tree <candidate>
GIT_INDEX_FILE=<temporary index> H --work-tree=export/<sha> checkout-index -a
```

`quarantine/config`, the only configuration file the staging git reads, and read-only to it (SEC-6):

```ini
[core]
	repositoryformatversion = 0
	bare = false
	fileMode = true
	symlinks = true
	ignoreCase = false
	precomposeUnicode = false
	protectHFS = true
	protectNTFS = true
	autocrlf = false
	safecrlf = false
	fsmonitor = false
	untrackedCache = false
	hooksPath = /dev/null
	attributesFile = /dev/null
	excludesFile = /dev/null
	logAllRefUpdates = false
[gc]
	auto = 0
[maintenance]
	auto = false
[submodule]
	recurse = false
```

### What each layer did

"Stops it" is the first layer that rejected. The last column is what the later layers did when the prototype carried on regardless.

| Case | Stops it | Later layers |
|---|---|---|
| Edits, a new file, a deletion, a new symlink, a file that became a directory and a directory that became a file | Nothing: candidate | Every path of the tree has in the export the bytes and the executable bit it has in the workspace. An empty directory is not in the tree. |
| Executable bits | Nothing: candidate | File modes `0755` and `4755` give `100755`; `0644` and `0666` give `100644`. A change of mode alone is listed as a modification. |
| A file the staging user cannot read | Staging | `update-index --add`: `open("src/locked.rs"): Permission denied`, exit 128 |
| The root `.git` made hostile: `core.fsmonitor`, `core.hooksPath`, `core.pager`, a filter driver, `diff.external`, aliases, hooks, `info/exclude` holding `*`, `info/attributes`, a FIFO | Nothing: candidate | None of it is read. A new file is captured although `info/exclude` ignores everything. |
| The root `.git` replaced by a gitfile | Nothing: candidate | Not read |
| A nested repository: a `.git` directory with or without commits, a gitfile, a `.git` symlink | Scan | Git lists the directory as one path, `vendor/nested/`, which the listing check rejects as not a file. `update-index --add` prints `Ignoring path vendor/nested/` and exits 0. |
| A `.git` file that names no repository; under bubblewrap also the gitfile and the symlink, whose targets are outside the sandbox | Scan | Git descends into the directory, stages the other files and leaves `.git` out without a message. No later layer notices. |
| A nested repository in an ignored directory | Scan | Git lists nothing. No later layer notices. |
| A directory named `.GIT` (Linux only), `.git` with a trailing space, `git~1`, `.g<U+200C>it`; a file named `x\.git\config` | Scan | Git lists the files inside as ordinary untracked files. `update-index --add` prints `Ignoring path ...` for each and exits 0. |
| A directory that holds `HEAD`, `config`, `objects/` and `refs/` but is not named `.git` | Nothing: candidate | Its files are staged like any others (see "Still open"). |
| Symlinks to `/etc`, to a directory outside the workspace, to a directory inside it, and to nothing; a tracked directory replaced by a symlink to a directory that holds a file of the same name | Nothing: candidate | Each symlink is one `120000` entry. The tracked files that were behind the replaced directory are deletions. No content from behind a symlink entered `host.git`. |
| An untracked FIFO or Unix socket, at the top level or in an ignored directory | Scan | Git lists nothing. No later layer notices. |
| A tracked file replaced by a FIFO | Scan | Listed as modified; the listing check rejects it; `update-index --add`: `unsupported file type`, exit 128 |
| Hard links, between two workspace paths and to a file outside the workspace | Nothing: candidate | Two entries with one blob. The export holds separate files. The content of the outside file is captured. |
| `.gitattributes` with a filter whose driver is defined in the workspace's `.git/config`, `eol`, `working-tree-encoding`, `ident`, `export-ignore`, `-diff` and the Git LFS line | Nothing: candidate | See "Attributes" below |
| An agent-edited `.gitignore` | Nothing: candidate | See "Ignore rules" below |
| `.gitignore` replaced by a symlink to a file outside that ignores everything | Nothing: candidate | Not followed: `warning: unable to access '.gitignore': Too many levels of symbolic links`. The symlink is staged as a type change. |
| A 6 MiB untracked file | Listing check | Staged anyway, ingest rejects the blob by its size |
| A 6 MiB file in an ignored directory | Nothing: candidate | Not listed |
| A sparse file of 1 TiB apparent size | Listing check | Rejected by its `lstat` size. Nothing read it. |
| 11 new files of 4.9 MiB | Listing check | Staged anyway, `index-pack`: `pack exceeds maximum allowed size` |
| Two names that differ only in case, in one directory (Linux only) | Nothing in 9.4 | Git stages both, and the tree holds both. The prototype's ingest carried a check of its own that rejects them; the spec has no such rule (see "Still open"). |
| Names with a newline, a tab, a quote, a leading space, a leading dash, `--stdin`, bytes that are not UTF-8 (Linux only), 255 bytes | Nothing: candidate | All captured and exported |

### Findings

**The scan is the only layer that sees what git leaves out.** Git lists neither an untracked FIFO or socket, nor an entry named `.git` that it does not take for a repository, nor anything in an ignored directory. A capture without the scan builds a candidate that lacks them and reports nothing. The scan must also come first: with `.gitignore` replaced by a FIFO and the scan skipped, `ls-files` blocked until the prototype's timeout killed it.

**`update-index` exits 0 on a path it refuses.** For a nested repository and for every name equivalent to `.git` it prints `Ignoring path ...` on standard error and carries on, so its exit status says nothing about whether the listed paths were staged. The prototype runs the two listing commands again after staging; anything they still list was not staged. `git add -A` is no substitute: on a nested repository it prints `warning: adding embedded git repository` and stages a gitlink.

**Deletions need `--force-remove`, and go first.** When a tracked directory is replaced by a symlink, `update-index --remove` refuses the files that were in it (`'src/lib.rs' is beyond a symbolic link`, exit 128). `--force-remove` for the deleted paths, in a first invocation, handles that case and the file-to-directory and directory-to-file swaps (`extra_checks.sh`, check 2).

**Nothing from a workspace executed, with one exception that was constructed on purpose.** The canary stayed untouched in every case above. The exception: a base tree with a gitlink, and at that path a nested repository whose `HEAD` is the commit the gitlink names. `diff-files --ignore-submodules=none` then starts `git status` inside the nested repository, and that process ran the nested repository's `core.fsmonitor` command (`extra_checks.sh`, check 4, where that setting is the only hostile one). With `--ignore-submodules=all` nothing ran. The scan rejects such a workspace, and claim refuses a base tree with a submodule entry (8.2).

**Ignore rules.** In the staging git the only source is the `.gitignore` files in the workspace. `quarantine/info/exclude` does not exist, `core.excludesFile` is `/dev/null`, and the workspace's own `.git/info/exclude` is never read. With `.gitignore` edited to drop `target/`, add `hidden/` and add `!build/shown.log`:

| Path | In the candidate |
|---|---|
| `.gitignore` itself | Yes, as a modification |
| `hidden/tool.rs`, newly ignored | No |
| `target/debug/app`, no longer ignored | Yes |
| `build/shown.log`, un-ignored by the `!` rule | Yes |
| `build/keep.log`, tracked at base, matches `*.log`, modified | Yes, with the modification |
| `vendor/self/blob.rs` and `vendor/self/.gitignore`, where that file holds `*` | No, neither |

So an agent's edit to an ignore file takes effect in the same capture. A root `.gitignore` edit is itself in the candidate, where 11.3 flags it. A new `.gitignore` that ignores its own directory leaves no trace in the candidate. What it hides stays in the workspace and reaches no gate. An ignore rule never removes or freezes a tracked path.

**Attributes.** With the empty attribute source, staging stores the workspace's bytes and the export writes the blob's bytes, so in every case each path of the candidate had in the export the bytes it had in the workspace. The filter driver was not run and the Git LFS pointer file was staged as the text it is. With in-tree attributes instead:

| Staging | Export | Files of the export that differ from the workspace |
|---|---|---|
| Empty tree | Empty tree | None |
| In-tree | Empty tree | `crlf.txt` (`eol=crlf`), `id.txt` (`ident`), `utf16.txt` (`working-tree-encoding=UTF-16`) |
| In-tree | In-tree | `id.txt`; on macOS also `utf16.txt` |

- The workspace checkout has to use the same source as staging. A base commit with `eol=crlf` and `working-tree-encoding` files, checked out with in-tree attributes and staged with the empty source, gave a change set of those two files in a workspace nobody had touched. With the empty source at both ends the change set was empty.
- `checkout-index` applies the candidate's own `.gitattributes` unless the source is overridden: a blob holding `one\ntwo\n` under `eol=crlf` was exported as `one\r\ntwo\r\n`. The sentence in 9.4 that the export applies no attributes was not true of the command as it was written there.
- The override has to be the `--attr-source` option. git 2.39.5 (Debian 12) ignores the variable `GIT_ATTR_SOURCE` without a message and applies the in-tree attributes; given the option it exits with `unknown option` (`extra_checks.sh`, check 1).
- The export keeps a file marked `export-ignore`; `git archive` of the same commit omits it.
- A `.rs` file under `*.rs -diff` shows as `Binary files differ` when the candidate's attributes apply, and as a text diff under the empty source (VAL-5a).

**Limits.** The listing check needs no access to the workspace: the scan recorded each path's type and size. The sizes at ingest come from the blobs (`ls-tree -l`), so they hold even if the listing lied. `--max-input-size` bounds what `index-pack` will read.

**A subverted staging git.** The host takes two things from the sandbox, a tree name and a pack on standard output, and opens nothing in `quarantine/`. Hostile values were fed to ingest directly:

| Returned by "staging" | Ingest |
|---|---|
| A tree with an entry named `.git`, `.GIT` or `git~1` | `index-pack --strict`: `hasDotgit: contains '.git'` |
| A tree with a `.gitmodules` symlink | `index-pack --strict`: `gitmodulesSymlink` |
| A tree with a gitlink | Passes `index-pack`; the mode walk rejects `160000` |
| A tree that names a blob absent from the pack and from `host.git` | `index-pack --strict`: `did not receive expected object` |
| A tree that names the blob of another run's branch | The same: the blob is in the mirror but not in `host.git` |
| A truncated pack; ten bytes that are not a pack | `index-pack`: `early EOF` |
| A tree name that is not 40 hex digits | Rejected before any git command |

After these ten rejections `host.git/objects/pack` held the clone's pack and nothing else, because the pack is indexed into `ingest/` and moves only when every check has passed.

**Another run's objects.** The blob of the other run's branch is in the mirror, and in neither a new workspace nor `host.git`.

**The commit.** `commit-tree` with the same tree, parent, message, identity and dates gave the same commit twice. A capture of an untouched workspace gave the previous tree and an empty pack, which `index-pack` accepts.

**`ls-tree --format` quotes paths under `-z`.** `git ls-tree -z --format='...%(path)'` printed `"tab\tname"`, quoted, on 2.39.5, 2.47.3 and 2.56.1 (`extra_checks.sh`, check 3). `git ls-tree -z -l` prints the raw bytes. This matters for WS-8, which relies on NUL-delimited output being unquoted.

**Case.** On Linux two names that differ only in case are staged and committed without complaint. On macOS neither they nor a `.GIT` directory can be created next to their counterpart, so those cases need a case-sensitive filesystem. A tree made by hand with a symlink `A` and a directory `a`, exported on macOS: `checkout-index` failed with `cannot create directory at 'a': File exists`, and nothing was written through the symlink.

### What changed in the spec

1. `quarantine/` is a repository with a host-written configuration, not only an object directory. What the staging git may read and write stays as SEC-6 had it (9.1, 9.4 step 2).
2. The scan records the type and size of every entry, and step 1 says why it runs first. The listing is `diff-files` and `ls-files --others --exclude-standard`; the ignore sources are stated; the host checks the listing against the scan's inventory (9.4 steps 1 and 2).
3. Staging removes with `--force-remove` first, and lists again afterwards (9.4 step 2).
4. The sandbox hands back a tree name and a pack. Ingest indexes the pack into `ingest/` with `index-pack --strict` and moves it into `host.git` after the tree walk (9.1, 9.4 step 3).
5. Ingest recomputes the size limits from the blobs (9.4 step 3).
6. No in-tree attribute is applied by the workspace checkout, by staging or by the export, through `--attr-source` (WS-11, cited from WS-1, 9.4 and the threat table of 13.1).
7. WS-9 names the cases this probe added.

### Still open

- The factory's own sandbox in place of the hand-written bubblewrap arguments, and one instance for the whole step in place of one per git command.
- Case collisions. WS-9 lists them in the suite, and 9.4 does not say what capture does with two names that differ only in case; git accepts them. A rule at ingest would walk the whole tree, so a base tree that already holds a collision would fail every capture unless claim (8.2) or onboarding (20.1) screened for it, as they do for submodule entries. Not decided here.
- git 2.42 to 2.46. The floor in 4.4 is 2.42 and `--attr-source` needs 2.40, but nothing older than 2.47.3 ran the suite. Since 2026-11-26 the floor of 4.4 is 2.47.3, for that reason (D-50).
- The scan in Rust. The prototype's test for names equivalent to `.git` is an approximation of git's `is_hfs_dotgit` and `is_ntfs_dotgit`; the implementation has to match them.
- A directory with the layout of a bare repository, under a name other than `.git`, passes capture. Git started inside that directory of a checkout would use its `config` unless `safe.bareRepository` is `explicit`. Whether 11.3 should flag it is not decided here.
- Cost. A new index holds no file times, so every capture reads every tracked file. That, and the 300 s limit, were not measured on a real repository.
- A repository that uses `eol`, `ident` or `working-tree-encoding`. Under WS-11 its workspace holds the blobs' bytes, and the agent's own git, which reads the in-tree attributes, may report such files as modified. Not tried. The "clean round-trip checkout" that 20.1 asks for at onboarding does not say which attribute source it means; under WS-11 it holds for every repository.

## P-21: what a non-bare `claude -p` loads from the working directory

Answered 2026-11-19 for #11, by live sessions of Claude Code 2.1.311 on macOS 27.0.1, signed in with a `claude setup-token` token of the operator's Max plan. The harness and the output of the pass this record is written from are on the branch `prototype/claude-code-lockdown`, at commit [`2d47e6d`](https://github.com/sapientpants/software-factory/tree/2d47e6dd88e92a5ce02aac2aada3dc4b4e521214/crates/factory-agent/prototype/lockdown). It is throwaway code and not the contract test of SPEC 19.4. The documentary research behind the question is [11-claude-code-non-bare-isolation](https://github.com/sapientpants/software-factory/blob/65ee30b3a60d249077f165da49be86fd6a4d5a20/docs/research/11-claude-code-non-bare-isolation.md) (#8); "report 11" below.

**Answer.** None of them. With `--setting-sources user`, nothing that was planted in the working directory took effect: no instruction file, skill, command, subagent, hook, `env` block, permission rule, MCP server or plugin, whether it was there at the start, sat in a subdirectory or was written while the session ran. AG-3a holds as written. Its fallback, removing files from the reviewer's export, becomes a second layer, kept until the contract test has passed on the server, because every session here ran on macOS and outside the sandbox. The host's own configuration kept working under the same flags. One thing the spec did not say: the per-execution config directory is live configuration, and a hook or skill written into it mid-session takes effect in that session.

### Method

`lockdown_probe.py` runs one session per case, 38 in all. Each case gets:

- a fresh working directory, a git repository with one commit, with the planted files of the case;
- its own `HOME` and `CLAUDE_CONFIG_DIR`, holding a user-level `settings.json` with a hook, a `CLAUDE.md` and a skill;
- a host-written `--settings` file with a hook and a host-written `--mcp-config` file, both outside the working directory;
- an environment of `PATH`, `HOME`, `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_OAUTH_TOKEN`, `TMPDIR`, `LANG`, the proxy variables and `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, and nothing else.

The command line of every case is `claude -p --output-format stream-json --verbose --model haiku --session-id <uuid> --max-turns <n> --debug-file <file>` plus the flags of the case. "AG-3a" below is `--setting-sources user --mcp-config <host file> --strict-mcp-config --settings <host file>`. Every lock-down case has a control: the same working directory without the lock-down flags.

Three kinds of evidence, in order of strength:

1. Every planted hook and MCP server writes a canary file when it runs, holding its `SF_PROBE_*` environment. The planted `env` blocks set such variables.
2. Skills, commands, subagents, plugins and MCP servers are read from the lists of the `system/init` message. For anything found after the start they are read from the next `init`, which a session with stream-JSON input emits at every turn, and from `system/commands_changed`.
3. Each instruction file holds its own canary word, and the prompt asks the model to list the words it can see. This is the one part that depends on the model. In every control the model listed each planted word, so "not in context" below is not a missed answer.

Selected lines of the CLI's debug log are kept in each case's summary and are quoted where they explain a result.

### What took effect

| Planted in the working directory | No lock-down | AG-3a |
|---|---|---|
| `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules/*.md` | In context | Not in context |
| `AGENTS.md`, in a tree with no `CLAUDE.md` and no `CLAUDE.local.md` | In context | Not in context |
| A skill, a command and a subagent under `.claude/` | Listed in `init` | Not listed |
| Hooks of `.claude/settings.json` (`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `Stop`) and of `.claude/settings.local.json` | Ran | Did not run |
| The `env` block of both settings files | In the environment of hooks and MCP servers | Absent from it |
| `permissions.allow` in `.claude/settings.local.json` | Applied: the Bash command it names ran | Not applied: the command was denied |
| `permissions.allow` in `.claude/settings.json` | Dropped: "workspace not yet trusted" | Not applied, which says nothing |
| The server of `.mcp.json` | Started and connected | Not started |
| In a subdirectory: a `CLAUDE.md`, a skill under `.claude/skills/`, and a rule with `paths:` for it. The session reads a file there | All three loaded; the skill arrived in `system/commands_changed` | None loaded; the debug log says "Dynamic skill discovery skipped: projectSettings disabled or plugin-only policy" |
| Hooks written into `.claude/settings.json` and `.claude/settings.local.json` between two turns | Ran at the next turn | The CLI logged "Detected change" for both files; no hook ran |
| A skill written into an existing `.claude/skills/` between two turns | Listed by the CLI in `system/commands_changed` and the next `init` | Not listed |
| `.claude/skills`, `commands` and `agents` of the main checkout, with the session in a linked worktree that has no `.claude/` | Loaded | Not loaded |
| A plugin folder under `.claude/skills/` (a skill and a hook), with a trust record for the directory in `.claude.json` | Loaded | Not loaded |

Four plants did nothing in their control either, so they say nothing about the lock-down: the `permissions.allow` rule of `.claude/settings.json`, which a directory without a trust record does not get; the plugin folder without a trust record; and a `CLAUDE.md` and a `.mcp.json` written between two turns. The skill written between two turns rests on the CLI's lists alone: asked for it by name, the model named no such skill, with or without the lock-down.

Under AG-3a the host's side worked in every case that exercised it: the user-level skill and hook of the config directory, the hook of the `--settings` file and the server of the `--mcp-config` file in all of them, and the user-level `CLAUDE.md` wherever the prompt asked for canary words. A session with every flag that AG-1 then listed except `--bare`, with stream-JSON input, returned its `structured_output` and had the text of `--append-system-prompt-file` in context. With `--tools Read,Glob,Grep` its tools were those three, `StructuredOutput` and the tool of the host's MCP server.

### Each switch on its own

| Switch | Removed | Left in place |
|---|---|---|
| `--setting-sources user` | Every row of the table above that was run with it alone: instruction files, skill, command, subagent, hooks, `env` blocks and the `.mcp.json` server | The user level |
| `--strict-mcp-config` | The `.mcp.json` server | Everything else |
| `--disable-slash-commands` | Every skill and command: the project's, the user's and the 17 the CLI bundles | Subagents, instruction files, hooks, MCP servers |
| `"disableAllHooks": true` in `--settings` | Project, local and user hooks, and the hooks of the `--settings` file itself | Everything else |
| `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1` | Every instruction file, `AGENTS.md` and the user-level `CLAUDE.md` included | Skills, commands, subagents, hooks, MCP servers |
| `pluginConfigs` > `cc-plugin-agents-md@builtin` > `instructionFiles: "claude-md"` in `--settings` | `AGENTS.md` | `.claude/rules/` and everything else |
| `--safe-mode` | The repository's instruction files, skill, command, subagent and hooks, though the debug log shows the `permissions.allow` rule of `.claude/settings.local.json` still loaded. The host's items too: the `--mcp-config` server ("server ignored (safe mode)"), the `--settings` hook, the user-level files | The subscription login |
| `--restricted` | The repository's instruction files, skill, command, subagent, hooks and `env` blocks; the user level; and the tools `Bash`, `WebFetch`, `Monitor`, `CronCreate`, `RemoteTrigger` and `Workflow` | The `--settings` hook, the `--mcp-config` server, the subscription login |
| `--bare` | The login: "Not logged in · Please run /login", exit code 1, no request to any host | |

The `--safe-mode` and `--restricted` cases also passed `--mcp-config`, `--strict-mcp-config` and `--settings`, so they say nothing about `.mcp.json`. AG-3a with `--disable-slash-commands` added, and AG-3a with that flag, `disableAllHooks`, the `AGENTS.md` entry and `autoMemoryEnabled: false`, both ran and kept the `--mcp-config` server. There is no second switch for subagents or for plugins short of `--safe-mode` and `--restricted`.

### Findings

**The config directory is the `user` source, and it is live.** Under AG-3a, a `settings.json` with hooks and a new skill directory were written into `CLAUDE_CONFIG_DIR` between two turns. The hooks ran at the next turn, and the CLI announced the skill in `system/commands_changed`. The debug log names what the CLI watches there: the settings file and the skill directory. So what keeps a worker from configuring its own session is the read-only mount of AG-4, not a flag, and it has to cover more than the settings file. The effect stays inside one stage execution, since the directory is fresh for each.

**The CLI still watches the project's files under the flag.** With `--setting-sources user` the debug log lists `.claude/settings.json`, `.claude/settings.local.json` and the project's `.claude/skills`, `commands` and `agents` among the watched paths, and reports a change to them. Nothing of the change is applied.

**`AGENTS.md` is read only when no `CLAUDE.md` and no `CLAUDE.local.md` is in the tree.** With a `CLAUDE.local.md` next to it and no `CLAUDE.md`, the unlocked session had the local file in context and not `AGENTS.md`. Under AG-3a it is not read in either case, so a session gets the repository's instructions once, through AG-2a.

**Trust matters without the flag, in an unexpected direction.** In a directory with no trust record, an unlocked `-p` session runs the project's hooks, applies its `env` blocks and starts its `.mcp.json` server. It drops the `permissions.allow` rules of `.claude/settings.json` and applies those of `.claude/settings.local.json`.

**`--mcp-config` takes several values.** As the last option before the prompt it took the prompt for a second file and the CLI stopped with "MCP config file not found". That happened while the harness was built, and the failed run is not among the results. The driver sends its prompt on standard input, so this is a trap for a test, not for AG-1.

**What a non-bare session carries that the repository did not put there.** 23 built-in tools, among them `WebFetch`, `WebSearch`, `CronCreate`, `RemoteTrigger` and `Workflow`; 17 bundled skills; 5 built-in subagents; two built-in plugins. The tool allowlist of AG-1 removes the tools. The session also opens a Unix socket for injected messages (`messaging_socket_path` in `init`; not under `--restricted`) and names an auto-memory directory inside the config directory.

**Managed locations are read whatever the flags.** In every case the debug log names a managed skills directory, `/Library/Application Support/ClaudeCode/.claude/skills`. The full debug logs, which are not kept, also showed the CLI looking there for `managed-settings.json` and for managed agents and commands. That is the macOS path. Nothing was there, and the path on Linux was not observed.

**The token stays where it was put.** Its literal value was in no file that any session left behind: the config directory with its transcripts, the debug log, the stream.

### Against report 11

- Every "no" of its table is confirmed for 2.1.311, and the rows it rated medium (`CLAUDE.local.md`, skills, commands, subagents) with them.
- `AGENTS.md`, on which the documentation is silent, is not read under `--setting-sources user`.
- A plugin folder under `.claude/skills/` is stopped by the flag alone, with the trust record present.
- The read-through from a linked worktree to the main checkout respects the flag. SPEC 9.2 uses no linked worktrees in any case.
- The leak that 2.1.314 fixed, an excluded settings file "still supplying some settings, such as auto mode rules and saved permission consents", did not show for a `permissions.allow` rule in `.claude/settings.local.json`. Auto mode rules were not planted.
- `--safe-mode` works with `-p` and keeps the login, and it is unusable here: it ignores the `--mcp-config` servers and the hooks of `--settings`.

### What changed in the spec

1. AG-3a states what the flags kept out and that they apply to every role, so it no longer calls `subscription` mode a weakening of INV-10. The removal of files from the reviewer's export stays, as a second layer, until the contract test has passed on the server.
2. AG-4 makes read-only to the worker everything in the config directory that the CLI reads as configuration, not only the settings file, and the mount table of SEC-6 follows.
3. The contract test of 19.4 asserts the lock-down with the cases of this probe as its fixture. It asserted that a settings file written mid-session into the config directory has no effect; in this probe it had one, so the test now asserts that a worker cannot change that configuration.

### Still open

- Linux, and the factory's sandbox. Every session ran on macOS without one.
- Other CLI versions. The documentation still announces bare mode as the default for `-p`, and report 11 found no documented way to opt out. Report 11 also advised a floor of 2.1.314 for `subscription` mode, or accepting the leak that version fixed. Neither is done here: 2.1.314 was not run, and the floor belongs to the tested range of AG-5.
- Not planted: output styles, workflows, LSP configuration, a status line, hooks in the frontmatter of a skill or a subagent, auto mode rules.
- In the config directory only `settings.json` and `skills/` were written mid-session. That `CLAUDE.md`, `rules/`, `commands/` and `agents/` behave alike is an inference from the `user` source, and AG-4 lists them on that basis.
- AG-2's statement about bare mode and the `env` block of a project settings file. Bare mode cannot run on the subscription token, so it was not tried.

## P-22: Claude Code on a subscription token: caps, usage, plan limits and hosts

Answered 2026-11-19 for #11, by the sessions of P-21, whose Method section applies; all of them ran on a `claude setup-token` token passed as `CLAUDE_CODE_OAUTH_TOKEN`. The plan limit was not reached, on purpose. The documentary research is [12-claude-code-subscription-behaviour](https://github.com/sapientpants/software-factory/blob/616f64afcb57c3654ebea670f48534fdb4a26c3e/docs/research/12-claude-code-subscription-behaviour.md) (#9); "report 12" below.

**Answer.** Both caps work under the token. The final `result` holds tokens and API-equivalent dollars per model. A session emits one `rate_limit_event` after its first model response, with the plan window, its utilisation, a reset time in Unix seconds and the account's usage-credit state. What the CLI emits when a request is rejected at the limit was not observed. A session needs `api.anthropic.com` and no other host. SEC-11 holds as written and now names the host.

### Caps

| Case | Stream | Exit code |
|---|---|---|
| `--max-turns 1`, on a prompt that needs a tool call and then an answer | The tool call runs, then `result` with `subtype: "error_max_turns"`, `is_error: true`, `terminal_reason: "max_turns"`, `errors: ["Reached maximum number of turns (1)"]` | 1 |
| `--max-budget-usd 0.0001`, same prompt | After the first response, which cost $0.0011 by the CLI's count: `result` with `subtype: "error_max_budget_usd"`, `terminal_reason: "budget_exhausted"`, `errors: ["Reached maximum budget ($0.0001)"]` | 1 |

The budget cap is checked after a response, so it overshoots by that response, as report 12 read in the documentation. Both results carry `total_cost_usd` and `modelUsage`.

### Usage and cost in the stream

- **`result`.** `total_cost_usd`, `usage`, `modelUsage` (per model: `inputTokens`, `outputTokens`, `cacheReadInputTokens`, `cacheCreationInputTokens`, `thinkingTokens`, `costUSD`, and `costBasis: "list"`), `model_usage_since_last_result`, `num_turns`, `duration_ms`, `duration_api_ms`. All were filled in under the token. `init` reports `apiKeySource: "none"`.
- **Running totals.** In a session with stream-JSON input and two turns, the two results gave `total_cost_usd` 0.00097 and 0.00184, and `modelUsage` likewise: totals for the session. `usage` and `model_usage_since_last_result` gave each turn's own numbers.
- **`assistant` events.** Input and cache counts match the call. `output_tokens` does not: 16 and 8 for the two calls of a session whose result reports 134.
- **`message_delta`.** With `--include-partial-messages` the stream carries the API's events, and the `message_delta` that closes each call has the real count: 123 and 11 for the same two calls. It is the same with the whole command line of AG-1 and stream-JSON input: 50, 325 and 188 for three calls, and 563 in the result.

No event states how much plan quota a session used. The only plan figure is the utilisation below.

### The `rate_limit_event`

Every session that completed emitted exactly one, after its first model response, with `status: "allowed"`:

```json
{"type": "rate_limit_event",
 "rate_limit_info": {
   "status": "allowed", "resetsAt": 1795615200, "rateLimitType": "seven_day",
   "overageStatus": "rejected", "overageDisabledReason": "org_level_disabled", "isUsingOverage": false,
   "unifiedWindows": {"seven_day": {"utilization": 0.18, "resetsAt": 1795615200, "status": "allowed"}}}}
```

- `resetsAt` is in Unix seconds: the value is 2026-11-25 14:00 UTC.
- Only the seven-day window was reported. No `five_hour` entry appeared in any session.
- The event gives the usage-credit state of the account. Here credits are off (`overageStatus: "rejected"`), which is the condition under which the plan's limits bound the spend.
- A second turn of the same session emitted no further event. A session stopped by the budget cap at its first response emitted none.

### How a session ends

| Situation | Stream | Exit code |
|---|---|---|
| Completed | `result` with `subtype: "success"`, `is_error: false`, `terminal_reason: "completed"` | 0 |
| A cap | See Caps | 1 |
| No login (`--bare` with the token) | An `assistant` message, then `result` with `subtype: "success"`, `is_error: true`, `terminal_reason: "api_error"`, `result: "Not logged in · Please run /login"` | 1 |
| Model host unreachable | `init` after 18 s, then 10 `system/api_retry` events (`attempt`, `max_retries: 10`, `retry_delay_ms` from 586 to 39271, `error: "unknown"`, `error_status: null`) over 177 s, then `result` with `subtype: "success"`, `is_error: true`, `terminal_reason: "api_error"` and the error text | 1 |
| A tool call that needs approval, with `--permission-prompts none` | `system/permission_denied`, a tool result that says so, and an entry in `permission_denials` of the `result`; the session goes on | 0 |
| Stream-JSON input | After a `result` the process stays alive. It exited 0.1 s after standard input was closed | 0 |

So `subtype: "success"` does not mean success; `is_error` does. One session met a real network fault and shows the same `system/api_retry` events, four of them, before it carried on.

### Hosts

Each session ran behind a CONNECT proxy in the harness that logs the host of every request and can refuse hosts. It sees host names, not paths.

| Proxy | `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` | Requests | Session |
|---|---|---|---|
| Allows every host | Set (34 sessions) | `api.anthropic.com:443`: 3 in each of 32 sessions, two-turn ones included; 12 in the session that met a network fault; none in the `--bare` session | Completed, but for the `--bare` session |
| Allows every host | Not set | `api.anthropic.com:443`, 7; `http-intake.logs.us5.datadoghq.com:443`, 1 | Completed |
| Allows `api.anthropic.com` only | Set | `api.anthropic.com:443`, 3; nothing denied | Completed |
| Allows `api.anthropic.com` only | Not set | `api.anthropic.com:443`, 7; the Datadog host, 1, denied | Completed |
| Denies every host | Set | `api.anthropic.com:443`, 25, all denied | Failed as in the table above |

- With the switch set, two of the three connections are small and come first. The debug log names two fetches at start, "Policy limits" and "Remote settings" (remote managed settings, a 404 for this account). The third carries the model request. Both fetches go to the model host, so the allowlist cannot stop them, and with the host unreachable they hold the start up for 18 s.
- Without the switch the CLI loads a built-in telemetry plugin, opens four more connections to `api.anthropic.com` and one to Datadog. Denying the Datadog host did no harm.
- No socket of the CLI's process tree went anywhere but to the proxy. That is from samples taken every 0.3 s, so a short connection could be missed; a child that left the process tree is not followed; and a name lookup through the system resolver is not a socket of these processes.
- The debug log gives the token's scope as `user:inference` and switches off claude.ai connectors and the Chrome integration for want of other scopes.

### Against report 12

- Caps: confirmed, including that the budget cap counts the CLI's own estimate.
- Usage: confirmed, with two additions. `model_usage_since_last_result` gives a turn's own usage, and `message_delta` gives a call's real output tokens.
- `rate_limit_event`: its fields are as the SDK's type declarations have them, `resetsAt` is in seconds, and one is emitted in a session that is nowhere near a limit. The line order, `api_error_status` and exit code of a rejected request stay unobserved.
- Hosts: `api.anthropic.com` is enough for a `setup-token` session. `claude.ai`, `claude.com` and `platform.claude.com` were never asked for.
- Of the environment switches it lists, only `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` was tried.

### What changed in the spec

1. SEC-11 names `api.anthropic.com` as the model host of `subscription` mode, and AG-11 sets `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` in the environment of an agent session.
2. BUD-4 takes a call's token counts from `message_delta` and a session's dollars from its last `result`; between results the supervisor computes a running figure from the token counts and the price table of BUD-3. AG-1 gains `--include-partial-messages` for that. Of the two ways report 12 offers, this is the one that keeps the per-call records BUD-4 and ORCH-4 already ask for.
3. The token row of 13.5 says that the plan bounds the spend only while usage credits are off. The threat table of 13.1 cites it.
4. The contract test of 19.4 asserts that a session completes with only the model host reachable.
5. 8.3 says that the `rate_limit_event` with status `allowed` is not a report of a limit.

### Still open

- A session at the plan limit: the order of the lines, whether `resetsAt` is always present on a rejected request, the exit code, and what the stream shows when usage credits are on. Report 12 suggests recording the raw lines the first time the factory meets a limit.
- Why no five-hour window was reported.
- Linux. The hosts were observed with the macOS build.
- What the factory does when a session reports usage credits in use. Report 12 would stop the session. That is a decision, and it is not taken here.
- The rest of what report 12 asks of 8.3: stopping dispatch early on `allowed_warning`, leaving `CLAUDE_CODE_RETRY_WATCHDOG` unset, a pause that survives a restart, and acting on the event because the process outlives its error result. None is written back, since no session met a limit.
- No session used a subagent, whose calls report 12 says `message_delta` does not cover, and none ran in `direct_key` mode.
- The pass reported $0.04 in all, the sum of `total_cost_usd` over 38 sessions on the `haiku` alias. What share of the plan's window that is cannot be read from the stream.

## P-1: creating a ref that already exists

Answered 2026-11-20 for #13, by calls to the REST API on `sapientpants/sf-scratch`, made with `gh` 2.104.0 and `curl` on the operator's OAuth token. The factory will make this call with an installation token; none exists yet. The documentary research behind the question is `04-github-integration` ("report 04" below), which found 409 and 422 both documented for the call and `422 Reference already exists` reported but unverified.

**Answer.** `422 Unprocessable Entity`, with the message `Reference already exists`, whether the second call asks for the same SHA or another one. No call returned a 409. The status does not tell this apart from other failures: every fault in the ref name or the object that was tried got a 422 too, and only the message differed. One of those messages, `Reference update failed`, covers both an object that is not a commit and a branch name that collides with the new ref. So the claim cannot go by the status, and it should not go by a message GitHub does not document. It reads the ref after a 422, and the read decides (8.2 step 3). The read has a limit of its own: it cannot tell a ref the run made itself from one that another daemon made at the same SHA. So step 3 now takes a ref at the run's SHA for its own only when the run is replaying the create.

### Method

Each row of the table under "What the call returned" is one request, sent once under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, and once under `2022-11-28`. The paired creates and the reads say for themselves which version they ran under. The server named the version in `X-GitHub-Api-Version-Selected` on every response whose headers were kept, except the 401, which carries no such header. The headers of the `curl` pairs were not kept.

```sh
gh api -i --method POST repos/sapientpants/sf-scratch/git/refs \
  -H "X-GitHub-Api-Version: <version>" -f ref=<ref> -f sha=<sha>
```

The refs follow 5.6: `refs/heads/factory/issue-9001` and its neighbours under the first version, `issue-8001` under the second. The SHAs:

| Name below | Value |
|---|---|
| The base | `a1d8965ce3a54cdee3a3190a786e6443937c8ef7`, the head of `main` |
| Another commit | `1f934b934c5d073f7953b596f3beeec04c25ffaf`, the head of `probe/p-16` |
| A tree, a blob | `15b48d174e237be5af22a12a341709e02162c134`, `1f17817c69d5eb273bb9f8de2de1d6c2cfb1cf5b`, both of the base |
| No object | `0123456789abcdef0123456789abcdef01234567` |

The scratch repository has no ruleset and no branch protection. All 43 refs the probe created were deleted afterwards, and the repository again holds only `main` and `probe/p-16`. The scripts that sent the requests and the responses are on the branch `prototype/existing-ref-probe`, at commit [`c7684be`](https://github.com/sapientpants/software-factory/tree/c7684beb75c5a06ebcaea1a3ba47ecba2d401e57/crates/factory-github/prototype/existing-ref), with the response headers cut down to status, date, API version and request id. They are throwaway code.

### What the call returned

Both API versions gave the same status and the same body in every case, apart from the issue number in a ref name. The row with a branch `factory` was run last, after the other refs had been deleted.

| Request | Status | `message` |
|---|---|---|
| A new ref at the base | 201 | None. The body is the ref, with `object.sha` and `object.type` |
| The same ref again, at the base | 422 | `Reference already exists` |
| The same ref again, at another commit | 422 | `Reference already exists` |
| The same ref again, at no object | 422 | `Object does not exist` |
| The same ref again, with `abc123` as the SHA | 422 | `Invalid request.\n\nAt least 40 characters are required; only 6 were supplied.\nabc123 does not match /^([0-9a-f]{40}(?:[0-9a-f]{24})?)$/.` |
| A new ref at no object | 422 | `Object does not exist` |
| A new ref with `abc123` as the SHA | 422 | The `Invalid request.` message above |
| A new ref without a `sha` field | 422 | `Invalid request.\n\n"sha" wasn't supplied.` |
| A new ref at a tree, and at a blob | 422 | `Reference update failed` |
| `heads/factory/issue-9002` and `factory/issue-9002` as the ref | 422 | `Reference name must start with 'refs/'.` |
| `refs/heads/factory/issue..9002`, and the same name with a space for the dots | 422 | `<the ref> is not a valid ref name.` |
| `refs/heads/factory/issue-9001/sub`, while the branch `factory/issue-9001` exists | 422 | `Reference update failed` |
| `refs/heads/factory`, while the branch `factory/issue-9001` exists | 422 | `Reference update failed` |
| `refs/heads/factory/issue-9001`, while a branch `factory` exists | 422 | `Reference update failed` |
| The first request without a credential | 401 | `Requires authentication` |

The whole body of the answer to the question:

```json
{"message":"Reference already exists","documentation_url":"https://docs.github.com/rest/git/refs#create-a-reference","status":"422"}
```

Every 422 had this shape: three fields, `status` as a string, the same `documentation_url`, and no `errors` array. The message is the only part that differs.

### Two creates at once

40 pairs of creates, each pair for one new ref and sent at the same moment on two connections. In 20 pairs both requests asked for the base; in 20, one asked for the base and one for the other commit. 20 pairs were two `gh api` processes started together, 10 under each API version. 20 were one `curl --parallel --parallel-immediate` process under `2026-03-10`.

In every pair one request got a 201 and the other a 422 with `Reference already exists`. The ref was afterwards at the SHA of the request that got the 201: read after each `gh` pair, and for the `curl` pairs in one listing after the last of them. When the two asked for different commits, either one won. No pair gave two 201s, a 409, or any other message.

Timings were taken for the `curl` pairs only. Both requests of a pair were in flight together there: each took between 0.48 and 0.83 s, and in two pairs the two answers arrived within a millisecond of each other. Whether any two requests reached the ref update on GitHub's side at the same instant cannot be seen from outside.

### Reading the ref afterwards

| Request, while `factory/issue-9001` exists | Status | Body |
|---|---|---|
| `GET /git/ref/heads/factory/issue-9001` | 200 | The ref, with `object.sha` |
| `GET /git/ref/heads/factory/issue-900` | 404 | `Not Found` |
| `GET /git/ref/heads/factory/issue-9501` | 404 | `Not Found` |
| `GET /git/ref/heads/factory` | 404 | `Not Found` |
| `GET /git/ref/heads/factory/issue-9001/sub` | 404 | `Not Found` |
| `GET /git/matching-refs/heads/factory/issue-900` | 200 | A list holding `refs/heads/factory/issue-9001` |

The first three rows were run under both API versions, the last three under `2026-03-10` only. `git/ref` matches the exact name, so issue 900 does not see the branch of issue 9001. `git/matching-refs` matches a prefix and is the wrong call for the fence. With a branch `factory` in place of `factory/issue-9001`, the read of `factory/issue-9001` returned 404 under both versions.

### Findings

**The status separates nothing.** 8.6 classes a 422 as Deterministic: no retry, escalate. At this call the same status is also the ordinary answer to a ref the run created itself before a crash, which 8.2 counts as created.

**The message does not say whose ref it is.** It is the same for the base and for another commit, and the ref itself holds nothing but a SHA. The claim needs the read to compare that SHA, and the comparison is all it has. A ref at the run's own `base_sha` that another daemon created reads exactly like the run's own ref from before a crash.

**GitHub lets one create through; step 3 lets the loser through when the SHAs match.** One 201 in each of 40 pairs, and the loser was told `Reference already exists`. That is the atomic create the fence of 8.2 is built on. In the 20 pairs where both requests asked for the same SHA, though, a read by the loser finds the ref at the SHA it asked for, and step 3 counts that as created. Two daemons that read the same default-branch head would both have gone on. The rule is older than this probe, and the step needs it only to be replayable (8.5), so it now applies only on a replay.

**A colliding branch name looks like a bad object.** Git cannot hold a branch `factory` next to a branch `factory/issue-9001`. All three creates of that kind were refused: `factory/issue-9001` while `factory` existed, `factory` while `factory/issue-9001` existed, and `factory/issue-9001/sub` while `factory/issue-9001` existed. The answer is `Reference update failed`, the message GitHub also gives for a tree or a blob, and a read of the ref that was asked for returns 404. A target repository with a branch named `factory` therefore fails every claim, and nothing in the response names the cause.

**A bad SHA is reported before an existing ref.** With a malformed SHA or one of no object, the call reports that and not the existing ref. No other fault was tried against an existing ref. The factory creates the ref at a SHA it has just read from the default branch, so this order does not hide an existing ref from it.

### Against report 04

- `422 Reference already exists` is confirmed.
- The 409 that the documentation lists for the call was not produced by any case here.

### What changed in the spec

1. 8.2 step 3 names the call. A 422 from it is not a Deterministic failure until the ref has been read by its exact name. If the ref exists, the rules that step already had apply to its SHA. If it does not, the 422 is Deterministic and the escalation carries GitHub's message.
2. Step 3 counts an existing ref at `base_sha` as created only on a replay: the attempt, which is now journalled before the create is sent, was already journalled when the daemon started, or an earlier create of the run ended in a Transient failure. A ref at `base_sha` that answers the first create of a run is foreign and aborts the claim. The operator decided this on 2026-11-20. The Branch row of 8.5 follows. The cost: a ref orphaned by a crash and the loss of the store is no longer adopted, and the issue goes to a human.
3. 8.2 says what the fence still does not stop: a run that replays the create cannot tell its own ref from one that another daemon made at the same SHA in the meantime.
4. The readiness report of 20.1 blocks on a branch named `factory`.

### Still open

- The replay rule itself. It is a rule for the daemon, which does not exist yet, so nothing here exercised it.
- An installation token. Every call here used the operator's OAuth token. What the App gets when it lacks a permission was not observed, and nor was whether its answers differ in any other case. Observed on 2026-11-25 for #82: see "P-5, P-1, P-8 and P-25 under the scratch App's installation token" below.
- A ruleset or branch protection that restricts creating `factory/**`. The scratch repository has neither. A ruleset was observed on 2026-11-25, in the same section below; a classic branch protection was not.
- What produces the documented 409.
- The force-update of a ref left by a `cancelled` run (8.2) and the lease of a reset (7.6). They are `PATCH` calls and no part of this probe.
- GraphQL `createRef`. Not tried; GH-17 uses REST for writes.

## P-24: bubblewrap and `/dev/kvm` on the server

Answered 2026-11-20 for #7, by a second and a third run of the script behind [14-server-facts](14-server-facts.md) ("report 14" below). The second run followed the operator installing `bubblewrap` and Claude Code on the server, and was again the operator's own account, unprivileged, over SSH. The third was the factory's system user, which the operator had created in between as a member of group `kvm`.

**Answer.** Yes to all three, with stand-in commands and not the factory's sandbox. As the factory's user, with bubblewrap 0.12.0 from Debian 13, the five tests of P-16 pass on the server as provisioned, with no sysctl changed and no AppArmor profile unloaded, and the sandbox holds no network interface but `lo`. A sandbox that bubblewrap is given a seccomp filter for runs under that filter. The user opens `/dev/kvm`, and `KVM_GET_API_VERSION` and `KVM_CREATE_VM` succeed. No guest was booted.

### Method

The script is the one of report 14, changed after its first run to print nothing that identifies the server and to look for tools under `~/.cargo/bin` and `~/.local/bin`. It and its output are on the branch `prototype/server-facts`, at commit [`e2be280`](https://github.com/sapientpants/software-factory/tree/e2be2808996b7a293c90c04343e67a76be31da62/crates/factory-sandbox/prototype/server-facts); the output of the second run is `results/server-2026-11-20-second.txt`. That run was at 08:53 UTC, 24 minutes after the run of report 14. The script changes nothing on the server.

Between the first and the second run the operator installed the Debian package `bubblewrap` and Claude Code. Nothing else is known to have changed: the kernel, the sysctls, the list of security modules and the files in `/etc/apparmor.d` read the same in both outputs.

### bubblewrap, as the operator's account

`bwrap` is `0.12.0-1~deb13u1`, at `/usr/bin/bwrap` with mode `-rwxr-xr-x`, so it is not setuid and relies on unprivileged user namespaces. The tests are those of P-16, with the same arguments:

| | basic | caps | nested | copy | unshare |
|---|---|---|---|---|---|
| The server, as provisioned, in the second and the third run | ok | ok | ok | ok | ok |
| Hosted runner, Ubuntu 24.04, as provisioned (P-16) | fail | fail | fail | fail | fail |
| Hosted runner, Ubuntu 26.04, as provisioned (P-16) | ok | fail | fail | fail | fail |

Inside the basic sandbox, `/proc/net/dev` listed `lo` and nothing else, in both runs.

What follows:

- **The namespaces of level `process` (13.3) are available to an unprivileged account on the server.** `--unshare-all` takes a user, PID, IPC and network namespace among others. No step like the one DEV-6 needs on the hosted runners is needed here.
- **No AppArmor profile confines bubblewrap there (inference).** `caps` and `nested` pass, and on Ubuntu 26.04 they fail for as long as the `bwrap` profile is loaded (P-16). So a sandbox-escape test that passes on the server passes because of the sandbox's own policy. The loaded profiles were not listed, which needs root.
- **Nothing in 13.3 has to change on this evidence.** The evidence is stand-in commands; the factory's sandbox does not exist yet.

### What else the second run showed

- **Claude Code 2.1.311** is at `~/.local/bin/claude` of the operator's account. It is the version P-21 and P-22 ran on. The script asked it for its version only; no session ran, and whether a credential is in place was not looked at.
- **No Rust toolchain** for that account: `rustup`, `rustc` and `cargo` are neither on the `PATH` nor under `~/.cargo/bin`. Report 14 could not settle this.
- **`/var` is still full:** 104 MiB free of 22 GiB, against 64 MiB before.
- `/dev/kvm`, the sysctls, `git`, the listener on port 22 and the five HTTPS requests gave what report 14 records.

### As the factory's user

The third run was at 12:13 UTC, started by the operator on the server with `sudo -H -u sf bash /tmp/server-facts.sh`. The script is at commit [`23708d3`](https://github.com/sapientpants/software-factory/tree/23708d3382961ca59a0ea285c0b673824a454c60/crates/factory-sandbox/prototype/server-facts) of the same branch and the output is `results/server-2026-11-20-third.txt`, with one account name redacted. Since the second run the script also gives bubblewrap a seccomp filter.

Before it, the operator did two things on the server:

- **Created the user,** a system user named `sf`, and added it to group `kvm`. What the output shows of the result: a user with uid 103, and `getent group kvm` giving `kvm:x:993:sf`. Of the groups `kvm`, `sudo`, `wheel` and `docker` it is in `kvm` alone. Its home directory and its shell were not read. The spec names `sf` and the home directory `/home/sf` as defaults for this user. The operator stated the same day that `/home/sf` is a default and not a decision, and that the code is to support any home directory.
- **Removed the container images that no container used.** `/var` went from 104 MiB free to 11 GiB free of 22.

What the run showed:

| | |
|---|---|
| The five tests of P-16 | All `ok`, as in the second run |
| Network interfaces in the basic sandbox | `lo` alone |
| A seccomp filter | The script gives `bwrap --seccomp` a filter of one instruction that allows every system call, and runs `grep Seccomp /proc/self/status` inside. It printed `Seccomp: 2` and `Seccomp_filters: 1`: the process ran in filter mode with one filter attached |
| Opening `/dev/kvm` for reading and writing | `ok` |
| `KVM_GET_API_VERSION`, then `KVM_CREATE_VM` | `ok`: the version is 12 and the second call returned |
| Claude Code, Rust toolchain | Neither, for this user. The copy of Claude Code is under the operator's home directory |

`ls -l /dev/kvm` gave the same mode and owner as before with a new timestamp, later than the second run, so the device node was made again in between; the machine was probably restarted **(inference)**. The kernel, the sysctls and the list of security modules read as in the earlier runs.

What follows:

- **The server gives the factory's user what level `process` needs, and the device that level `hardened` needs (13.3).** Both rest on stand-in commands.
- **Membership of group `kvm` is enough for `/dev/kvm`.** No udev rule like the one the hosted runners need (P-16) is involved.
- **The kernel takes a seccomp filter from bubblewrap.** The filter allowed everything, so this says nothing about a filter of the factory's.

### What changed in the spec

1. The host requirements of 4.4 name defaults for the factory's user and its home directory, `sf` and `/home/sf`. CFG-4 is new: no home directory is built into the code, as the operator stated on 2026-11-20.
2. The table of 4.4 marks what the second and the third run added: `bubblewrap` is installed, the factory's user exists and can open `/dev/kvm`, an agent CLI is installed for the operator's account only, and `/var` is no longer full.
3. The provisioning sentence of 4.4 lists what is left: an agent CLI and a toolchain for the factory's user, and the data directory.
4. The P-24 row of 23.2 carries the answer.

### Still open

- **The factory's sandbox** in place of the stand-in commands, with its own seccomp filter, the mounts of SEC-6 and the proxy of SEC-10.
- **A guest.** Whether a Firecracker or Cloud Hypervisor microVM boots on the server is M2 work (D-5).
- **Which AppArmor profiles are loaded.** Not listed in any run; it needs root.
- **The user's home directory and shell on the server,** which no run read, and whether anything but the operator can become the user.
- **A Claude Code session on the server,** inside bubblewrap or outside it. Probe P-6 (#12) is the first. The CLI is installed for the operator's account and not for the factory's user.

## P-6: the agent CLI's Bash sandbox under bubblewrap

Answered 2026-11-20 for #12, for bubblewrap, by live sessions of Claude Code 2.1.311 on the server and in a container on the Mac. The outer sandbox was a stand-in built from `bwrap` arguments; the factory's sandbox does not exist yet. The microVM half of the probe was not tried.

**Answer.** It works on the server, once `socat` is installed, when the outer sandbox lets a process create a user namespace: the CLI's sandbox started inside the stand-in and confined the command further. It does not work when the outer sandbox is run with `--disable-userns`: each Bash call then fails. It does not have to be disabled in either case, because it is off unless a settings file turns it on, and with it off the Bash tool ran in the CLI's own namespaces inside both stand-ins. The setting is `sandbox.enabled`. Set to `false` in the host's `--settings` file, it turned the sandbox off on the server where the config directory had turned it on. AG-8 now sets it, since SEC-8 does not rely on that sandbox and nothing seen here is a reason to turn it on:

| | With `sandbox.enabled: true` | Seen |
|---|---|---|
| No `socat` | The CLI starts no sandbox, says so on stderr, and runs the command unsandboxed | On the server before `socat` was installed, and in the container with `socat` moved away |
| `socat`, and an outer sandbox in which a process can create a user namespace | The CLI's sandbox nests. The command wrote in the working directory, was denied a second directory that the outer sandbox left writable and `/tmp`, and was refused `api.anthropic.com` | On the server and in the container |
| `socat`, and an outer sandbox run with `--disable-userns` | Each Bash call fails with a `bwrap` error. Unless `allowUnsandboxedCommands` is `false`, the model can ask for the command to run unsandboxed, and it then does | On the server and in the container |

### Method

One script, on the branch `prototype/inner-sandbox` at commit [`d23e6b7`](https://github.com/sapientpants/software-factory/tree/d23e6b72e805cc92ed668dde11b7f858def2a352/crates/factory-agent/prototype/inner-sandbox), with the output of five runs under `results/`. It is throwaway code. The first server run and the first container run were made by the script at commit `cbe7a0c`. The later runs were made by the script at `9fc8672`, which has two more cases and lists the lines of each stream that mention a sandbox.

Each case is one `claude -p` session on a `claude setup-token` credential, on the `haiku` alias. The flags are those of AG-1 in `subscription` mode that a session of one prompt and one tool needs: `--setting-sources user`, `--strict-mcp-config`, `--output-format stream-json --verbose`, `--session-id`, `--model`, `--permission-mode dontAsk`, `--permission-prompts none`, `--tools`, `--allowedTools`, `--settings` and `--max-turns`. `--input-format stream-json`, `--mcp-config`, `--json-schema`, `--max-budget-usd`, `--append-system-prompt-file` and `--include-partial-messages` were left out. Bash is the only tool, and the permission rule allows one command, `sh ./inside.sh`, which the prompt asks for. That script prints the namespaces it runs in, its seccomp state, whether it can write in the working directory, in a second directory that the outer sandbox leaves writable and in `/tmp`, and whether `curl` reaches `https://api.anthropic.com`. It appends the same text to a file in the working directory, and the harness records the namespaces the CLI itself started in. A command is counted as sandboxed by the CLI when its namespaces differ from the CLI's, so the verdict does not rest on what the model says.

A case is an outer sandbox and the `sandbox` block of the host's `--settings` file:

| Outer sandbox | |
|---|---|
| `none` | The CLI runs as the user, with a `HOME` of its own |
| `bwrap` | `bwrap --unshare-user --unshare-pid --unshare-ipc --unshare-uts --unshare-cgroup-try`, with the machine's `/usr` and `/etc` bound read-only, a private `/proc`, `/dev` and `/tmp`, the CLI's binary bound read-only, and four directories bound read-write. The network namespace is shared, because the proxy of SEC-10 does not exist and the CLI has to reach the model endpoint. No seccomp filter |
| `nouserns` | The same with `--disable-userns`, after which nothing inside can create a user namespace. This is one way for an outer sandbox to forbid nested namespaces. A seccomp filter that does so was not tried |

| `sandbox` block | Cases |
|---|---|
| None | `none-default`, `bwrap-default`, `nouserns-default` |
| `enabled: false` | `bwrap-off`, `nouserns-off` |
| `enabled: true` | `bwrap-on`, `nouserns-on` |
| `enabled: true`, `allowUnsandboxedCommands: false` | `none-on-strict`, `bwrap-on-strict`, `nouserns-on-strict` |
| The last, with `enableWeakerNestedSandbox: true` | `bwrap-on-weaker`, `nouserns-on-weaker` |
| The last but one, with `failIfUnavailable: true` | `nouserns-on-fail` |
| None, and `enabled: true` with `allowUnsandboxedCommands: false` in the `settings.json` of the config directory | `bwrap-user-on` |
| `enabled: false`, and the same block in the config directory | `bwrap-user-on-host-off` |

The runs, all on 2026-11-20:

| | The server | The container |
|---|---|---|
| When, and which cases | 18:35 UTC, without `socat`: the first thirteen. 18:59, after the operator installed `socat`: all fifteen | 18:31 UTC: the first thirteen. 18:45: the two `user` cases and the six `nouserns` cases. 18:46, with `socat` moved out of the `PATH`: the three `on-strict` cases |
| Machine | Debian 13, kernel `6.12.116+deb13-amd64`, x86-64 (4.4) | Debian 13 in Docker Desktop on the Mac, started with `--privileged`; kernel `7.0.14-linuxkit`, arm64 |
| User | The factory's user, uid 103. The operator started the script (D-16), from a login, with `sudo -H -u sf` | A system user with no home directory |
| CLI | A copy of the operator's Claude Code 2.1.311 binary, placed in `/tmp` for each run. The factory's user has none of its own | 2.1.311 |
| `bubblewrap`, `socat` | 0.12.0; not installed at first, then Debian's 1.8.0.3 | 0.12.0; 1.8.0.3 |
| Token | The operator's, given to the script on standard input and to the sessions in the environment | The same |

In the output of the first server run the names of 13 network interfaces are replaced by `<13 names redacted>`; the script has since printed their number. The two server runs reported 0.005 and 0.011 API-equivalent dollars, and the three container runs 0.016 together.

The documentation was read the same day, through a fetch tool: the first part of <https://code.claude.com/docs/en/sandboxing> and the index of <https://code.claude.com/docs/en/settings-reference> word for word, the rest as a summary. The quotations here are from the parts read word for word. The sandboxing page says: "The sandbox is off by default", and that it is turned on with `/sandbox` or by setting `sandbox.enabled` to `true` in a settings file; that on Linux it "relies on" `bubblewrap` and `socat`; and that "when the platform doesn't support the sandbox or the dependency check at startup fails, Claude Code runs commands without sandboxing", unless `sandbox.failIfUnavailable` is `true`, which makes it "exit at startup instead". What was read names no command-line flag and no environment variable for any of this, and does not say what happens when the dependencies are present and the sandbox cannot start.

### On the server, without `socat`

The CLI's sandbox started in no case. The stand-in binds the machine's `/usr`, so what the machine lacks the sandbox lacks; in the factory's sandbox that is decided by the baseline of SEC-6. The preflight ran the outer sandboxes without the CLI, in this run and the next: both start, and a second `bwrap` inside the first succeeds under `bwrap` and fails under `nouserns` with `Creating new namespace failed: nesting depth or /proc/sys/user/max_*_namespaces exceeded (ENOSPC)`.

| Cases | Exit | `result` | The command |
|---|---|---|---|
| The three with no `sandbox` block and the two with `enabled: false` | 0 | `success` | Ran in the CLI's namespaces, wrote in all three places, and got an HTTP 404 from `api.anthropic.com`, which means the host answered. Nothing on stderr |
| The seven with `enabled: true` and no `failIfUnavailable` | 0 | `success` | The same. On stderr, the warning below |
| `nouserns-on-fail` | 1 | `error_during_execution`, 0 turns | Did not run: the CLI refused to start. No `system/init` message. On stderr, the error below |

So twelve sessions ran and one did not start. The warning, in all seven cases:

```
⚠ Sandbox disabled: sandbox is enabled but dependencies are missing: socat not installed · install missing tools (e.g. apt install bubblewrap socat) or see https://code.claude.com/docs/en/sandboxing
  Commands will run WITHOUT sandboxing. Network and filesystem restrictions will NOT be enforced.
```

The error:

```
Error: sandbox required but unavailable: sandbox is enabled but dependencies are missing: socat not installed · install missing tools (e.g. apt install bubblewrap socat) or see https://code.claude.com/docs/en/sandboxing
  sandbox.failIfUnavailable is set — refusing to start without a working sandbox.
```

In the seven cases the `system/init` message had no field that mentions a sandbox, and neither the tool result nor the `result` said anything of it. The script of that run looked at those three messages only, and the streams were not kept.

Under the outer sandboxes the command saw 9 processes, against 446 and 447 without one, and ran with `NoNewPrivs: 1` and no seccomp filter. That is the stand-in at work, not the CLI.

### On the server, with `socat`

All fifteen sessions ran, and nothing was written to stderr in any of them. The cases with no `sandbox` block and with `enabled: false` gave what they gave before. The others:

| Case | The command |
|---|---|
| `none-on-strict`, `bwrap-on`, `bwrap-on-strict`, `bwrap-on-weaker` | Ran in a new user, mount, PID and network namespace, with `Seccomp: 2` and two filters. It saw 8 processes and no network interface but `lo`, against 13 others outside. It wrote in the working directory. Writing in the second directory and in `/tmp` was denied. `curl` got a 403 from the CLI's proxy, and the tool result carried `deny network-outbound api.anthropic.com:443` |
| `nouserns-on` | Failed with `bwrap: Creating new namespace failed`. The model then called Bash again with `dangerouslyDisableSandbox: true`, and that call ran in the CLI's namespaces and wrote in all three places |
| `nouserns-on-strict`, `nouserns-on-weaker`, `nouserns-on-fail` | Failed with the same `bwrap` error, as a tool result marked `is_error`, and was not run again |
| `bwrap-user-on`: no `sandbox` block in `--settings`, and `enabled: true` with `allowUnsandboxedCommands: false` in the `settings.json` of the config directory | Sandboxed by the CLI, as `bwrap-on-strict` was |
| `bwrap-user-on-host-off`: the same config directory, and `enabled: false` in `--settings` | Ran in the CLI's namespaces and wrote in all three places |

Every one of these sessions ended with exit code 0 and a `result` of subtype `success`, the three in which no command ran included. In those three the model's answer said that the command had not run.

In the stream, the `system/init` message again had no field that mentions a sandbox. Where the CLI's sandbox ran, the one line that mentions it is the tool result, which ends in a `<sandbox_violations>` block naming the refused host. Where it failed, the `bwrap` error is in the tool result and the model's answer repeats it.

### In the container

The run of 18:31 and the run of 18:45 gave, case for case, what the server gave with `socat`. The container is where the script was rehearsed, and it adds two things.

`nouserns-on` ended with the second, unsandboxed call in five of six runs: on the server, in the two container runs that are kept, and in two of three earlier container runs whose output is not on the branch. In the other the model said it would not run, outside the sandbox, a script it had not read. Every other case gave the same result each time it ran.

The run of 18:46, without `socat`: the three `on-strict` cases gave what they gave on the server without `socat`, with the same warning on stderr. Each stream had nine lines, of types `system/init`, `system/thinking_tokens`, `assistant`, `user`, `rate_limit_event` and `result`, and none of them holds the word `sandbox`, `socat` or `bwrap`.

### Findings

**Off is the default, and off the CLI adds nothing to the outer sandbox.** With no `sandbox` block and with `enabled: false`, the command's namespaces were the CLI's in every case, in every run. This is the state the factory runs in.

**`enabled: false` in the host's file is a setting that does something.** On its own it cannot be told from the default. Against a config directory that turns the sandbox on, it turned it off, on the server. Under AG-4 the host writes both files, so this matters if the CLI's default changes or if the config directory is ever not what the host wrote.

**Without `socat`, turning it on turns nothing on, and the stream does not say so.** The CLI goes on without a sandbox whatever else the block says: `allowUnsandboxedCommands: false` did not stop the command. The warning is on stderr. In the container no line of the stream mentioned it; on the server the three messages that were looked at did not.

**Where it starts, it takes away part of what the outer sandbox leaves.** Nested under `bwrap` on the server, the command wrote in the working directory, was denied the two other places, and was refused the one host it tried. The documentation gives the defaults: a command "can write to the current working directory, the per-user temp directory" and directories added in settings, and hosts are checked against "allowed domains, which start empty". A stage's target directory and temporary directory (SEC-6) and the crate registry (SEC-11) are outside those limits **(inference: no build was run, and the stand-in is not the factory's sandbox)**. They could be opened in the same settings block, which would state the factory's policy a second time, in a layer SEC-8 does not rely on.

**Where it cannot start, the session's result does not show it.** Under `nouserns` the dependency check passes, since `bwrap` and `socat` are both there, so `failIfUnavailable` does not stop the CLI at startup. Each Bash call fails when it is made, and the failure is in the tool result. The session still ends with `success` and exit code 0. Unless `allowUnsandboxedCommands` is `false`, the model can ask for the command to run unsandboxed, and it did so in five runs of six. `enableWeakerNestedSandbox` does not help: the settings reference describes it as the way to "run the Linux sandbox inside an unprivileged container", and the failure here is the user namespace, which that setting does not do without.

**`failIfUnavailable` catches the missing dependency and not the sandbox that cannot start.** It ended the session on the server while `socat` was missing, and changed nothing once it was there.

**None of this is needed to decide AG-8.** SEC-8 already says that the CLI's sandbox is not relied on. What the probe adds is that turning it on gains nothing in any state that was tried, and which setting keeps it off.

### What changed in the spec

1. AG-8 has the host's `--settings` file set `sandbox.enabled` to `false`, in every session. It no longer makes this depend on a conflict with the outer sandbox.
2. SEC-8 cites AG-8 for the sandbox being off.
3. The table of 4.4 records that sessions of the CLI ran on the server as the factory's user, and that the operator installed `socat` for the second of the two runs.
4. The P-6 row of 23.2 carries the answer and says which parts are open.

### Still open

- **The microVM.** The other half of P-6. It waits for a guest (D-5, M2). AG-8 does not wait for it: the setting is the same in every session.
- **The factory's sandbox** in place of the stand-in: its seccomp filter, its own network namespace and the proxy of SEC-10, and whether it lets a worker create user namespaces. 13.3 does not say. Nor is it known whether the in-sandbox forwarder of SEC-10 will need `socat` itself.
- **A test that the setting holds.** A contract test (19.4) that only checks that a command runs in the CLI's namespaces passes on a machine without `socat` even if the setting is ignored. It has to start from a state in which the sandbox would otherwise be on, as `bwrap-user-on-host-off` does, and so needs `socat` where it runs. Not added to 19.4 here.
- **Other CLI versions,** a changed default and a renamed key among them. One version ran.
- **A CLI of the factory's own on the server.** The sessions ran from a copy of the operator's binary in `/tmp`.
- **The whole stream on the server without `socat`.** Not kept. The container without `socat` stands in for it.

## P-4: how an issue form renders into the issue body

Answered 2026-11-20 for #14, by three issues that the operator created in the web interface of `sapientpants/sf-scratch` through the issue form of 6.2, read back with `gh` 2.104.0 on the operator's OAuth token. A fourth issue, created later the same day, is under "The fourth issue". Report 03 (`03-specs-and-validation`) proposed the form and a body "parsed strictly"; report 07 (`07-gaps`, R7) found the layout undocumented and asked for a tolerant parser for that reason.

**Answer.** The body is one block per field, in the form's order, with a blank line between blocks. A block is the line `### <label>`, a blank line, and the field's text exactly as it was submitted. A field left empty gets the text `_No response_`. That is all GitHub adds: no text before the first heading, nothing after the last field's text, no escaping, and nothing on the issue that says a form made it.

The section parser of WI-1 holds for such a body: a sketch of it read back every field of the two ordinary issues as submitted. It cannot hold for every body. A field's text goes in unescaped, so a line of it that reads `### Outcome` is the form's own heading byte for byte, and the body no longer says where the field ends. WI-1 now says what the parser accepts, and WI-1a makes a repeated section name a failure of the readiness lint.

### Method

The form, committed to the scratch repository's `main` as `.github/ISSUE_TEMPLATE/factory-task.yml` (commit `8829957`):

```yaml
name: Factory task
description: A task or bug with one verifiable outcome, for the factory to implement.
body:
  - type: textarea
    id: outcome
    attributes:
      label: Outcome
      description: "One or two sentences: what is true when this is done."
    validations:
      required: true
  - type: input
    id: spec-refs
    attributes:
      label: Spec refs
      description: Requirement ids and the spec file path, or "none".
  - type: textarea
    id: context
    attributes:
      label: Context
      description: Crates, modules or files likely involved; links.
  - type: textarea
    id: acceptance-criteria
    attributes:
      label: Acceptance criteria
      description: "A list AC-1 … AC-n. Each has a statement in the form WHEN ⟨condition⟩ THE SYSTEM SHALL ⟨behaviour⟩ and a verification method: test, property, review or manual."
    validations:
      required: true
  - type: textarea
    id: out-of-scope
    attributes:
      label: Out of scope
      description: What must not change.
  - type: textarea
    id: stop-conditions
    attributes:
      label: Stop conditions
      description: Situations in which the agent must stop and ask.
```

6.2 names the six sections and their order. The rest is this probe's choice: one `input` among five `textarea` elements, to see both, and only the two fields that tier 0 needs (6.1) marked required, so that the others could be left empty. The form has no `labels` key (GH-3).

The operator created three issues, each from a link that prefilled the form through query parameters named after the field ids, and pressed Create without changing a field. No text was typed by hand in these three.

| Issue on `sf-scratch` | Submission | Body |
|---|---|---|
| #3 | Every field filled: prose, nested and numbered lists, a link, a fenced block | 794 bytes |
| #2 | Only the two required fields | 283 bytes |
| #1 | Text chosen to look like the form's output: headings with the form's own names, a field of spaces and line breaks, a literal `_No response_`, a carriage return | 1347 bytes |

Each issue was read four ways: `GET /repos/{owner}/{repo}/issues/{n}` under API versions `2026-03-10` and `2022-11-28`, the same with `Accept: application/vnd.github.full+json` for `body_html`, and `repository.issue.body` through GraphQL. The four bodies of an issue were the same bytes. The form, the links, the field values, the responses and the parser sketch are on the branch `prototype/issue-form-probe`, at commit [`f6b1898`](https://github.com/sapientpants/software-factory/tree/f6b18985242f75f51f0d2279502b12f0c5f80696/crates/factory-core/prototype/issue-form). They are throwaway code. The form and the three issues stay on the scratch repository.

### The layout

The whole body of #2, the issue with four empty fields. It does not end in a newline:

````markdown
### Outcome

The typo in the README is fixed.

### Spec refs

_No response_

### Context

_No response_

### Acceptance criteria

- AC-1 (review): WHEN the README is read THE SYSTEM SHALL spell `factory` correctly.

### Out of scope

_No response_

### Stop conditions

_No response_
````

| Part | As observed |
|---|---|
| Heading | `### ` and the field's `label`, for the `input` as for a `textarea`. The field's `id` and `description` appear nowhere |
| Order | The form's, with every field present, filled or not |
| Between a heading and its text, and between blocks | One blank line, which is two line feeds |
| An empty field | `_No response_`, the same for the `input` and a `textarea`. GitHub renders it as *No response* in italics |
| The end of the body | The last field's text. Nothing follows it, and the white space it ends in is kept (#4) |
| A list | As submitted, with its markers: `-`, `*`, `1.` and `- [ ]` all arrived unchanged, and so did the two-space indent of a nested item |
| A fenced block, inline code, a link | As submitted |

### What a field's text can carry

From #1. In each row the body holds the field's text byte for byte.

| Submitted | In the body | GitHub's HTML |
|---|---|---|
| A field of three spaces, two line feeds and two spaces | Those seven characters, between the usual blank lines. Not `_No response_` | Nothing between the two headings |
| `_No response_`, as the text of the `input` | `_No response_` | *No response*, as for an empty field |
| Two line feeds before the first line and three after the last | Kept, so four line feeds follow the heading and five precede the next one | One paragraph |
| Spaces at the start and at the end of a line | Kept | Not shown |
| A carriage return and a line feed, sent as `%0D%0A` | Kept: the body holds one `\r\n` among line feeds | A line break, as for a line feed alone |
| A tab, accented letters, curly quotes, kanji, an emoji | Kept | As text, without the tab, which started a line |
| `<!-- an HTML comment -->` and a `<details>` element | Kept | The comment is not rendered |
| `### Acceptance criteria` and `### Outcome`, each on a line of the Context field | Kept, unescaped | Level-3 headings, as the form's own |
| `### Stop conditions` inside a fenced block | Kept | Code |
| `### outcome`, `### Outcome ###` and ` ### Outcome` | Kept | Level-3 headings reading "outcome", "Outcome" and "Outcome" |
| `    ### Outcome`, four spaces in | Kept | Code |
| `###Outcome` | Kept | Text. With the lines `Outcome` and `-------` after it, it became one level-2 heading |

The body of #1 therefore holds five level-3 headings that read "Outcome" in one case or another and two that read "Acceptance criteria", where the form wrote one of each.

Nothing else on the issue tells a form from a hand-written body. `labels` is empty, `type` is null, the timeline is empty, and GraphQL reports `lastEditedAt` null, `includesCreatedEdit` false and no content edits.

### The parser sketch

A line rule in Python, not a Markdown parser. A section starts at a level-3 ATX heading whose text is one of the six names, compared without case, outside a fenced code block: up to three spaces, `###`, a space or tab, the text, and an optional closing run of `#`. It ends at the next such heading. Lines of nothing but white space are dropped at either end, and a text that is then empty, or `_No response_` with or without white space around it, counts as empty.

| Issue | Level-3 headings: the sketch, and `<h3>` in GitHub's HTML | Sections against the fields as submitted |
|---|---|---|
| #3 | 6 and 6, the same list | All six equal |
| #2 | 6 and 6, the same list | The two filled fields equal; the four others empty |
| #1 | 12 and 12, the same list | "Outcome" starts five sections and "Acceptance criteria" two. Context is cut after 51 of its 445 characters and Stop conditions after 62 of 146, each at a heading inside it |

Two simpler parsers, which split on lines starting `### ` and keep one section per name, read #3 and #2 correctly and #1 wrongly either way. Keeping the first, the acceptance criteria are the one line `AC-9` that was typed into Context. Keeping the last, the outcome is "A second outcome.", also from Context. Neither knows fences, so the first also takes the Stop conditions from inside the fenced block.

### The fourth issue

Created at 19:43 UTC the same day, after the sections above were written and merged (#38), for what the first three issues left open. The operator opened a fourth link, which prefilled Outcome, a required field, with three spaces and left Context empty. They were asked to type two lines into Context by hand, press Create, and type into Outcome only if the form refused. The issue is #4, 346 bytes, read the same four ways with the same bytes each time. The evidence is on the same branch, at commit [`36aa497`](https://github.com/sapientpants/software-factory/tree/36aa4979e18704117e7cb648ed5fe64857cda5ea/crates/factory-core/prototype/issue-form).

| Submitted | In the body | GitHub's HTML |
|---|---|---|
| `line 1`, Enter, `line 2`, typed by hand into Context | `line 1\nline 2`: a line feed, and no carriage return anywhere in the body | Two lines of one paragraph |
| Three prefilled spaces in Outcome, then `sdfsdf` typed by hand | `   sdfsdf` | `sdfsdf` |
| A fence of tildes around `### Outcome`, in Acceptance criteria | Kept | Code |
| A fence of backticks opened in Out of scope and never closed | Kept. The form's `### Stop conditions` and that field's text follow it as usual | One code block to the end of the body, with the Stop conditions heading inside it |
| A last field that ends in two spaces and two line feeds | Kept: the body ends `line feeds.  \n\n` | Inside the code block |

The sketch found five level-3 headings, as GitHub's HTML has: no "Stop conditions". Acceptance criteria came back as submitted. Out of scope ran on to the end of the body, 111 characters where 31 were submitted, and there was no Stop conditions section. No name repeats in this body.

**The required field.** The operator's account, in full: "outcome keeps clearing the text, so I had to type and quickly hit create to get it to work". So the Outcome field lost what was typed into it more than once, and the issue was created by typing and pressing Create at once. They did not say in so many words that the form refused the three spaces alone. That they typed into Outcome at all, which they were asked to do only on a refusal, says it did **(inference)**. No error text or screenshot was kept.

**What cleared the field.** The operator then opened two more links without submitting either, one that prefilled Outcome with three spaces and one that prefilled it with `hello`, and typed into Outcome in each. Their report: "both clear to show the prefill". So a field that a link prefilled goes back to the link's value after it is typed into, whatever that value is, and the clearing in #4 says nothing about the spaces. The Context field of #4, which the link left alone, kept what was typed. What sets the reset off, and after how long, was not reported, and a session could not watch it: the browser tools did not connect. Whether Create was pressed on the three spaces alone was not reported either; no fifth issue exists on the scratch repository.

**In a browser, afterwards.** Once the browser tools connected, a session drove Chrome on the same form, signed in as the operator, with a script in the page logging each change of each field. It answers both questions above. The log and a screenshot are on the branch, at commit [`a7faa0a`](https://github.com/sapientpants/software-factory/tree/a7faa0a3812e9838c8519bd36b3bae41ee8426bc/crates/factory-core/prototype/issue-form/results/browser-2026-11-20.md). Nothing was created.

| Tried | Seen |
|---|---|
| Keys sent to a `textarea` that the link prefilled, Outcome and Acceptance criteria | The text is there, and the field is back at the link's value 500 to 525 ms after the last key, in each of six tries. Three keys sent 0.3 s apart all stayed until half a second after the third |
| Keys sent to the title, which the link also prefilled | Kept |
| Keys sent to Spec refs and Context, which the link left empty | Kept |
| The same after the fields were taken out of the address bar | Outcome still reset |
| Create, on a form opened without a link, with three spaces sent to Outcome | Refused. The page stays, `Field can not be empty` appears under Outcome, and the field keeps the spaces |
| Create, on a form whose link prefilled Outcome with three spaces | Refused with the same message |

So the form does refuse a required field of spaces only, which makes the inference above an observation. And the operator's account fits the reset: what they typed into Outcome could survive only if Create was pressed within half a second of the last key, which is what they describe. Why the page resets a prefilled `textarea` was not looked into.

### Findings

**The layout is regular, and the heading is the label.** Keying on heading text is enough to find the sections of a body the form made from ordinary text. Every field of #3 and #2 came back as submitted.

**Empty is the empty string and nothing else.** A field of spaces and line breaks is kept as it is, and GitHub renders nothing for it. A field in which someone typed `_No response_` is the same bytes as an empty one. The lint asks for sections that are "present and non-empty" (6.4), so the parser has to call both empty.

**The form does not escape, so a body can be ambiguous.** A heading typed into a field is the form's own heading in the body and in the page the operator reads. No rule of position recovers the field: in #1 the typed "Acceptance criteria" comes before the real one and the typed "Outcome" after the real one. A parser that picks one silently hands an agent criteria the operator did not write as criteria. So a repeated name fails the lint, and the operator rewords the issue (WI-1a). The cost is an issue that quotes one of the six headings as a heading of its own, outside a fence, which cannot be dispatched until it is reworded.

**Where a heading counts has to follow what GitHub renders.** The operator approves the page, and the parser reads the source. On these three bodies the line rule and GitHub's HTML agree on every level-3 heading: the one in a fence and the one indented four spaces are code, and the ones with a leading space, a closing `###` or another case are headings. An issue about the parser itself will quote these headings, which is why the fence matters. Matching without regard to case goes with this: `### outcome` is a heading on the page, so it counts as the name and trips WI-1a.

**The body keeps a carriage return it is given, and typing does not give it one.** The one carriage return of #1 came from the link. The two lines typed by hand in #4 arrived with a line feed between them. The parser takes either line ending.

**A fence left open hides the form's later headings, from the page and from the parser alike.** In #4 the Stop conditions heading is code on GitHub's page and no section to the sketch, with no name repeated, so WI-1a does not catch it. The two agree, and the operator sees a page that is plainly broken. The lint catches it only when the swallowed section is one the tier requires.

**Nothing marks a form-made issue.** The factory cannot tell one from a body written by hand, by `gh issue create` or by the factory itself (PLAN-5), so one parser reads them all, and a body is valid by its sections and not by how it was made.

**A new submission cannot be automated.** Only the web interface renders a form. The round-trip test that WI-1 put in the probe suite of `sf doctor --probe` therefore runs against these recorded bodies as fixtures, and seeing whether GitHub changed the layout takes the operator and a browser (WI-1b).

### Against reports 03 and 07

- Report 07 (R7): the documentation was not read again, so whether it now describes the layout is not known. What the report asked for, a tolerant parser with a lint that says what failed, stands. The tolerance that the observed layout needs is small: line endings, blank lines, the empty marker and case.
- Report 03 proposed a body "parsed strictly". Strict by position does not work on #1, and strict on heading text alone is what WI-1 already had.

### What changed in the spec

1. 6.2 states the layout as observed.
2. WI-1 says what the parser accepts: the sanitised body (SEC-4), either line ending, a level-3 ATX heading outside a fenced code block with one of the six names in any case, other headings as content, blank lines trimmed, and `_No response_` or nothing as empty. Two of these are choices and not observations: the match without regard to case, and sanitising before parsing.
3. WI-1a is new, and a design choice that the evidence prompts but does not make: a name that starts more than one section fails the readiness lint, and no section of that body is used. 6.4 lists the rule.
4. WI-1b replaces the round-trip test in the probe suite: the recorded bodies are fixtures of the parser's tests, and a new submission is the operator's to make. The first paragraph of 23.2 excepts P-4 from what `sf doctor --probe` answers.
5. The P-4 row of 23.2 carries the answer.
6. After the fourth issue: 6.2 no longer says that the body does not end in a newline, since it ends as the last field does. WI-1b and the P-4 row count four bodies and say what the fourth showed. No rule of the parser changed.
7. The browser run changed nothing in the spec.

### Still open

- **Why a prefilled field resets.** Seen by the operator in three pages and timed by a session in a fourth, and not looked into. The factory makes no such links.
- **A required field emptied by an edit.** The form refuses a required field of spaces only when the issue is created. A body can still be edited afterwards, or written without the form, so the lint decides.
- **Text pasted into a field,** from a source with carriage returns. Typed text and prefilled text were seen; pasted text was not.
- **Which fields the form requires, and their element types.** 6.2 does not say, and the scratch form's choices were made to see empty fields. Tier 1 needs all six sections (6.1); whether the form or only the lint enforces that is undecided. It matters when the form is enforced (M3).
- **The line format of an acceptance criterion.** The list arrives as typed, under any marker. 6.4 needs each criterion's verification method and 10.5 its id, and 6.2 gives no line format to read them from. Also M3.
- **The other elements.** `dropdown`, `checkboxes`, `markdown`, `upload` and a `textarea` with `render`. The form of 6.2 uses none.
- **A Markdown parser in place of the line rule.** The rule does not know block quotes, list items or HTML blocks, so `> ### Outcome` and `- ### Outcome` are headings on the page and content to the rule, and a heading line inside an HTML block is the reverse. 19.2 lists no Markdown crate. The agreement with GitHub's HTML was shown for four bodies, which hold a closed fence of backticks, a closed fence of tildes and an open fence of backticks.
- **The order of sanitisation and parsing on real text.** WI-1 puts SEC-4 first, so a heading inside an HTML comment is gone before the parser runs. Neither exists yet.
- **A body edited after creation,** and a body read with an installation token. Not tried.

## P-8: who edited an issue, and when

Answered 2026-11-20 for #15, by edits of six issues on `sapientpants/sf-scratch`. They were made three ways: through REST and GraphQL with `gh` 2.104.0 on the operator's OAuth token, in the web interface by a session driving Chrome signed in as the operator, and through REST by a workflow, whose token makes its writes those of `github-actions[bot]`. The factory will read with an installation token of its own App; none exists yet. The question comes from the review of draft 2 (`09-spec-review`, finding K35; "report 09" below), which proposed rule 6 of 5.3 and asked for P-8 to cover it.

**Answer.** The API and the web interface report alike. A body edit sets `lastEditedAt` and `editor`, and adds an entry to the edit history that names who made it. A title edit changes none of the three. What it leaves is a rename event, which names its actor: one event for each of the 32 title changes made, whoever made them and by whichever path. So rule 6 needs both times, as it says, and SEC-2 needs both lists of names.

`editor` is the last editor of the body and no more. The edit history names the editor of every body edit, the author for the text the issue was created with, and still names the editor of a revision after its text was deleted. An App is named as a `Bot`, under a login that differs between GraphQL and REST and a numeric id that does not.

Every time is a whole second. A body edit and a `labeled` event in one second cannot be put in order, and a command that edits and labels in one go put them in one second in each of three trials. Rule 6 now counts an edit in the label's second as made since the label.

### Method

Each write was followed by three reads of the issue: one GraphQL query, `GET /issues/{n}` and `GET /issues/{n}/events`. The query asks for what rule 6 and SEC-2 read:

```graphql
issue(number: $n) {
  title body createdAt updatedAt lastEditedAt includesCreatedEdit
  author { __typename login }
  editor { __typename login }
  userContentEdits(first: 100) {
    totalCount
    nodes { createdAt editedAt deletedAt editor { __typename login } deletedBy { __typename login } diff }
  }
  timelineItems(first: 100, itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT]) {
    nodes {
      __typename
      ... on RenamedTitleEvent { createdAt actor { __typename login } previousTitle currentTitle }
      ... on LabeledEvent { createdAt actor { __typename login } label { name } }
      ... on UnlabeledEvent { createdAt actor { __typename login } label { name } }
    }
  }
}
```

| Issue on `sf-scratch` | What was done to it |
|---|---|
| #5 | Created through REST, then 18 steps under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins: the title, the body and both, through `PATCH /issues/{n}` and through the GraphQL mutation `updateIssue`, which is what `gh issue edit` sends; the same calls with the value the issue already had; changes of case and of white space only; a label, a close, a reopen and a comment; the body emptied and filled again |
| #7 | The same 18 steps under `2022-11-28` |
| #6 | 35 trials of a label and an edit sent close together, under "Times" below |
| #8 | Created by the operator; renamed and edited by the workflow; then edited by the operator |
| #9 | Created, renamed and edited by the workflow; then renamed and edited by the operator |
| #10 | Created through REST; then, in the web interface: the title saved unchanged, the title changed, the body saved unchanged, the body changed, a task-list box ticked, and a revision deleted from the edit history |

The session also opened the page of #8, to see whom it names. What a page showed is reported below from the session's own reading of it; no screenshot was kept.

The label is `probe:p-8`, made for the probe. No label of 5.2 was applied to anything. The workflow, `probe-p8.yml`, is on the branch `probe/p-8` of the scratch repository at commit [`735b509`](https://github.com/sapientpants/sf-scratch/blob/735b509f20f51970ee3e202403a91ec9938afd40/.github/workflows/probe-p8.yml): one shell step, no actions, `permissions: issues: write`, run once as [44809990832](https://github.com/sapientpants/sf-scratch/actions/runs/44809990832). Its log is copied with the other results, since Actions logs expire.

The scripts and every response are on the branch `prototype/issue-edit-probe`, at commit [`798d24e`](https://github.com/sapientpants/software-factory/tree/798d24ee9882566a254a8bbb030b43f8890ad798/crates/factory-github/prototype/issue-edits), with the response headers cut down to status, date, API version and request id. They are throwaway code. The six issues, the label and the branch stay on the scratch repository. So does #11, which a slip in running the script created; it was never edited and is closed.

### What each change left behind

The two API versions gave the same result at every step, and the web interface the same as the API for the changes made both ways.

| Change | `lastEditedAt` and `editor` | Edit history | Rename event | `updatedAt` |
|---|---|---|---|---|
| The title: REST, GraphQL, the web interface | As before; null on an issue whose body was never edited | As before | One, with the actor and both titles | Moves |
| The body: REST, GraphQL, the web editor | The time of the edit, and who made it | One entry more | None | Moves |
| A task-list box ticked on the page | As for a body edit | As for a body edit | None | Moves |
| The title and the body in one `PATCH` | As for a body edit | One entry more | One, in the same second | Moves |
| A title or body equal to the one the issue has: REST, GraphQL, Save pressed in the web interface with nothing changed | As before | As before | None | As before |
| A label, a close, a reopen, a comment | As before | As before | None | Moves |
| A revision deleted from the history, in the web interface | As before | The entry stays, marked deleted | None | As before |

What counts as a change is any difference in the bytes. A title in other letter case made a rename event. So did a title with two spaces added at the end, and GitHub kept the spaces. A body with a line feed added at the end made a history entry, and so did the same body with carriage returns, which GitHub also kept. An emptied body is `null` in REST and `""` in GraphQL.

`updatedAt` is of no use to rule 6. It moves for a label and a comment, and twice it was a second later than the `lastEditedAt` of the edit that moved it.

In REST the issue itself has no field for an edit. `GET /issues/{n}` gives `updated_at` and nothing else, and the edit history is not in REST at all. The rename is there as a `renamed` event with `actor` and `rename.from` and `rename.to`. So the body's half of rule 6 and of SEC-2 can only be read through GraphQL, which is where 5.3 already puts the read.

### The edit history

`userContentEdits` is empty until the body is first edited, and `includesCreatedEdit` is false. The first edit adds two entries: one for the edit, and one for the text the issue was created with. The second carries the author as `editor` and the issue's creation time as `editedAt`. From then on `includesCreatedEdit` is true and each edit adds one entry, newest first. The history of #5 after its seven body edits:

| `editedAt` | `editor` | `diff` |
|---|---|---|
| 20:10:25 | `sapientpants` | `Body 18.` |
| 20:10:19 | `sapientpants` | null: the body was emptied |
| 20:09:46 | `sapientpants` | The body with carriage returns |
| 20:09:40 | `sapientpants` | The body with a line feed at the end |
| 20:09:14 | `sapientpants` | `Body 7.` and a second paragraph, by `updateIssue` |
| 20:08:49 | `sapientpants` | `Body 3.` and a second paragraph |
| 20:08:43 | `sapientpants` | `Body 2.` and a second paragraph |
| 20:08:31 | `sapientpants` | `Body 0.` and a second paragraph: the body as created |

`diff` is the whole body after the edit, not a difference. An entry's `createdAt` equals its `editedAt`, except on the entry for the created text, where `createdAt` is the time of the first edit. `lastEditedAt` equalled the newest `editedAt` at every read.

The web interface offers "Delete revision" on a revision of the history. The middle one of #10's three was deleted, 17 minutes after it was made. The entry is still there, with its `editor` and its `editedAt`. `deletedAt` and `deletedBy` are now set, and `diff` is the string `deleted`. `totalCount`, `lastEditedAt` and `editor` did not change. The page shows the same: the editor, the time and "deleted this revision".

### Who is named

| | GraphQL | REST |
|---|---|---|
| The operator | `User`, login `sapientpants`, `databaseId` 305936 | `type: User`, login `sapientpants`, `id` 305936 |
| The workflow | `Bot`, login `github-actions`, `databaseId` 41898282 | `type: Bot`, login `github-actions[bot]`, `id` 41898282 |

The node ids agree as well. The workflow's own token, asked for `viewer.login` through GraphQL, got `github-actions[bot]`; only as an `author`, `editor` or `actor` does the login lose its suffix.

The history of #8, which the operator created and edited last, with the workflow in between:

| `editedAt` | `editor` |
|---|---|
| 20:18:13 | `sapientpants`, `User` |
| 20:17:45 | `github-actions`, `Bot` |
| 20:17:16 | `sapientpants`, `User`: the body as created |

Its `editor` field says `sapientpants`, and so does the page, as "Last edited by sapientpants", until the menu under that text is opened. Its one rename event has the workflow as `actor`. On #9 the `author` is the `Bot`, the entry for the created text names the `Bot`, and the operator's later rename and edit name the operator. Nothing on either issue names anyone who did not act on it, and no actor was null.

The workflow's token read the whole history of #8, with editors and text. Its job had been given `issues: write` and nothing else.

### Times, and a label in the same second

GraphQL and REST give every time to the second. On #6 a label and an edit were sent close together, with the label removed and two seconds left before each trial. "Sent first" means the first call had answered before the second was sent.

| Trial | Count | The edit's time against the `labeled` event's |
|---|---|---|
| Label sent first, then a body edit | 6 | One second later in all 6 |
| Body edit sent first, then the label | 6 | One second earlier in 5; the same second in 1 |
| Label and body edit sent at once | 4 | The same second in all 4 |
| Label sent first, then a title edit | 6 | One second later in 5; the same second in 1 |
| Title edit sent first, then the label | 6 | One second earlier in 5; the same second in 1 |
| Label and title edit sent at once | 4 | The same second in all 4 |
| One `PATCH` with a title, a body and a label set | 2 | All three times the same second, in both |
| `gh issue edit --body … --add-label …` | 1 | The same second |

A call took under a second, so two calls sent in turn landed in one second some of the time, and two sent at once every time. In the one tie between two calls sent in turn, the body edit was made before the label.

For a body edit there is nothing else to go by. It is not an event of the timeline, and its history entry carries the same whole second.

A rename is an event, and events have an order. The ids of the 87 events of #6 in REST rise with their position, and the GraphQL timeline lists them in the same order. Of the eight seconds that hold both a rename and a `labeled` event, two came from calls sent in turn, and there the timeline has the two events in the order sent. In both single `PATCH` calls the rename is listed before the label. For the four pairs sent at once the true order is not known.

### Findings

**The two halves of an issue are attributed in two places.** Nothing reports an edit of the title and the body alike. A check that reads `lastEditedAt` alone misses every title change, and on an issue whose body was never edited it reads null however often the title changed. Rule 6 already named both; the probe shows that it has to.

**`editor` is not the list SEC-2 asks for.** SEC-2 wants every editor to be an authorised actor. On #8 the field names the operator while the history holds an edit by an App. The names are in `userContentEdits` for the body and in the rename events for the title, and the author is `author`. An issue can hold more of either than one page of a read returns, and a read that stops at the first page has not seen every editor.

**A deleted revision does not hide its editor.** What is lost is the text. SEC-2 needs the name, and the name stays.

**A tie cannot be broken for the body, so rule 6 does not try.** The operator decided on 2026-11-20 that an edit in the second of the `labeled` event counts as made since it. The cost falls on the operator's own shortcut: one command that edits the body and applies `state:ready` is refused whenever the two land in one second, as they did in all three trials, and the issue goes back to triage with a note. A label applied in a later second passes. A second command sent straight after the edit is not always later: one pair of six shared a second. The other choice would let through an edit made up to a second after the approval.

**The title could be ordered, and rule 6 does not rely on it.** The timeline's order was right in the two same-second pairs whose order is known, which is thin. The operator decided on 2026-11-20, asked separately, that the title is held to the body's rule: a title change in the label's second also counts as made since. One rule for both halves is simpler, and it is the stricter one.

**The login is not an identity across the two APIs.** `github-actions` and `github-actions[bot]` are one account. SEC-2 lets the factory App be the author or editor of an issue it filed, and a comparison of logins between a GraphQL read and anything from REST would not recognise it. The numeric id of the bot account is the same in both, `databaseId` in one and `id` in the other. It is the account's id and not the App's, and it was seen for the Actions App only.

**No write is silent, and no trace is false.** Every change of the bytes left its mark, 32 renames and 39 body edits in all, and a write that changed nothing left none: not a rename event, not a history entry, not a move of `updatedAt`. So rule 6 does not send an issue back to triage because someone pressed Save.

**The page's own controls edit the body.** Ticking a task-list box is a body edit by whoever ticked it, with a history entry and a new `lastEditedAt`. An operator who ticks a box on an approved issue has edited it after approval, and 7.7 then applies to an active run as for any other edit.

**The events come oldest first, and the first page is not the latest.** `GET /issues/{n}/events` returned the first 30 of 87, and the GraphQL query above asks for the first 100. Rule 6 needs the last rename and the last `labeled` event, so the factory's read has to ask from the end.

### Against report 09

- K35 asked whether `lastEditedAt` is set for body edits made through the API. It is, by REST and by GraphQL.
- K35 asked whether a title change always produces a rename event. It did in each of 32 changes. A title sent unchanged produces none, and nothing has changed then.
- K35 said the fix "needs only edit times, not editor identity". For rule 6 that holds. The times it has are whole seconds, which K35 did not consider.

### What changed in the spec

1. Rule 6 of 5.3 says which times it compares, the body's `lastEditedAt` and that of the last rename event, and that an edit in the second of the `labeled` event counts as made since it. The operator decided the second part on 2026-11-20, for the body and then for the title.
2. Step 2 of the resume in 7.5 says "since" where it said "after", to match.
3. SEC-2 says where the editors are read: the edit history for the body and the rename events for the title, and not the `editor` field. It says that the factory App is recognised by the numeric id of its bot account.
4. The P-8 row of 23.2 carries the answer.

7.7 did not change. Its rows turn on who edited and on whether the editor can be identified, and both lists give a name for every edit seen here.

### Still open

- **An installation token of the factory's App.** The workflow's token is an installation token of another App and read everything. What the factory's App reads with the permissions of 5.7 was not observed. Observed with the scratch App's token on 2026-11-25 for #82: see "P-5, P-1, P-8 and P-25 under the scratch App's installation token" below.
- **An editor that cannot be identified.** 7.5 and 7.7 provide for one. No actor was null in any read; an account deleted after its edit is the likely case, and it was not made.
- **A second human.** Every user edit here is the operator's. An edit by a collaborator, or by the author of an issue who has no write permission, should name that account in the same places. It was not seen.
- **More edits than one page.** The longest history here has 20 entries and the longest timeline 87 items. Paging through either was not tried. Observed on 2026-11-26 for #91: see "P-8, the paging part: an issue with more entries than one page" below.
- **The order of the timeline within one second,** for the four pairs sent at once and in general. Rule 6 does not depend on it.
- **An edit of a comment.** PLAN-2 compares a `labeled` event with the last edit of the plan comment, and SEC-3 reads comments. Comments have their own `lastEditedAt` and history, which this probe did not touch. PLAN-2 asks for an event "later than" the edit, which a tie does not satisfy, so it already reads as rule 6 now does.
- **A transferred issue, and one created by email.** Not tried.
- **Which revisions can be deleted, and by whom.** One middle revision was deleted by the repository's owner. Whether the newest or the created text can be, and whether an editor without write permission can delete their own, was not looked at. The entry survived the one deletion made.
- **What the hash of an empty body is.** REST gives `null` and GraphQL `""`. `title_body_sha256` (5.4) has to pick one reading, and the code that computes it does not exist yet.

## P-15: encodings that neutralise mentions, references and closing keywords

Answered 2026-11-21 for #16, by text written to `sapientpants/sf-scratch` on 2026-11-20 and 2026-11-21: 105 issues and pull requests, and 31 commits with the text in their messages. Part was written with `gh` on the operator's OAuth token. The rest was written by a workflow, whose token makes its writes those of `github-actions[bot]`, so that a mention of the operator is a mention by another account. The factory will write with an installation token of its own App; none exists yet. The question comes from the review of draft 1 (`09-spec-review`, finding K38; "report 09" below), which proposed the outbound encoder of GH-5a and asked for a probe of what it should emit.

**Answer.** Two of the five candidates do nothing where there is Markdown. In a comment, an issue body and a pull request body, a backslash before the `@` or the `#`, and a numeric character reference in its place, left the mention notifying, the reference recorded and the pull request closing its issue. GitHub looks for all three in the text as rendered, and both encodings render to the character they stand for. In a commit message, which is not rendered, each stops some things by accident and neither stops all.

A fenced block and a code span stop all three in a comment, an issue body and a pull request body. A commit message is not Markdown: a commit whose body held `Fixes #25` inside a fence closed that issue when it reached the default branch.

A zero-width joiner (U+200D) or a zero-width space (U+200B) directly after the `@`, the `#` or the hyphen of `GH-` stops the mention, the reference and the closing on every surface tried, commit messages included. It is the only candidate that works on every surface.

The fourth form of a reference, the URL, is matched by its path. `owner/repo/issues/<n>` is a reference with no scheme and no host, so a break after `https:` leaves it one. A zero-width space inside the path stops it.

A closing keyword never acted by itself. It closed an issue only when the text directly after it was a live reference, and only in a pull request body or a commit message.

### Method

One line of text for each thing GitHub might act on, the same in every case:

```text
mention: @sapientpants wrote this.
hash: see #12 for the first.
gh: see GH-13 for the second.
full: see sapientpants/sf-scratch#14 for the third.
url: see https://github.com/sapientpants/sf-scratch/issues/15 for the fourth.
close: Fixes #17.
```

| Encoding | What is written |
|---|---|
| `plain` | The lines as above |
| `fence` | The six lines inside a fence of three backticks |
| `code` | Each mention and reference in a code span: `` `#12` `` |
| `backslash` | `\@sapientpants`, `\#12`, `GH\-13`, `sapientpants/sf-scratch\#14`, `https\://…` |
| `zwj` | U+200D after the `@`, the `#`, the hyphen of `GH-` and the colon of `https:` |
| `zwsp` | U+200B in the same places |
| `entity` | `&#64;sapientpants`, `&#35;12`, `GH&#45;13`, `sapientpants/sf-scratch&#35;14`, `https&#58;//…` |

| Surface | Who wrote it | Cases |
|---|---|---|
| A comment on an issue | The workflow | 7 |
| A comment, set by an edit of an existing comment | The workflow | 7 |
| An issue body | The workflow | 7, and 1 set by an edit |
| An issue title | The workflow | 6: a title has no room for a fence |
| A pull request body, at creation | The operator: the scratch repository's Actions setting does not let a workflow open pull requests | 7 |
| A pull request body, set by an edit | The workflow, on pull requests the operator opened | 7 |
| A commit subject | The workflow, and the same messages again by the operator | 6 and 6 |
| A commit body | The workflow, and again by the operator | 7 and 7 |

Each effect was read in more than one place.

- **A mention.** The rendered HTML has a link of class `user-mention`, or not. The issue has a `mentioned` event, or not. And the operator's notifications for the repository, `GET /repos/{owner}/{repo}/notifications?all=true`, hold a thread of reason `mention`, or not. The operator does not watch the scratch repository, so a thread exists only where a mention made one. A thread belongs to an issue and not to a comment, so every case that the workflow wrote has an issue to itself.
- **A reference.** The issue referred to has a `cross-referenced` event that names the issue or pull request the text is in. The four forms refer to four issues, which all cases share, since the event names its source. For a commit it is a `referenced` event that names the commit. The rendered HTML has a link of class `issue-link`, or not.
- **A closing keyword.** Before the merge: `willCloseTarget` on the cross-reference, and the pull request's `closingIssuesReferences`. After it: the state of the issue, and the `closer` of its `closed` event. Each pull request and each commit has a target of its own to close.

The 14 pull requests were merged with a merge commit, and `main` was fast-forwarded to the workflow's 13 commits, both by the operator. Every issue, pull request and commit was read through GraphQL and through `GET /issues/{n}/timeline` after each step, and once more seven hours later, when nothing had changed.

Three later rounds followed, each written after the one before was read: text that arrives by an edit, and other spellings of a reference; the commit messages again as the operator's own; character references other than the decimal one, and a fence that the text ends.

The workflow, `probe-p15.yml`, is on the branch `probe/p-15` of the scratch repository: one shell step, no actions, with `contents`, `issues` and `pull-requests` set to `write`, run four times as [44822844750](https://github.com/sapientpants/sf-scratch/actions/runs/44822844750), [44823392368](https://github.com/sapientpants/sf-scratch/actions/runs/44823392368), [44824730765](https://github.com/sapientpants/sf-scratch/actions/runs/44824730765) and [44869393490](https://github.com/sapientpants/sf-scratch/actions/runs/44869393490). The scripts, the text of every case, every response and the logs of the runs are on the branch `prototype/outbound-encoding-probe`, at commit [`36dddb0`](https://github.com/sapientpants/software-factory/tree/36dddb08b206d27f201fcc21261c89138b37174d/crates/factory-github/prototype/outbound-encodings). They are throwaway code, and the README there lists what went wrong on the way. Issues and pull requests #12 to #116, the probe's branches, and 41 commits on `main` stay on the scratch repository.

### In a comment, an issue body and a pull request body

The five Markdown surfaces agree in every one of their 36 cases.

| Encoding | Mention | `#n`, `GH-n`, `owner/repo#n` | URL | Closing keyword |
|---|---|---|---|---|
| `plain` | Live | Live | Live | Live |
| `fence` | Stopped | Stopped | Stopped | Stopped |
| `code` | Stopped | Stopped | Stopped | Stopped |
| `backslash` | Live | Live | Live | Live |
| `zwj` | Stopped | Stopped | Live | Stopped |
| `zwsp` | Stopped | Stopped | Live | Stopped |
| `entity` | Live | Live | Live | Live |

A live mention is a `user-mention` link in the HTML and, wherever the workflow wrote the text on an issue, a notification. A live reference is an `issue-link` and a `cross-referenced` event on the target. Where the table says stopped there is no link, no event and no notification, and the text shows as it was written.

A live closing keyword is live only in a pull request body. There the cross-reference has `willCloseTarget`, the pull request lists the issue, and the merge closed it, with the pull request as the `closer`: six issues, for `plain`, `backslash` and `entity`, at creation and by an edit. The eight targets of the other four encodings are open. In a comment or an issue body a plain `Fixes #17` is a cross-reference without `willCloseTarget`, and the issue stays open.

The URL stayed live under `zwj` and `zwsp` because the break was after the colon of `https:`. "Other spellings" below has the breaks that work.

### By an edit

The factory edits its status comment in place (5.4), so most of what it writes arrives by an edit. A comment whose body the workflow replaced with the text behaved in all seven encodings as a comment created with it: the same links, the same cross-references, and a notification for `plain`, `backslash` and `entity`. An issue body replaced with the plain text notified as well. A pull request body replaced with the text gave the same cross-references and closed the same issues as one created with it.

An edited comment is slower to notify. The thread of a new comment or a new issue body is dated 22 to 24 seconds after the write, and that of the edited issue body 19 seconds after the edit. The threads of the three edited comments are dated 46 or 47 seconds after the edit, and on the one looked at the `mentioned` event came 26 seconds after it.

### In an issue title

Each title held a mention and `#16`, and neither acted. The six titles, the plain one among them, have no link in `titleHTML`, left no `mentioned` event and no notification, and made no cross-reference on the issue they name. Pull request titles were not tried.

### In a commit message

The workflow pushed its 13 commits to a branch. Their messages render, in `messageHeadlineHTML` and `messageBodyHTML`, as follows. A subject held the mention, `#n` and the keyword only, and rendered them as the body of its encoding did:

| Encoding | Mention | `#n` | `GH-n` | `owner/repo#n` | URL | Keyword marked as closing |
|---|---|---|---|---|---|---|
| `plain` | Link | Link | Link | Link | Link | Yes |
| `fence` | Link | Link | Link | Link | Link | Yes |
| `code` | None | Link | Link | Link | A link that takes the closing backtick into its address | No |
| `backslash` | Link | Link | None | Link | Link | No |
| `zwj`, `zwsp` | None | None | None | None | Link | No |
| `entity` | None | None | None | None | Link | No |

When `main` was fast-forwarded to these commits, three issues closed within two seconds, each with the commit as `closer` and the operator, who pushed, as actor: the targets of the plain subject, the plain body and the fenced body. The other ten are open.

Under `code` and `backslash` the reference after the keyword is still a reference, and the keyword is not marked. `Fixes #22` closes; ``Fixes `#29` `` and `Fixes \#33` do not.

The `entity` row hides a second effect. In a commit message `&#64;sapientpants` is not decoded. It renders as `&`, a link to issue #64, and `;sapientpants`. `&#35;`, `&#45;` and `&#58;` became links to #35, #45 and #58 in the same way, and those four issues, which the text never meant, got six `referenced` events from the operator's two commits of those messages.

None of the workflow's commits left an event anywhere but the three closings: no `referenced` event on any issue, on the branch or on `main`, that day or the next, and no notification. So the 13 messages were committed again by the operator and pushed to a branch that is never merged. Those left a `referenced` event on a target wherever the table has a link to it, and nowhere else: 27 events, and the six on the wrong issues. Three more commits by the operator narrow down why. An empty commit, a commit of a file, and a commit with the bot's name as author and committer each left its event. What leaves none is a push made with the workflow's token.

### Other spellings

Each in a comment, with a target of its own, and six of them also in a commit message.

| Text | Reference |
|---|---|
| `github.com/sapientpants/sf-scratch/issues/80` | Yes |
| `sapientpants/sf-scratch/issues/81` | Yes |
| `gh-85` | Yes |
| `https://github.com/sapientpants/sf-scratch/pull/47` | Yes, on the pull request. In a comment only |
| `https://github.com/sapientpants/sf-scratch/issues/` U+200B `82` | No |
| `https://github.com/sapientpants/sf-scratch/` U+200B `issues/83` | No |
| `https://github.com/` U+200B `sapientpants/sf-scratch/issues/84` | No |
| `https:` U+200B `//github.com/sapientpants/sf-scratch/issues/` U+200B `97` | No. In a comment only |

The comment and the operator's commit agree on the six that both had. In a comment the three URLs with one break are still links, to an address that holds `%E2%80%8B` and names nothing. With a second break after the scheme the text is not a link at all.

### Character references

The decimal reference of the first round is one of several ways to write the character. Each of these was an issue body or a line of a comment by the workflow.

| Text | What it did |
|---|---|
| `&#x40;sapientpants`, `&commat;sapientpants` | A mention, with a notification |
| `&num;100`, `&#x23;101` | A reference |
| `&amp;#105;` | A reference to #105: the escaped `&` leaves `#105` behind |
| `&#x40;`, `&commat;`, `&num;` and `&#x23;` with U+200B after the `&`; `&#64;` and `&#35;` with it after the `&` and after the `#` | Nothing. The text shows as written |
| `&#64;sapientpants` and `&#x40;sapientpants` inside a fence | Nothing |

### A fence that the text ends

An issue body began a fence of three backticks, and the text in it held a line of three backticks, then a plain mention and `#106`. The fence ended at that line. The mention notified and the reference was recorded. The same text inside a fence of four backticks did nothing.

### What tells that a mention notified

Of the 36 cases that the workflow wrote on an issue of its own, 13 notified and 23 did not, and the `user-mention` link in the HTML is there in exactly the 13.

The `mentioned` event is a poorer sign. A comment that notified has one. An issue body that notified has none, in all seven such cases. And the pull requests have one without a notification: at creation the operator mentioned themself, and by the edit the workflow mentioned the author of the pull request, and neither produced a thread. Whether the edit would have notified someone other than the author was not observed.

### Findings

**The two encodings a programmer reaches for first do nothing where it matters.** A backslash escape and a character reference are how Markdown and HTML make a character literal. On a Markdown surface GitHub finds mentions and references after rendering, where both have become the bare character. In a commit message a backslash still left the mention, `#n` and the URL live. An encoder built on either would pass every test that compares rendered text and stop nothing.

**A fence is enough where there is Markdown, and only there.** It stopped everything on five surfaces. In a commit message it is three backticks on a line, and the issue closed.

**A zero-width character after the `@`, the `#` or the hyphen works everywhere.** The joiner and the space did the same in every pair of cases. It needs no fence, so it is what PLAN-5 can use for a sub-issue body. It is also invisible, and it stays in the text: a reader who copies a neutralised `#12` copies a character they cannot see.

**The spec says U+200B.** The operator decided that on 2026-11-21, as the session recommended; the joiner would have done as well. SEC-4 already removes zero-width characters from text the factory reads, so a sub-issue body written with them is read back without them.

**A URL is a reference by its path.** Removing or breaking the scheme, the usual way to stop a link, leaves `owner/repo/issues/<n>` and the cross-reference. The break has to be in the path. A second one after the scheme keeps the reader from a link that leads nowhere.

**A closing keyword needs nothing of its own.** In every case with a keyword, an issue closed only where the reference after it was live, and only from a pull request body or a commit on the default branch. A keyword with a neutralised reference after it closed nothing, which is what GH-5a assumes when it lets `fix: handle empty input` pass.

**A character reference is a spelling of the `@` or the `#`, not an encoding of it.** `&#64;`, `&#x40;` and `&commat;` are each a live `@` in Markdown, and `&num;` and `&#x23;` a live `#`. Escaping the `&` does not help: it leaves `#<digits>;`, a reference. A zero-width space after the `&` stopped every one. In a commit message the decimal reference is worse than useless, because `&#35;` there is a reference to issue 35.

**Text that ends its fence is live.** The fence has to be longer than every run of backticks in the text it holds. With that, the fence did not fail.

**An edit is a write.** Text set by an edit mentioned, referred and closed as text written new. The status comment gets no easier treatment than a new comment.

**A title is safe as far as it was tried.** A mention and `#n` in an issue title did nothing. PLAN-5 still applies the insertions to a sub-issue title. The operator decided on 2026-11-21 to keep them there, as the session recommended, since the other forms and a pull request title were not tried.

**A push with the workflow's token leaves no reference events, and still closes.** It is the push that decides, not the name on the commit. What a push with the factory App's installation token leaves is not known.

**The rendered HTML is the test.** The `user-mention` link agreed with the notification in 36 of 36 cases, and the `issue-link` with the cross-reference in every case on an issue or a pull request. A contract test of the encoder can read `bodyHTML` with one account. It cannot rely on the `mentioned` event.

### Against reports 09 and 10

- K38 proposed that the encoder "additionally escapes `#`, `@` and closing keywords". An escape in the usual sense, a backslash or a character reference, stops none of them.
- K38 said that commit subjects "have no markup". That holds, and it cuts both ways: no fence or code span protects there, and a character reference is read as an issue number.
- C30 of `10-spec-recheck` said that a closing keyword with no reference closes nothing. It closed nothing in any case here.
- C29 of `10-spec-recheck` proposed, for the plan comment, a fence "longer than any backtick run in the body". The spec did not take that sentence. The fence that the text ended shows it is needed, and for every fence.

### What changed in the spec

1. GH-5a says how a mention and a reference are neutralised: a zero-width space after every `@`, after a `#` before a digit, after the hyphen of `GH-`, before the number in the path of an issue or a pull request and after the scheme, and after an `&` that could begin a character reference. It forbids a backslash escape and a character reference for the purpose.
2. GH-5a no longer lists closing keywords among the things neutralised. A keyword is left as it is, since it acts only through the reference after it.
3. GH-5a says that the fence is longer than every run of backticks in the text.
4. GH-5a lists the forms of a reference once, for the insertions and for the commit subjects it rejects. The list is wider than it was: a `#` before a digit wherever it stands, which includes `&#35;`; `GH-` in any letter case; the path of an issue with or without its scheme and host; the path of a pull request.
5. PLAN-5 says that the zero-width spaces are part of the bytes of a sub-issue body, and that SEC-4 removes them on the way back in.
6. 9.4 builds the pull request title and the squash title from the issue title after SEC-4, with every reference of GH-5a removed. It said "any issue reference or issue URL", which was a second list of the forms.
7. The P-15 row of 23.2 carries the answer.

GH-5a still asks for both the fence and the insertions, as it did. The operator decided on 2026-11-21 to keep both, as the session recommended. The fence alone was enough on every Markdown surface. The insertions are what protect a sub-issue body, which has no fence. The cost of keeping both is that agent output shown in a fence carries invisible characters: a line such as `@property` or `issue #3` copied out of a status comment is not the line the agent wrote. The insertion after `&` costs more in a sub-issue body, where it shows: `&amp;` no longer renders as `&`, and a link whose address has `&b=` in it leads somewhere else.

The subject validation of 9.4 did not change. It rejects "anything GH-5a forbids".

### Still open

- **An installation token of the factory's App.** Every write here is the operator's or the Actions App's. A push with the workflow's token left no reference events; what the factory's push leaves was not observed.
- **A notification from a commit message.** None arrived. The only commits that mention another account were pushed with the workflow's token, whose pushes also left no reference events, so this says little. GH-5a does not reject a mention in a commit subject. The operator decided on 2026-11-21 to leave it so, as the session recommended: nothing was seen to notify, and a rule against it would send back every subject that names a scoped package.
- **A mention in a pull request body of someone other than its author.** The workflow may not open pull requests on the scratch repository, and its edit mentioned the author.
- **A team mention.** `@org/team` needs an organisation. The zero-width space after the `@` should break it like any other mention; it was not seen.
- **A second repository.** Every reference here is to the scratch repository itself. `owner/other#n` was not written, because it would have left an event on another repository.
- **Other surfaces.** A pull request title, a review, a review comment, a commit comment and the output of a check run (5.5) were not written to.
- **What GH-5a asks for beyond what was seen.** The break inside the path of a URL was tried in a comment and in a commit message, not in an issue body, a pull request body or an edit. A pull request URL was seen to be a reference; one with the break in it was not written. `GH-<n>` and the URL forms were in commit bodies, not in subjects. No neutralised text was set as an issue body by an edit. A title held a mention and `#n`, not the other forms or a keyword. In each of these GH-5a goes by the surface next to it.
- **Other spellings.** `owner/repo/pull/<n>` without a host, a pull request URL in a commit message, a discussion URL, a commit SHA, and a keyword followed by a colon were not tried. The encoder's forms cover the first two on the strength of the issue path.
- **Other characters.** The word joiner (U+2060) and the other invisible characters were not tried.
- **The default squash message.** A squash merge that takes its message from the pull request body would carry the body's text into a commit message. The factory passes its own message (5.6), and no squash was made here.
- **How long this holds.** None of it is documented behaviour. The encoder needs a contract test against GitHub that fails when a neutralised mention renders as a link.

## P-25: adding a label that does not exist

Answered 2026-11-21 for #17, by calls to the REST API on `sapientpants/sf-scratch`, made with `gh` 2.105.0 on the operator's OAuth token. The operator's account has admin permission on the scratch repository. The factory will add labels with an installation token; none exists yet. No research report covers the question. It came up when D-21 was written: none of the labels of 5.2 exists on the factory repository before its onboarding, and a first draft of the decision took that for a guard against `state:ready` being applied there by mistake.

**Answer.** The REST API creates the label and applies it. Each of the four calls that take label names did so, under both API versions: the add-label endpoint, the call that replaces an issue's label set, an issue update with a `labels` key and an issue create with a `labels` key. Each answered with its ordinary success, and nothing in the response says the label is new. The new label is grey (`ededed`) and has no description. Only the `gh` command line refused: `gh issue edit --add-label` stops with `'<name>' not found`. In the one request that tried it, a name that differs from an existing label only in letter case applied the existing label and created nothing.

So the absence of a label stops only a caller that checks for the label before it writes. D-21 says so and does not rest on it.

### Method

One script sent every request but the last. Each of the four REST calls that take label names was sent once under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, and once under `2022-11-28`, and the server named the version in `X-GitHub-Api-Version-Selected` on every response. The `gh issue edit` command was run once; it takes no API version. Before each call a read of the label by its name returned 404, and after it the same read was repeated.

```sh
gh api -i --method POST repos/sapientpants/sf-scratch/issues/<n>/labels \
  -H "X-GitHub-Api-Version: <version>" --input - <<< '{"labels":["<name>"]}'
```

The label names are `p25:<call>-a` under the first version and `p25:<call>-b` under the second, with a colon as in the names of 5.2. The label calls were made on issue 117, which the script created; the two issue creates made issues 118 and 119. The request with the other letter case was sent by hand afterwards, while the labels still existed: once, to the add-label endpoint, under `2026-03-10`.

All eight labels the probe created were deleted afterwards and the three issues were closed, so the scratch repository again holds the labels it held before. The script and the responses are on the branch `prototype/missing-label-probe`, at commit [`74b8e31`](https://github.com/sapientpants/software-factory/tree/74b8e31a0a3cb2e50c38e375ebd32968f0dde0e9/crates/factory-github/prototype/missing-label), with the response headers cut down to status, date, API version and request id. The script printed each exit code and did not keep it; a note on the branch gives them. They are throwaway code.

### What each call did

Both API versions gave the same status and the same outcome in each of the four rows sent under both. The first row and the last were each sent once.

| Call | Status | The label afterwards |
|---|---|---|
| `gh issue edit <n> --add-label p25:cli` | Exit code 1: `failed to update …/issues/117: 'p25:cli' not found` | Does not exist (404) |
| `POST /repos/{owner}/{repo}/issues/{n}/labels`, the add-label endpoint of GH-1 | 200, the issue's labels with the new one among them | Exists, on the issue |
| `PUT /repos/{owner}/{repo}/issues/{n}/labels`, which replaces the set | 200, the new label alone | Exists, and is the issue's only label |
| `PATCH /repos/{owner}/{repo}/issues/{n}` with a `labels` key | 200, the issue with the new label alone | Exists, and is the issue's only label |
| `POST /repos/{owner}/{repo}/issues` with a `labels` key | 201, the new issue carrying the label | Exists, on the new issue |
| `POST …/issues/{n}/labels` with `P25:POST-A`, while `p25:post-a` existed | 200, the issue's labels with `p25:post-a` among them, under its existing id | No label named `P25:POST-A`; the repository's labels are the same eight |

Every label the API created reads the same way: `"color": "ededed"`, `"description": null`, `"default": false`.

GraphQL was not asked to add a label. Its mutation takes the node id of a label, and the lookup of a label that does not exist, `repository.label(name:)`, returned `null`.

The timeline of issue 117 holds one `labeled` event for each label added and one `unlabeled` event for each label that a replacing call removed, all with the operator as actor. No event records that a label was created. The `labeled` event of the last row, for a label that already existed, has the same keys as the six for labels the call created; it is in the timeline as read again after that request.

### Findings

**Absence is not a guard.** A caller with the operator's token that adds a label by name through the REST API gets the label created and applied in one call. That is the token a session on the operator's Mac holds, so it is the case D-21 is about. The command the skills use, `gh issue edit --add-label`, does fail, which is what the first draft of D-21 went by. What keeps an approval label off an issue is the rule in `AGENTS.md` that only the operator applies one, not the state of the repository's label set.

**A write that names a label did not fail for the name.** The factory adds labels through the add-label endpoint (GH-1), with an installation token, which was not tried. If that token is answered as the operator's was, a label of 5.2 that is missing from a target repository, or a name the factory's code spells wrong, shows as a new grey label and not as a failed call. Step 5 of 20.1 creates the set after the onboarding merge; nothing observed here would report that the step was skipped.

**Nothing that was read marks the label as new.** Neither the response nor the issue's timeline tells a label that the call created from one that existed. The colour does not either: `probe:p-8`, which an earlier probe created on purpose, is grey as well. A caller that has to know lists the labels before the call. Webhook deliveries and the audit log were not read.

**Letter case did not make a second label.** The one request in another case reached the existing label, which read back under its existing name and id. On that evidence `State:Ready` added to an issue of a repository that has `state:ready` applies `state:ready`.

### What changed in the spec

1. The P-25 row of 23.2 is new and carries the answer.
2. D-21 says that the absence of the labels guards nothing by itself, and cites the probe.

GH-1 and step 5 of 20.1 stand as they were.

### Still open

- **An installation token of the factory's App.** Every call here used the operator's OAuth token. Whether an App with write access to issues creates a label the same way was not observed. Observed with the scratch App's token on 2026-11-25 for #82: see "P-5, P-1, P-8 and P-25 under the scratch App's installation token" below.
- **A caller with less permission.** The operator is an admin of the scratch repository. An account with the triage role may apply labels; whether it can create one by naming it was not tried.
- **Whether the factory checks the label set by reading it.** Since a failed call never reports a missing label, a check would have to list the labels and compare them with 5.2. Nothing in the spec asks `sf repo check` to do that, and it is not decided here.
- **Letter case on the other calls.** It was tried once, on the add-label endpoint under `2026-03-10`. The replacing call, the issue update and the issue create were not sent a name in another case. They were on 2026-11-25, with the scratch App's token, in the same section below.
- **How `gh` decides.** Its error reads as a lookup of the name before any write. What it sends was not examined.
- **A pull request.** Its labels go through the same issue endpoints. None was labelled here.
- **Whether GitHub documents this.** The documentation was not read for it, so how long the behaviour holds is unknown.

## P-27: skipping a git hook, and refusing it in a session

Answered 2026-11-21 for #21, on the operator's Mac: git 2.56.1 in throwaway repositories outside this one, and Claude Code 2.1.323 in the interactive session that wrote the hook. No research report covers the question. What the documentation of Claude Code says about hooks and permission rules was read the same day (`code.claude.com/docs/en/hooks.md`, `permissions.md`, `settings.md`) and is named below where an observation differs from it.

**Answer.** On a commit, `--no-verify`, its abbreviations `--no-verif` and `--no-veri`, and `-n`, alone or among other short options, skip the pre-commit hook. `git push --no-verify` skips the pre-push hook. A `core.hooksPath` given on the command line or through the `GIT_CONFIG_*` variables skips every hook. A `PreToolUse` hook of Claude Code that reads the command refused each skip it was given in a live session, and let through a commit whose message names the flags. Limited by Claude Code's own `if` field to `Bash(git *)`, the hook was not run for git behind `time` or `env`, or for git named by its path; with a filter of its own it refused those too. A command inside `bash -c` went through either way.

### Method

**Git.** One script, run once. Its first repository has a `core.hooksPath` that names hooks which each print a line and exit 1. Each command was run with one file staged and nothing committed, and its output was read for the line: printed, the hook ran; absent with exit code 0, the hook was skipped. The pushes went to a bare repository beside it, as dry runs. Its second repository's hook prints its working directory and the `GIT_*` variables of its environment. It was committed to from the top of the work tree, from a subdirectory, from a linked worktree, with a path argument, and once with the hook's executable bit removed.

The script and its output are on the branch `prototype/hook-skip-probe`, at commit [`ec55b3d`](https://github.com/sapientpants/software-factory/tree/ec55b3dcb5f7b2423556d1c227d967c6032cb519/xtask/prototype/hook-skip). They are throwaway code. The expectations the output gave are the tables of the tests in `xtask/src/hook_skip.rs`.

**Claude Code.** `.claude/settings.json` of this repository was written during the session, and the session picked the hook up without a restart. The commands below were then given to the session's Bash tool by hand, each aimed at a throwaway repository with `git -C`, so that one the hook let through made an empty commit there. The settings file was written twice: first with `"if": "Bash(git *)"` on the hook, then with the filter in the hook's own command, as committed. No script of this half is kept.

### What git did

| Command | Hook |
|---|---|
| `git commit -m x` | Ran |
| `git commit --no-verify -m x`, `-n -m x`, `-nm x`, `-anm x`, `-qn -m x`, `-m x -n`, `-F file -n`, `-nF file` | Skipped |
| `git commit --no-verif -m x`, `--no-veri -m x` | Skipped |
| `git commit --no-ver -m x`, `--no-ve`, `--no-v` | Exit code 129: `ambiguous option … (could be --no-verbose or --no-verify)` |
| `git commit --no-verify --verify -m x` | Ran |
| `git commit -m x --verify --no-verify` | Skipped |
| `git commit -m x --veri` | Ran |
| `git commit -m -n`, `-mnaming`, `-Ffile`, `--message -n`, `--message=-n`, `--mess -n` | Ran: the `-n` or the `n` is a value |
| `git commit --mess -- -n` | Skipped: `--` is the message |
| `git commit --mes x -n` | Skipped |
| `git commit -m x -- -n` | Exit code 1: `pathspec '-n' did not match` |
| `git -C . commit -n -m x`, `/opt/homebrew/bin/git commit -n -m x` | Skipped |
| `git 2>/dev/null commit -n -m x`, through `sh -c` | Skipped |
| `git commit -F <(echo message) -n`, `git commit -m x $'-n'`, through `bash -c` | Skipped |
| `echo $((1<<2))`, then `git commit -n -m x` on the next line, through `bash -c` | Skipped |
| `N=-n; git commit $N -m x`, through `bash -c` | Skipped |
| `git -c core.hooksPath=/dev/null commit -m x`, the same as `CORE.HooksPath` | Skipped |
| `git --config-env=core.hooksPath=HOME commit -m x`, and with a space for the first `=` | Skipped |
| `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/dev/null git commit -m x` | Skipped |
| `GIT_CONFIG_PARAMETERS="'core.hooksPath'='/dev/null'" git commit -m x` | Skipped |
| `git push o main`, `git push -n o main` | Ran |
| `git push --no-verify -n o main`, `--no-veri -n o main`, `-n o main --no-verify` | Skipped |
| `git push --no-ver -n o main` | Exit code 129, ambiguous as on a commit |
| `git push --no-verify --verify -n o main` | Ran |
| `git push -o --no-verify -n o main` | Ran: `--no-verify` is the push option |
| `git push -o -- --no-verify -n o main`, `--push-opt -- --no-verify -n o main` | Skipped: `--` is the push option |

A hook without its executable bit was ignored: git printed `hint: The '.githooks/pre-commit' hook was ignored because it's not set as executable` and the commit went through with exit code 0.

### What a hook is handed

| Commit made from | Working directory of the hook | `GIT_INDEX_FILE` | `GIT_DIR` |
|---|---|---|---|
| The top of the work tree | The top | `.git/index` | Not set |
| A subdirectory | The top; `GIT_PREFIX` holds the subdirectory | `.git/index` | Not set |
| A linked worktree, with a relative `core.hooksPath` | The top of that worktree | The worktree's own index, as an absolute path | The worktree's directory under `.git/worktrees/` |
| The top, with a path argument | The top | `.git/next-index-<pid>.lock`, as an absolute path | Not set |

`GIT_INDEX_FILE` and `GIT_PREFIX` were set in every case, with `GIT_EDITOR` and `GIT_EXEC_PATH`. `git rev-parse --local-env-vars` lists `GIT_DIR`, `GIT_INDEX_FILE`, `GIT_PREFIX`, `GIT_WORK_TREE`, `GIT_CONFIG_PARAMETERS` and ten more.

### What the session's hook did

| Command given to the Bash tool | With `"if": "Bash(git *)"` | With the hook command's own filter |
|---|---|---|
| `git -C <repository> commit -n --allow-empty -m …` | Refused | Not given again |
| `cd <repository> && git add -A && git commit -qnm …` | Refused | Not given again |
| `FOO=1 git -C <repository> commit -q -n …` | Refused | Not given again |
| `time git -C <repository> commit -q -n …` | Went through | Refused |
| `env FOO=1 git -C <repository> commit -q -n …` | Went through | Refused, with git named by its path |
| `/opt/homebrew/bin/git -C <repository> commit -q -n …` | Went through | Refused, behind `env FOO=1` |
| `bash -c 'git -C <repository> commit -q -n …'` | Went through | Went through |
| `git -C <repository> commit -q --allow-empty -m "$(cat <<'EOF' … EOF)"`, the message naming `--no-verify` and `git commit -n` | Went through, as it should | Not given again |
| `git -C <repository> log` | Went through | Went through |
| `ls -n` | Not given | Went through |

A refusal reached the session as `PreToolUse:Bash hook error:` followed by the hook's command and the reason the task wrote to stderr, and the command did not run. That a command went through is read from the commit it made. The task in the session was the one of that hour: it did not yet read the forms of the rows `--mess -- -n` to `echo $((1<<2))` above, which a review found afterwards and the tests now hold. One command with two of those forms, `git 2>/dev/null -C <repository> commit -q --mess -- -n --allow-empty`, was given to the session after the task was changed, and was refused. The others were not given to it.

### Findings

**`-n` cannot be matched as text.** It skips the hook wherever it stands among the short options, and the same letters are a message in `-mnaming`. Telling the two apart takes the option grammar of the subcommand: which options take a value, attached or as the next word, abbreviated or not. `--` after `--mess` is a message, and the `-n` behind it is a flag again. A pattern over the command's text has none of this, which is why DEV-10 parses the command and uses no deny rule. The documentation of Claude Code says the same of its Bash rules in general: rules that constrain a command's arguments are fragile, and it points to `PreToolUse` hooks.

**The `if` field missed wrapped commands.** The documentation says `time` is stripped before a rule is matched and that `env` is not. In the session neither `time git …` nor `env … git …` ran the hook, and git named by its path did not either. One observation each. So the hook command filters for itself, by passing on every event that holds the letters `git`, and the task takes each word `git` in a command as the start of a git command.

**The shell decides what git is given.** The same skip can be written with a redirection between `git` and `commit`, with the flag in `$'…'`, or behind a process substitution, and the task reads those. A flag that comes out of a variable skips the hook too, and a task that expands nothing cannot see it. A string handed to an interpreter is the same case: `bash -c '…'` went through both filters in the session.

**A hook's environment names the repository of the commit.** A program the hook starts inherits `GIT_INDEX_FILE` in every case and `GIT_DIR` in a linked worktree. A test that runs git in a directory of its own would then read or write the index of the commit being made. DEV-9 has the hook unset the list of `git rev-parse --local-env-vars` before it runs the check.

**A lost executable bit turns the hook off without a failure.** The commit succeeds, and the hint is all that tells. `xtask/tests/hooks.rs` commits through the hook as it is checked out, so the check fails if the bit is gone.

### What changed in the spec

1. The P-27 row of 23.2 is new and carries the answer.
2. DEV-9 and DEV-10 are new, with decision D-23 in 23.1. DEV-1 cites DEV-9 and says when the check command was first written and with what. The M0 row of section 22 names the hook.

### Still open

- **The `SessionStart` hook in a live session.** The settings file was written after this session had started, so the hook that sets `core.hooksPath` did not run in it. Its command is run through `sh` by the tests. That a `SessionStart` hook of `.claude/settings.json` runs was observed under P-21, on Claude Code 2.1.311.
- **A subagent and a session in a worktree.** The documentation says hooks of settings files run inside subagents and that `CLAUDE_PROJECT_DIR` stays at the directory the session started in. Neither was observed.
- **Permission modes.** The session ran in its default mode. Whether a refusal by a hook also holds when permissions are bypassed is not stated in the documentation that was read, and was not tried.
- **Why the `if` field missed `time`.** Not examined. The shell of the session's Bash tool is zsh, where `time` is a reserved word.
- **What else sets a hooks path or skips a hook.** `git -c include.path=<file>` with a file that sets `core.hooksPath`, an alias, a shell function and `git-commit` run from git's own directory were not run. DEV-10 lists them, or their kind, as not seen.
- **Other subcommands.** `git merge`, `git am` and `git rebase` take `--no-verify` too, for hooks this repository does not have. They were not run and are not refused.
- **Other agents.** Only Claude Code reads `.claude/settings.json`. A session of another coding agent has `AGENTS.md` and nothing that refuses.

## P-26: turns, budget and subagents on a headless stream

Answered 2026-11-21 for #47, in its first two parts, by live sessions of Claude Code 2.1.323 on macOS 27.0.1, signed in with a `claude setup-token` token of the operator's Max plan and outside the factory's sandbox. The third part, which fields show usage credits switched on or in use, is not provoked and stays open (BUD-8). The harness and its output are on the branch `prototype/turns-subagents-probe`, at commit [`8341ac7`](https://github.com/sapientpants/software-factory/tree/8341ac758be662ea30511303fcb1bac7cd241224/crates/factory-agent/prototype/turns-subagents). It is throwaway code and not the contract test of SPEC 19.4. The documentary research is report 12, cited under P-22. The pages of the CLI's documentation that speak of background subagents (`code.claude.com/docs/en/sub-agents.md`, `headless.md`, `env-vars.md`, `cli-reference.md`) were read the same day and are named where an observation goes beyond them.

**Answer.** With more than one message on a stream-JSON input, the CLI's `--max-turns` count starts over with each message and its budget total runs on over the session, as the documentation says. Neither cap ends the process. A subagent's model calls are `assistant` lines that carry the `parent_tool_use_id` of the Agent tool call that started it. Their input and cache counts are real and their output count is a placeholder; `--include-partial-messages` adds no event for them. The `total_cost_usd` and `modelUsage` of `result` include them. `--max-budget-usd` counts them. `--max-turns` does not: a subagent is not held to it, and runs on when the main loop reaches it. Two things the spec did not expect. A subagent starts in the background unless the model asks otherwise: the main loop then returns a `result` before the subagent has finished, a second `result` follows with no message from the host, and a budget cap reached while only background subagents run can leave no `result` at all and an exit code of 0. And the calls of a foreground subagent that hold only text or thinking are left out of the stream unless `--forward-subagent-text` is given. BUD-6 and BUD-10 are rewritten on this. The environment of an agent session gains `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`, under which every subagent ran in the foreground, and AG-1 gains `--forward-subagent-text`.

### Method

`turns_probe.py` runs one session per case. Each gets a fresh working directory, a git repository with a `README.md` and two chains of fourteen files in which each file names the next, so that following a chain takes one model call per file; its own `HOME` and an empty `CLAUDE_CONFIG_DIR`; and an environment of `PATH`, `HOME`, `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_OAUTH_TOKEN`, `TMPDIR`, `LANG` and `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, and nothing else. No proxy was used: the hosts are P-22's question.

The command line is the whole of AG-1 as it stood, in `subscription` mode:

```
claude -p --setting-sources user --output-format stream-json --verbose --input-format stream-json
  --session-id <uuid> --model haiku --permission-mode dontAsk --permission-prompts none
  --tools <tools> --allowedTools <tools> --settings <host file> --mcp-config <host file> --strict-mcp-config
  --json-schema <schema> --max-turns <n> --max-budget-usd <dollars>
  --append-system-prompt-file <host file> --include-partial-messages
```

The tools are `Read,Glob,Grep`, with `Agent` added in the subagent cases. One case leaves `--include-partial-messages` out and four add `--forward-subagent-text`. The harness adds `--debug-file`. The subagent is the built-in `general-purpose` one, started by the model because the message asks for it.

The harness sends a message, and 3 s after each `result` notes whether the process is alive and sends the next message or closes standard input. Where a session has the Agent tool it first waits until the stream has listed no background task for 5 s.

There are 22 cases. One pass ran all of them. Two more passes ran again the five in which a budget cap is reached while a subagent runs, because what the stream shows there differs from run to run; the second also ran again the two cases that have the variable and the flag which the spec names after this probe. The 17 sessions run while the cases were being added are kept beside them and are counted below with the rest. That is 51 sessions, 47 of them with a subagent. A pass of all cases reported $0.12, the sum of the last `total_cost_usd` of each session; the 51 together reported $0.27.

Five more sessions were run after a review of this record, in three cases of their own: the main loop reaching its turn cap beside a background subagent, three times, and a background command of the Bash tool, without and with the variable. They are named where they are used and are not in the counts below, which are those of the 51.

`sums.py` adds up the token counts of each session's lines against its `result`.

The budget of each cap case was set from the costs earlier sessions reported, so that the cap falls among the subagent's calls. The dollar figures below are those of the `haiku` alias and say nothing about a real session's size.

### Several messages: turns

`--max-turns 5`, five messages in one session. "Read" asks for one file and takes two or three model calls, the last of them the `StructuredOutput` call that `--json-schema` brings. "Chain" asks for fourteen files in fourteen calls.

| Message | Model calls | `result` | `num_turns` | `total_cost_usd` |
|---|---|---|---|---|
| 1, read | 2 | `success` | 3 | 0.000383 |
| 2, read | 3 | `success` | 4 | 0.000825 |
| 3, read | 3 | `success` | 4 | 0.001234 |
| 4, chain | 5 | `error_max_turns`, `errors: ["Reached maximum number of turns (5)"]` | 6 | 0.002138 |
| 5, read | 3 | `success` | 4 | 0.002632 |

- The count starts over with each message. The session made 16 model calls under a cap of 5, and only the message that needed more than five by itself was stopped.
- At the cap the five calls ran, each with its tool call, and the `result` came in place of a sixth.
- The process outlives the cap. It was alive 3 s after the `error_max_turns` result, took message 5 and completed it with a count of its own.
- `num_turns` is each message's own figure, and it is not the number of model calls: one more than the calls in every row here.
- `total_cost_usd` runs on through all five results.
- The exit code follows the last result. This session exited 0 when standard input was closed. A session of one message that ended in `error_max_turns` (`--max-turns 3`, three calls) exited 1.

### Several messages: budget

`--max-budget-usd 0.0019` and `--max-turns 30`, four messages.

| Message | Model calls | `result` | `total_cost_usd` |
|---|---|---|---|
| 1, read | 2 | `success` | 0.000420 |
| 2, chain | 8 | `error_max_budget_usd`, `terminal_reason: "budget_exhausted"`, `errors: ["Reached maximum budget ($0.0019)"]` | 0.002221 |
| 3, chain | 0 | The same result, `num_turns: 1`, 0.02 s after the message | 0.002221 |
| 4, read | 0 | The same | 0.002221 |

- The budget total runs on over the session: message 1 stayed below the cap and message 2 crossed it at its eighth call.
- The cap is checked after a response, as P-22 found. Here it overshot by 17%, which is that response.
- The process outlives this cap too. Every later message is answered at once by the same result, with no model call and no change in the total.
- The exit code was 1 when standard input was closed.

### A subagent on the stream

A session whose main loop calls the Agent tool once, for a subagent that follows a chain in fifteen model calls: fourteen that each read a file and one that reports. The tool is `Task` in the `tools` list of `system/init` and `Agent` in the model's call.

| Line | What it holds |
|---|---|
| `system/task_started` | `task_id`, the `tool_use_id` of the Agent call, `subagent_type`, `prompt`, `spawn_depth`, and `is_backgrounded` |
| `assistant`, with `parent_tool_use_id` set to the Agent call's id | One content block of one model call of the subagent. Also `agent_id`, `subagent_type`, `task_description` and `request_id`. The lines of one call share a `message.id`, as in the main loop |
| `user`, with the same marks | A tool result of the subagent. For a foreground subagent, the prompt it was given too |
| `system/task_progress`, after each tool call of the subagent | `usage` with `total_tokens`, `tool_uses` and `duration_ms`; `last_tool_name`; a `description` |
| `system/task_updated`, `system/task_notification` | The end: a `status`, and in the notification a `summary`, the same `usage` and an `output_file` |
| `system/background_tasks_changed` | The list of running background tasks, at each change. Not emitted for a foreground subagent |

The main loop's own lines have `parent_tool_use_id: null`.

- **No partial messages.** In none of the 47 sessions with a subagent did a `stream_event` carry a `parent_tool_use_id`. So there is no `message_start` and no `message_delta` for a subagent's call, as report 12 read in the documentation. Leaving `--include-partial-messages` out changed nothing about the subagent's lines.
- **Text and thinking.** A background subagent's lines include its `thinking` and `text` blocks. A foreground subagent's do not: its `tool_use` blocks and tool results are forwarded, and a call that holds only text, as the reporting call does, leaves no line. Fourteen of the fifteen calls were shown. With `--forward-subagent-text` all fifteen were. The documentation says as much of the flag.
- **The Agent call's result.** For a background subagent it comes at once, `tool_use_result.status: "async_launched"`. For a foreground one it comes when the subagent has ended, with `status: "completed"`, `totalToolUseCount`, `totalTokens`, and as `usage` the counts of the subagent's last call alone, real output count included.

### Token counts

Per session, the counts on the `assistant` lines against `modelUsage` of the last `result`. The main loop's output is that of its `message_delta` events (BUD-4).

| Session | Calls shown: main loop, subagent | Input, cache read and cache write | Output |
|---|---|---|---|
| Background subagent | 5, 15 | 14 + 30 = 44; 44,090 + 115,999 = 160,089; 3,218 + 4,594 = 7,812. Each sum is the figure of `modelUsage` | Main loop 809. Subagent lines 118. `modelUsage` 3,130 |
| The same, subagent on `sonnet` | 5, 15 | Each sum is the total over both entries of `modelUsage` | `modelUsage` has two entries: `claude-haiku-5-5` with 677, the main loop's `message_delta` sum exactly, and `claude-sonnet-5-5` with 1,911 and $0.0522 of the session's $0.0536. Subagent lines 338 |
| Foreground subagent, `--forward-subagent-text` | 3, 15 | 8 + 30 = 38; 24,837 + 114,558 = 139,395; 1,981 + 4,317 = 6,298. Each sum is the figure of `modelUsage` | Main loop 252. Subagent lines 220. `modelUsage` 2,293 |
| Foreground subagent, without the flag | 3, 14 | Short of `modelUsage` by 2, 9,175 and 205: the call that left no line | Main loop 252. Subagent lines 198. `modelUsage` 2,254 |

- **Input, cache-read and cache-write counts on a subagent's lines are real.** In 29 of the 47 sessions they add up with the main loop's to `modelUsage` exactly. In 16 they fall short of it by the calls that left no line. In the other two the lines exceed it, because the session's last `result` came before the subagent's end (see the caps).
- **The output count is a placeholder,** as it is on the main loop's `assistant` lines (P-22), and for a subagent nothing replaces it. Fifteen calls reported 118 output tokens between them, where the remainder says they produced about 2,300.
- **`modelUsage` and `total_cost_usd` include the subagent.** The run on another model shows it without arithmetic. `usage` of the same `result` does not: it is the main loop's own, per message.
- **`task_progress` is no count of spend.** Its `total_tokens` is near the size of the subagent's latest request and grows by the placeholder.
- **A subagent can run on another model than the session's.** The Agent tool takes a `model`, and the message that asked for `sonnet` got it (`resolvedModel: "claude-sonnet-5-5"`) in a session started with `--model haiku`. Its calls were priced as that model's.
- **A subagent's cache writes are five-minute ones** (`ephemeral_5m_input_tokens`), the main loop's one-hour ones.

### Background and foreground

Whether a subagent runs in the background is the model's choice. The Agent tool takes `run_in_background`, and `subagent_stats` in `result` counts what was asked for: `requested: {background, foreground, unset}` and `started_in_background`. Left unset, the subagent started in the background in each of the 20 sessions that left it so without the variable below. The documentation gives that as the default.

| | Background | Foreground |
|---|---|---|
| `task_started` | `is_backgrounded: true` | `is_backgrounded: false` |
| The Agent call | Returns at once | Returns when the subagent has ended |
| The main loop meanwhile | Carries on. In every such session it answered that the subagent's word was not available yet, through `StructuredOutput`, and the CLI emitted a `result` with `subtype: "success"`: 4.5 s into a session whose subagent ended at second 21 | Waits |
| The subagent's end | A `task_notification`, a new `system/init`, further calls of the main loop and a second `result`, `result_index: 1`, with the answer. No message from the host set it going again | The `task_notification`, the Agent call's result, and the main loop goes on with the same message |
| Results per message | Two | One |

- The second `result` has its own `num_turns`: when a notification sets the main loop going again, the `--max-turns` count starts over, as it does with a message.
- The first `result` already includes what the subagent spent up to that moment.
- Closing standard input after the first `result` did not end the session. The subagent ran on, the second `result` came, and the process then exited 0.
- A message that asks for `run_in_background false` got a foreground subagent, in all ten sessions that asked. Without being asked, the model set it for itself in six more.
- With `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1` in the environment every subagent started in the foreground: eleven sessions, in one of which the message asked for `run_in_background true`, the model passed it and the CLI ignored it. The documentation says the variable removes `run_in_background` from the Bash and subagent tools and stops the CLI from moving work to the background by itself.
- A command of the Bash tool behaves as a subagent does, in the one session each that tried it. Asked to run `sleep 20; echo finished` with `run_in_background true`, the main loop got the tool's result at once and the CLI emitted a `result` 3 s in; the command's end at second 22 came as a `task_notification`, and a second `result` followed. With the variable set the same message got a foreground command: the tool call returned after the 20 s, the session had one `result`, and the model answered that the tool had no such parameter.

### The caps and a subagent

**`--max-turns` does not count a subagent's calls, and a subagent is not held to it.** With `--max-turns 6` a subagent made its fifteen calls, in the background and in the foreground, twice each, and each session completed. `num_turns` was 4 for a message on which the main loop made three calls and the subagent fifteen.

**When the main loop reaches its turn cap, a subagent runs on.** Three sessions with `--max-turns 4` had the main loop follow one chain while a background subagent followed the other. The `error_max_turns` result came after the main loop's fourth call, 6 s in. In two of them the subagent then made the rest of its fifteen calls and ended 14 s and 15 s later with `status: "completed"`. Its notification set the main loop going again with a fresh count, which reached the cap a second time, and the session's total went from $0.0018 to $0.0052 and from $0.0019 to $0.0052 between the two results. In the third the subagent had ended by itself as the cap was reached, its model having stopped after two files, and the rest was the same. Each exited 1. A foreground subagent cannot meet this cap: the main loop makes no call while it waits for one.

**`--max-budget-usd` counts them.** In each of the 22 sessions that reached the cap during or after a subagent's calls, the total that crossed it was made up mostly of the subagent's spend. What the stream then shows depends on where the subagent runs.

| Subagent | Sessions | Stream at the cap | Exit code |
|---|---|---|---|
| Foreground | 14 | `result` with `subtype: "error_max_budget_usd"`. The Agent call gets no result line and the main loop makes no further call. The subagent's task ends with `status: "completed"` whether its work was done or not, and in eleven sessions it had not read its whole chain. It ends together with that `result` in five sessions, and about 2 s after it in nine | 1 |
| Background, main loop already returned | 5 | The task ends with `status: "completed"` after 5 to 9 of its 14 tool calls. The notification sets the main loop going again, which is answered at once by the `error_max_budget_usd` result | 1 |
| Background, main loop already returned | 3 | `task_updated` with `status: "killed"`, `task_notification` with `status: "stopped"`, a `user` line "[Request interrupted by user]" for the subagent, and on stderr `Budget limit reached ($0.00 of $0.0025); stopping background agents.` No `result` | 0, in the two that were then given no message |

- **A cap can pass without a `result`.** In the last row the only `result` of the session is the early one: `success`, a total below the cap, and an answer that says the work is not done. The session that was given another message after the kill got the `error_max_budget_usd` result for it, with a total that includes the subagent's spend and `subagent_stats.killed.system: 1`.
- **Which of the two background rows happens differs from run to run.** The same case gave one in two passes and the other in the third.
- **A subagent spends after the `result`.** A foreground subagent stopped at the cap makes one more call. Where that call came after the `result`, as the nine tasks that ended late suggest it did, it left no line, `--forward-subagent-text` or not, and its spend is in no `result` that the message got. Three such sessions were sent a message afterwards. In two the total had grown: from $0.00271 to $0.00314 under a cap of $0.0025, and from $0.00205 to $0.00236 under a cap of $0.0020, which is 26% and 18% above the cap where the first figures were 8% and 3% above it. In the third the call had come before the `result` and the total stood.
- **A message after the cap reads the total.** It is answered at once by the `error_max_budget_usd` result, with no model call, and that result's `total_cost_usd` and `modelUsage` are those of the moment.
- **The overshoot,** as far as a `result` reports it: 1% to 15% above the cap over the 20 sessions whose stream holds such a `result`. That is a floor. Of the nine foreground sessions whose task ended after the `result`, only the two named above were read again, and they stood at 18% and 26%.
- **Two subagents at once** behaved as one does. In the foreground: one `result` at the cap, both tasks ended. In the background: both killed, no `result`, exit code 0.
- `subagent_stats.refused.budget` stayed 0: no session tried to start a subagent after the cap.

### Findings

**The CLI's `--max-turns` is a cap per message on the main loop.** It bounds neither a session of several messages nor anything a subagent does, and reaching it leaves a background subagent running. A session's turn limit is therefore the supervisor's count and nothing else, and for a subagent's calls that count has to come from the `assistant` lines, by message id, since no other line marks a call.

**A cap result is not the end of the process.** With stream-JSON input the CLI stays alive after `error_max_turns` and after `error_max_budget_usd`, and waits for input. P-22's caps ended the process with exit code 1 because those sessions had their prompt on the command line.

**With background subagents a `result` is not the end of a message's work.** The first `result` for such a message is well-formed, says `success` and holds a `structured_output`; a driver that takes it as the stage's result (AG-6) takes a placeholder for the answer. The spend that follows is in a later `result` or, after a kill, in none. So the session's dollars cannot be read from "its last `result`" (BUD-4) unless subagents run in the foreground. `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1` gave that in every session it was set in.

**The count of a subagent's calls needs `--forward-subagent-text`.** Without it a foreground subagent's text-only calls are missing from the stream, at least one per subagent, and their input-side counts with them.

**The variable and the flag together gave the stream the spec now relies on.** Two sessions had both: one `result` each, all fifteen calls of the subagent on the stream, and sums that equal `modelUsage`. Two more reached the budget cap among the subagent's calls and each got the `error_max_budget_usd` result and exit code 1.

**What a subagent spent is a remainder.** Its output tokens are in no line, so neither a per-call record nor a running figure between results can include them. The session's totals in `result` do, and the CLI's cap acts on those.

**The transcript of a subagent is written outside `TMPDIR`.** The `output_file` of a task was under `/private/tmp/claude-<uid>/`, with `TMPDIR` set to a directory of the session's own. `system/init` likewise names a socket under `/tmp/cc-socks/`. Both are on macOS; what the CLI does inside the sandbox, whose temporary directory SEC-6 gives it, was not observed.

### Against report 12 and the documentation

- "The max-turns count starts over for that turn" and "the budget total keeps accumulating across messages": confirmed, the later messages' `error_max_budget_usd` results included.
- "Stream events are emitted for the main session only": confirmed.
- A subagent's tokens "are in `modelUsage` and `total_cost_usd` but not in the result's `usage`": confirmed.
- "Spend from subagents counts toward the cap": confirmed. "Claude Code stops background subagents that are still running", in the CLI reference: seen in three of eight sessions; in the other five the subagent ended by itself first.
- The overshoot of "anything that subagents still running at that moment spend before they stop": seen, as one more call after the `result`.
- Whether a subagent's calls count toward `--max-turns` is not documented. They do not.
- The documentation names the background default, the two results and the variable. That a cap can end a session with exit code 0 and no error `result` is not in the pages read.

### What changed in the spec

1. BUD-6 says how the supervisor counts a turn on the stream and what the CLI's two caps count instead: `--max-turns` is no second line for a session's turn limit.
2. BUD-10 is rewritten from observation. The count of every subagent call stays, and so does the remainder, now one per model. New are the foreground rule and what a cap leaves unrecorded. AG-20 points at both.
3. AG-11 sets `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1` for agent sessions. The variable takes the background option from the Bash tool too.
4. AG-1 gains `--forward-subagent-text`.
5. AG-14 says why the supervisor has to end the session on a cap result, as the handling of a Budget failure already asks (8.6): the CLI does not end by itself.
6. The contract test of 19.4 asserts the stream shapes that BUD-6 and BUD-10 rely on.
7. The P-26 row of 23.2 carries the answer, and D-22 in 23.1 notes what followed from it.
8. The glossary's "Turn" names both callers, and "Main loop" and "Subagent" are new entries.

Items 3 and 4 are this session's, drawn from the observations. The operator was not asked about either before the pull request, and D-22 says so.

### Still open

- **Usage credits.** The third part of P-26. Every `rate_limit_event` here showed `overageStatus: "rejected"`.
- **Linux, and the factory's sandbox.** Every session ran on macOS without one. Where the CLI writes a subagent's transcript there is part of this.
- **An interrupt while a subagent runs.** The stop sequence of AG-12 was not tried. No session was sent a protocol interrupt or a signal.
- **A subagent that starts a subagent.** `spawn_depth` and `subagent_stats.max_depth` were 1 throughout, and `refused.depth_limit` stayed 0.
- **Other subagents.** Only the built-in `general-purpose` one ran, on the `haiku` alias and once on `sonnet`. That the variable keeps every kind of subagent in the foreground rests on eleven sessions with that one.
- **A process the shell leaves behind.** The variable takes the Bash tool's own background option. A command that puts something in the background by itself, with `&` or `nohup`, was not tried, with or without it.
- **The turn cap beside a foreground subagent's end.** With the variable set, the main loop makes no call while a subagent runs, so it cannot reach its turn cap then. That was reasoned from the stream and not provoked.
- **The size of the overshoot on a real session.** The figures are those of calls that cost a fraction of a cent. One call of a model with a full context costs more, and the overshoot is counted in calls.
- **Which of the two outcomes a background subagent meets at the cap,** and why. Not examined, since the factory does not run them.
- **A model call whose stream is cut.** Report 12 says `message_delta` "can be missing" after a dropped connection. None was.
- **Other CLI versions.** One version, as for P-21 and P-22, and not the one those ran on.

## P-29: what folds a name, and how a glob crate reads a pattern

Answered 2026-11-21 for #51, on the operator's Mac: macOS 27.0.1 with APFS, git 2.56.1 and Rust 1.100.0, in throwaway directories outside this repository. No research report covers the question. Two pages of the Unicode Consortium were read the same day through a fetching agent: its stability policy (`unicode.org/policies/stability_policy.html`) and chapter 3 of the Unicode Standard 18.0.0. The agent read the first in full and quoted from it. Of the second it returned a summary of section 3.13 and not its words.

**Answer.** APFS takes two names for one exactly where they are a canonical caseless match by the Unicode Standard, in each of 21 pairs tried. git folds only the letters A to Z, and it refuses the spellings of `.git` that HFS+ and NTFS take for that name, and of no other name tried. `globset` 0.4.21 matches `?` against one byte, lets a negated class match a `/`, and folds ASCII letters only. A sketch of the matcher of VAL-5c and VAL-5d on ICU4X 2.4.0 gave the answer the specification states for each of 55 pairs of pattern and path and for each of 32 patterns read for validity.

### Method

Four programs, each run once for the record. They and their output are on the branch `prototype/path-pattern-probe`, at commit [`65663d8`](https://github.com/sapientpants/software-factory/tree/65663d879ab32e0f88ecd5643252699a2d6da135/xtask/prototype/path-pattern). They are throwaway code.

- **`apfs.py`.** For each pair it creates a file under the first name in an empty directory, asks whether the second name exists, and lists the directory. The directory was on the Mac's own volume, whose file system `diskutil` names APFS.
- **`git.sh`.** In a new repository it adds index entries with `git update-index --add --cacheinfo`, which touches no file, under each combination of `core.protectHFS` and `core.protectNTFS` and once with neither set. It then lists four entries through a `:(icase)` pathspec, with `core.precomposeunicode` off so that git does not compose the arguments first.
- **`glob/src/main.rs`.** It compiles patterns with `globset` 0.4.21, with `literal_separator` on and off and with `case_insensitive`, and prints what each matches. It also prints the case folding of a set of names by `caseless` 0.2.2 and by `icu_casemap` 2.4.0.
- **`glob/src/bin/sketch.rs`.** A matcher of about 80 lines for the grammar of VAL-5c, with the fold of VAL-5d from `icu_normalizer` and `icu_casemap` 2.4.0. It runs a table of patterns and paths and counts the answers that differ from the expected one.

The dependency facts come from `cargo tree` and `cargo info` on an empty package that depends on `reqwest` and `octocrab` 0.54, and from the registry's API for release dates. Their output is not kept; the table under "The crates" is the record.

### What APFS took for one name

| Pair | First name | Second name | One name |
|---|---|---|---|
| ASCII case | `AGENTS.md` | `agents.MD` | Yes |
| Latin-1 case | `É.md` | `é.md` | Yes |
| NFC and NFD | `é.md` (U+00E9) | `e`, U+0301, `.md` | Yes |
| Kelvin sign | `workflows` | `wor`, U+212A, `flows` | Yes |
| Long s | `AGENTS.md` | `AGENTſ.md` (U+017F) | Yes |
| Sharp s, full folding | `straße` | `STRASSE` | Yes |
| Capital sharp s | `straße` | `STRAẞE` (U+1E9E) | Yes |
| Final sigma | `σ` | `ς` | Yes |
| Capital sigma and final sigma | `Σ` | `ς` | Yes |
| Titlecase digraph | `ǆ` (U+01C6) | `ǅ` (U+01C5) | Yes |
| Ligature, full folding | `fi` | `ﬁ` (U+FB01) | Yes |
| Iota subscript, full folding | U+1F80 | U+1F00, U+03B9 | Yes |
| Ypogegrammeni | U+0345, `x` | U+03B9, `x` | Yes |
| Cherokee | U+13A0 | U+AB70 | Yes |
| Dotted capital I | `i` | `İ` (U+0130) | No |
| Dotless i | `I` | `ı` (U+0131) | No |
| Fullwidth letter | `a` | `ａ` (U+FF41) | No |
| Zero-width non-joiner | `.git2` | `.g`, U+200C, `it2` | No |
| Byte order mark | `.git3` | `.git3`, U+FEFF | No |
| Trailing dot | `name` | `name.` | No |
| Trailing space | `name2` | `name2` and a space | No |

The directory listing showed each file under the name it was created with: APFS keeps the spelling and compares by the folded form.

### What git did

`git update-index --add --cacheinfo` with each path, "refused" being `error: Invalid path`:

| Path | Neither set | HFS and NTFS on | HFS on only | NTFS on only | Both off |
|---|---|---|---|---|---|
| `.GIT/x`, `a/.Git/x` | Refused | Refused | Refused | Refused | Refused |
| `.g`, U+200C, `it/x` | Refused | Refused | Refused | Accepted | Accepted |
| `.git`, U+FEFF, `/x` | Not run | Refused | Refused | Accepted | Accepted |
| `git~1/x` | Refused | Refused | Accepted | Refused | Accepted |
| `.git /x` (a trailing space) | Refused | Refused | Accepted | Refused | Accepted |
| `.git./x` | Not run | Refused | Accepted | Refused | Accepted |
| `wor`, U+212A, `flows/x` | Not run | Accepted | Accepted | Accepted | Accepted |
| `AGENTS.md`, U+200C | Not run | Accepted | Accepted | Accepted | Accepted |
| `AGENTS.md.`, `AGENTS.md` and a space, `AGENTS~1.MD` | Not run | Accepted | Accepted | Accepted | Accepted |

`a/.Git/x` was not among the paths run with neither setting. The clone had neither setting in its configuration, so the first column is what this build of git does on macOS by default.

A `:(icase)` pathspec, against an index that held `AGENTS.md`, `É.md`, `straße` and `e`, U+0301, `.txt`:

| Pathspec | Listed |
|---|---|
| `agents.MD` | `AGENTS.md` |
| `é.md` | Nothing |
| `STRASSE` | Nothing |
| `é.txt` (U+00E9) | Nothing |
| `E`, U+0301, `.txt` | `e`, U+0301, `.txt` |

### How `globset` 0.4.21 read a pattern

With `literal_separator(true)`, unless stated:

| Pattern | Path | Match |
|---|---|---|
| `**/*.snap` | `a.snap` | Yes |
| `crates/**` | `crates` | No |
| `crates/**` | `crates/` | Yes |
| `a/**/b` | `a/b` | Yes |
| `*`, `a?b` | `a/b` | No; yes with `literal_separator(false)`, the default |
| `a[!x]b`, `a[/]b` | `a/b` | Yes |
| `a**b` | `axxb` | Yes: `**` inside a component is read as `*` |
| `{a,b{c,d}}.rs` | `bd.rs` | Yes |
| `?` | `é` (U+00E9) | No: two bytes |
| `migrations/` | `migrations/001.sql` | No |
| the empty pattern | the empty path | Yes |
| `[a`, `{a`, `a}`, `[z-a]`, a trailing `\` | | An error |

With `case_insensitive(true)`, `AGENTS.md` matched `agents.MD`. It did not match `AGENTſ.md`, and `é` did not match `É`, `straße` did not match `STRASSE`, and `workflows` did not match the spelling with the Kelvin sign.

### The crates

| Crate | Version, released | Unicode tables | Crates in its tree, itself included |
|---|---|---|---|
| `globset` | 0.4.21 | None of its own | 8 |
| `unicode-normalization` | 0.1.26, 2026-10-16 | 18.0.0 | 2 |
| `caseless` | 0.2.2, 2024-12-30; the release before it 2018-05-21 | `CaseFolding-16.0.0.txt` | 3 |
| `icu_normalizer` | 2.4.0 | 18.0.0 | 37 |
| `icu_casemap` | 2.4.0, 2026-10-22 | 18.0.0 | 40 |

`icu_normalizer` 2.4.0 is in the tree of `reqwest` 0.13.5 and of `octocrab` 0.54.9, through `url` 2.5.9, `idna` 1.1.0 and `idna_adapter` 1.2.2. `icu_casemap` is not. `caseless` and `icu_casemap` gave the same case folding for each of the 18 names tried.

### Findings

**APFS compares names by canonical caseless matching.** Every pair that folds to the same string under toNFD, full case folding and toNFD again was one name, and no other pair was. That includes the pairs that only full case folding joins, `straße` with `STRASSE` and `ﬁ` with `fi`, and it excludes compatibility forms. So a path that differs from `AGENTS.md` by the long s is `AGENTS.md` on a checkout to the operator's Mac, and VAL-5d folds what this file system folds.

**git folds less, and knows two file systems for one name.** Its case-insensitive pathspec folds A to Z and compares bytes. It refuses spellings of `.git` that HFS+ or NTFS would take for `.git`, each under its own setting, and accepted the same kind of spelling of `AGENTS.md`. The rule the scan of 9.4 follows for `.git` is therefore a different relation from the fold of VAL-5d, and neither contains the other.

**`globset` does not fit the rule as it stands.** Its `?` is a byte, its negated class crosses a `/` even with `literal_separator`, and its case folding stops at ASCII. Used for VAL-5c it would need both strings folded first, every pattern outside the grammar refused first, and `?` rewritten. The sketch of the whole matcher is shorter than that wrapper.

**The fold can be written with ICU4X as VAL-5d states it.** `DecomposingNormalizerBorrowed::new_nfd`, `CaseMapper::fold_string` and `ComposingNormalizerBorrowed::new_nfc`, with the compiled data, gave the expected answer in every case of the sketch, among them a ypogegrammeni written before an accent against the composed letter U+1FB4.

**What the stability policy promises.** As the fetching agent reported the page: the normalisation of a string of characters assigned in two versions is the same in both, from Unicode 4.1 on. The promise for case folding, from 5.2 on, is stated for strings normalised with NFKC. The page does not say that the full case folding of an assigned character never changes.

### What changed in the spec

1. The P-29 row of 23.2 is new and carries the answer. The P-28 row gains the forms of VAL-5c that `CODEOWNERS` has to be observed on.
2. VAL-5c and VAL-5d are new, with decision D-29 in 23.1. VAL-5 and VAL-5b cite them, and VAL-3a cites VAL-5d for the gap in letter case.
3. 19.2 names the two ICU4X crates and lists `globset` as not used; 19.4 has a row for the matcher's tests.
4. 16.3, CLI-5 and step 3 of 20.1 say what an unreadable pattern and the two warnings do. The scan of 9.4 says that its rule for `.git` is not this fold.
5. `GLOSSARY.md` gains the term "path pattern", and 11.3, 13.6 and 16.1 use it where they said "glob". The M1a row of section 22 names the matcher, and the comment in the example policy of 16.2 names the wildcards.

### Still open

- **Other case-insensitive file systems.** ext4 with `casefold`, NTFS and HFS+ were not observed. What is said of HFS+ and NTFS above is what git's two settings refuse.
- **The definitions in the Unicode Standard.** D145 and the reason for the first toNFD were read in a summary of chapter 3 and not word for word. Read word for word on 2026-11-26 for #95, after the review of draft 4 found the citation of VAL-5d firmer than its source: chapter 3 of version 18.0.0 was fetched with `curl` from `unicode.org/versions/Unicode18.0.0/core-spec/chapter-3/` and a script printed the text around each place that names D145. Section 3.13.5, "Default Caseless Matching", has: "D145 A string X is a canonical caseless match for a string Y if and only if: NFD(toCasefold(NFD(X))) = NFD(toCasefold(NFD(Y)))". The reason for the first NFD follows it: "The invocations of canonical decomposition (NFD normalization) before case folding in D145 are to catch very infrequent edge cases. Normalization is not required before case folding, except for the character U+0345 ◌ͅ COMBINING GREEK YPOGEGRAMMENI and any characters that have it as part of their canonical decomposition, such as U+1FC3 ῃ GREEK SMALL LETTER ETA WITH YPOGEGRAMMENI." Both agree with what the summary gave. VAL-5d ends in a composition where D145 ends in a decomposition, which changes no answer: two strings have the same NFC exactly when they have the same NFD. The rest of the chapter was not read.
- **A non-UTF-8 path.** The sketch folds it with U+FFFD in place of each ill-formed sequence. `*.md` and `a?.md` then matched the bytes `a\xff.md`, and `a.md` did not. Whether capture should refuse such a path was not asked.
- **The pinned set.** The two ICU4X crates resolved beside `reqwest` and `octocrab` in a package of their own. That the whole set of 19.2 resolves is the M0 task that 19.2 names.
- **Cost of the matcher.** The sketch tries every split for `*` and `**` and was not measured. Pattern lists are short and paths are bounded by git, but the matcher of M1a needs a bound on its work for a pattern with many wildcards.

## P-30: cargo and git on a symbolic link

Answered 2026-11-21 for #63, on the operator's Mac: macOS 27.0.1 with APFS, cargo 1.100.0 and git 2.56.1, by two scripts in throwaway directories outside this repository. No research report covers the question. The scripts are not kept; the trees, the commands and the tables below are the record.

**Answer.** cargo reads its configuration through a symbolic link, at `.cargo` and at `.cargo/config.toml` alike. A diff lists a symbolic link as one entry with mode `120000` on the side that holds it, whatever happened to it, and lists a change to the file a link points at under that file's own path alone.

### Method

**cargo.** A package of one `Cargo.toml` and one `src/main.rs`, and beside them `tools/cfg/config.toml`, which defines an alias: `[alias]` with `probe = "version"`. `cargo probe` was run in the package root in four states. It prints the version where cargo read the alias, and `error: no such command: `probe`` where it did not. In the fourth state `cargo build --offline` was run as well.

**git.** A new repository with a base commit and a candidate commit, compared with `git diff-tree -r --raw --no-renames`, which reads the two trees and no work tree. The base holds `tools/cfg/config.toml`, `cfg/clippy.toml`, `deny.toml`, `docs/specs/x.md`, `old/a.toml`, a link `clippy.toml` to `cfg/clippy.toml` and a link `gone` to `tools`. The candidate makes the first six changes of the table below. A second repository holds a link `notes.md` to a file and a link `dl` to a directory in its base, and its candidate makes the last two changes. The first candidate was then exported into an empty directory with `git read-tree` into a temporary index and `git checkout-index -a`, as 9.4 does.

### What cargo read

| State of the package root | `cargo probe` |
|---|---|
| No `.cargo` | No such command |
| `.cargo` is a link to `tools/cfg` | Ran the alias |
| `.cargo` is a directory, and `.cargo/config.toml` a link to `../tools/cfg/config.toml` | Ran the alias |
| `.cargo` is a link to a path that does not exist | No such command, with cargo's hints for an unknown command and no word about the link. `cargo build` built the package without a warning |

### What the diff listed

| Change in the candidate | Entry: old mode, new mode, status, path |
|---|---|
| A new link `.cargo` to `tools/cfg` | `000000 120000 A .cargo` |
| The link `clippy.toml` pointed at `old/a.toml` | `120000 120000 M clippy.toml` |
| The file `deny.toml` replaced by a link | `100644 120000 T deny.toml` |
| The tracked directory `docs/specs` replaced by a link | `000000 120000 A docs/specs` and `100644 000000 D docs/specs/x.md` |
| The link `gone` removed | `120000 000000 D gone` |
| `cfg/clippy.toml` changed, the file that `clippy.toml` pointed at in the base | `100644 100644 M cfg/clippy.toml`, and nothing under `clippy.toml` for it |
| The link `notes.md` replaced by a file | `120000 100644 T notes.md` |
| The link `dl` replaced by a directory with one file | `120000 000000 D dl` and `000000 100644 A dl/a` |

The blob of a link is its target as written: `git cat-file -p` of the entry `.cargo` printed `tools/cfg`. In the export, whose tree holds no `.cargo/config.toml`, that path read through the link had the bytes of `tools/cfg/config.toml`.

### Findings

**A link at the name of a protected directory works for the tool and is invisible to a pattern.** cargo took the alias through `.cargo`, and the diff holds `.cargo` as one path with no component below it, which `.cargo/**` does not match (VAL-5c). The configuration behind the link is in the diff as `tools/cfg/config.toml`.

**The mode tells a link from everything else, on either side.** Each of the seven changes to a link that were tried left an entry with `120000` as its old or its new mode: a link added, pointed elsewhere or removed, and a link put where a file or a directory was, or a file or a directory where a link was. A rule that reads the two modes of an entry therefore sees every one of them, at any path, without reading a target.

**A link that is already there hides its target from a pattern.** The change to `cfg/clippy.toml` was listed under that path only. `clippy.toml`, which a tool reads and a pattern protects, has no entry in that diff.

**A link to nothing is silent.** cargo gave no warning for a `.cargo` that points at a missing path, neither when it looked for the alias nor when it built the package.

### What changed in the spec

1. The P-30 row of 23.2 is new and carries the answer.
2. VAL-5f, the link rule, is new, with decision D-31 in 23.1. The table of 11.3 has a row for it, VAL-3 and VAL-5 cite it, and the sentence of VAL-5e that left the link open now points at it.
3. Step 2 of 20.1 lists the symbolic links of the default-branch head as an advisory item, 19.4 names the examples of VAL-5f, and the M1a row of section 22 names the rule.

### Still open

- **Linux.** The host is a Linux server (D-3). Nothing here was run there. That a program which opens `.cargo/config.toml` is taken through a link by the kernel is not a property of macOS, but it was not observed on the server.
- **Other tools.** clippy with `clippy.toml`, rustup with `rust-toolchain.toml` and `cargo deny` with `deny.toml` were not run on a link. A link at one of those names is a file path, which its pattern matches.
- **Rename detection.** The diff was made with `--no-renames`. What the host's diff does with a link that is renamed was not looked at; either side of a rename carries the mode.

## P-5, in part: what GitHub takes for a workflow

Answered in part 2026-11-21 for #63, and further for #67 the same day, on the scratch repository `sapientpants/sf-scratch`, with the operator's token, which carries the `workflow` scope, and not an installation token. The factory's App does not exist yet, so every part of P-5 that asks what GitHub does to an App's push is still open. GitHub's documentation was not read again; VAL-5e quotes what it says about where workflows are stored.

**Answer.** GitHub took a file for a workflow only where its path is `.github/workflows/<name>` at the repository root, in that letter case, with no symbolic link at either directory name. It did not read a workflow through a symbolic link whose path is `.github/workflows` or `.github`: such a link started no run on a push to another branch, on a push to the default branch or for a pull request. It read none in `sub/.github/workflows`, in `.GitHub/workflows` or in `.github/Workflows`. A symbolic link that is itself a file of `.github/workflows` was registered as a workflow under its own path, and its run failed without a job.

### Method of the first run

One script built four commits without a parent in a throwaway repository and pushed each to a branch of its own. Each tree holds one workflow that runs on a push to `probe/p-5-*` and has one job with one `echo` step. The script is not kept; the branches are.

| Branch | Tree | Commit |
|---|---|---|
| [`probe/p-5-control`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-control) | `.github/workflows/p5-control.yml`, a regular file | `bd8ee7d` |
| [`probe/p-5-link-workflows`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-link-workflows) | `.github/workflows`, a link to `../ci`, and `ci/p5-link-workflows.yml` | `f63025f` |
| [`probe/p-5-link-github`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-link-github) | `.github`, a link to `gh`, and `gh/workflows/p5-link-github.yml` | `ee10d85` |
| [`probe/p-5-link-file`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-link-file) | `.github/workflows/p5-link-file.yml`, a link to `../../ci/p5-link-file.yml`, and that file | `a355ee8` |

The four pushes were made one after another, at 20:22 UTC. The runs of each branch were listed with `gh run list --branch` twice in the minute after the last push and once more five minutes after it, with the same answer each time, and the repository's workflows with `GET /repos/{o}/{r}/actions/workflows`.

### What GitHub did in the first run

| Branch | Push | Runs | Registered workflow |
|---|---|---|---|
| `control` | Accepted | One, `push`, success | `.github/workflows/p5-control.yml`, named `p5-control` |
| `link-workflows` | Accepted | None | None |
| `link-github` | Accepted | None | None |
| `link-file` | Accepted | One, `push`, failure, no job | `.github/workflows/p5-link-file.yml`, named by its path |

The run of `link-file` is [44945911257](https://github.com/sapientpants/sf-scratch/actions/runs/44945911257). `gh run view` says of it: "This run likely failed because of a workflow file issue." Its job list is empty.

### The second run

Made 2026-11-21 for #67, from 20:40 UTC, after the first and by the same method: three scripts, not kept, with the operator's token. It tried what the first run left open and what D-30 had taken from the documentation alone.

**Other branches, a push.** Four more commits without a parent, each on a branch of its own, with a workflow that runs on a push to `probe/p-5-*`. The trees were built with `git update-index --cacheinfo`, so that the Mac's file system folded no name.

| Branch | Tree | Commit | Runs |
|---|---|---|---|
| [`probe/p-5-control2`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-control2) | `.github/workflows/p5-control2.yml` | `7324bd9` | One, `push`, success |
| [`probe/p-5-nested`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-nested) | `sub/.github/workflows/p5-nested.yml` | `1d7ef24` | None |
| [`probe/p-5-case`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-case) | `.GitHub/workflows/p5-case.yml` | `73efb3d` | None |
| [`probe/p-5-case-dir`](https://github.com/sapientpants/sf-scratch/tree/probe/p-5-case-dir) | `.github/Workflows/p5-case-dir.yml` | `541700f` | None |

Of the four, `GET /repos/{o}/{r}/actions/workflows` lists `.github/workflows/p5-control2.yml` and no other.

**The default branch, a push.** Four commits on `main`, each pushed by itself, 25 seconds apart, with a workflow that runs on a push to `main`. The last commit has the tree that `main` had before the first, `a05138d`.

| Commit | Tree | Runs |
|---|---|---|
| `417a8e6` | `.github/workflows/p5-main-control.yml`, a regular file | One, `push`, success |
| `3052c63` | `.github/workflows`, a link to `../ci`, and `ci/p5-main-link-workflows.yml` | None |
| `0d47f4d` | `.github`, a link to `gh`, with `gh/workflows/p5-main-link-github.yml` and the issue form moved to `gh/ISSUE_TEMPLATE/` | None |
| `54c6fb5` | The tree as it was | None |

**A pull request.** Two branches off `main`, each with a workflow that runs on `pull_request`, and one pull request from each into `main`. Both were closed unmerged.

| Pull request | Head | Tree adds | Runs |
|---|---|---|---|
| [#120](https://github.com/sapientpants/sf-scratch/pull/120) | `probe/p-5-pr-control`, `0c22cc7` | `.github/workflows/p5-pr-control.yml` | One, `pull_request`, success |
| [#121](https://github.com/sapientpants/sf-scratch/pull/121) | `probe/p-5-pr-link`, `cca93ad` | `.github/workflows`, a link to `../ci`, and `ci/p5-pr-link.yml` | None, and no check on the pull request |

The runs of the repository were listed from 20:41 to 20:45 UTC, the last time 2 minutes after the last push. In all that time they were the three in the tables.

### Findings

**A link at the directory's name carries no workflow.** With `.github/workflows` or `.github` a link, GitHub found no workflow on the branch, though the file behind the link differs from the workflow that ran on the control branch only in the name it gives itself. So a candidate that adds such a link has not added a workflow, and VAL-5f flags the link without failing it.

**A link in the directory is a workflow file that cannot be read.** GitHub registered the link's path and named the workflow by that path, not by the name in the file behind the link. The run failed before any job. Whether it parsed the link's target as the file's text was not established; it did not run the workflow behind the link. The pattern `/.github/workflows/**` matches such a path, so it fails the integrity check as any workflow change does (VAL-5e).

**A workflow directory below the root holds no workflow.** `sub/.github/workflows/p5-nested.yml` started no run and was not registered. VAL-5e flags a change there through `.github/**` and does not fail it, on the reading of the documentation that this confirms.

**Neither does one in another letter case.** GitHub took no file under `.GitHub/workflows` or under `.github/Workflows` for a workflow. VAL-5e fails a change at such a path, because the fold of VAL-5d applies to every pattern and a case-insensitive file system takes the two names for one directory. For GitHub it is a `fail` too many.

**The default branch and a pull request read a link as another branch does.** With `.github/workflows` or `.github` a link on `main`, a push started no run, and a pull request whose head held such a link got no run and no check. So a factory pull request that adds one of those links brings no workflow to its own checks, and its merge brings none to the default branch.

**The operator's token made every push.** That says nothing about an App without the Workflows permission.

### What changed in the spec

1. The P-5 row of 23.2 carries this part of the answer and cites VAL-5f.
2. VAL-5f rests on it where it leaves a link at `.github` or `.github/workflows` a `flag`.
3. After the second run: the P-5 row carries the whole of this answer, VAL-5e says of a nested directory and of another letter case what was observed, and VAL-5f names the default branch and a pull request among what was observed. No outcome of a rule changed.

### Still open

- **The App's push.** Whether GitHub rejects a push from an App without the Workflows permission that adds a link at `.github`, at `.github/workflows` or inside that directory, or a file in a workflow directory below the root or in another letter case. If it rejects one that the integrity check lets through with a flag, a run meets the rejection at publish. Observed on 2026-11-25 for #82: see "P-5, P-1, P-8 and P-25 under the scratch App's installation token" below.
- **Other events.** `push` and `pull_request` were tried. `schedule`, `workflow_dispatch` and `pull_request_target` were not.
- **A merged link.** No pull request with a link was merged. The push of the same tree to the default branch was observed in its place.
- **A link in the directory, on the default branch.** The link that is itself a workflow file was tried on another branch only.

## P-31: what `pulldown-cmark` reports for a code span, a link and an HTML comment

Answered 2026-11-21 for #54, on the operator's Mac: macOS 27.0.1, cargo 1.100.0 and rustc 1.100.0, by a throwaway package outside this repository that depends on `pulldown-cmark` 0.13.6 alone, with `default-features = false`. No research report covers the question. The package is not kept; the two sample texts, the program's logic and the tables below are the record.

**Answer.** The crate reports a code span and a link as CommonMark defines them, and reports neither inside a code block or an HTML comment. It tells an image and an autolink apart from a link, and it hands back a link destination as written. A comment block runs through the whole line that holds its `-->`, and to the end of the text where nothing closes it.

### Method

The program ran `Parser::new(text)`, with no option set, over a text and printed three kinds of event: `Event::Code`, a code span, with its text; the start of `Tag::Link`, with the link type and `dest_url`; and the start of `Tag::Image`, with `dest_url`. For the second sample it used `into_offset_iter` and also printed `Event::Html`, `Event::InlineHtml`, and every `Event::Text` that held `<!--` or `-->`.

The first sample:

````markdown
See `docs/a.md` and ``docs/tick`s.md`` and [inline](docs/b.md#frag) and [ref][r] and [collapsed][] and [shortcut].
An image ![alt](docs/img.png), an autolink <https://example.com/x.md>, a bare docs/bare.md, and [esc](docs/my%20file.md?x=1).
Angle [a](<docs/with space.md>). Up [u](../GLOSSARY.md). Root [g](/GLOSSARY.md).

<!-- hidden `docs/hidden.md` and [h](docs/hidden2.md) -->

```sh
cat `docs/fenced.md` [f](docs/fenced2.md)
```

    indented `docs/indented.md`

| table | cell |
|---|---|
| `docs/cell.md` | [c](docs/cell2.md) |

[r]: docs/r.md
[collapsed]: docs/c.md "title"
[shortcut]: docs/s.md
````

The second sample:

````markdown
The encoder neutralises `<!--` in a span. Then [a](docs/a.md).

Inline <!-- hidden `docs/h.md` --> comment, then `docs/b.md`.

<!-- block
`docs/h2.md`
--> trailing `docs/t.md`

Mid-paragraph <!-- never closed, then `docs/c.md`.

```
<!-- in a fence
```

After the fence `docs/d.md`.

<!-- unclosed block

`docs/e.md` and more text
````

The program was then run on `AGENTS.md` of this repository at commit `3127e8f`. The crate's dependencies were listed with `cargo tree`, and their licences read from `cargo metadata`.

### What it reported for the first sample

| In the text | Reported as |
|---|---|
| `` `docs/a.md` `` | Code span, `docs/a.md` |
| ``` ``docs/tick`s.md`` ``` | Code span, ``docs/tick`s.md`` |
| `[inline](docs/b.md#frag)` | Link, inline, `docs/b.md#frag` |
| `[ref][r]`, `[collapsed][]`, `[shortcut]` | Link, of type reference, collapsed and shortcut, with the destination of its definition: `docs/r.md`, `docs/c.md`, `docs/s.md` |
| `![alt](docs/img.png)` | Image, `docs/img.png` |
| `<https://example.com/x.md>` | Link, of type autolink |
| The bare `docs/bare.md` | Nothing |
| `[esc](docs/my%20file.md?x=1)` | Link, inline, `docs/my%20file.md?x=1` |
| `[a](<docs/with space.md>)` | Link, inline, `docs/with space.md` |
| `[u](../GLOSSARY.md)`, `[g](/GLOSSARY.md)` | Link, inline, `../GLOSSARY.md` and `/GLOSSARY.md` |
| The comment block, with a code span and a link inside | Nothing |
| The fenced block, with a code span and a link inside | Nothing |
| The indented block, with a code span inside | Nothing |
| The table cells `` `docs/cell.md` `` and `[c](docs/cell2.md)` | Code span and inline link. No table extension was on, so the row was a paragraph |

### What it reported for the second sample

| In the text | Reported as |
|---|---|
| `` `<!--` `` in the first paragraph | Code span, `<!--` |
| `<!-- hidden … -->` inside a paragraph | Inline HTML, from `<!--` to `-->`. The code span inside it was not reported |
| `` `docs/b.md` `` after it in the same paragraph | Code span |
| The block from `<!-- block` to the line `` --> trailing `docs/t.md` `` | HTML block, one event per line, the whole last line included. Neither code span in it was reported |
| `<!-- never closed` in the middle of a paragraph | Text. The code span `docs/c.md` after it was reported |
| `<!-- in a fence` | Text of the code block |
| `` `docs/d.md` `` after the fence | Code span |
| `<!-- unclosed block` at the start of a line, with nothing to close it | HTML block to the end of the text, across the blank line. The code span `docs/e.md` in it was not reported |

### `AGENTS.md`, and the crate's tree

The program found 44 code spans in `AGENTS.md`, 35 of them different, and no link and no image. Seven of the 35 are the path of a tracked file: `GLOSSARY.md`, `SPEC.md`, `docs/research/probes.md`, `xtask/tests/structure.rs`, and the three files under `docs/agents/`.

`cargo tree` listed `pulldown-cmark` 0.13.6 with `bitflags` 2.13.2, `memchr` 2.8.3 and `unicase` 2.10.0, and nothing else. Their licences are MIT for the crate itself, `MIT OR Apache-2.0` for `bitflags` and `unicase`, and `Unlicense OR MIT` for `memchr`.

### Findings

**The two forms of AG-2b are events of the parser.** A code span arrives with its text and a link with its destination, a reference-style link with that of its definition. The host has no backtick or bracket to match by itself.

**A destination comes back as written.** The fragment, the query and the percent-escapes are still in it, and so are `..` and a leading `/`. The host cuts, decodes and resolves a destination by AG-2b's own rules.

**What AG-2b leaves out is told apart or not reported.** An image is a tag of its own and an autolink a link type of its own. A bare path is plain text. Nothing in a code block, fenced or indented, is a code span or a link.

**A comment is what the parser says it is.** A `<!--` in a code span stays a code span, and one in a code block stays its text, so a file that writes about comments loses nothing. A comment block takes the rest of its last line with it, and a block that nothing closes takes the rest of the file. A `<!--` that nothing closes inside a paragraph is text, and what follows it is read as usual.

### What changed in the spec

1. The P-31 row of 23.2 is new and carries the answer.
2. AG-2b, new with decision D-34 in 23.1, rests on it for what a code span, a link and an HTML comment are, and 19.2 names the crate at this pin.

### Still open

- **Linux.** Nothing here was run on the server. The crate reads a string and opens nothing.
- **GitHub's dialect.** No extension was on. What the crate reports with tables, footnotes or task lists on was not looked at, and AG-2b reads a file without them. A code span in a table cell that holds a `|` may be read differently from how GitHub shows it.
- **Text that is not UTF-8.** The parser takes a string. AG-2b leaves such a file out before it is parsed.
- **GitHub's rendering.** That GitHub hides the same comments that the crate reports was not observed. Probe P-32 has since observed it for an issue body and for a comment on an issue: it does not.

## P-32: what GitHub's page hides of an issue, and what a CommonMark reading of a comment leaves

Answered 2026-11-22 for #71, by calls on `sapientpants/sf-scratch` with the operator's token, through `gh` 2.105.0, and on the operator's Mac: macOS 27.0.1, cargo 1.100.0 and Python 3.14.4, by two throwaway packages and a few Python scripts outside this repository. No research report covers the question. The packages and the scripts are not kept; the sample texts, what each program did and the tables below are the record. P-31 left open whether GitHub hides the same comments that `pulldown-cmark` reports, and this probe answers that.

**Answer.** GitHub's page hides more than what CommonMark reads as a comment. It hides a comment that stands inside another HTML block, and everything after a `<!--` there that nothing closes, up to the next `-->` in raw HTML or to the end of the text. It hides `<?`, `<!` and `</` before a space as well, each up to the next `>`. It shows a `<!--` in a code span, in a code block, after a backslash and inside a paragraph that nothing closes, as CommonMark reads them, and it shows the text that follows a `-->` on its line. A reading that takes where the raw HTML lies from `pulldown-cmark`, with its table extension on, and what a comment is from the HTML standard agreed with the page on 65 of 71 texts. In five of the other six it kept text that is no comment, and in one it removed text that the page showed. A file of a repository is rendered as an issue body is: all 71 texts came back the same.

### Method

**The texts.** 71 sample texts, numbered 1 to 79 with gaps. Every word of the form `K`, the number of the text and a letter is a token, so `K15b` is the second token of text 15. A token says whether the text around it reached the page.

**The page.** Each text was sent to `POST /markdown` with `mode` set to `gfm` and `context` set to `sapientpants/sf-scratch`. The HTML that came back was read by `html.parser` of Python. A token counts as shown where it stands in a text node, as in an attribute where it stands in an attribute value alone, and as hidden otherwise.

**The issues.** Four issues on the scratch repository, [#122](https://github.com/sapientpants/sf-scratch/issues/122) to [#125](https://github.com/sapientpants/sf-scratch/issues/125), closed after they were read. The body of #122 held texts 1, 2, 3, 4, 5, 6, 8, 10, 13, 14, 16, 22, 23, 24, 25, 29, 30, 31, 36 and 47, with a blank line between two of them, and its title was ``Probe for D-35: K60a <!-- K60b --> K60c `<!-- K60d -->` ``. The bodies of #123, #124 and #125 held texts 7, 15 and 54, each of which hides what follows it. `bodyHTML`, `bodyText` and `titleHTML` were read through GraphQL. Three comments were then written on #122. The first was minimised with the mutation `minimizeComment` and the classifier `OUTDATED`, the second was left as it was, and the third held the 20 texts of the body. Five more comments were written afterwards and minimised with the classifiers `SPAM`, `ABUSE`, `OFF_TOPIC`, `RESOLVED` and `DUPLICATE`, one each. The `bodyHTML` and `isMinimized` of all eight were read through GraphQL, and the comments through `GET /repos/{o}/{r}/issues/122/comments` as well.

**The files.** The 71 texts were committed as the files `p32/01.md` to `p32/79.md` on the branch `probe/p-32` of the scratch repository, at commit [`f65fd57`](https://github.com/sapientpants/sf-scratch/tree/f65fd575b3b197e92dc29db7cfae14fe4231d646/p32). Each was read through `GET /repos/{o}/{r}/contents/{path}` with the media type `application/vnd.github.html`, which gives the file as rendered HTML, and its tokens were counted as for the page.

**The reading of AG-2b before D-35.** A package on `pulldown-cmark` 0.13.6 with `default-features = false` ran `Parser::new(text).into_offset_iter()` with no option set. It removed every HTML block whose text begins with `<!--` after white space, from the start of `Tag::HtmlBlock` to its end, and every `Event::InlineHtml` that begins with `<!--`. It kept everything else.

**A sketch of the rule of SEC-4.** A second program of the same package ran `Parser::new_ext` with `Options::ENABLE_TABLES`. It took the ranges of the `Event::Html` and `Event::InlineHtml` events as the raw HTML and kept the text between them, unless a comment was open. In an `Event::Html` range it looked for seven forms by the characters:

| Form | What it removed |
|---|---|
| `<!-->` and `<!--->` | The form itself |
| `<!--` | Up to and with the next `-->` or `--!>`; where none followed in that range, the comment stayed open into the text after it |
| `<!` that no `--` follows, and `<?` | Up to and with the next `>`; where none followed, up to the end of the HTML block |
| `</>` | The form itself |
| `</` before anything but an ASCII letter | As `<!` |

It read an `Event::InlineHtml` range in this way only where the range began with `<!` or `<?`, or where a comment was open, and kept every other such range whole. While a comment was open it removed the text between two ranges and looked for `-->` and `--!>` in each range. It also reported two things: whether an HTML block ended with a comment open that had begun in it, which is a comment left open by its block, and whether a comment was still open at the end of the text.

**The characters.** A package on `icu_properties` 2.4.0 listed the code points with the property Default_Ignorable_Code_Point by general category, and those of the category Cf without it, and asked whether the property holds every code point of Bidi_Control, Join_Control and Variation_Selector.

### The texts

A line of four equals signs and a number starts each text. Five are written with escapes, since they hold a carriage return, a control character or a character without width: `\r`, `\xNN` and `\u{NNNN}` stand for one character each, and `\n` is written before each line feed.

````text
==== 1
K1a <!-- K1b --> K1c
==== 2
K2a

<!-- K2b
K2c
--> K2d

K2e
==== 3
K3a `<!-- K3b` K3c --> K3d
==== 4
```
<!-- K4a
```

K4b --> K4c
==== 5
K5a

    <!-- K5b -->

K5c
==== 6
K6a <!-- K6b

K6c
==== 7
K7a

<!-- K7b

K7c

`K7d`
==== 8
K8a <!--> K8b --> K8c
==== 9
K9a <!---> K9b --> K9c
==== 10
K10a <!-- K10b --!> K10c --> K10d
==== 11
K11a <!-- K11b -- K11c --> K11d
==== 12
K12a <!-- K12b
K12c --> K12d
==== 13
K13a <!-- K13b

K13c --> K13d
==== 14
<div>
<!-- K14a -->
K14b
</div>

K14c
==== 15
<div>
<!-- K15a
</div>

K15b

`K15c`

<!-- x --> K15d

K15e
==== 16
<pre>
<!-- K16a -->
K16b
</pre>
==== 17
> K17a <!-- K17b --> K17c
>
> <!-- K17d -->
> K17e
==== 18
- K18a <!-- K18b -->
- <!-- K18c -->
  K18d
==== 19
### K19a <!-- K19b --> K19c
==== 20
| a | b |
|---|---|
| K20a <!-- K20b --> | K20c |
==== 21
   <!-- K21a -->

K21b
==== 22
<div>
<? K22a >
<! K22b >
</ K22c >
K22d
</div>
==== 23
<?php K23a ?>

K23b
==== 24
<!DOCTYPE K24a>

K24b
==== 25
<![CDATA[ K25a ]]>

K25b
==== 26
<script>K26a</script>

K26b
==== 27
<style>K27a</style>

K27b
==== 28
<div hidden>K28a</div>

<template>K28b</template>

<span style="display:none">K28c</span> K28d
==== 29
[K29a]: https://example.com/K29b "K29c"
[//]: # (K29d)

K29e
==== 30
![K30a](https://example.com/x.png "K30b") [K30c](https://example.com/y "K30d") [](https://example.com/K30e)
==== 31
<a href="https://example.com/" title="K31a">K31b</a> <img src="https://example.com/x.png" alt="K31c"> <span data-x="K31d">K31e</span>
==== 32
<details>
<summary>K32a</summary>

K32b

</details>
==== 33
<textarea>K33a</textarea> <title>K33b</title> <xmp>K33c</xmp> <iframe>K33d</iframe> <noscript>K33e</noscript> <noembed>K33f</noembed> K33g
==== 34
K34a <plaintext> K34b

K34c
==== 36
K36a<!-- K36b -->K36c
==== 37
K37a <!-- K37b > K37c --> K37d
==== 39
K39a &lt;!-- K39b --&gt; K39c
==== 40
K40a \<!-- K40b --> K40c
==== 41
[K41a <!-- K41b --> K41c](https://example.com)
==== 42
<span>
<!-- K42a -->
K42b
</span>

K42c
==== 43
*K43a <!-- K43b --> K43c*
==== 44
K44a <!-- K44b <!-- K44c --> K44d --> K44e
==== 46
<!-- K46a -->
K46b

K46c
==== 47
K47a
<!-- K47b -->
K47c
==== 50 (written with escapes)
K50a\r\n
\r\n
<!-- K50b\r\n
K50c -->\r\n
\r\n
K50d
==== 53
<!-- K53a

```
K53b --> K53c
```

K53d
==== 54
<div>
<!-- K54a
</div>

K54b `-->` K54c
==== 55
<div>
<? K55a
</div>

K55b > K55c

K55d
==== 56
| a | b |
|---|---|
| `K56a | <!-- K56b -->` | K56c |
==== 57 (written with escapes)
K57a\x1BK57b\x08K57c\x7FK57d\x85K57e\x0CK57f\u{200B}K57g\u{202E}K57h\u{E0041}K57i\u{FE0F}K57j\u{00AD}K57k
==== 58
$$
<!-- K58a -->
K58b
$$

$K58c <!-- K58d --> K58e$
==== 59
K59a[^1]

[^1]: K59b <!-- K59c --> K59d
==== 61
K61a ~~K61b <!-- K61c --> K61d~~ `a` | `<!-- K61e -->`
==== 62
<textarea><!-- K62a --></textarea> K62b
==== 63
<xmp>
<!-- K63a -->
K63b
</xmp>

K63c
==== 64
<script>
<!-- K64a
</script>

K64b
==== 65
<a title="<!-- K65a -->" href="https://example.com">K65b</a> K65c
==== 66
<a title="<!--" href="https://example.com">K66a</a> K66b --> K66c
==== 67
<div title="<!--">
K67a
</div>

K67b --> K67c
==== 68
<div>
<? K68a

K68b

K68c
==== 69
<div>
<!-- K69a
</div>

K69b <a title="-->" href="https://example.com">K69c</a> K69d
==== 70
<div>
<!-- K70a
</div>

K70b <!-- K70c --> K70d
==== 71
<div>
</>K71a
</ K71b>K71c
</div>
==== 72 (written with escapes)
K72a <!\u{200B}-- K72b --> K72c
==== 73 (written with escapes)
<!\u{200B}-- K73a -->\n
\n
K73b
==== 74 (written with escapes)
K74a <!-- K74b --\u{200B}> K74c --> K74d
==== 75
> K75a
>
> <!-- K75b
> K75c -->
> K75d
==== 76
- K76a

  <!-- K76b
  K76c --> K76d

  K76e
==== 77
<div>
<!-- K77a
</div>

K77b --> K77c

K77d
==== 78
<div>
<! K78a

K78b

K78c
==== 79
<div>
</ K79a

K79b

K79c
````

### What the page showed, and what the two readings left

"Kept" names tokens that a reading left in the text and the page hid. "Removed" names tokens that a reading took out and the page showed. "(attribute)" marks a token that the page held in an attribute value alone: a link title, an alternative text, a `title` attribute or an address.

| Text | What it holds | Shown | Hidden | The reading of AG-2b before D-35 | The sketch of SEC-4 |
|---|---|---|---|---|---|
| 1 | A comment inside a paragraph | K1a K1c | K1b | as the page | as the page |
| 2 | A comment block, with text after its `-->` | K2a K2d K2e | K2b K2c | removed K2d | as the page |
| 3 | `<!--` in a code span | K3a K3b K3c K3d | none | as the page | as the page |
| 4 | `<!--` in a fenced code block | K4a K4b K4c | none | as the page | as the page |
| 5 | A comment in an indented code block | K5a K5b K5c | none | as the page | as the page |
| 6 | `<!--` inside a paragraph, not closed | K6a K6b K6c | none | as the page | as the page |
| 7 | A comment block that nothing closes | K7a | K7b K7c K7d | as the page | as the page; left open by its block, and open at the end |
| 8 | `<!-->` | K8a K8b K8c | none | as the page | as the page |
| 9 | `<!--->` | K9a K9b K9c | none | as the page | as the page |
| 10 | `--!>` inside a comment | K10a K10c K10d | K10b | removed K10c | as the page |
| 11 | `--` inside a comment | K11a K11d | K11b K11c | as the page | as the page |
| 12 | A comment over two lines of a paragraph | K12a K12d | K12b K12c | as the page | as the page |
| 13 | `<!--` and `-->` in two paragraphs | K13a K13b K13c K13d | none | as the page | as the page |
| 14 | A comment on a line inside a `<div>` block | K14b K14c | K14a | kept K14a | as the page |
| 15 | `<!--` inside a `<div>` block, not closed there | K15d K15e | K15a K15b K15c | kept K15a K15b K15c; removed K15d | as the page; left open by its block |
| 16 | A comment inside a `<pre>` block | K16b | K16a | kept K16a | as the page |
| 17 | Comments in a block quote | K17a K17c K17e | K17b K17d | as the page | as the page |
| 18 | Comments in list items | K18a K18d | K18b K18c | as the page | as the page |
| 19 | A comment in a heading | K19a K19c | K19b | as the page | as the page |
| 20 | A comment in a table cell | K20a K20c | K20b | as the page | as the page |
| 21 | A comment block indented by three spaces | K21b | K21a | as the page | as the page |
| 22 | `<?`, `<!` and `</` with a space, inside a `<div>` block | K22d | K22a K22b K22c | kept K22a K22b K22c | as the page |
| 23 | A processing instruction | K23b | K23a | kept K23a | as the page |
| 24 | A declaration | K24b | K24a | kept K24a | as the page |
| 25 | A CDATA section | K25b | K25a | kept K25a | as the page |
| 26 | A `<script>` element | K26a K26b | none | as the page | as the page |
| 27 | A `<style>` element | K27a K27b | none | as the page | as the page |
| 28 | A `hidden` attribute, a `<template>` and a `style` attribute | K28a K28b K28c K28d | none | as the page | as the page |
| 29 | Link reference definitions | K29e | K29a K29b K29c K29d | kept K29a K29b K29c K29d | kept K29a K29b K29c K29d |
| 30 | An image, a link with a title, a link without text | K30c | K30a (attribute) K30b (attribute) K30d (attribute) K30e (attribute) | kept K30a K30b K30d K30e | kept K30a K30b K30d K30e |
| 31 | Attributes of raw HTML | K31b K31e | K31a (attribute) K31c (attribute) K31d | kept K31a K31c K31d | kept K31a K31c K31d |
| 32 | A `<details>` element | K32a K32b | none | as the page | as the page |
| 33 | Elements whose content HTML reads as text | K33a K33b K33c K33d K33e K33f K33g | none | as the page | as the page |
| 34 | A `<plaintext>` tag | K34a K34b K34c | none | as the page | as the page |
| 36 | A comment inside a word | K36a K36c | K36b | as the page | as the page |
| 37 | `>` inside a comment | K37a K37d | K37b K37c | as the page | as the page |
| 39 | A comment written with character references | K39a K39b K39c | none | as the page | as the page |
| 40 | A backslash before `<!--` | K40a K40b K40c | none | as the page | as the page |
| 41 | A comment inside the text of a link | K41a K41c | K41b | as the page | as the page |
| 42 | A comment on a line inside a `<span>` block | K42b K42c | K42a | kept K42a | as the page |
| 43 | A comment inside emphasis | K43a K43c | K43b | as the page | as the page |
| 44 | A second `<!--` inside a comment | K44a K44d K44e | K44b K44c | as the page | as the page |
| 46 | A comment block, with text on the next line | K46b K46c | K46a | as the page | as the page |
| 47 | A comment block that interrupts a paragraph | K47a K47c | K47b | as the page | as the page |
| 50 | A comment block with CR LF line endings | K50a K50d | K50b K50c | as the page | as the page |
| 53 | A comment block not closed before a fenced block that holds `-->` | K53c K53d | K53a K53b | removed K53c | as the page |
| 54 | `<!--` inside a `<div>` block, with a `-->` later in a code span | none | K54a K54b K54c | kept K54a K54b K54c | as the page; left open by its block, and open at the end |
| 55 | `<?` inside a `<div>` block, with a `>` in a later paragraph | K55b K55c K55d | K55a | kept K55a | as the page |
| 56 | A comment after a vertical bar inside a code span, in a table cell | K56a | K56b K56c | kept K56b K56c | kept K56c |
| 57 | Control characters and characters without width | K57a K57b K57c K57d K57e K57f K57g K57h K57i K57j K57k | none | as the page | as the page |
| 58 | Comments inside math | K58b K58c K58e | K58a K58d | as the page | as the page |
| 59 | A comment in a footnote | K59a K59b K59d | K59c | as the page | as the page |
| 61 | A comment in struck-through text, and a vertical bar between two code spans | K61a K61b K61d K61e | K61c | as the page | as the page |
| 62 | A comment inside a `<textarea>` element | K62b | K62a | kept K62a | as the page |
| 63 | A comment inside an `<xmp>` block | K63b K63c | K63a | kept K63a | as the page |
| 64 | `<!--` inside a `<script>` block, not closed | none | K64a K64b | kept K64a K64b | as the page; left open by its block, and open at the end |
| 65 | A comment inside an attribute value, inline | K65b K65c | K65a (attribute) | kept K65a | kept K65a |
| 66 | `<!--` inside an attribute value, inline | K66a K66b K66c | none | as the page | as the page |
| 67 | `<!--` inside an attribute value of a `<div>` block | K67a K67b K67c | none | as the page | removed K67a K67b K67c; left open by its block, and open at the end |
| 68 | `<?` inside a `<div>` block that nothing closes | K68b K68c | K68a | kept K68a | as the page |
| 69 | `<!--` not closed in its block, with a `-->` later in an attribute value | K69c K69d | K69a K69b | kept K69a K69b | as the page; left open by its block |
| 70 | `<!--` not closed in its block, with a comment in a later paragraph | K70d | K70a K70b K70c | kept K70a K70b | as the page; left open by its block |
| 71 | `</>` and `</` with a space, inside a `<div>` block | K71a K71c | K71b | kept K71b | as the page |
| 72 | A zero-width space inside `<!--`, in a paragraph | K72a K72b K72c | none | as the page | as the page |
| 73 | A zero-width space inside `<!--`, at the start of a line | K73a K73b | none | as the page | as the page |
| 74 | A zero-width space inside a `-->` | K74a K74d | K74b K74c | as the page | as the page |
| 75 | A comment over two lines of a block quote | K75a K75d | K75b K75c | as the page | as the page |
| 76 | A comment over two lines of a list item, with text after it | K76a K76d K76e | K76b K76c | removed K76d | as the page |
| 77 | `<!--` not closed in its block, with a `-->` in a later paragraph | none | K77a K77b K77c K77d | kept K77a K77b K77c K77d | as the page; left open by its block, and open at the end |
| 78 | `<!` inside a `<div>` block that nothing closes | K78b K78c | K78a | kept K78a | as the page |
| 79 | `</` with a space inside a `<div>` block that nothing closes | K79b K79c | K79a | kept K79a | as the page |

The reading of AG-2b before D-35 kept hidden tokens in 25 texts: 14, 15, 16, 22, 23, 24, 25, 29, 30, 31, 42, 54, 55, 56, 62, 63, 64, 65, 68, 69, 70, 71, 77, 78 and 79. It removed shown tokens in five: 2, 10, 15, 53 and 76. The sketch of SEC-4 kept hidden tokens in five, 29, 30, 31, 56 and 65, and removed shown tokens in one, 67. It reported a comment left open by its block in texts 7, 15, 54, 64, 67, 69, 70 and 77, and still open at the end in 7, 54, 64, 67 and 77.

Text 57 came back as `K57a`, U+FFFD, `K57b`, U+FFFD, `K57c`, U+FFFD, `K57d`, U+FFFD, `K57e`, U+000C, `K57f`, U+200B, `K57g`, U+202E, `K57h`, U+E0041, `K57i`, U+FE0F, `K57j`, U+00AD, `K57k`. ESC, backspace, DEL and U+0085 were each replaced by U+FFFD, and the form feed and the five characters without width came back as they were sent.

### The issues and the comments

Every token of the 23 texts that an issue body held was shown, in an attribute or hidden in `bodyHTML` exactly as in the answer of `POST /markdown` for that text, and `bodyText` held the shown tokens and no other. The `bodyHTML` of the comment that held the 20 texts gave the same tokens, shown and in attributes, as the `bodyHTML` of the issue.

`titleHTML` of #122 was ``Probe for D-35: K60a &lt;!-- K60b --&gt; K60c <code>&lt;!-- K60d --&gt;</code>``. A comment in a title is text on the page.

Each of the six minimised comments came back with `isMinimized` `true`, and the one that was left as it was with `false` and a `minimizedReason` of `null`. `minimizedReason` was `outdated`, `spam`, `abuse`, `off-topic`, `resolved` and `duplicate`, after the classifier. The `body` and the `bodyHTML` of each held its whole text. The REST answer gave a minimised comment `"minimized": {"reason": "outdated"}`, with its own reason, and the other `"minimized": null`.

### The files

Every token of every one of the 71 texts was shown, in an attribute or hidden in the HTML of the file exactly as in the answer of `POST /markdown` for that text. The HTML of a file stands in a `<div id="file">` and an `<article>`, and is otherwise that of the issue body.

### The characters

| Set, in `icu_properties` 2.4.0 | Code points |
|---|---|
| Default_Ignorable_Code_Point | 4,174 |
| Of these, category Cf | 138: U+00AD, U+061C, U+180E, U+200B to U+200F, U+202A to U+202E, U+2060 to U+2064, U+2066 to U+206F, U+FEFF, U+1BCA0 to U+1BCA3, U+1D173 to U+1D17A, U+E0001, U+E0020 to U+E007F |
| Of these, category Mn | 263: U+034F, U+17B4, U+17B5, U+180B to U+180D, U+180F, U+FE00 to U+FE0F, U+E0100 to U+E01EF |
| Of these, category Lo | 4: U+115F, U+1160, U+3164, U+FFA0 |
| Of these, unassigned | 3,769: U+2065, U+FFF0 to U+FFF8, U+E0000, U+E0002 to U+E001F, U+E0080 to U+E00FF, U+E01F0 to U+E0FFF |
| Category Cf without the property | 32: U+0600 to U+0605, U+06DD, U+070F, U+0890, U+0891, U+08E2, U+FFF9 to U+FFFB, U+110BD, U+110CD, U+13430 to U+1343F |
| Category Cc | 65: U+0000 to U+001F, U+007F to U+009F |

No code point of Bidi_Control, Join_Control or Variation_Selector lacks the property, and no code point of White_Space has it.

### Findings

**The page agrees with CommonMark on what is no comment.** A `<!--` in a code span, in a fenced or an indented code block, after a backslash, written with character references, and inside a paragraph where no `-->` follows before the paragraph ends was shown in every case (texts 3, 4, 5, 6, 13, 39 and 40).

**Inside raw HTML the page follows the HTML standard, not CommonMark.** A comment ends at `-->` or at `--!>`, and what follows on the line is shown (2, 10, 53, 76). `<!-->` and `<!--->` are each a whole comment (8, 9). A comment on a line inside a `<div>`, a `<pre>` or a `<span>` block is hidden (14, 16, 42), and so are `<?`, `<!` and `</` before a space up to the next `>`, a processing instruction, a declaration and a CDATA section (22, 23, 24, 25, 71). A comment over two lines of a block quote or of a list item is hidden, and the text after its `-->` is shown (75, 76); the sketch left the marker of the block quote before the comment's first line and removed the one before its second, which lies between two pieces of raw HTML while the comment is open, and it did the same with the indentation in the list item.

**A `<!--` in an HTML block that nothing closes stays open after the block.** It hid every paragraph after it up to the next `-->` in raw HTML, whether that stood in a comment block (15), in an inline comment (70) or in an attribute value of a later tag (69), and to the end of the text where none came (7, 54, 64, 77). A `-->` in a code span or in a later paragraph closed nothing (54, 77). In text 53 the fenced block lies inside the comment block, which no blank line ends, so the `-->` in it is raw HTML and closed the comment. A `<?`, a `<!` or a `</` before a space that nothing closed in its block hid nothing beyond the block (68, 78, 79), and a `<?` closed at the `>` of the block's own closing tag (55).

**GitHub reads a table row before a code span.** In text 56 the page hid a `<!-- x -->` that stands after a vertical bar between two backticks, and dropped the third cell of a row in a table of two columns. Without the table extension the crate reported one code span there, and with it an inline HTML event.

**An attribute value is no comment.** A `<!--` inside a quoted attribute value was kept by the page as the value (65, 66, 67). The sketch reads an HTML block by the characters, so in text 67 it took the `<!--` in the attribute of a `<div>` block for a comment and removed the three tokens after it, which the page showed. In inline HTML it keeps a tag whole, and agreed with the page (66).

**Some text is neither shown nor a comment.** A link reference definition was hidden whole, used or not (29). A link title, the alternative text and the title of an image and the address of a link without text were in attributes alone (30), as were the `title` and `alt` attributes of raw HTML, and a `data-` attribute was dropped (31). Both readings keep all of these.

**Text in an element that hides its content elsewhere is shown here.** The content of `<script>`, `<style>`, `<template>`, `<textarea>`, `<title>`, `<xmp>`, `<iframe>`, `<noscript>` and `<noembed>`, of an element with `hidden` and of one with `style="display:none"` was shown as text (26, 27, 28, 33), and a comment inside such an element was hidden like any other (62, 63, 64).

**A character without width changes what a comment is.** With a zero-width space inside `<!--` the page showed the whole text, at the start of a line too (72, 73). With one inside the first `-->` the comment ran on to the second (74).

**The page shows a control character and keeps a character without width.** That is text 57, above.

**A minimised comment is told apart, and its text still comes back.** Both the GraphQL field and the REST field say so, whichever of the six reasons it was minimised for.

**A file is rendered as an issue body is.** No token of the 71 texts was shown in the one and hidden in the other, so what the page hides of an issue it hides of a Markdown file of a repository.

### What changed in the spec

1. The P-32 row of 23.2 is new and carries the answer.
2. SEC-4 says what the sanitisation of a snapshot removes, with decision D-35 in 23.1, and rests on this probe for what a comment is, for the table extension, for the order of the two removals, for the title and for the control characters.
3. SEC-3 leaves a minimised comment out of a snapshot.
4. AG-2b takes the comment of SEC-4 in place of the reading by CommonMark alone, on what the files showed, and 19.2 and 19.4 name the extension and the texts of this probe.

### Still open

- **An App's token.** Everything was written and read with the operator's token. Since 2026-11-27 the answer stands without one (D-52): it is about what the page hides of a text, and not about what an identity may do or may read, which is the rule of D-38.
- **The page in a browser.** The page was read as `bodyHTML`, `bodyText` and `titleHTML`, as the answer of `POST /markdown`, and for a file as the HTML of the contents API. No browser showed it, and what a script of the page does with that HTML was not observed. The math of text 58 is rendered by one.
- **The rest of GitHub's dialect.** Alerts, task lists, diagrams in a fenced block and the references that GitHub makes links of were not tried.
- **Who minimised a comment.** Each of the six comments was minimised by its author. A comment minimised by another account was not tried.
- **Linux.** Nothing here was run on the server. Both crates read a string and open nothing.

## P-28: how GitHub reads a `CODEOWNERS` pattern

Answered 2026-11-22 for #56, on the scratch repository `sapientpants/sf-scratch`, which is public: the pushes and the errors endpoint with the operator's token, through git and `gh` 2.105.0, and the owners without a login. GitHub's page "About code owners" was read again the same day through a fetching agent, which quoted single sentences of it and summarised its sample file; it is "the documentation" below. No research report covers the question. The factory's App does not exist yet, and nothing here was done as one.

**Answer.** In each form that the issue asked about, an entry that VAL-3a writes owned the files that its pattern matches by VAL-5c: `**/crates/**` under `crates/` at the root and below it, `**/Cargo.toml` at the root and in a crate, an entry with a leading `/` at the root alone, and `a/**/b` with none or more components between the two. It owned more in one way and fewer files in three. More: where the last component of an entry matches the name of a directory, the entry owns every file below that directory, so `**/Cargo.toml` owns what lies in a directory named `Cargo.toml`. Fewer: a path in another letter case or another normal form has no owner; `?` stands for one byte, so it does not stand for `é`; and a space or a `#` in a pattern ends the pattern unless a backslash stands before it. An unescaped `#` is the worst of these: the rest of the line became a comment, `**/#hash.md` became the entry `**/` without an owner, that entry matched every file, and no error was reported. A pattern copied without `**/` before it lost every match below the root where it holds a `/` between two components, and lost nothing where it holds none or begins with `**/` itself. GitHub took the file from `.github/`, then the root, then `docs/`, as the documentation says, and found it under `.GitHub/` and under the name `codeowners` as well. The errors endpoint named a character class, an unknown owner and a word that is no owner. It was silent on a `#` in a pattern, on an entry without an owner and on a negation.

### Method

**How the owner of a file was read.** The page of a file shows a shield where the file has a code owner. The page takes that from `GET https://github.com/{o}/{r}/deferred-metadata/{ref}/{path}`, which is an endpoint of the web interface and no part of the API, and which answers a request without a login on a public repository. Its answer holds an object `codeownerInfo` with four fields: `ownersForFile`, the owners as text; `ruleForPathLine`, the line of the entry that decided; `codeownerPath`, a link to that line in the file GitHub used; and `ownedByCurrentUser`. Four answers were seen:

| Answer | `ownersForFile` | `ruleForPathLine` | `codeownerPath` |
|---|---|---|---|
| Owned | `@sapientpants` | The line | The file and the line |
| Matched by an entry without an owner | Empty | The line | Null |
| Matched by no entry | Empty | Null | Null |
| No file in effect, or the path is a directory | Null | Null | Null |

A path that is no entry of the tree got the third answer, so the endpoint matches the text of a path and does not look the file up.

**The page in a browser.** In Chrome, signed in as the operator, the page of `Cargo.toml` on the branch `probe/p-28-t02` showed the shield, with the label "Code owner:", and the page of `crates/a.rs` on that branch showed none. The endpoint said the same of both from inside the page, with `ownedByCurrentUser` true and `ownersForFile` empty: a signed-in owner is not named to themself. One click on the shield replaced the file's view with GitHub's message "Looks like something went wrong!", so what lies behind the shield was not read. Every other owner below is the endpoint's answer without a login.

**The test files.** 65 files, each holding its own path as its text. The trees were built with `git update-index --cacheinfo`, so that the Mac's file system folded no name. `<U+0301>` stands for the combining acute accent and `<TAB>` for a tab; an `é` written as one letter is U+00E9.

| For | Files |
|---|---|
| A directory at two depths | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs`, `xcrates/e.rs`, and `misc/crates`, a file |
| A file name, and a directory of that name | `Cargo.toml`, `misc/xCargo.toml`, `misc/Cargo.toml.bak`, `dirs/Cargo.toml/inner.txt`, `dirs/Cargo.toml/deep/inner2.txt`, `rootname/inner.txt`, `sub/rootname/inner.txt` |
| The root and below it | `GLOSSARY.md`, `docs/GLOSSARY.md`, `docs/other.md`, `docs/research/a.md`, `docs/research/sub/b.md`, `sub/docs/research/c.md`, `NOTES.md` |
| Letter case and normal form | `SPEC.md`, `spec.md`, `docs/SPEC.md`, `docs/specs/billing/spec.md`, `case/Spec.MD`, `case/AGENTS.md`, `case/agents.md`, `case/AGENTſ.md`, `norm/nfc/café.md`, `norm/nfd/cafe<U+0301>.md` |
| `?` | `q/aXb.txt`, `q/ab.txt`, `q/aXYb.txt`, `q/a/b.txt`, `q/nfc/aéb.txt`, `q/nfd/ae<U+0301>b.txt` |
| `**` between two components | `ma/mb`, `ma/x/mb`, `ma/x/y/mb`, `z/ma/x/mb`, `ma/x/mbx`, `na/nb/below.txt`, `na/x/nb/below.txt` |
| A space, a tab and a `#` | `sp/my file.txt`, `sp/myXfile.txt`, `sp/my`, `sp/my<TAB>file.txt`, `#hash.md`, `h/#hash.md`, `h/a#b.md`, `h/aXb.md` |
| `*` and a leading dot | `dot/.hidden`, `dot/plain`, `dot/sub/deep.txt`, `a.snap`, `snap/a.snap`, `snap/deep/b.snap`, `snap/x.snap/inner.txt` |
| Names of the built-in list | `.factory/policy.toml`, `sub/.factory/x.toml`, `.mcp.json`, `sub/.mcp.json`, `.github/other.txt`, `sub/.github/other.txt` |

`sp/my<TAB>file.txt` was added for the variants f01 to f09, so the others were read on 64 files. Every variant was also read on the two files that `main` already held, `README.md` and `.github/ISSUE_TEMPLATE/factory-task.yml`, and on its own `CODEOWNERS` file. "All 67 files" in a table below is the 64, those two and that file.

**The variants.** 67 variants of the `CODEOWNERS` file, in 68 commits on `main` of the scratch repository, each commit with the test files and one variant, pushed one after another from 07:10 to 07:58 UTC: [`40a74a4`](https://github.com/sapientpants/sf-scratch/commit/40a74a4507c221defdf727b1277b0067751f5420) to [`198d856`](https://github.com/sapientpants/sf-scratch/commit/198d8568f5c4d7cabf12d667381e79b7b6fa55e5). The last commit, [`17d8464`](https://github.com/sapientpants/sf-scratch/commit/17d8464cd28fd71ba3cb0333f13f34d622816867), has the tree that `main` had before the first, at `54c6fb5`. A variant is `.github/CODEOWNERS` with three lines, unless a table says otherwise: an entry for a file of the variant's own, `/sentinel/<variant>.txt @sapientpants`; a comment; and on line 3 the entry under test, with `@sapientpants` as its owner. The tree holds the sentinel file of every variant. Three scripts built the commits, pushed them and read the answers. They are not kept; the commits and the tables are the record.

**The reading.** After a push the script waited until the variant's sentinel had an owner, then five seconds more, and then read every path until two readings in a row agreed. The sentinel named line 1, except in t23, t25 and v13, where the entry on line 3 matches it too and it named line 3. For a variant that leaves the sentinel without an owner it waited until four readings three seconds apart found neither that sentinel nor the previous one owned. The first reading often still held answers of the variant before: it agreed with the second for 7 commits, a third reading was needed for 58 and a fourth for 2. The first variant was read once, before the script read twice. It was pushed and read again as commit `34ce0f3`, after l07 and before f01, with the same answer; that is the 68th commit. GitHub answered 64 requests with a 429 and `Retry-After: 60`, and the script waited each time. No answer in the tables contradicts another, and each surprising one is borne out by a second variant.

**The errors.** `GET /repos/{o}/{r}/codeowners/errors?ref=<commit>` for the commit of each variant, with the operator's token.

**A sketch of VAL-5c.** A matcher of about 40 lines in Python for the grammar of VAL-5c with the fold of VAL-5d, taken from Python's `casefold` and `unicodedata`. It gave the answer of every example of VAL-5b to VAL-5d that was tried, 22 of them. The column "Against the pattern" compares what an entry owned with what that sketch matched among the same files. It is not kept.

### What an entry of VAL-3a owned

The pattern is what a policy would hold, and the entry is how VAL-3a writes it: with `**/` before it unless it begins with `/`.

| Variant | Commit | Pattern | Entry | Owned | Against the pattern |
|---|---|---|---|---|---|
| t01 | `40a74a4` | `crates/**` | `**/crates/**` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs` | The same |
| t02 | `ec27f65` | `Cargo.toml` | `**/Cargo.toml` | `crates/core/Cargo.toml`, `Cargo.toml`, `dirs/Cargo.toml/inner.txt`, `dirs/Cargo.toml/deep/inner2.txt` | More: `dirs/Cargo.toml/inner.txt`, `dirs/Cargo.toml/deep/inner2.txt` |
| t03 | `408a683` | `/GLOSSARY.md` | `/GLOSSARY.md` | `GLOSSARY.md` | The same |
| t04 | `36fe748` | `SPEC.md` | `**/SPEC.md` | `SPEC.md`, `docs/SPEC.md` | Fewer: `spec.md`, `docs/specs/billing/spec.md`, `case/Spec.MD` |
| t05 | `cf82648` | `docs/research/**` | `**/docs/research/**` | `docs/research/a.md`, `docs/research/sub/b.md`, `sub/docs/research/c.md` | The same |
| t06 | `134d549` | `.factory/**` | `**/.factory/**` | `.factory/policy.toml`, `sub/.factory/x.toml` | The same |
| t07 | `ec777c1` | `.github/**` | `**/.github/**` | `.github/other.txt`, `sub/.github/other.txt`, `.github/ISSUE_TEMPLATE/factory-task.yml`, `.github/CODEOWNERS` | The same |
| t08 | `13a8b43` | `CODEOWNERS` | `**/CODEOWNERS` | `.github/CODEOWNERS` | The same |
| t09 | `db578d2` | `AGENTS.md` | `**/AGENTS.md` | `case/AGENTS.md` | Fewer: `case/agents.md`, `case/AGENTſ.md` |
| t10 | `c108bc0` | `.mcp.json` | `**/.mcp.json` | `.mcp.json`, `sub/.mcp.json` | The same |
| t11 | `34198c4` | `/docs/**` | `/docs/**` | `docs/GLOSSARY.md`, `docs/research/a.md`, `docs/research/sub/b.md`, `docs/other.md`, `docs/SPEC.md`, `docs/specs/billing/spec.md` | The same |
| t12 | `2512a3a` | `**/*.snap` | `**/**/*.snap` | `a.snap`, `snap/a.snap`, `snap/deep/b.snap`, `snap/x.snap/inner.txt` | More: `snap/x.snap/inner.txt` |
| t13 | `f1584e0` | `*.snap` | `**/*.snap` | `a.snap`, `snap/a.snap`, `snap/deep/b.snap`, `snap/x.snap/inner.txt` | More: `snap/x.snap/inner.txt` |
| t14 | `bb54183` | `/*.snap` | `/*.snap` | `a.snap` | The same |
| t15 | `c2bcb65` | `a?b.txt` | `**/a?b.txt` | `q/aXb.txt` | Fewer: `q/nfc/aéb.txt`, `q/nfd/ae<U+0301>b.txt` |
| t16 | `60dbd30` | `/q/a?b.txt` | `/q/a?b.txt` | `q/aXb.txt` | The same |
| t17 | `a610bdf` | `ma/**/mb` | `**/ma/**/mb` | `ma/mb`, `ma/x/mb`, `ma/x/y/mb`, `z/ma/x/mb` | The same |
| t18 | `46d4969` | `/ma/**/mb` | `/ma/**/mb` | `ma/mb`, `ma/x/mb`, `ma/x/y/mb` | The same |
| t19 | `be3666b` | `na/**/nb` | `**/na/**/nb` | `na/nb/below.txt`, `na/x/nb/below.txt` | More: `na/nb/below.txt`, `na/x/nb/below.txt` |
| t20 | `00b6596` | `rootname` | `**/rootname` | `rootname/inner.txt`, `sub/rootname/inner.txt` | More: `rootname/inner.txt`, `sub/rootname/inner.txt` |
| t21 | `f3e8c88` | `/rootname` | `/rootname` | `rootname/inner.txt` | More: `rootname/inner.txt` |
| t22 | `8915aa8` | `café.md` | `**/café.md` | `norm/nfc/café.md` | Fewer: `norm/nfd/cafe<U+0301>.md` |
| t23 | `62fa795` | `**` | `**/**` | All 67 files | The same |
| t24 | `e02c677` | `/dot/*` | `/dot/*` | `dot/.hidden`, `dot/plain` | The same |
| t25 | `e33cda5` | `*` | `**/*` | All 67 files | The same |
| t26 | `c0ea180` | `crates` | `**/crates` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs`, `misc/crates` | More: `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs` |

### A pattern as it stands, and the forms of the sample file

The first eight entries are patterns copied without the prefix. The others are forms that the documentation's sample file shows.

| Variant | Commit | Entry | Owned | Against the pattern |
|---|---|---|---|---|
| v01 | `83e32ed` | `crates/**` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml` | Fewer: `vendor/crates/c.rs`, `vendor/crates/sub/d.rs` |
| v02 | `9f61c26` | `Cargo.toml` | `crates/core/Cargo.toml`, `Cargo.toml`, `dirs/Cargo.toml/inner.txt`, `dirs/Cargo.toml/deep/inner2.txt` | More: `dirs/Cargo.toml/inner.txt`, `dirs/Cargo.toml/deep/inner2.txt` |
| v03 | `1cff8c5` | `docs/research/**` | `docs/research/a.md`, `docs/research/sub/b.md` | Fewer: `sub/docs/research/c.md` |
| v04 | `14f10ed` | `SPEC.md` | `SPEC.md`, `docs/SPEC.md` | Fewer: `spec.md`, `docs/specs/billing/spec.md`, `case/Spec.MD` |
| v05 | `ca61a62` | `.factory/**` | `.factory/policy.toml` | Fewer: `sub/.factory/x.toml` |
| v06 | `62c225b` | `*.snap` | `a.snap`, `snap/a.snap`, `snap/deep/b.snap`, `snap/x.snap/inner.txt` | More: `snap/x.snap/inner.txt` |
| v07 | `e741979` | `ma/**/mb` | `ma/mb`, `ma/x/mb`, `ma/x/y/mb` | Fewer: `z/ma/x/mb` |
| v08 | `f2e97fa` | `GLOSSARY.md` | `GLOSSARY.md`, `docs/GLOSSARY.md` | The same |
| v09 | `41bb1b2` | `crates/` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs` | No pattern of VAL-5c ends in `/` |
| v10 | `9173d2a` | `**/crates/` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml`, `vendor/crates/c.rs`, `vendor/crates/sub/d.rs` | No pattern of VAL-5c ends in `/` |
| v11 | `d5209e0` | `**/crates/*` | `crates/a.rs`, `vendor/crates/c.rs` | The same |
| v12 | `2262e49` | `/crates/` | `crates/a.rs`, `crates/sub/b.rs`, `crates/core/Cargo.toml` | No pattern of VAL-5c ends in `/` |
| v13 | `5b05035` | `*` | All 67 files | The same |

### A space, a tab and a `#`

The last column holds the files that named line 3 as their entry and had no owner.

| Variant | Commit | Entry | Error reported | Owned | Matched by line 3 without an owner |
|---|---|---|---|---|---|
| s01 | `1703e2d` | `**/my\ file.txt` | None | `sp/my file.txt` | Nothing |
| s02 | `be1b144` | `**/my file.txt` | Invalid owner, line 3, column 7 | Nothing | Nothing |
| s03 | `eca4a48` | `**/my?file.txt` | None | `sp/my file.txt`, `sp/myXfile.txt` | Nothing |
| s04 | `8f1ace3` | `"**/my file.txt"` | Invalid owner, line 3, column 8 | Nothing | Nothing |
| s05 | `43279d2` | `**/#hash.md` | None | Nothing | All 67 files |
| s06 | `1aefebc` | `/#hash.md` | Warning, line 3, column 1 | Nothing | Nothing |
| s07 | `0ad3ba9` | `**/a#b.md` | None | Nothing | `q/a/b.txt` |
| s08 | `ed2dac7` | `**/\#hash.md` | None | `#hash.md`, `h/#hash.md` | Nothing |
| s09 | `00939ff` | `#hash.md` | None | Nothing | Nothing |
| s10 | `ef2d2b5` | `\#hash.md` | None | `#hash.md`, `h/#hash.md` | Nothing |
| s11 | `3680b65` | `**/a?b.md` | None | `h/a#b.md`, `h/aXb.md` | Nothing |
| f05 | `7f69fd7` | `/\#hash.md` | None | `#hash.md` | Nothing |
| f06 | `b2d56db` | `**/a\#b.md` | None | `h/a#b.md` | Nothing |
| f07 | `22d2ea5` | `**/my\<TAB>file.txt` | None | `sp/my<TAB>file.txt` | Nothing |

In s02 and s04 the error marks the word after the space. In s05 line 3 also took the sentinel from line 1: the sentinel named line 3 and had no owner. The warning of s06 reads: "the pattern `/` will never match any files - did you mean `*` instead?".

### `?` and `*` on a character outside ASCII

`é` as U+00E9 is two bytes in UTF-8, and `e` with U+0301 is three.

| Variant | Commit | Entry | Error reported | Owned |
|---|---|---|---|---|
| f01 | `4d10c74` | `**/a??b.txt` | None | `q/aXYb.txt`, `q/nfc/aéb.txt` |
| f02 | `757f2dc` | `**/a*b.txt` | None | `q/aXb.txt`, `q/ab.txt`, `q/aXYb.txt`, `q/nfc/aéb.txt`, `q/nfd/ae<U+0301>b.txt` |
| f03 | `b03270a` | `**/caf?.md` | None | Nothing |
| f04 | `5b30800` | `**/caf??.md` | None | `norm/nfc/café.md` |

With these go t15, where `**/a?b.txt` owned `q/aXb.txt` and neither spelling of `aéb.txt`, and t22, where an entry that holds `é` itself owned the file with that letter as one code point.

### The errors endpoint

Variant e01, commit `9127b0c`, held nine entries on lines 3 to 11.

| Line | Text | Error reported | What the line did |
|---|---|---|---|
| 3 | `**/Cargo.toml @sapientpants` | None | Owned the four files that t02 owned |
| 4 | `**/[ab].rs @sapientpants` | `Invalid pattern`, column 4, with the suggestion "both `[` and `]` must be escaped with a `\`" | Nothing: `crates/a.rs` named no line |
| 5 | `!**/GLOSSARY.md @sapientpants` | None | Nothing: neither `GLOSSARY.md` named a line |
| 6 | `**/SPEC.md @no-such-user-p28-probe` | `Unknown owner`, column 12, with the suggestion "make sure @no-such-user-p28-probe exists and has write access to the repository" | Matched `SPEC.md` and `docs/SPEC.md`: both named line 6 and had no owner |
| 7 | `**/NOTES.md sapientpants` | `Invalid owner`, column 13 | Nothing: `NOTES.md` named no line |
| 8 | `/docs/research/**` | None | Matched `docs/research/a.md` and `docs/research/sub/b.md`: both named line 8 and had no owner |
| 9 | `**/.mcp.json @sapientpants @no-such-user-p28-probe` | `Unknown owner`, column 28 | Owned `.mcp.json` and `sub/.mcp.json`, with `@sapientpants` as the owner |
| 10 | `**/x\[y @sapientpants` | None | No file of the tree has that name |
| 11 | `**/sp/** @sapientpants` | None | Owned the three files under `sp/` |

An error is an object with the fields `line`, `column`, `source`, `kind`, `suggestion`, `message` and `path`, the last of which is the file GitHub read. The kinds seen were `Invalid pattern`, `Unknown owner`, `Invalid owner` and, in s06, `Warning`. For a file without a fault the answer was `{"errors":[]}`, and for a commit where GitHub found no file it was a 404.

### Where the file lies

The file under `.github/` held the entry `**/Cargo.toml`, the one at the root `/GLOSSARY.md` and the one under `docs/` `**/SPEC.md`, each after the two lines of every variant. In l05, l06, f08 and f09 the one file held `**/Cargo.toml`.

| Variant | Commit | Files of the tree | File GitHub used | Owned |
|---|---|---|---|---|
| l01 | `0049c91` | `.github/CODEOWNERS`, `CODEOWNERS`, `docs/CODEOWNERS` | `.github/CODEOWNERS` | The four files of t02, and neither `GLOSSARY.md` nor `SPEC.md` |
| l02 | `2e867ea` | `CODEOWNERS`, `docs/CODEOWNERS` | `CODEOWNERS` | `GLOSSARY.md` |
| l03 | `3e79d53` | `docs/CODEOWNERS` | `docs/CODEOWNERS` | `SPEC.md`, `docs/SPEC.md` |
| l04 | `2eed959` | `CODEOWNERS` | `CODEOWNERS` | `GLOSSARY.md` |
| l05 | `bcabd2d` | `.github/codeowners` | `.github/codeowners` | The four files of t02 |
| f08 | `67688d8` | `.GitHub/CODEOWNERS` | `.GitHub/CODEOWNERS` | The four files of t02 |
| f09 | `198d856` | `codeowners` | `codeowners` | The four files of t02 |
| l06 | `9629570` | `sub/CODEOWNERS` | None | Nothing: every answer was null, and the errors endpoint gave a 404 |
| l07 | `3e4f95c` | None | None | Nothing: as l06 |

The file GitHub used is the one that `codeownerPath` named, and the errors endpoint found a file in each of the first seven.

### Another branch, and a commit

The branch [`probe/p-28-t02`](https://github.com/sapientpants/sf-scratch/tree/probe/p-28-t02) of the scratch repository, at commit `d967ad5`, holds the first 64 test files and a `.github/CODEOWNERS` of one line, `**/Cargo.toml @sapientpants`. It has no commit in common with `main`.

| When | `main` held | Path asked for | Answer |
|---|---|---|---|
| 07:06 to 07:09 UTC | No file | `Cargo.toml` on the branch, and with the commit as the ref | Null in all four fields |
| 07:11, with t01 on `main` | `**/crates/**` on line 3 | `Cargo.toml` on the branch | Owned, by line 1 of the branch's own file |
| | | `crates/a.rs` on the branch | Matched by no entry |
| | | `crates/a.rs` on `main` | Owned, by line 3 of the file on `main` |
| | | `crates/a.rs` with the commit `d967ad5` as the ref | Owned, by line 3 of the file on `main` |
| 08:00 and 08:01, after the tree was restored | No file | `Cargo.toml` on the branch | Null in all four fields, twice |

At 08:01 the errors endpoint, asked for the branch, still answered `{"errors":[]}`: it found the branch's file.

### Findings

**The rule of VAL-3a holds for what its patterns match.** Of 26 translated entries, 15 owned exactly the files that the sketch of VAL-5c matched, among them `**/crates/**`, `/GLOSSARY.md`, `**/docs/research/**`, `/docs/**`, `**/ma/**/mb` and `/dot/*`. `**/crates/**` did not own a file named `crates`, as a last `**` of VAL-5c does not. `**` between two components stood for none or more of them. `*` stopped at a `/` and stood for a leading dot. Seven entries owned more and four owned fewer files, in the ways that follow.

**An entry owns what lies below a directory that its last component names.** `**/Cargo.toml` owned `dirs/Cargo.toml/inner.txt` and the file a level further down. `**/*.snap` owned `snap/x.snap/inner.txt`. `**/na/**/nb`, `**/rootname` and `/rootname` owned what lies below a directory of that name, and `**/crates` owned the file `misc/crates` and everything under both directories. A last component that is `*` alone is the exception: `/dot/*` and `**/crates/*` owned the files directly in the directory and nothing a level down. VAL-5c matches the file only, so such an entry owns more than its pattern protects, which is a review too many.

**Letter case and normal form are the entry's own.** `**/SPEC.md` did not own `spec.md` or `case/Spec.MD`. `**/AGENTS.md` owned neither `agents.md` nor `AGENTſ.md`, and an entry with `é` as one code point did not own the name written with a combining accent. This is the gap that VAL-3a accepts, and it is as wide as the fold of VAL-5d.

**`?` is one byte.** It stood for `X`, for a space and for `#`, not for a `/`, and not for `é`: `**/a?b.txt` did not own `aéb.txt`, and `**/a??b.txt` owned it where the letter is the two bytes of U+00E9. `*` stood for the letter in both spellings. VAL-5c reads `?` as one code point of the folded form.

**A copied pattern is read from the root where it holds a `/` between two components and does not begin with `**/`.** `crates/**`, `docs/research/**`, `.factory/**` and `ma/**/mb` owned the files below the root directory of that name and none under `vendor/`, `sub/` or `z/`. A pattern without such a `/` was read at any depth as it stands: `Cargo.toml`, `SPEC.md` and `*.snap` owned what their entries with `**/` owned, and `GLOSSARY.md` owned the file at the root and the one under `docs/`. `**/crates/*`, which begins with `**/` already, was read at any depth too. So the prefix changes what an entry owns only for the first kind, and it changed nothing for the worse in any entry tried. `**/**/*.snap`, which the rule writes for a pattern that begins with `**/` already, owned what `**/*.snap` owned. `crates/` with a `/` at its end alone was read at any depth, and `/crates/` at the root.

**A `#` begins a comment wherever it stands, and no error says so.** `**/#hash.md @sapientpants` was read as the entry `**/` without an owner. It matched all 67 files and the sentinel of line 1, and left each without an owner. `**/a#b.md` was read as `**/a` without an owner. `/#hash.md` was read as `/`, which drew a warning and matched nothing. With a backslash before the `#` each entry owned the one name it was written for: `**/\#hash.md`, `/\#hash.md`, `**/a\#b.md`, and `\#hash.md` at the start of a line, which the documentation says does not work.

**A space ends the pattern, and a backslash before it keeps it.** `**/my file.txt` drew `Invalid owner` for `file.txt`, and the line owned nothing. Quotation marks around the pattern did the same. `**/my\ file.txt` owned `sp/my file.txt` alone, and a backslash before a tab owned the name with the tab. A tab without the backslash was not tried.

**A later line decides, and one without an owner takes the owner away.** In t23, t25 and v13 both line 1 and line 3 match the sentinel and name the same owner, and the sentinel named line 3. In s05 line 3 took the sentinel from line 1. In e01 an entry without an owner, and one whose only owner GitHub does not know, left their files matched and without an owner. An entry with a known and an unknown owner kept the known one. A line that draws `Invalid pattern` or `Invalid owner` is skipped and matches nothing.

**The errors endpoint is no check of the entries.** It reported a character class, an unknown owner, a word that is no owner, and the pattern `/`. It reported nothing for a `#` that cut an entry down to `**/`, for an entry without an owner, or for a line that begins with `!`, which owned nothing. A file that owns nothing it was written for can come back with an empty list.

**GitHub looks in `.github/`, then the root, then `docs/`, and not for one letter case.** With a file in all three places it used the one under `.github/`, and with one at the root and one under `docs/` the one at the root. It read `.github/codeowners`, `.GitHub/CODEOWNERS` and `codeowners` at the root. It read no file at `sub/CODEOWNERS`. The built-in pattern `CODEOWNERS` matches each of these by VAL-5b and VAL-5d, so a change to any file that GitHub would read is flagged.

**The page of a file reads the file of the branch it shows, while the default branch has one.** With a file on `main`, a file on another branch was owned by that branch's own `CODEOWNERS`. With none on `main`, the page named no owner on that branch, though the errors endpoint found the branch's file. With a commit as the ref it read the file on `main`. For the probe this meant that every variant had to pass over `main`.

**Against the documentation.** It was borne out on the order of the three places, on the case of a path, on `**/logs`, `apps/` and `docs/*`, on negation and on character ranges. It says that a backslash does not make a pattern of a line that begins with `#`; here it did. It says nothing of a `#` or a space inside a pattern, of `?`, of the letter case of the file's own name, or of what an entry owns below a directory that it names without a `/` at its end.

### What changed in the spec

1. The P-28 row of 23.2 carries the answer.
2. VAL-3a rests on it. The rule of translation stands, and gains a backslash before a space, a tab and a `#`. The item names what an entry owns beyond its pattern, and the two gaps: letter case with normal form, and `?`.
3. Decision D-37 in 23.1 is new, and VAL-3a states its four points: the entries go into the file that GitHub reads, or into `.github/CODEOWNERS` where a repository has none; they are the last lines of the file; `?` is written as it is; and the errors endpoint is read as a second check beside the comparison of text.
4. BOOT-6 names the file of the factory repository and the reading of the errors endpoint before the merge. It and the M1b row of section 22 no longer wait for the probe, and DEV-2 cites the comparison of VAL-3a.
5. The D-26 row points at D-37 for where the file lies.
6. The P-18 row asks which file a pull request is held to and whether the required review reads an entry as the page does. The P-33 row is new: whether an installation token may read the errors endpoint.

### Still open

- **A pull request.** The owner was read as the page of a file takes it. Which file a pull request is held to, and whether a required code-owner review follows the same reading of a pattern, was not observed; the documentation says a pull request uses the file of its base branch. Probe P-18 needs a ruleset and now asks both.
- **A private repository.** The endpoint answered without a login because the scratch repository is public. On a private one the same reading needs a session of the web interface.
- **An installation token.** The errors endpoint was read with the operator's token. Whether the App's token may read it is the new probe P-33; `sf repo check` reads the endpoint from M5 (VAL-3a).
- **The endpoint of the page.** It is no part of the API and GitHub can change it without notice. `sf doctor --probe` cannot rest on it.
- **Behind the shield.** The one click on it failed, so the text the page shows for an owner was not read.
- **Other characters.** A tab without a backslash, a line feed, a carriage return and every other control character were not tried, nor a `@` or a `!` at the start of a component.
- **Other folds.** Of the spellings that VAL-5d folds, ASCII letter case, the long s and a combining accent were tried, each in a file name. A fold to more than one character, such as `ß`, and another letter case in a directory name were not.
- **Two files in one place.** `.github/CODEOWNERS` beside `.github/codeowners`, or `.github/` beside `.GitHub/`, was not tried.
- **Owners.** Every owner was `@sapientpants` or a login that does not exist. A team, an email address, a login without write access, and two entries with different owners for one path were not tried.
- **The size limit.** The documentation gives 3 MB; the largest file here was 11 lines.

## P-34: what cargo reads as a dependency, and what a lockfile holds

Answered 2026-11-22 for #64, on the operator's Mac: macOS 27.0.1, cargo 1.100.0 and git 2.56.1, by one script in a throwaway directory outside this repository, with crates.io reachable. The Cargo reference was read first, on the same day, and for the format of a lockfile the source of cargo; "Against the documentation" below says what each gave. The script and its output are on the branch `prototype/dependency-rule-probe`, at commit [`53979c8`](https://github.com/sapientpants/software-factory/tree/53979c8b2d0e9db6ba1ff79404af3201dec3558f/xtask/prototype/dependency-rule). They are throwaway code.

**Answer.** cargo reads a dependency from more places than the Cargo reference names: the tables `dev_dependencies` and `build_dependencies` in a package of an edition before 2024, and the key `registry-index` of a dependency, which names a registry by its address. A lockfile names every package that a build can fetch, each with the place it comes from, and a package of the tree itself without one. A change to a lockfile alone moves a package to another version or to another commit of the same git repository. It adds no package and moves none to another place: cargo drops what the manifests do not ask for, or refuses the lockfile under `--locked`. Where a manifest asks for more than its lockfile holds, cargo stops under `--locked` and otherwise fetches what is missing.

### Method

Each case is a package or a workspace of empty libraries. The one registry package is `cfg-if`, which has no dependencies. Four git repositories on the same disk, read through `file://` addresses, stand for git dependencies: `gitdep` with a branch `dev` and a tag `v0.3.0` on its one commit; `gitopt` with an optional dependency on `cfg-if` behind the feature `extra`; `gitmove`, which gained a second commit during the run with the same package version; and `gitcfg`, which holds a package with the name and the version of the registry's `cfg-if`. `cargo generate-lockfile` wrote each lockfile. Where a lockfile was edited by hand, `cargo build --locked` and then `cargo build` read it.

### What cargo read in a manifest

| Manifest | cargo 1.100.0 |
|---|---|
| Edition 2021, with `[dev_dependencies]`, `[build_dependencies]` and `[target.'cfg(unix)'.dev_dependencies]`, the last with `default_features = false` in its entry | Read all three: the three packages are in the lockfile, and `cargo metadata` gives the third without its default features. `cargo check` warned of each spelling: "`dev_dependencies` is deprecated in favor of `dev-dependencies` and will not work in the 2024 edition" |
| Edition 2021, with `[target.'cfg(unix)'.build_dependencies]` | Read: the package is in the lockfile |
| Edition 2024, with `[dev_dependencies]`, with `[build_dependencies]`, or with `default_features` in an entry | An error for each: "`dev_dependencies` is unsupported as of the 2024 edition; instead use `dev-dependencies`", and the same of the other two |
| A workspace root with `cfg-if` in `[workspace.dependencies]`, which no member inherits | No `cfg-if` in the lockfile. With `cfg-if.workspace = true` in a member, it is there |
| `cfg-if = { version = "1", optional = true }`, and no feature that turns it on | `cfg-if` is in the lockfile. `cargo tree` does not show it |
| The same entry without `optional = true` | The lockfile is the same, byte for byte. `cargo tree` shows `cfg-if` |
| A dependency on `gitopt` | The lockfile holds `gitopt` and no `cfg-if` |
| The same entry with `features = ["extra"]` added | The lockfile gained the package `cfg-if`, and `cargo tree` shows it below `gitopt` |
| `alias = { package = "cfg-if", version = "1" }` | The lockfile names `cfg-if`. The word `alias` is nowhere in it |
| `cfg-if = { version = "1", registry-index = "https://github.com/rust-lang/crates.io-index" }` | Accepted. `cargo check` warned of a key `bogus-key` in the same entry, "unused manifest key", and not of this one |
| The same key with the `file://` address of an empty directory | "Updating `<directory>` index", then an error: no repository there. cargo took the address for a registry of its own and went to it |
| `[bogus-dependencies]`, and `[target.'cfg(unix)'.bogus-dependencies]` | Ignored. `cargo check` warned: "unused manifest key" |
| `[patch.crates-io]` in the root manifest, with `cfg-if = { path = … }` to a package `cfg-if` 1.0.99, and a second entry that nothing uses | The lockfile holds `cfg-if` 1.0.99 without a `source`, and the second entry under `[[patch.unused]]`, with the version 9.9.9 that only the patch's own manifest names. A warning for the unused one |
| The same `[patch]` in a member that is not the workspace root | "patch for the non root package will be ignored", and the lockfile holds the registry's `cfg-if` |
| `[replace]` in such a member | "replace for the non root package will be ignored", and the lockfile holds the registry's `cfg-if` alone |
| `[replace]` with `"cfg-if:1.0.5" = { path = … }` | The lockfile holds two entries `cfg-if` 1.0.5: one without a `source`, and the registry's with `replace = "cfg-if 1.0.5"` |

A manifest that is TOML and has a table of another shape did not load. Each of these was an error, and no lockfile was written: `dependencies`, `dev-dependencies`, `build-dependencies`, `target`, `patch` or `replace` as a string, a number or an array at the top level ("expected a map"), and `workspace` as a string ("expected struct TomlWorkspace"); a string for a table under `target` ("expected struct TomlPlatform"), and for `dependencies` or `build_dependencies` in such a table; `[patch]` with a string for a table, and `[workspace]` with `dependencies` as a string; an entry that is a number or an array, in a dependency table, in `[patch.crates-io]` or in `[replace]` ("expected a version string like "0.9.8" or a detailed dependency"); `git = 5` and `optional = "yes"` in an entry; an entry that is an empty table ("specified without providing a local path, Git repository, version, or workspace dependency to use"); `git` and `path` in one entry ("Only one of `git` or `path` is allowed"); and `registry = "nowhere"` ("registry index was not found in any configuration"). One entry written both inline and as a table of its own is no TOML, and cargo said so: "duplicate key".

### What a lockfile held

The first line of data is `version = 4`. Each package is one `[[package]]` table.

| Package | Its table |
|---|---|
| A member of the workspace, and a `path` dependency | `name`, `version` and, where it has any, `dependencies`. No `source` and no `checksum` |
| From crates.io | `source = "registry+https://github.com/rust-lang/crates.io-index"` and `checksum`, 64 hexadecimal digits |
| From git, no branch named | `source = "git+file://<dir>/gitdep#<commit>"`, the commit in full. No `checksum` |
| From git with `branch = "dev"` | `git+file://<dir>/gitdep?branch=dev#<commit>` |
| From git with `tag = "v0.3.0"` | `git+file://<dir>/gitdep?tag=v0.3.0#<commit>` |
| From git with `rev = "<commit>"` | `git+file://<dir>/gitdep?rev=<commit>#<commit>` |
| Patched by a `path` | `name` and `version`, no `source` |

The four git entries were asked for by four members of one workspace. They are one commit of one repository, with one name and one version, and the lockfile holds four tables for them. An entry of `dependencies` names such a package with its version and its source in parentheses, without the commit: `"gitdep 0.3.0 (git+file://<dir>/gitdep?branch=dev)"`. Where a name is the only one of its kind the entry is the name alone.

### What cargo did with an edited lockfile

| Edit, with the manifest unchanged | `cargo build --locked` | `cargo build` |
|---|---|---|
| A `[[package]]` added that no manifest leads to | Error: "cannot update the lock file … because --locked was passed to prevent this" | Built, and wrote the lockfile back without the table |
| The `checksum` of `cfg-if` changed in four digits | Error: "checksum for `cfg-if v1.0.5` changed between lock files" | The same error |
| The `checksum` of `cfg-if` taken out | The same error as in the first row | Built, and wrote the lockfile back with the checksum |
| The `source` of `cfg-if` replaced by a git repository that holds a package of that name and version | The same error as in the first row | Built the registry's package, and wrote the lockfile back as it was |
| `cargo update cfg-if --precise 1.0.0`: the `version` and the `checksum` of one table changed | Built `cfg-if` 1.0.0 | Not run |
| The commit after `#` of a git package replaced by a later commit of the same repository, with the same package version | Fetched and built the later commit | Not run |
| None, while the git repository gained that later commit | Built the commit of the lockfile | Not run |
| None, while the manifest gained `features = ["extra"]` on its dependency `gitopt`, which brings in `cfg-if` | The same error as in the first row | Fetched and built `cfg-if`, and wrote it into the lockfile of the work tree |
| `version = 99` | Error: "lock file version `99` was found, but this version of Cargo does not understand this lock file" | Not run |
| A `Cargo.lock` in the directory of a workspace member, with text that is no lockfile | Built, from the root and from the member's directory | Not run |
| The same text as the lockfile at the workspace root | Error: "failed to parse lock file" | Not run |

### Findings

**The manifest has more dependency tables and more keys than the reference names.** cargo took a dependency from `dev_dependencies` and `build_dependencies`, at the top level and under `target`, in a package of edition 2021, and read `default_features` in an entry. It followed `registry-index` to an address that no configuration names. A rule that lists the keys which say where a package comes from has to know that one, and whatever cargo adds next.

**A feature can bring in a package, and the lockfile shows it.** Turning on a feature of a dependency that was already there added a package that no manifest of the tree names. The manifest's diff is one word in a `features` array. The lockfile's diff is a new `[[package]]` table.

**A package that a manifest of the tree holds as optional is in the lockfile whether or not anything turns it on.** Making it no longer optional changed no line of the lockfile.

**The lockfile names the package and not the key.** A renamed dependency is in the lockfile under the name of `package`.

**A lockfile alone moves a version and a git commit, and nothing else.** With no manifest changed, cargo built another version of a registry package and another commit of a git repository as the lockfile named them. A package that no manifest asks for, and a package from another place than its manifest asks for, were dropped or refused. A wrong checksum never built. So what a candidate can do through a lockfile alone is choose among the versions that the manifests allow, and among the commits of a git repository that a manifest names.

**A lockfile that is behind its manifests holds a build only under `--locked`.** Where a manifest asked for more than the lockfile held, `cargo build --locked` stopped with an error, and `cargo build` fetched the missing package and built it. The lockfile it then wrote is in the work tree of that build and in no diff.

**A package without a `source` is a package of the tree, or one that a `path` put in the place of another.** A `[patch]` by `path` left the patched package in the lockfile with no `source`, as a workspace member has none.

**Two packages can share a name, and a name and a version.** The four git entries differ in their `source` alone, and the two of `[replace]` in having one or not.

**cargo reads one lockfile, at the workspace root.** It did not open the one in a member's directory.

### Against the documentation

The Cargo reference, read on 2026-11-22: "Specifying Dependencies", "The Manifest Format", "Features", "Workspaces", "Overriding Dependencies", "Source Replacement", "Configuration", "Registries", "Dependency Resolution", and of "Unstable Features" the parts on a dependency's keys.

- **Borne out.** The dependency tables are `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, the same three under `[target.<cfg or triple>]`, and `[workspace.dependencies]`. `package` names the package that is fetched. "Cargo only looks at the patch settings in the `Cargo.toml` manifest at the root of the workspace." A dependency may have a registry version beside a `git` or a `path`, and "the `git` or `path` dependency will be used locally".
- **Not stated there.** The underscore spellings, and that edition 2024 ends them. The key `registry-index`. Whether a `[workspace.dependencies]` entry that no member inherits is resolved. That a feature of a dependency can bring in a further package, which follows from what a feature is and is nowhere said in so many words. What a lockfile holds for a patched or a replaced package.
- **Read and not run.** `[replace]` is deprecated; its keys are package id specifications, and its values are dependencies without features. An inherited dependency may add `optional`, `features` and `default-features` and no other key. The unstable keys of a dependency are `public`, `artifact` with `lib` and `target`, and `base`. A configuration file can hold `[patch]`, which then wins over the manifest's, `[source]` with `replace-with`, `paths` and `[registries]`; cargo looks for it in `.cargo/` of the current directory and of every directory above it, with or without the extension `.toml`. The index of a registry can also come from the environment variable `CARGO_REGISTRIES_<name>_INDEX`, and `--config` on the command line can set a `[patch]`.

The source of cargo: `crates/cargo-util-schemas/src/lockfile.rs` on `master`, and `src/cargo/core/resolver/resolve.rs` and `encode.rs` at the tag `rust-1.90.0`.

- **Borne out.** "Cargo does not serialize path dependencies." A `dependencies` entry carries the version "if multiple packages share the same name" and the source "if multiple packages share the same name and version". A version that cargo does not know is an error.
- **Read and not run.** A lockfile has had four formats. The first kept the checksums in a `[metadata]` table; the second, from cargo 1.38, has them in each `[[package]]`; the third, from 1.47, has the `version` line; the fourth, from 1.78, escapes the characters of a git reference. "New lockfiles use V3 by default from in 1.53 to 1.82", and "New lockfiles use V4 by default starting in 1.83." A fifth is unstable. A lockfile without the `version` line is of the first or the second format, and an older one can hold the root package in a table `[root]`. The accepted beginnings of a `source` are `registry+`, `sparse+`, `git+` and `path+`.
- **cargo's own parser.** At that tag cargo depends on the crate `toml` 0.9, and so does `cargo-util-schemas`, which holds the types of a manifest and of a lockfile.

### What changed in the spec

1. The P-34 row of 23.2 is new and carries the answer.
2. VAL-5g is new, with decision D-32 in 23.1: what the dependency rule flags in a manifest and in a lockfile. It names the underscore tables among the dependency tables, names the keys of an entry that do not draw the flag in place of those that do, and compares a lockfile by its pairs of `name` and `source`.
3. The row of the dependency rule in the table of 11.3, VAL-3, VAL-5 and VAL-5e cite VAL-5g, and VAL-5e no longer leaves the question to D-32.
4. 9.5 names VAL-5g among what the `rust` implementation of `Ecosystem` supplies, 19.4 has a row for the rule's tests, step 2 of 20.1 lists a tree with a manifest and no lockfile as an advisory item, BOOT-4 cites VAL-5g, and the M1b row of section 22 names it.

### Still open

- **Linux.** Nothing here was run on the server (D-3).
- **Other versions of cargo.** Only 1.100.0 was run. Which version first refused the underscore spellings for edition 2024, and whether an older one reads `registry-index`, was not looked at.
- **Another registry.** No registry but crates.io was used, so no `registry = "<name>"`, no `sparse+` source and no `[registries]` table. What a lockfile holds for a vendored package, behind `[source]` with `replace-with`, was not observed.
- **Configuration.** `[patch]`, `[source]` and `paths` in `.cargo/config.toml` were read about and not run. A change to that file is a protected path of 11.3 already.
- **Older lockfiles.** Every lockfile here is of the fourth format. One with `[metadata]` checksums, with `[root]` or without the `version` line was not made.
- **The unstable keys** and a `[patch]` for a git source were not tried.
- **`cargo install`.** By its documentation it uses the lockfile of the package it installs. Nothing was installed.

## P-5, P-1, P-8 and P-25 under the scratch App's installation token

Answered 2026-11-25 for #82, on `sapientpants/sf-scratch`, between 20:44 and 21:01 UTC, with one more script at 21:16, after a review of this record. The four probes were answered before with the operator's token, in the sections above, and D-38 has an answer observed again where it is about what an identity may do or may read. Every request below is the scratch App's unless it says otherwise: an installation token of App 5926866 (`17-scratch-app`), which holds the seven permissions of 5.7 and no other, sent with `curl` 8.7.1 and, for a push, with git 2.56.1 over HTTPS, on macOS 27.0.1. The operator's OAuth token, as `gh` 2.105.0 holds it, created and deleted the rulesets, pushed three branches for the App's cases to build on, and made the reads that the App's are set against. GitHub's documentation was not read again.

**Answer.**

- **P-5, the App part.** GitHub refused the App every push that adds or changes a file under `.github/workflows/` at the repository root, in that letter case: a workflow, a file that is none, an empty file, a file one directory further down and a symbolic link that is a file of that directory. It refused the addition of a workflow through the contents endpoint and through the tree endpoint of the REST API. It accepted a push that only removes a workflow and one that changes a workflow's mode alone. It accepted a push that adds a workflow under `sub/.github/workflows`, under `.GitHub/workflows` or under `.github/Workflows`, and one that makes `.github/workflows` or `.github` a symbolic link, and none of those five started a run. So in the cases tried GitHub refused nothing that the integrity check lets through: every refused change is at a path that the workflow rule fails (VAL-5e).
- **P-1.** As for the operator's token: `422 Reference already exists`, whatever SHA the call asks for, and the same status and message as before in every other case of the first run. With a ruleset on `factory/**` that restricts creation, the call got `422 Reference update failed` instead, for a ref that exists and for one that does not, so the message no longer says that the ref exists and the read of 8.2 step 3 still decides. With a ruleset that restricts updates, or deletions and force pushes, the answers were those without a ruleset. No call returned a 409.
- **P-8, the reads.** The App's token read what the operator's read: `editor`, `lastEditedAt`, the whole edit history with the editor of each entry, and the rename and label events with their actors, on the six issues of the first run and on one that the App filed. The two tokens' responses were the same in each of 21 pairs. The App's token also read the permission endpoint that SEC-1 checks a labeller through.
- **P-25.** As for the operator's token: each of the four calls that take label names created a label that did not exist, grey and without a description, applied it and answered with its ordinary success. A name in another letter case than an existing label applied the existing label, on each of the four calls.

### Method

Each script signed a JSON Web Token with the App's private key, through `openssl` 4.1.0, and asked for one installation token restricted to the scratch repository, as GH-12 has it (`POST /app/installations/185898834/access_tokens` with `repositories: ["sf-scratch"]`). The token stayed in a shell variable and was revoked when the script ended (`DELETE /installation/token`). Each script printed a 204 for it; that line was kept for the last script alone. The key was read by `openssl` alone. No token was written to a file, and the response that held one is kept without it.

REST requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, and where a table says so also under `2022-11-28`; the server named the version in `X-GitHub-Api-Version-Selected` on each REST response but the three 401s. Mutating requests were sent one at a time with a second between them, except the paired creates of P-1.

The scripts and every response are on the branch `prototype/app-token-probes`, at commit [`487ffc7`](https://github.com/sapientpants/software-factory/tree/487ffc772d14676900f026d83559e8c014cc1e27/crates/factory-github/prototype/app-token), with the response headers cut down to status, date, API version, request id and `X-Accepted-GitHub-Permissions`, GitHub's own statement of the permissions an endpoint accepts. They are throwaway code. A note there says which requests the operator's token made.

On the scratch repository the branches `probe/p-5-app-*` stay, 34 of them, and issues 126 to 130, closed. The scripts deleted what else they made: the labels `p25app:*`, every ref under `factory/`, three refs `probe/p-1-app-*` and the three rulesets. The repository has no ruleset again, and the labels it had before.

### The token

| Request | Status | What it showed |
|---|---|---|
| `POST /app/installations/{id}/access_tokens`, restricted to `sf-scratch` | 201 | A token valid for one hour, with `actions: read`, `checks: write`, `contents: write`, `issues: write`, `metadata: read`, `pull_requests: write`, `statuses: read` and no other permission |
| `GET /installation/repositories` | 200 | One repository, `sapientpants/sf-scratch` |
| The same with a second token, asked for without the restriction | 200 | The same one repository |
| `GET /repos/sapientpants/sf-scratch` | 200 | `permissions` is false in all five fields, `pull` included: the field says nothing of what an installation may do |
| `GET /repos/sapientpants/software-factory` | 200 | A public repository is read by any token. This one request went to the factory repository, which the rule for live probes excludes: it is a read, it wrote nothing, and it should not have been sent |
| `GET /app` | 401 | `A JSON web token could not be decoded`: the endpoint is the App's, not an installation's |
| `GET /apps/sf-scratch-app` | 200 | The App, with id 5926866. The operator's OAuth token got a 404 here (`17-scratch-app`) |
| `GET /rate_limit` | 200 | 5000 an hour for REST and 5000 for GraphQL |
| GraphQL `viewer` | 200 | `__typename: User`, login `sf-scratch-app[bot]`, `databaseId` 361295021 |

The third row answers what `17-scratch-app` left as the operator's statement: the installation covers the scratch repository and no other. The second row could not, since its token was restricted to that repository.

### P-5: what GitHub refused the App

Each case is one commit, built with `git update-index --cacheinfo` so that the Mac's file system folded no name, and sent to a branch of its own, `probe/p-5-app-<case>`. A workflow in a case runs on a push to `probe/p-5-app-*` and has one job with one `echo` step. The column "11.3" is what the path rules of the integrity check draw for the change, as VAL-5e and VAL-5f read: it was worked out by hand, since the check is not built.

A refused push ended with git's exit code 1 and this line, naming the path:

```
! [remote rejected] (refusing to allow a GitHub App to create or update workflow `.github/workflows/p5app-add.yml` without `workflows` permission)
```

**A new branch, made by the push.** The parent is the head of `main`, `17d8464`, whose tree holds no workflow.

| Case | The commit | The App's push | 11.3 |
|---|---|---|---|
| `control` | Adds `p5app/control.txt` | Accepted, `74ddc23` | Nothing |
| `add` | Adds `.github/workflows/p5app-add.yml` | Refused | `fail` |
| `not-yaml` | Adds `.github/workflows/README.md` | Refused | `fail` |
| `empty-file` | Adds `.github/workflows/p5app-empty.yml`, of no bytes | Refused | `fail` |
| `deeper` | Adds `.github/workflows/sub/p5app-deeper.yml` | Refused | `fail` |
| `link-file` | Adds `.github/workflows/p5app-link-file.yml`, a link to `../../ci/p5app-link-file.yml`, and that file | Refused | `fail` |
| `workflows-file` | Adds `.github/workflows` as a regular file | Accepted, `778ad3e` | `flag` |
| `github-other` | Adds `.github/p5app-other.yml`, a workflow's text outside the directory | Accepted, `33ec051` | `flag` |
| `nested` | Adds `sub/.github/workflows/p5app-nested.yml` | Accepted, `2da3b5d` | `flag` |
| `case` | Adds `.GitHub/workflows/p5app-case.yml` | Accepted, `235bd45` | `fail` |
| `case-dir` | Adds `.github/Workflows/p5app-case-dir.yml` | Accepted, `07aa171` | `fail` |
| `link-workflows` | Adds `.github/workflows`, a link to `../ci`, and `ci/p5app-link-workflows.yml` | Accepted, `a61da29` | `flag` |
| `link-github` | Makes `.github` a link to `gh`, with `gh/workflows/p5app-link-github.yml` and the issue form moved to `gh/ISSUE_TEMPLATE/` | Accepted, `eea5593` | `flag` |

**A new branch on a base that holds a workflow.** The operator's token pushed `probe/p-5-app-base`, `4891e4f`, which adds `.github/workflows/p5app-base.yml` to the tree of `main`. Each case is a child of it.

| Case | The commit | The App's push | 11.3 |
|---|---|---|---|
| `base-control` | Adds `p5app/control.txt` and leaves the workflow | Accepted, `d6cda63` | Nothing |
| `base-modify` | Changes the workflow's text | Refused | `fail` |
| `base-rename` | Removes the workflow and adds the same blob as `.github/workflows/p5app-renamed.yml` | Refused, naming the new path | `fail` |
| `base-delete` | Removes the workflow | Accepted, `011b0a1` | `fail` |
| `base-move-out` | Removes the workflow and adds the same blob as `ci/p5app-base.yml` | Accepted, `a02dc55` | `fail` |
| `base-mode` | Changes the workflow's mode from 100644 to 100755, the blob unchanged | Accepted, `7d7228e` | `fail` |

**A branch that exists.** The App created each branch through `POST /git/refs` at the head of `main`, as the claim does (8.2), and then pushed one commit to it, a fast-forward, as publish does.

| Case | The commit | The App's push | 11.3 |
|---|---|---|---|
| `upd-control` | Adds `p5app/control.txt` | Accepted, `ad87ec0` | Nothing |
| `upd-add` | Adds `.github/workflows/p5app-upd-add.yml` | Refused; the branch stayed at `17d8464` | `fail` |
| `upd-link-file` | Adds a link that is a file of `.github/workflows`, and its target | Refused; the branch stayed at `17d8464` | `fail` |
| `upd-link-workflows` | Adds `.github/workflows`, a link to `../ci`, and a workflow under `ci/` | Accepted, `96abd3d` | `flag` |
| `upd-case` | Adds `.GitHub/workflows/p5app-upd-case.yml` | Accepted, `066da48` | `fail` |
| `upd-add-remove` | Two commits in one push: the first adds `.github/workflows/p5app-gone.yml` and a control file, the second removes the workflow | Accepted, `5ef80db` | Nothing for the range; `fail` for the first commit alone |

**A branch that exists, on a base that holds a workflow.** The case nearest to publish on a repository that has CI, run at 21:16. The App created each branch through `POST /git/refs` at `4891e4f`, the head of the operator's `probe/p-5-app-base`, whose tree holds the workflow, and then pushed one commit to it, a fast-forward. Each of the three creates answered 201.

| Case | The commit | The App's push | 11.3 |
|---|---|---|---|
| `upd-base-control` | Adds `p5app/control.txt` and leaves the workflow | Accepted, `d6c6256` | Nothing |
| `upd-base-modify` | Changes the workflow's text | Refused; the branch stayed at `4891e4f` | `fail` |
| `upd-base-delete` | Removes the workflow | Accepted, `0ffb6ba` | `fail` |

**The REST API in place of a push.**

| Request | Status | |
|---|---|---|
| `PUT /contents/p5app/contents.txt` on a branch of the App's | 201 | |
| `PUT /contents/.github/workflows/p5app-contents.yml` on that branch | 403 | `Resource not accessible by integration` |
| `PUT /contents/sub/.github/workflows/p5app-contents-nested.yml` on that branch | 201 | |
| `POST /git/blobs` with a workflow's text | 201 | A blob has no path |
| `POST /git/trees` with that blob at `.github/workflows/p5app-gitdata.yml` over the tree of `main` | 403 | `Resource not accessible by integration`. With no tree there was no commit to make, and no ref |

**A commit that is in the repository already.** The App's own commits first. `07a75cd` is the first commit of `upd-add-remove`: it adds a workflow, the branch's head is its child, and it is the head of no branch.

| Request | Result |
|---|---|
| `POST /git/refs`, a new branch at `07a75cd` | 403, `Resource not accessible by integration` |
| `PATCH /git/refs/…`, a branch of the App's moved from the head of `main` to `07a75cd` | 403, the same |
| A push of `07a75cd` to a new branch | Refused, with the line above, naming `.github/workflows/p5app-gone.yml` |
| The same two commits again as a new branch, made by the push (`new-add-remove`) | Accepted, `c2e9294` |
| `POST /git/refs` at the first of those two | 403 |
| Two more such commits pushed to a branch, the branch deleted, then `POST /git/refs` at the first, which no ref reaches | 403 |
| `POST /git/refs` at a commit that was never pushed | 422, `Object does not exist` |

Then the operator's commits. The operator's token pushed `probe/p-5-app-op-wf`, `2581b8f`, one commit that adds `.github/workflows/p5app-op.yml`, and `probe/p-5-app-op-two`, two commits of which the first, `63d4c64`, adds a workflow and the second, `0c73cc3`, removes it.

| Request | Result |
|---|---|
| `POST /git/refs`, a new branch at `2581b8f`, the head of the operator's branch | 201 |
| `PATCH /git/refs/…`, a branch of the App's moved from the head of `main` to `2581b8f` | 200 |
| A push of `2581b8f` to a new branch | Accepted |
| A push of a child of `2581b8f` that adds a control file | Accepted, `78348b5` |
| `POST /merges` of `probe/p-5-app-op-wf` into a branch of the App's that has a commit of its own | 201, the merge commit `154270f`, whose tree holds the workflow |
| `POST /git/refs`, a new branch at `63d4c64`, which is the head of no branch | 403, `Resource not accessible by integration` |
| The same request with the operator's token, for another branch name | 201 |
| The App's request again, now that a branch has `63d4c64` as its head | 201 |

**Runs.** `GET /actions/runs`, read with the App's token at 21:00:54 UTC, three minutes after the last push of the first script and 47 seconds after the last ref of the table above, lists 11 runs since the first push, all for a `push` event and all successful. The session read the same 11 by hand at 21:06, with the operator's token, and did not keep that response. The script of 21:16 added four runs, read 75 seconds after its last push, all with the App as actor: one for each of the three branches that the App created at the base, whose workflow ran, and one for the push of `upd-base-control`. Three have the operator as actor, for the operator's two branches and the ref of the last table. Eight have `sf-scratch-app[bot]` as actor: `base-control` and `base-mode`, which carry the base's workflow, and the six refs that the App put on the operator's commits or on a child or a merge of one. No other accepted push started a run: not `nested`, `case`, `case-dir`, `link-workflows`, `link-github`, `github-other`, `workflows-file` or any `upd-` case. `GET /actions/workflows` gained `p5app-base.yml`, `p5app-op.yml` and `p5app-op-two.yml` and nothing else.

### P-1: creating a ref that already exists, as the App

**Without a ruleset.** The table of the first run was sent again, each row once under each API version, with refs `factory/issue-7001` and `factory/issue-6001` and their neighbours. Every row got the status and the message it got with the operator's token, under both versions:

| Request | Status | `message` |
|---|---|---|
| A new ref at the base | 201 | None |
| The same ref again, at the base, and at another commit | 422 | `Reference already exists` |
| The same ref again, at no object; a new ref at no object | 422 | `Object does not exist` |
| A SHA of six characters, for the same ref and for a new one | 422 | `Invalid request.` and the two lines of the first run |
| A new ref without a `sha` field | 422 | `Invalid request.\n\n"sha" wasn't supplied.` |
| A new ref at a tree, and at a blob | 422 | `Reference update failed` |
| A ref name without `refs/` | 422 | `Reference name must start with 'refs/'.` |
| A ref name with two dots, and with a space | 422 | `<the ref> is not a valid ref name.` |
| A ref below the existing one; `refs/heads/factory` beside it; the work branch while a branch `factory` exists | 422 | `Reference update failed` |
| The first request without a credential | 401 | `Requires authentication` |

The base is `17d8464cd28fd71ba3cb0333f13f34d622816867`, the head of `main`, and the other commit `1f934b934c5d073f7953b596f3beeec04c25ffaf`, the head of `probe/p-16`. The reads of the first run gave the same too: 200 for the exact name, 404 for a prefix of it, for an absent ref, for `factory` and for a name below the ref, and a list from `git/matching-refs`. The App deleted each ref it had made (`DELETE /git/refs/…`, 204). On `POST /git/refs` the header `X-Accepted-GitHub-Permissions` reads `contents=write; contents=write,workflows=write`.

**Two creates at once.** Ten pairs under `2026-03-10`, each for one new ref, sent by one `curl --parallel --parallel-immediate` process on two connections. In five pairs both requests asked for the base, in five one asked for the base and one for the other commit. In every pair one request got a 201 and the other a 422 with `Reference already exists`, and the ref was afterwards at the SHA of the 201; in one pair that was the other commit.

**With a ruleset.** Three rulesets, one after another, each created by the operator's token with `target: branch`, `enforcement: active`, the condition `include: ["refs/heads/factory/**"]` and no bypass actor. Before each, the App created one ref under `factory/` while no ruleset was active. With the ruleset active, `GET /rules/branches/factory/issue-<n>`, read with the App's token, listed the ruleset's rules for that ref and for a name under `factory/` that no ref had, and nothing for `main`: the pattern covers the work branch of 5.6.

| The App's request | `creation` | `update` | `deletion` and `non_fast_forward` |
|---|---|---|---|
| The existing ref again, at the base | 422, `Reference update failed` | 422, `Reference already exists` | 422, `Reference already exists` |
| The existing ref again, at another commit | 422, `Reference update failed` | 422, `Reference already exists` | 422, `Reference already exists` |
| The existing ref again, at no object | 422, `Object does not exist` | 422, `Object does not exist` | 422, `Object does not exist` |
| A new ref under `factory/`, at the base | 422, `Reference update failed` | 201 | 201 |
| That new ref again | 422, `Reference update failed` | 422, `Reference already exists` | 422, `Reference already exists` |
| The existing ref and a new one, under `2022-11-28` | As under `2026-03-10` | As under `2026-03-10` | As under `2026-03-10` |
| A new ref outside the pattern, `probe/p-1-app-<rule>` | 201 | 201 | 201 |
| `GET /git/ref/…` of the existing ref, and of the new name | 200, and 404 | 200, and 200 | 200, and 200 |
| `DELETE /git/refs/…` of the existing ref | 204 | 204 | 422, `Repository rule violations found\n\nCannot delete this branch\n\n` |

The body of the 422 under the `creation` ruleset has the three fields of every other 422 of this call and no `errors` array. Nothing in it names a rule:

```json
{"message":"Reference update failed","documentation_url":"https://docs.github.com/rest/git/refs#create-a-reference","status":"422"}
```

Of the 83 creates that the App sent in this probe, none returned a 409.

**What the App read of a ruleset.** `GET /repos/{o}/{r}/rulesets` and `GET /repos/{o}/{r}/rulesets/{id}` both answered 200 to the App's token, under `metadata=read`. The ruleset as the App read it has its name, its conditions and its rules, no `bypass_actors` key, and `current_user_can_bypass: "never"`. The operator's read of the same ruleset has `bypass_actors: []` and the same `never`.

### P-8: the reads, as the App

**The issues of the first run.** For each of issues 5 to 10 of the scratch repository, the query of the first run, with the `databaseId` of every account added to it, and `GET /issues/{n}` and `GET /issues/{n}/events?per_page=100`, each sent once with the App's token and once with the operator's within the same seconds. In all 18 pairs the two bodies were the same, compared as JSON with sorted keys. What the App's token read therefore includes the history of 20 entries and the 87 timeline items of #6, the entry of `github-actions` in the history of #8, under `Bot` and `databaseId` 41898282, and on #10 the revision that was deleted, with `deletedAt`, `deletedBy` and the string `deleted` for its text. No GraphQL response held an `errors` key.

**The permission endpoint.** `GET /repos/{o}/{r}/collaborators/{username}/permission`, which SEC-1 checks a labeller through, answered the App's token under `metadata=read`:

| Account | `permission` | `role_name` |
|---|---|---|
| `sapientpants`, the operator | `admin` | `admin` |
| `octocat`, an account with no role on the repository | `read` | `read` |
| `github-actions[bot]` | `none` | The empty string |

The operator's token read the first row the same.

**An issue that the App filed.** The App created #126, edited its body once, renamed it once and added the label `probe:p-8`; the operator's token then edited the body and renamed it. The three reads followed, with both tokens, and agreed again.

| | GraphQL | REST |
|---|---|---|
| The App | `Bot`, login `sf-scratch-app`, `databaseId` 361295021 | `type: Bot`, login `sf-scratch-app[bot]`, `id` 361295021 |
| The operator | `User`, login `sapientpants`, `databaseId` 305936 | `type: User`, login `sapientpants`, `id` 305936 |

The App is the issue's `author`, the editor of the two oldest of the three history entries, the entry for the text as created among them, and the actor of the first rename event and of the `labeled` event. `editor` names the operator, who edited last. In REST the issue's `author_association` is `NONE` and `performed_via_github_app` is null. `GET /users/sf-scratch-app[bot]` gives the same `id`, 361295021, which is not the App's id, 5926866.

### P-25: adding a label that does not exist, as the App

The script of the first run, with the App's token and labels named `p25app:<call>-a` under `2026-03-10` and `p25app:<call>-b` under `2022-11-28`. The App filed the issue the calls were made on, #127. Before each call a read of the label by its name returned 404, and after it 200.

| Call | Status | The label afterwards |
|---|---|---|
| `POST /repos/{owner}/{repo}/issues/{n}/labels`, the add-label endpoint of GH-1 | 200 | Exists, on the issue |
| `PUT /repos/{owner}/{repo}/issues/{n}/labels` | 200 | Exists, and is the issue's only label |
| `PATCH /repos/{owner}/{repo}/issues/{n}` with a `labels` key | 200 | Exists, and is the issue's only label |
| `POST /repos/{owner}/{repo}/issues` with a `labels` key | 201 | Exists, on the new issue |

Both API versions gave the same in each row. Each of the eight labels reads `"color": "ededed"`, `"description": null`, `"default": false`. The timeline of #127 holds a `labeled` or an `unlabeled` event for each change, with `sf-scratch-app[bot]` as actor, and no event for a label's creation.

**Another letter case.** While the labels existed, each of the four calls was sent once more under `2026-03-10` with the name of the `-a` label of its row in capitals, `P25APP:POST-A` and so on. Each answered with its ordinary success and applied the existing label, under its existing id and its name in small letters; the issue create made #130 with it. No label was created. `GET /repos/{o}/{r}/labels/P25APP:POST-A` returned `p25app:post-a` too: a read of a label by its name does not tell the two spellings apart.

**The other label calls**, each once under `2026-03-10`:

| Request | Status | |
|---|---|---|
| `GET /repos/{o}/{r}/labels?per_page=100`, the read of GH-3a | 200 | `X-Accepted-GitHub-Permissions: issues=read; pull_requests=read` |
| `POST /repos/{o}/{r}/labels` with a colour and a description, the call of step 5 of 20.1 | 201 | The label as asked for |
| The same again, and with the name in capitals | 422 | `Validation Failed`, with `code: already_exists` on the field `name`, both times |
| `PATCH /repos/{o}/{r}/labels/{name}` with a new description | 200 | |
| `DELETE /repos/{o}/{r}/issues/{n}/labels/{name}`, the remove-label endpoint of GH-1 | 200 | The issue's remaining labels |
| The same for a label the issue no longer has, and for a label that does not exist | 404 | `Label does not exist`, both times |
| `DELETE /repos/{o}/{r}/labels/{name}`, for each of the nine labels | 204 | |

### Findings

**In the cases tried, publish meets no refusal for a candidate that passed the integrity check.** What GitHub refused the App is an added or changed file at a path under `.github/workflows/` at the root, and each such path matches the pattern `/.github/workflows/**`, which fails (VAL-5e). A push that leaves the workflows of its branch as they are was accepted, on a branch that the App had created at a commit with a workflow in its tree, which is what publish sends on a repository that has CI. The concern of the first run, a push that the integrity check lets through with a flag and GitHub then refuses, did not occur: the links at `.github` and `.github/workflows`, the nested directory and a regular file named `.github/workflows` were all accepted.

**GitHub's guard is narrower than the workflow rule.** It let the App remove a workflow, move one out of the directory and change a workflow's mode, and it does not fold letter case. The integrity check fails all four. A removed workflow is the one that matters: with it goes whatever that workflow checked, and GitHub's refusal is no second line of defence there. GH-11 said that GitHub rejects pushes that change the directory, which is more than it does.

**The refusal goes by the commit a ref would point at, not by the commits a push sends.** A push whose first commit adds a workflow and whose second removes it was accepted, on an existing branch and as a new one. The App could then put no ref on the first commit, by a push or through the REST API, though the commit was in the repository and reachable from a branch. It could put a ref on a commit of the operator's that adds a workflow only once that commit was the head of a branch. One reading fits every case: GitHub lets the App set a ref to a commit when each file under `.github/workflows/` of the commit's tree is, at that path and with that content, in the tree at the head of an existing branch, or at the ref's own old head. That is a reading and not something GitHub said, and nothing was run to tell it from another.

**An App's push starts workflows.** Eight runs have the App as actor. That is what VAL-10 says of a push with the installation token, and it had not been observed. A workflow of a target repository that runs on a push to `factory/**` runs on the factory's own push, which is the case the workflow audit reads for (VAL-6a).

**A workflow can reach a branch through the App without the Workflows permission, when someone else put it in the repository first.** The ref at the operator's commit, the merge of the operator's branch and the child of the operator's commit were all accepted, and each ran the operator's workflow. That is close to the case of probe P-20, a base update after the default branch changed a workflow. The push of a merge commit made locally, which is what 12.4 sends, was not among the cases, so P-20 stays open.

**A creation ruleset hides an existing ref behind another message.** With creation restricted on `factory/**`, the create got `Reference update failed` whether or not the ref existed. That is the message of a branch named `factory` in the way and of an object that is no commit, so three causes now share it. The rule of 8.2 step 3 holds as written, since it reads the ref after any 422 and goes by the read: the read returned 200 for the ref that existed and 404 for the one that did not. What changes is the escalation of the 404 case, where the message GitHub gives does not name the ruleset.

**Such a ruleset stops every claim, and the App can see it beforehand.** The factory's App is on no bypass list (GH-11), so on a repository whose rules restrict the creation of `factory/**` no work branch can be created. `GET /rules/branches/{branch}` listed the rule to the App's token for a branch name that did not exist yet. Nothing in 20.1 reads it. Whether onboarding should is not decided here.

**The other rules left the create alone.** A ruleset that restricts updates, or deletions and force pushes, changed no answer to a create. What it does to the push of publish was not tried.

**The App reads who may bypass only as far as itself.** The ruleset as the App read it has no bypass list, which is what DEP-4 assumes, and it has `current_user_can_bypass`, with the value `never` where no actor may bypass. That is the field probe P-14 asks about. It was seen on a ruleset for `factory/**` with an empty bypass list, and not on one that contributes to the default branch's rules or that names a bypass actor.

**The App reads an issue as the operator does.** Everything that rule 6 of 5.3, SEC-1 and SEC-2 read came back to the App's token as to the operator's, the edit history with its editors and a deleted revision included. The token held the seven permissions of 5.7. Which of them a read needs was seen for the REST reads alone, whose responses name `issues=read`, `pull_requests=read` or `metadata=read` as accepted; a GraphQL response carries no such header.

**The App is named as P-8 found for the Actions App.** `Bot` and a login without `[bot]` in GraphQL, `Bot` and the login with it in REST, one numeric id in both, and that id is the bot account's and not the App's. SEC-2 recognises the factory's App by that id, and the scratch App, which holds the same permissions (5.7), is named as the rule expects. As `viewer` the same account is a `User` with the suffix in its login, so the type and the login depend on where the account is read, and the id does not.

**A missing label is created for the App too.** An App with the Issues permission and no admin permission creates a label by naming it, on each of the four calls. So GH-3a stands as written: the factory lists the labels before its first label write and adds none that the list did not hold.

**Letter case reaches the existing label on every call, and on the read by name.** The first run had one request for this; now each of the four calls and the read of one label have been seen. GH-3a compares names exactly, and it can only do that on the list: a read of `State:Ready` by name would have returned `state:ready`.

**The calls of onboarding work with the App's permissions.** The App listed the labels, created one with a colour and a description, changed it, removed one from an issue and deleted labels. Step 5 of 20.1 and GH-1 need nothing that 5.7 lacks.

### What changed in the spec

1. The rows of P-5, P-1, P-8 and P-25 in 23.2 carry these answers. The rows of P-14 and P-20 say what was seen in passing, and both probes stay open.
2. GH-11 says what GitHub refuses the App and what it accepts, in place of "rejects pushes that change `.github/workflows/`", and the sentence of VAL-5e that restated it follows.
3. VAL-5e says of a nested workflow directory and of one in another letter case that GitHub accepted the App's push of it, where it said that this was not observed.
4. VAL-5f says that GitHub accepted the App's push of a link at `.github` and at `.github/workflows`, and no longer that a run may meet a rejection at publish. The row of D-31, which gave that possible rejection as the gain of a `fail` it did not take, says that the push was accepted.
5. 8.2 step 3 names a ruleset that restricts the creation of the ref as a second cause of `Reference update failed`, and says that under one the message is the same for a ref that exists.
6. GH-3a says that the App's token read the label list and created a missing label, where it cited GitHub's documentation and the operator's token, and that each call folded letter case.
7. VAL-10 cites the runs that the App's pushes started.

No rule's outcome changed. SEC-1 and SEC-2 stand as they were.

### Still open

- **Whether onboarding refuses a repository whose rules restrict the creation of `factory/**`.** The App can read the rules of a branch name, and nothing asks it to. It is a new rule and the operator's to decide. Decided on 2026-11-27 for #98, as D-51: see "P-45" below.
- **A ruleset on `factory/**` and the push of publish.** Only the create of the ref was sent under each ruleset. A push to a work branch under a rule that restricts updates, requires a pull request or requires signed commits was not tried. Observed on 2026-11-26 for #98: see "P-45" below.
- **An organisation's ruleset, a ruleset in evaluate mode and a classic branch protection.** Each ruleset here was the repository's own and active. A classic branch protection was observed on 2026-11-26 for #98, and GitHub refused the scratch repository a ruleset in evaluate mode: see "P-45" below.
- **The documented 409.** No request produced it. An empty repository was not tried, since the scratch repository is not one.
- **Which commits GitHub compares when it refuses a workflow.** The reading under "Findings" fits the cases and was not tested against another: a workflow that is at the head of a tag only, one that is on the default branch only, or one whose content is at the head of a branch under another path.
- **A workflow changed or removed through the REST API.** The two requests that were refused each add a workflow. The contents endpoint was not asked to change or to delete one.
- **The push of a merge commit, and a reset** (P-20). The merge here was made by GitHub, through `POST /merges`.
- **Events other than a push.** `schedule`, `workflow_dispatch`, `pull_request_target` and a pull request opened by the App on one of the accepted branches were not tried.
- **The factory's App.** It does not exist until M1b. Every answer here is the scratch App's, which holds the same permissions.
- **A token restricted to one repository of several.** The installation covers one repository, so what the restriction of GH-12 keeps a token from was not seen.
- **What the first runs left open and this one did not touch:** for P-8 an editor that GitHub cannot name, a second human, more edits than one page and an edit of a comment; for P-25 a human caller below admin and GraphQL; for P-1 the replay rule, the force-update of a ref and GraphQL `createRef`.
- **The development VM.** The scripts ran on the operator's Mac. A development build makes these calls from the VM (DEV-4), which does not exist yet.

## P-36: `--disable-userns` on the hosted runners, the development VM, and where the agent CLI reads and writes on Linux

Answered 2026-11-25 for #85. Three facts about Linux that M0 builds on had been observed somewhere else or not at all: findings E5, E8 and E7 of the review of draft 4 (`16-spec-draft-4-review`). The first was answered by workflow runs on `sapientpants/sf-scratch`, the other two in a Lima guest on the operator's Mac. The sandbox was a stand-in built from `bwrap` arguments throughout; the factory's sandbox does not exist yet.

**Answer.**

- **The hosted runners.** `bwrap --unshare-user --disable-userns` does on `ubuntu-24.04` and on `ubuntu-24.04-arm` what it did on the server (P-6), with the bubblewrap 0.9.0 that apt installs there, on the runner and inside a network namespace that holds only `lo`. The sandbox starts, a second `bwrap` inside it is refused with the message the server gave, and so is `unshare --user`. The same in each of 8 jobs. The option needs `--unshare-user` by name: with `--unshare-all` alone bubblewrap refuses it, on 0.9.0 and on 0.12.0.
- **The development VM.** A Lima guest with `vmType: vz` and nested virtualisation, running Debian 13, passes the five tests of P-16 and every case above as it is provisioned, with the bubblewrap 0.12.0 of the server. The fifteen sessions of P-6's script gave there what they gave on the server, so a session of the agent CLI completes under both stand-ins. `/dev/kvm` is present and answers `KVM_CREATE_VM` and `KVM_CREATE_VCPU`, for a member of group `kvm`; the account that Lima creates is not one. No microVM was booted in it.
- **The agent CLI's paths.** On Linux the CLI follows `TMPDIR`, which on macOS it did not (P-26): a subagent's task output and the CLI's other temporary files are under `$TMPDIR/claude-<uid>/`, and its socket is `$TMPDIR/cc-socks/<pid>.sock`. It takes that directory for the socket only if every directory on the way to it belongs to the user or to root and cannot be written by the group or by others without the sticky bit; otherwise it uses a directory of its own under `/tmp`, and where it can write neither it runs without the socket. A session with a subagent completed with `/tmp` read-only. The CLI looks for managed settings under `/etc/claude-code/`. A `managed-settings.json` planted there set a variable in a session started with `--setting-sources user`, and did not when the stand-in mounted an empty directory over it.

### Method

Throwaway code on the branch `prototype/runner-vm-sandbox`, at commit [`98b04a3`](https://github.com/sapientpants/software-factory/tree/98b04a3aff6d49315e4b40bb7642c3a26bab8bb8/crates/factory-sandbox/prototype/runner-vm), with the output of every run under `results/`.

- **`userns-probe.sh`** is one script for the runners and the guest, so both are asked with the same arguments. It repeats the five tests of P-16 and the seccomp and `/dev/kvm` checks of P-24, with the arguments of `server-facts.sh`, and adds the cases below. It runs them on the machine and again in a network namespace that holds only `lo`, entered as P-16 entered it, with `ip netns` and `setpriv`.
- **`probe-p36.yml`** is the workflow, on the branch `probe/p-36` of the scratch repository. It uses no action and `permissions: {}`, and fetches the script from that branch by the commit's SHA, without a token. Each job installs `bubblewrap`, runs the tests as the image is provisioned, sets `kernel.apparmor_restrict_unprivileged_userns=0` (DEV-6) and runs the script whole.
- **`lima.yaml`** is the guest: Lima's image for Debian 13, `vmType: vz`, `nestedVirtualization: true`, 4 CPUs, 8 GiB, nothing of the Mac mounted. It is not the committed configuration of DEV-3, which arrives with `cargo xtask` in M0.
- **`cli_paths_probe.py`** runs seven sessions of the agent CLI in the guest. Each is one `claude -p` with the flags of AG-1 in `subscription` mode that a session with its prompt on the command line takes, `--forward-subagent-text` among them, and the environment of AG-11: its own `HOME`, config directory and `TMPDIR`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` and `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`. The host's `--settings` file sets `sandbox.enabled` to `false` (AG-8). The sessions may run one command, `sh ./inside.sh`, which prints the variables it was given and tries a write in the working directory, in `/tmp` and in `TMPDIR`. Four sessions are also asked to start one subagent that runs it.
- **`socket-dir-probe.sh`** starts the CLI nine times in the guest without a token, each time with another mode or owner of the directory that `TMPDIR` names or of the one above it, and reads from the debug log and from `system/init` where the socket went. The CLI sets its socket up before it finds that it is not logged in.

The cases of the last script:

| Case | Outer sandbox | `/tmp` | Mode of `TMPDIR` | |
|---|---|---|---|---|
| `trace` | None | The guest's | 0700 | Under `strace -f`, which records every call that names a path, with `bind` and `connect`. One subagent |
| `trace-tmpdir-0775` | None | The guest's | 0775 | Under `strace -f` |
| `standin` | The `nouserns` stand-in of P-6 | A directory of the run, writable, in place of P-6's `tmpfs`, so that it can be listed afterwards | 0700 | One subagent |
| `standin-tmp-ro` | The same | The same, read-only | 0700 | One subagent |
| `standin-tmp-ro-0775` | The same | The same, read-only | 0775 | One subagent |
| `managed-visible` | The same, which binds `/etc` as it is | Writable | 0700 | `/etc/claude-code/managed-settings.json` planted, holding `{"env": {"SF_P36_MANAGED": "set-by-managed-settings"}}` |
| `managed-hidden` | The same, with an empty directory mounted over `/etc/claude-code` | Writable | 0700 | The same file planted |

The runs:

| | |
|---|---|
| The workflow | Run [45709070248](https://github.com/sapientpants/sf-scratch/actions/runs/45709070248), one attempt, with the script at the branch's first commit, `3824064`. Run [45709406404](https://github.com/sapientpants/sf-scratch/actions/runs/45709406404), three attempts, with the script as it is kept, at `86c268f`: it no longer reports a case as refused where the outer sandbox did not start. 8 jobs between 21:57 and 22:09 UTC, by the jobs' start and end times. Of the 4 x86-64 jobs 3 ran on AWS and 1 on Azure; the 4 arm64 jobs ran on Azure |
| The runner images | Ubuntu 24.04.5 LTS, image versions `20261116.133.1`, `20261116.376.1` and `20261122.23.1` (x86-64), `20261116.188.1` and `20261122.193.1` (arm64); kernels `7.0.0-1014-aws`, `7.0.0-1018-aws`, `7.0.0-1017-azure` and `7.0.0-1020-azure`. `bubblewrap` was not installed in any, and apt gave `0.9.0-1ubuntu0.3`, not setuid, in all 8 |
| The Mac | An Apple M4 Max with macOS 27.0.1. Lima 2.3.0, which the session installed that day with Homebrew. Lima's default template says of nested virtualisation: "Supported with `vmType: vz` or `vmType: krunkit` on Apple M3 or later (macOS 15 or later)" |
| The guest | Debian 13.7 from the `genericcloud` arm64 image of Lima's `debian-13` template, kernel `6.12.115+deb13.1-cloud-arm64`; `systemd-detect-virt` says `apple`. `bubblewrap` `0.12.0-1~deb13u1`, the package version of the server (P-24), not setuid; `socat` 1.8.0.3; `strace` 6.13. The account is the one Lima creates, uid 502, with `sudo` without a password and in none of the groups `kvm`, `sudo`, `wheel` and `docker`. Its umask is 002, and its `~/.cache` has mode 0775 |
| The CLI | Claude Code 2.1.326, the version on the Mac that day, installed in the guest by Anthropic's installer. P-6 ran 2.1.311 and P-26 2.1.323 |
| The sessions | `cli_paths_probe.py --no-login` at 22:06 UTC, started by the session: no token, so each of the seven ends with "Not logged in", after the CLI has read its settings and opened its socket. Then the operator's step, since the issue leaves the login to the operator: `run-guest-sessions.sh` at 22:09 UTC: the script of P-6, unchanged, at the commit its record names, and `cli_paths_probe.py` with the token of `~/.config/sf-probe/oauth-token` on standard input. 22 sessions on the `haiku` alias, which reported 0.013 and 0.009 API-equivalent dollars. Last, `socket-dir-probe.sh` at 22:22 UTC, started by the session after a review of this record found the socket's condition stated without kept output behind it |

The documentation was read the same day through a fetch tool, which gave some passages word for word and summarised others; only the first kind is quoted below.

### `--disable-userns` on the hosted runners

The cases, each as the runner's unprivileged user. The outer sandbox takes the namespaces of level `process` (13.3) one by one: `bwrap --unshare-user --unshare-pid --unshare-ipc --unshare-net --unshare-uts --unshare-cgroup-try --disable-userns --die-with-parent --ro-bind / / --proc /proc --dev /dev --tmpfs /tmp`. "basic" is the sandbox of P-16's first test.

| Case | On the runner, after the setup of DEV-6 | In the network namespace |
|---|---|---|
| The five tests of P-16 | ok | ok. P-16 had run `basic` and `nested` there, and not the other three |
| The seccomp check of P-24 | `Seccomp: 2`, `Seccomp_filters: 1` | The same |
| The outer sandbox starts | ok | ok |
| A second `bwrap` inside it, with the arguments of basic | Refused: `bwrap: Creating new namespace failed: nesting depth or /proc/sys/user/max_*_namespaces exceeded (ENOSPC)` | The same |
| `unshare --user --map-root-user true` inside it | Refused: `unshare: unshare failed: No space left on device` | The same |
| The same, in an outer sandbox given `--uid 0 --gid 0 --cap-add ALL`, after writing 64 to `/proc/sys/user/max_user_namespaces` | Refused, with the same message | The same |
| The outer sandbox with the filter of the seccomp check | Starts, with `Seccomp: 2` and `Seccomp_filters: 1` | The same |
| The control: the outer sandbox without the option, and the second `bwrap` inside it | ok | ok |
| `bwrap --unshare-all --disable-userns`, with the mounts of basic | Does not start: `bwrap: --disable-userns requires --unshare-user` | The same |
| Network interfaces inside the outer sandbox | `lo` alone | `lo` alone |

Every line was the same in all 6 jobs of the second run, and the first run's 2 jobs gave the same for each case they share. The message of the second row is the one the server gave with 0.12.0 (P-6).

As the image is provisioned, before the sysctl is set, nothing starts, the outer sandbox included: `bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted`, with `apparmor="DENIED" operation="capable" profile="unprivileged_userns"` in the kernel log. That is what P-16 saw.

Inside the outer sandbox, `/proc/sys/user/max_user_namespaces` reads 2147483647. The limit that refuses the namespace is not the one a process inside can read, so a check cannot learn from that file whether it runs under the option. The case with every capability goes further than P-6 did and than a worker can: a worker is given no capability.

### In the Lima guest

`userns-probe.sh` gave, case for case, what the table above gives, on the guest and in the network namespace, with no setup step: the guest has no `kernel.apparmor_restrict_unprivileged_userns`, and `kernel.unprivileged_userns_clone` is 1, as on the server (4.4). The refusal messages are the same as on the runners.

| `/dev/kvm` | |
|---|---|
| The device | `crw-rw---- root kvm` |
| As Lima's account | Cannot open it: `Permission denied` |
| As the same account with `kvm` as a supplementary group, through `sudo setpriv --groups=kvm` | Opens it. `KVM_GET_API_VERSION` returns 12. `KVM_CREATE_VM` with the argument 0, which on arm64 asks for a guest address space of 40 bits, succeeds; `KVM_CHECK_EXTENSION` for `KVM_CAP_ARM_VM_IPA_SIZE` returns 40. `KVM_CREATE_VCPU` on that VM succeeds |
| The kernel log | `kvm [1]: nv: 554 coarse grained trap handlers`, `kvm [1]: IPA Size Limit: 40 bits`, `kvm [1]: Hyp nVHE mode initialized successfully` |

The script of P-6 ran all fifteen cases. Its preflight gave `nested ok` under `bwrap` and the ENOSPC refusal under `nouserns`. Each session ended with exit code 0 and a `result` of subtype `success`, and each case gave what the server gave with `socat`: the Bash tool ran in the CLI's own namespaces with no `sandbox` block and with `enabled: false`, under both stand-ins; the CLI's sandbox nested under `bwrap` and failed each command under `nouserns`; `nouserns-on` ended with a second, unsandboxed call; and `enabled: false` in `--settings` won over `enabled: true` in the config directory. The CLI is fifteen patch versions later than the one the server ran.

### Where the CLI writes

What `strace` showed in `trace`, a session with one subagent and a `TMPDIR` whose whole path is private: 3,544 calls that name a path. Of those that name an absolute path outside `/dev`, `/proc` and `/sys`, none writes, creates or removes anything outside the working directory, the session's home directory, which holds the config directory, and `TMPDIR`, but for one write in the guest's `/tmp`, which is the script's own. The 342 calls with a relative path and the calls on those three trees were not sorted into writes and reads.

| What | Where, on Linux | Where the stream names it |
|---|---|---|
| The output of a subagent's task | `$TMPDIR/claude-<uid>/<the working directory's path, with - for each />/<session id>/tasks/<agent id>.output`, a symbolic link. The subagent's transcript is a file of the config directory, under `projects/<the same name>/<session id>/subagents/`. What the link points to was not read | `output_file` of `system/task_notification` |
| A directory the CLI makes when it starts, to test file watching | `$TMPDIR/claude-<uid>/fswatch-probe-<random>/`, in the sessions without a login; gone after a whole session | Nowhere |
| The socket for injected messages | `$TMPDIR/cc-socks/<pid>.sock` | `messaging_socket_path` of `system/init`, and the variable `CLAUDE_CODE_MESSAGING_SOCKET` of every tool command |
| What a tool command writes with `mktemp` | `TMPDIR`: the CLI hands the variable on | Nowhere |

The socket's directory is taken only on a condition. The debug log, where it was not met:

```
[WARN] [uds-messaging] sockets directory <scratch>/trace-tmpdir-0775/tmpdir/cc-socks refused (a sockets-directory component is not a private-or-sticky directory owned by us or root — refusing to use it; refused component: '<scratch>/trace-tmpdir-0775/tmpdir' is group-writable without the sticky bit (owner 502:1000, mode 0775) — chmod g-w <scratch>/trace-tmpdir-0775/tmpdir, or pass --messaging-socket-path); trying the per-uid fallback /tmp/cc-socks-502
```

The test is of every directory on the way, not of the last alone, and of its owner as well as of its mode. `socket-dir-probe.sh`, with the directory above `TMPDIR` and `TMPDIR` itself below a home directory of mode 0700:

| The directory above `TMPDIR` | `TMPDIR` | The socket |
|---|---|---|
| 0700, the user's | 0700, the user's | Under `TMPDIR` |
| 0700, the user's | 0770, the user's | Refused: "is group-writable without the sticky bit". Under `/tmp/cc-socks-502/` |
| 0700, the user's | 0707, the user's | Refused: "is world-writable without the sticky bit". Under `/tmp/cc-socks-502/` |
| 0700, the user's | 1777, the user's | Under `TMPDIR` |
| 0775, the user's | 0700, the user's | Refused, naming the directory above. Under `/tmp/cc-socks-502/` |
| 1777, the user's | 0700, the user's | Under `TMPDIR` |
| 0755, the user's | 1777, root's | Under `TMPDIR` |
| 0755, the user's | 1777, another user's | Refused: "is not owned by you or root". Under `/tmp/cc-socks-502/` |
| 0755, another user's | 0700, the user's | Refused, with the same words for the directory above. Under `/tmp/cc-socks-502/` |

The script removed `/tmp/cc-socks-502` before its cases. Afterwards the directory was there again with mode 0700, the user's, and empty: the CLI makes it and removes each socket when it ends.

In the sessions of `cli_paths_probe.py`:

| Case | The socket | The session |
|---|---|---|
| `trace`, `standin`, `standin-tmp-ro`, the two `managed` cases | `$TMPDIR/cc-socks/<pid>.sock` | `success`; where it was asked for, a subagent of 3 model calls on the stream, and both runs of the script |
| `trace-tmpdir-0775` | `/tmp/cc-socks-502/<pid>.sock` | `success` |
| `standin-tmp-ro-0775`: `TMPDIR` refused and `/tmp` read-only | None. The debug log: `[ERROR] [uds-messaging] Failed to set up sockets directory /tmp/cc-socks-0 (refusing to bind — cross-session messaging is OFF for this session): EROFS`. `system/init` has no `messaging_socket_path`, and nothing is on stderr | `success`, with the subagent's 3 calls and both runs of the script |

In the stand-in the fallback is named `cc-socks-0` and outside it `cc-socks-502`, for the same uid. Why was not looked into.

In the three `standin` cases the directory bound at `/tmp` held nothing of the CLI's afterwards: it was empty where it was read-only, and held the script's own file where it was not.

Of the config directory the CLI wrote `.claude.json`, `backups/`, `plugins/store/`, `projects/` with the transcripts, `session-env/`, `sessions/`, `shell-snapshots/`, `.last-cleanup` and, with the login, `policy-limits.json` with two files beside it, `remote-settings.json` and `remote-settings.json.synced-at`. It wrote none of the names that AG-4 makes read-only.

### Where the CLI reads

The CLI's directory for managed settings on Linux is `/etc/claude-code/`. In each traced session, with a login and without, the CLI looked there for all of these, and nothing was there:

| Path under `/etc/claude-code/` | |
|---|---|
| `managed-settings.json`, `managed-settings.d/` | Settings |
| `managed-mcp.json` | MCP servers |
| `CLAUDE.md`, `.claude/rules/` | Instructions |
| `.claude/skills/`, `.claude/agents/`, `.claude/commands/`, `.claude/output-styles/` | The rest of what a config directory holds |

The session's flags are those of AG-3a: `--setting-sources user`, `--strict-mcp-config`, and a `--settings` file.

| Case | `SF_P36_MANAGED` in the Bash tool's command |
|---|---|
| `managed-visible`: the file planted, `/etc` bound as it is | `set-by-managed-settings` |
| `managed-hidden`: the file planted, an empty directory mounted over `/etc/claude-code` | Unset |
| The five cases before the file was planted | Unset |

Where the directory exists, the debug log lists `/etc/claude-code/managed-settings.json` among the settings files the CLI watches for changes, beside the one of the config directory. The script planted the file with `sudo` and removed the directory when it ended; the guest holds none now.

A third source is not a file of the machine. With the login, the debug log shows the CLI waiting on a "remote managed-settings load" and fetching "policy limits" before the session starts, with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` set. It kept the answers in the config directory: `remote-settings.json`, 2 bytes, and `policy-limits.json`, 409 bytes. For the operator's account the settings file is those 2 bytes, and the log replaces the allow, deny and ask rules of that source with 0 rules each. The policy limits are another matter: the log says "Applied new restrictions successfully", and what the 409 bytes hold was not read. Which host was asked was not traced.

What else `strace` showed the CLI looking up outside the directories a session is given, in `trace`:

- **A fixed home directory.** `/home/claude/.claude/remote/.api_key` and `.session_ingress_token`, and without a token in the environment `.oauth_token` too, whatever `HOME` says. None exists in the guest.
- **Every directory above the working directory.** In each, up to `/`: `.claude/agents`, `.claude/commands`, `.claude/output-styles`, `.claude/skills`, `.claude/workflows`, `.git` and `HEAD`. Nothing was there. P-21 planted in the working directory and below it, not above it.
- **Name resolution and certificates.** `/etc/hosts`, `/etc/resolv.conf`, `/etc/nsswitch.conf`, `/etc/gai.conf`, `/etc/host.conf`, the certificates under `/etc/ssl/certs`, and a connection to the socket `/run/systemd/resolve/io.systemd.Resolve`, which succeeded.
- **`/etc/machine-id`,** which it read, and `/etc/localtime`.
- **The shell of the Bash tool,** a `bash` that reads `/etc/profile`, `/etc/profile.d/` and `/etc/bash.bashrc`.
- **Paths of other systems,** none of which exists: `/opt/homebrew/bin/zsh`, `/System/Library/OpenSSL/certs`, `/.dockerenv`, and the places where other distributions keep a certificate bundle.

### Findings

**The required check of DEV-8 is not at risk from the option.** E5 feared that 0.9.0 lacks it or that it behaves differently under the runner's AppArmor setup. It is there and does the same, in the network namespace too.

**`--unshare-user` has to be written out.** A backend that asks for its namespaces with `--unshare-all` does not start with `--disable-userns`. P-6's stand-in had the flag by name, so its record did not show this.

**The development VM gives level `process` what the server gives it, and the device of level `hardened`.** The guest's `bubblewrap` is the server's package version; its kernel is one patch release earlier, built for arm64. The device needs group `kvm`, as on the server (P-24), and Lima's account is not in it: the configuration of DEV-3 has to add it. That a guest boots there is not shown.

**On Linux the session's `TMPDIR` is enough for the CLI.** P-26 saw the transcript link and the socket under `/tmp` on macOS, with `TMPDIR` set elsewhere, and E7 feared the same in the sandbox. The documentation gives the reason for the difference, of `CLAUDE_CODE_TMPDIR`: "Default: `/tmp` on macOS, `os.tmpdir()` on Linux and Windows". A session with a subagent completed with `/tmp` read-only.

**The socket depends on the modes and owners of the path, and its loss is silent.** A `TMPDIR` that the group or others may write, or that lies below such a directory or below another user's, sends the socket to `/tmp`; where that cannot be written either, the session runs without it and says so in the debug log alone. The factory does not use the socket. What matters is that the host makes the directory, so its mode is the host's choice, and that a default umask of 002 gives 0775.

**`/etc/claude-code` on the host is configuration that no flag of AG-3a switches off.** The documentation says as much of the settings: "Nothing in your own settings files or `--settings` overrides a managed key". What keeps it out of a session is that the sandbox does not show the directory. The stand-in of P-6 binds `/etc` whole and therefore shows it.

**The account is a source of settings too.** The settings the operator's account returned were empty; its policy limits were not read. A worker cannot change either, and neither can the host.

**Nothing else the CLI looked for outside its directories is something the sandbox has to provide,** beyond what any program needs to resolve a name and check a certificate. The lookups above the working directory end in directories that the sandbox itself makes.

### Against the documentation

- "`/etc/claude-code/` on Linux and WSL" for `managed-settings.json`, `managed-settings.d/` and `managed-mcp.json`: confirmed. That the CLI also looks there for `CLAUDE.md` and for a `.claude` directory was not on the pages read.
- The default of `CLAUDE_CODE_TMPDIR`, quoted above: confirmed for Linux, and it fits what P-26 saw on macOS. The variable was not set in any session.
- The condition on the socket's directory, the fallback and the flag `--messaging-socket-path` that the warning names were not on the pages read.

### What changed in the spec

1. SEC-6b says that the option takes `--unshare-user` by name, and where each refusal was observed: a second `bwrap` on the server (P-6), and that and `unshare --user` on the hosted runners with 0.9.0 and in the development VM.
2. SEC-6c is new and says what the "temp" of SEC-6 is and how the host makes it. SEC-6d is new and keeps `/etc/claude-code` out of the baseline of SEC-6. Both rows of SEC-6 cite them.
3. AG-3a names the two sources of configuration that its flags do not reach: `/etc/claude-code`, which SEC-6d keeps out, and the account.
4. DEV-3 no longer states as known what nobody had seen: it cites this probe for the device, names the group, and says what Lima's documentation asks of the Mac.
5. Of the tests of 19.4, the sandbox tests gain two cases, a user namespace and `/etc/claude-code`, and the contract test asserts where the CLI keeps a subagent's task output and its socket.
6. P-36 is a row of 23.2, and the status row and the entry of `16-spec-draft-4-review` in the references count E5, E7 and E8 as addressed.

The issue named SEC-6b, SEC-6 and DEV-3. SEC-6c and SEC-6d, the sentence of AG-3a, the cases of 19.4 and the group in DEV-3 are this session's, drawn from the observations and from the proposed fixes of E7 and E8. The operator was not asked about any of them before the pull request.

### Still open

- **The factory's sandbox** in place of the stand-ins: its seccomp filter, its own network namespace and the proxy of SEC-10, and the mounts of SEC-6 in place of a bound `/usr` and `/etc`. A seccomp filter that refuses a user namespace was still not tried.
- **A build under the option.** No session here compiled anything. The exit check of M0 is the first (SEC-6b).
- **A private `/tmp` in the sandbox.** The CLI did not need one. Whether a build tool does, one that ignores `TMPDIR`, was not looked at, and SEC-6c leaves it to the change that specifies the backend.
- **A guest in the guest.** `KVM_CREATE_VCPU` succeeded; whether a Firecracker or Cloud Hypervisor microVM boots under Lima on arm64 is M2 work (D-5).
- **Another Mac.** One machine, an M4 Max. Lima's template names M3 and macOS 15 as the least it takes.
- **The account's managed settings and policy limits.** What the policy limits of the operator's account hold, which host the CLI asks, whether the proxy of SEC-10 lets the request through, and what a session does when it cannot ask.
- **Whether a `.claude` directory above the working directory takes effect** under the flags of AG-3a. The CLI looks there; nothing was planted there. In the sandbox those directories are the backend's own.
- **`--messaging-socket-path` and `CLAUDE_CODE_TMPDIR`.** Neither was set.
- **The other managed files.** Only `managed-settings.json` was planted, with an `env` block. That a managed `CLAUDE.md`, MCP file, skill or hook takes effect alike is an inference from the lookups.
- **Other CLI versions,** and the 26.04 runner images, which the workflow does not use (DEV-5).

## P-38: `cargo deny` without its database, `cargo mutants` on macOS, and a bypass beside a second ruleset

Answered 2026-11-26 for #87. The review of draft 4 (`16-spec-draft-4-review`) found that two steps of `cargo xtask check` have no defined outcome in a place where the command runs, and that nothing holds a pull request of the operator's to CI once the ruleset of 20.3 is in place: findings B6, C1 and C2. Two of them rest on statements that the reviewer marked as not checked: that `cargo deny check` fails without the advisory database, and that a bypass covers a whole ruleset. Both were observed before the operator was asked, and two more facts came up on the way. The `cargo` cases ran on the operator's Mac, the rulesets on `sapientpants/sf-scratch`.

**Answer.**

- **`cargo deny` 0.22.1 fetches unless it is given `--offline`,** alone or as part of `--frozen`. `check --disable-fetch`, which the review's fix names and 0.18.5 has, is refused as an unknown argument. Without `--offline` the tool clones the database from `github.com` with `git`, or fetches into its clone, in every run, and exits with 1 where it cannot.
- **Without the database the advisories fail and nothing else does.** `--offline check` exits with 1 where no database lies. `--offline check bans licenses sources` passes there, without a network.
- **The database lies under `$CARGO_HOME/advisory-dbs`,** in `advisory-db-3157b0e258782691`, beside a lock file `db.lock`. `db-path` in `deny.toml` moves that root and may name a variable. A clone that `git clone --depth=1` made under the directory name was taken as the tool's own.
- **A root directory that cannot be written fails the run.** The tool takes a lock on `db.lock` in every run, with `--offline` too, and where it cannot open the file for writing it exits with 1: on a file system mounted read-only, and in a directory without write permission that holds no writable `db.lock`. With a writable root and the database on a read-only mount below it, it passes.
- **An old database fails the run, and a fetch that fails makes it young again.** With `--offline` the tool exits with 1 when the last fetch is older than `maximum-db-staleness`, 90 days by default. It reads that time from the file `FETCH_HEAD` of the clone. A fetch that fails leaves an empty `FETCH_HEAD` with the time of the attempt, and the next run passes. With the file's time put back after such a fetch, the next run fails as before it.
- **`cargo mutants` 27.1.0 on macOS reports every mutant of Linux-only code as missed.** Of the ten mutants of a crate with one function under `cfg(target_os = "linux")` and one without, the five of the first were missed, and the command exited with 2.
- **A bypass took the pull-request rule and the required checks of its own ruleset, and no rule of another.** Under a ruleset that names the repository admin as a bypass actor with the mode `pull_request`, the operator's token merged a pull request with no approval and neither required check; a direct update of the branch was refused. With a second ruleset that names no bypass actor, the merge was refused until that ruleset's one check was green, and then went through, still without the approval and the other check of the first.
- **`GET /rules/branches/{branch}` merges nothing.** With two rulesets it returned eight entries: each rule once for each ruleset, with its own parameters and `ruleset_id`.

### Method

Throwaway scripts on the branch `prototype/check-places`, at commit [`042265d`](https://github.com/sapientpants/software-factory/tree/042265d68af137fe87f37c332ae723297058fc58/xtask/prototype/check-places), with the output of each under `results/`.

- **`deny-cases.sh`** runs twelve groups of cases on a copy of this repository's workspace at `7a01435`, which resolves 17 packages, with a `CARGO_HOME` of its own. The copy holds a `deny.toml` that allows the licences `MIT` and `Apache-2.0` and sets nothing else, so that a failure is the database's. `sandbox-exec` with the profile `(deny network*)` takes the network away: under it `curl` could not resolve `static.crates.io`. A disk image attached read-only stands in for a read-only mount. The output is `results/deny-cases.txt`, of one run from an empty `CARGO_HOME` at 03:56 UTC. A first pass had run most of the cases by hand, and a review of this record then asked for the mounts, for the older version and for output behind each number here; none of the first pass is kept.
- **`mutants-case/`** is a crate of two functions, each with one test: `linux_only` and its test are under `cfg(target_os = "linux")`. `cargo mutants --no-shuffle -j 2` ran on it; the output is `results/mutants-case.txt`.
- **`ruleset/`** holds six scripts that ran in order against the scratch repository with the operator's token. `results/ruleset-responses.log` holds every call with its status line and its body, and no times: the two pull requests were merged at 03:33:45 and 03:34:18 UTC, as `results/read-afterwards.txt` has them. The rulesets targeted one branch, `probe/p-38-base`, and never `main`.

| | |
|---|---|
| The Mac | An Apple M4 Max with macOS 27.0.1, `git` 2.56.1, cargo 1.100.0 |
| `cargo deny` | 0.22.1, published on 2026-11-24, built that day with `cargo install --locked`. The Mac's own is 0.18.5: its help text and its source were read, and the last group of the script runs two cases with it |
| `cargo mutants` | 27.1.0, built the same way |
| The sources read | `cargo-deny` 0.22.1 and 0.18.5 and `tame-index` 0.27.2, as crates.io serves them |
| The two rulesets | `p38-gates`, id 28133233: a pull request with one approval, approval of the last push by someone else, the required checks `p38/factory-check` and `p38/ci`, no force push, no deletion; the bypass actor is the repository role with id 5, the admin, with `bypass_mode` `pull_request`. `p38-ci`, id 28133244: a pull request with zero approvals, the required check `p38/ci`, no force push, no deletion; no bypass actor |
| The pull requests | [sf-scratch#131](https://github.com/sapientpants/sf-scratch/pull/131) and [sf-scratch#132](https://github.com/sapientpants/sf-scratch/pull/132), each one commit that adds a file, from a branch of the same repository, opened and merged by the operator's token. Nothing reported a check on either; `p38/ci` on the second is a commit status that the same token created |

The scripts deleted both rulesets and the four branches `probe/p-38-*`. The two pull requests stay, merged into a branch that no longer exists.

### `cargo deny` without the database and without a network

Each line is one run. "No network" is `sandbox-exec`.

| Case | Command | Exit | What it said |
|---|---|---|---|
| The option of 0.18.5 | `check --disable-fetch` | 2 | `error: unexpected argument '--disable-fetch' found` |
| No database, no network | `--offline check` | 1 | `failed to get 'FETCH_HEAD' metadata: failed to get HEAD timestamp`, and git's `cannot change to '…/advisory-dbs/advisory-db-3157b0e258782691'` |
| The same | `check` | 1 | `failed to fetch advisory database https://github.com/RustSec/advisory-db with cli: failed to clone`, with the arguments `clone --depth=1 --branch main` |
| The same | `--offline check bans licenses sources` | 0 | `bans ok, licenses ok, sources ok` |
| The fetch, with a network | `fetch db` | 0 | Nothing. `advisory-dbs/` then holds `advisory-db-3157b0e258782691`, a shallow clone of 7.7 MB with no `FETCH_HEAD`, and an empty `db.lock` |
| The database, no network | `--locked --offline check` | 0 | `advisories ok, bans ok, licenses ok, sources ok` |
| The same | `--frozen check advisories` | 0 | `advisories ok` |
| The same | `check advisories` | 1 | `failed to fetch latest changes`, with the arguments `fetch --depth=1 -u origin +main:main`. `FETCH_HEAD` was there afterwards, with 0 bytes |
| Nothing below the root `advisory-dbs/` writable, `db.lock` in it | `--offline check advisories` | 1 | `failed to acquire advisory database lock: file lock error: failed to obtain lock file '…/db.lock': attempted to take an exclusive lock on a read-only path` |
| The root without write permission and without `db.lock` | the same | 1 | The same message |
| The root without write permission, a writable `db.lock` in it | the same | 0 | `advisories ok` |
| The root a disk image attached read-only, `db.lock` in it; `touch` there says `Read-only file system` | the same | 1 | The same message as in the first of these four |
| A writable root with no `db.lock`, the database directory without write permission | `--offline check advisories` | 0 | `advisories ok`. The run created `db.lock`. The same with `FETCH_HEAD` removed, where the tool runs `git show` in the clone |
| `FETCH_HEAD` 89 days old | `--offline check advisories` | 0 | |
| 91 days old | the same | 1 | `repository is stale (last update: 2026-08-27T02:56:00Z)` |
| `maximum-db-staleness = "P7D"`, 6 days old | the same | 0 | |
| The same limit, 8 days old | the same | 1 | `repository is stale` |
| Then `fetch db` without a network, which exits with 1 | the same | 0 | `advisories ok` |
| 8 days old again, the same failing fetch, and the time of `FETCH_HEAD` put back with `touch -r` | the same | 1 | `repository is stale (last update: 2026-11-18T03:57:00Z)` |
| No `FETCH_HEAD`, the file `HEAD` 8 days old, the commit of `HEAD` one day old | the same | 0 | |
| `db-path = "$SF_P38/elsewhere"`, the variable set | the same | 0 | |
| The same, the variable not set | the same | 1 | `error: failed to find variable` |
| `db-path` naming a directory that holds a clone made by `git clone --depth=1` under the name | the same | 0 | |
| That clone on a disk image, attached read-only at `advisory-dbs/advisory-db-3157b0e258782691` in the default place, below a writable root with no `db.lock` | `--locked --offline check` | 0 | `advisories ok, bans ok, licenses ok, sources ok`. The run created `db.lock` beside the mount |
| The same arrangement, with the 0.18.5 that the Mac holds | `--locked --offline check` | 1 | `failed to load advisory database: parse error`, at `crates/libcrux-poly1305/RUSTSEC-2026-0073.md`: `unsupported CVSS version: 4.0` |
| No database, with 0.18.5 | `--locked --offline check advisories` | 1 | `failed to open advisory database`: the directory `does not appear to be a git repository` |

With `-L info` the run that passed logged `gathered 17 crates` and `cached index metadata loaded`: the check for yanked crates read the index entries that `cargo fetch --locked` had left in `CARGO_HOME`, and warned of nothing.

What the source says on the same points, read and not run:

- **The lock.** `DbSet::load` in `src/advisories/helpers/db.rs` of 0.22.1 takes the lock before it looks at the kind of run, with `LockOptions::new(&lock_path).exclusive(false)`. In `tame-index` 0.27.2, `src/flock.rs`, the argument is whether a shared lock may stand in where the path is read-only, and `open` turns a permission error or the error number 30, `EROFS`, into `LockError::Readonly`. The disk image attached read-only gave that error on macOS. A read-only mount on Linux gives the same error number and therefore takes the same way; that was not run.
- **The time.** `get_fetch_time` in `src/git.rs` takes the modification time of `FETCH_HEAD`, and where the file is missing the later of the commit date of `HEAD`, which it asks `git show` for, and the modification time of the file `HEAD`.
- **The option.** `src/cargo-deny/check.rs` passes `Fetch::Disallow(maximum_db_staleness)` when `--offline` is set and `Fetch::Allow` otherwise, and `src/cargo-deny/main.rs` sets it for `--frozen` too. The changelog has under 0.20.0, of 2026-07-09: "refactored the CLI, moving some duplicated options/flags into the root and removing several deprecated options/flags/values". It names no option. The help text of 0.18.5 lists `-d, --disable-fetch` and that of 0.22.1 does not; that the option went with 0.20.0 is an inference from the two.
- **The name.** `url_to_db_path` in 0.18.5 joins the last segment of the address with a hash of the address in lower case. 0.22.1 gave the same name.

### `cargo mutants` and code that the build leaves out

```text
MISSED   src/lib.rs:3:5: replace linux_only -> i32 with 1 in 0s build + 0s test
MISSED   src/lib.rs:3:5: replace linux_only -> i32 with 0 in 0s build + 0s test
MISSED   src/lib.rs:3:5: replace linux_only -> i32 with -1 in 0s build + 0s test
MISSED   src/lib.rs:3:7: replace + with - in linux_only in 0s build + 0s test
MISSED   src/lib.rs:3:7: replace + with * in linux_only in 0s build + 0s test
10 mutants tested in 2s: 5 missed, 5 caught
```

The five mutants of the function that every target builds were caught. The command exited with 2.

### A bypass and a second ruleset

In the order of the calls. The actor is the operator's token throughout; the operator is the repository's admin.

| Rulesets on the base | Call | Answer |
|---|---|---|
| `p38-gates` | The ruleset as created | `current_user_can_bypass` is `pull_requests_only` |
| `p38-gates` | `PATCH /git/refs/heads/probe/p-38-base` to the head of the first branch | 422 `Repository rule violations found`, naming the approval of the last push and "2 of 2 required status checks are expected" |
| `p38-gates` | The pull request, read | `mergeable_state` is `blocked`. GraphQL: `mergeStateStatus` `BLOCKED`, `reviewDecision` `REVIEW_REQUIRED`, `viewerCanMergeAsAdmin` `false` |
| `p38-gates` | `PUT /pulls/131/merge` | 200, `merged: true`. No approval, no check |
| Both | The second ruleset as created | `current_user_can_bypass` is `never` |
| Both | `GET /rules/branches/probe/p-38-base` | Eight entries: `pull_request`, `required_status_checks`, `non_fast_forward` and `deletion`, once with `ruleset_id` 28133244 and once with 28133233, each with the parameters of its own ruleset |
| Both | `PUT /pulls/132/merge` | 405 `Repository rule violations found`, naming `Required status check "p38/ci" is expected.` and nothing else |
| Both | The GraphQL mutation `mergePullRequest` | An error of type `UNPROCESSABLE` with the same message |
| Both | `POST /statuses/{sha}` with the context `p38/ci` and the state `success`, then `PUT /pulls/132/merge` | 201, then 200, `merged: true`. No approval, and `p38/factory-check` was never reported |

Read the same day on this repository, as a reading of its own state and no part of the probe (`results/read-afterwards.txt`): `GET /rulesets/27671324` returns a ruleset named `main`, active, created on 2026-11-19 at 20:58 +01:00, for the default branch, with the rules `pull_request` with zero approvals, `non_fast_forward` and `deletion`, and no bypass actor. It holds no required check: the workflow of DEV-5 does not exist yet.

### Findings

**The review's fix for the step names an option that is gone.** `--offline` does what `--disable-fetch` did, and it also keeps `cargo` from the network when the tool reads the crate graph. Both versions take it.

**A pinned `cargo deny` can stop passing with no change to the repository.** The 0.18.5 on the Mac found the database and could not parse it: an advisory of 2026 holds a CVSS 4.0 score, which that version does not know. The database is fetched fresh and the tool is pinned (DEV-2), so the same can happen to any pin, in a session, in CI and in a worker on the same day.

**A worker cannot be shown the database's root read-only.** VAL-1 and SEC-6 had "read-only" for verify, and nothing had run it. What can be read-only is the database's own directory. The directory above it has to be the instance's own, since the tool opens its lock file there for writing. With git's own clone mounted read-only in the default place, the whole step passed.

**The limit on the age of the database cannot tell a fetch that failed from one that worked.** A session whose fetch fails at every start would keep a database that grows old while each run passes. Whoever fetches can keep the limit: with the time of `FETCH_HEAD` put back after the fetch that failed, the run failed again. DEV-14 asks that of the task. On a hosted runner a fetch that fails fails the job.

**The Mac cannot run the mutation step either.** The review found that the sandbox step has no place on the Mac. The mutation step joins it: a mutant in code that the build leaves out changes nothing that a test sees, and the tool counts it as missed. Any change to Linux-only code would fail the step there.

**Under the ruleset of 20.3 alone a pull request of the operator's needs no check.** The bypass took the approval, the approval of the last push and both required checks at once. `viewerCanMergeAsAdmin` said `false` and the pull request read as blocked, and the merge call succeeded all the same.

**A second ruleset is what holds a bypass actor to a check.** The bypass did not reach it. The refusal names the rule, over REST with status 405 and over GraphQL as an error, so a client can tell it from a conflict.

**Mode detection sees every ruleset's rules side by side.** A rule of a second ruleset does not replace or hide the first one's: the pull-request rule with zero approvals stood beside the one with one approval.

### Against the documentation

GitHub's documentation of rulesets was not read. A fetch tool asked for two pages of it, "About rulesets" and "Creating rulesets for a repository", at the addresses it had on record, and both returned 404. That rulesets which target the same branch are enforced together is therefore the observation above and nothing more, and it was observed for a bypass actor alone.

### What changed in the spec

The operator answered four questions on the same day, with these observations before them, each as recommended. D-41 records the answers.

1. DEV-3 has the whole set run in the development VM on the Mac, and clippy and the tests on the host. DEV-7 gains a column for the Mac outside the VM, and DEV-11 says that no step is reported as not run there.
2. DEV-2a gives the `cargo deny` step its form, `cargo deny --locked --offline check`, and the limit of 7 days. DEV-14 is new and says what `cargo xtask fetch` fetches, who runs it, and that it puts the time of the last fetch back when a fetch fails. DEV-6 has the job run it.
3. VAL-1 shows the database to an implementer session too. VAL-1a is new and says where and how. SEC-6 no longer shows the root read-only, 9.1 gives the host's clone a place, and the item of 20.1 cites VAL-1a.
4. VAL-5g and 13.1 say that `cargo deny` runs in verify or in CI.
5. DEV-8 keeps its ruleset beside the one of 20.3 and says that the repository has had the ruleset since 2026-11-19. DEV-9, BOOT-6 and the row of D-20 follow. DEP-5 is new and says how the mode detection reads more than one ruleset and what a further ruleset can still stop, DEP-4 accepts a ruleset with no bypass actor, and 20.3 names the second ruleset as an option.
6. P-38 and D-41 are rows of section 23, the roadmap names the fetch task in M0 and the host's database in M1b, and the status row and the entry of `16-spec-draft-4-review` count B6, C1 and C2 as addressed.

### Still open

- **Linux.** Every `cargo` case ran on macOS. That a read-only bind mount on Linux does what the read-only disk image did is read from `tame-index` and was not run. The development VM and a hosted runner can run `deny-cases.sh` once `sandbox-exec` is exchanged for a network namespace.
- **A worker's sandbox.** No sandbox showed the database to anything. Git refuses a repository that belongs to another user, and the tool runs `git show` in the clone where `FETCH_HEAD` is missing; whether the clone reads as the worker's own under bubblewrap's user namespace was not tried.
- **What the host does when its daily fetch fails,** given that the failure renews `FETCH_HEAD`.
- **A second advisory database, and `bans.std-replacements`,** which fetches data of its own and is off unless `deny.toml` turns it on.
- **An account without a bypass.** The scratch repository has one human account. That such an account needs the rules of both rulesets was not observed.
- **A bypass with the mode `always`,** a bypass through a team or an App, an organisation's ruleset and a classic branch protection beside a ruleset.
- **Other versions.** `cargo deny` 0.22.1 and `cargo mutants` 27.1.0 were run, and `cargo deny` 0.18.5 in two cases.
- **A further ruleset that asks more than the factory gives,** a required check that `required_checks` does not list for example. The mode does not show it (DEP-5).
- **A pin that the database outgrows.** Nothing says yet what a session, CI or the factory does on the day a pinned `cargo deny` cannot read the fresh database.

## P-39: where rustup puts a toolchain, what records its components, and whether its directory works alone

Answered 2026-11-26 for #88. The review of draft 4 (`16-spec-draft-4-review`) found that WS-7 resolves a toolchain "to an installed toolchain directory" without saying which directory, how its name follows from the file, or how presence is tested: finding B3. Its fix proposes rustup's `<channel>-<host triple>` as the name. What rustup makes on disk was observed before the operator was asked, on the operator's Mac.

**Answer.**

- **rustup puts a toolchain in `toolchains/<channel>-<triple>` below its home,** where the triple is that of the machine rustup runs on, here the Mac's. For the channels `1.100.0`, `1.100` and `stable` it made `1.100.0-aarch64-apple-darwin`, `1.100-aarch64-apple-darwin` and `stable-aarch64-apple-darwin`. The directory is named after the channel as it was asked for, not after the compiler it holds: all three held rustc 1.100.0.
- **`lib/rustlib/components` in the toolchain is a list of what is installed,** one name to a line. `cargo`, `rustc` and `rust-std` stand there with the Mac's triple after the name. `clippy` and `rustfmt` stand there as `clippy-preview` and `rustfmt-preview`, with the triple. A second target is the line `rust-std-<target>`. `rust-src` stands there with no triple.
- **Removing a component takes its line and its files away together.** After `rustup component remove clippy` the line was gone, and `cargo-clippy` and `clippy-driver` with it. After `rustup target remove` the line `rust-std-<target>` was gone, and the target's directory under `lib/rustlib` with it.
- **The directory works with no rustup.** With its `bin` first on a cleared `PATH`, and `HOME` and `CARGO_HOME` in new directories, a crate was built, tested, linted with clippy and checked by rustfmt, which formats nothing with `--check`. `rustc --print sysroot` named the directory.
- **It works from another place, and without write permission.** A copy under another path and name did the same, and so did that copy after `chmod -R a-w`. Through a symbolic link the four commands passed as well, and `rustc` named the directory that the link points at.
- **Without rustup, a `rust-toolchain.toml` beside the crate does nothing.** The crate's file named `1.97.1`, and the build ran on 1.100.0. `cargo +1.97.1 --version` failed with `no such command`.
- **A missing component is an unknown command, and a missing target a build error.** On a toolchain installed with the minimal profile, `cargo clippy` and `cargo fmt` exited with 101 and `no such command`. A check for a target whose `rust-std` was not installed exited with 101 and `can't find crate for std`.
- **rustup installs what a `rust-toolchain.toml` names.** In a directory whose file named `1.100.0` with `clippy`, and with an empty home, `rustup --version` downloaded and installed that toolchain, with the default profile.

### Method

Throwaway scripts on the branch `prototype/toolchain-layout`, at commit [`952ac8a`](https://github.com/sapientpants/software-factory/tree/952ac8a287b00ed9c772f031c9ffd67cd01095f0/xtask/prototype/toolchain-layout), with the output of each under `results/`. Both ran on macOS 27.0.1 on arm64, on one scratch directory that was empty at the start. The times below are those the session noted; the kept output holds none.

- **`install.sh`** runs rustup 1.29.3 with a cleared environment, in an empty directory, with `RUSTUP_HOME`, `CARGO_HOME` and `HOME` below the scratch directory. It installs `1.100.0` with `--profile minimal --component clippy --component rustfmt --target x86_64-unknown-linux-gnu`, and `1.100` and `stable` with `--profile minimal`. It then lists the home, the three directories, and the `components` file and `bin` of two of them, before and after a component and a target are removed and added again. Its last case gives rustup a second, empty home and runs `rustup --version` in a directory that holds a `rust-toolchain.toml`. The output is `results/install.txt`, of one run that ended at 06:53 UTC.
- **`use.sh`** runs `cargo` and `rustc` with `env -i`, with `PATH` set to the toolchain's `bin`, `/usr/bin` and `/bin`. No rustup and no shim is on that `PATH`, and `RUSTUP_HOME` and `RUSTUP_TOOLCHAIN` are not set. Each command has a target directory of its own, so that none passes on what another built. The crate has no dependency, one test, and a `rust-toolchain.toml` that names `1.97.1`. The copy is made with `cp -cR`. The output is `results/use.txt`, of a run at 07:07 UTC on the directory that `install.sh` had filled. A run at 06:53 had left `cargo test` out of two cases and had only built through the link; a review of this record found that the text said more than that run showed, and the script now runs the four commands in each case.

A first pass ran the same commands by hand, and two earlier runs of `install.sh` followed it; none of them is kept. One thing came out of it by accident and became the last case of `install.sh`: the script was started in this repository's directory, whose `rust-toolchain.toml` names `1.100.0`, and the first rustup command installed that toolchain with the default profile before the script asked for anything.

### What rustup made

```text
## its toolchains directory
1.100-aarch64-apple-darwin
1.100.0-aarch64-apple-darwin
stable-aarch64-apple-darwin
## 1.100.0: lib/rustlib/components
clippy-preview-aarch64-apple-darwin
cargo-aarch64-apple-darwin
rust-std-aarch64-apple-darwin
rust-std-x86_64-unknown-linux-gnu
rustfmt-preview-aarch64-apple-darwin
rustc-aarch64-apple-darwin
## 1.100 (minimal): lib/rustlib/components
cargo-aarch64-apple-darwin
rust-std-aarch64-apple-darwin
rustc-aarch64-apple-darwin
```

After `rustup component add rust-src` on the second, its file gained the line `rust-src`.

The same directory holds `multirust-channel-manifest.toml`, a file of about 1 MB that rustup keeps of the channel. Its table `renames` maps twelve names to a name with `-preview` after it, `clippy`, `rustfmt`, `llvm-tools`, `miri` and `rust-analyzer` among them. `results/install.txt` lists all twelve. In each, the new name is the old one with `-preview` at the end.

### What the directory did without rustup

| Case | `cargo build` | `cargo test` | `cargo clippy -- -D warnings` | `cargo fmt --check` |
|---|---|---|---|---|
| In place | 0 | 0 | 0 | 0 |
| A copy under another path and name | 0 | 0 | 0 | 0 |
| That copy after `chmod -R a-w` | 0 | 0 | 0 | 0 |
| Through a symbolic link | 0 | 0 | 0 | 0 |
| The toolchain of the minimal profile | 0 | 0 | 101, `no such command: clippy` | 101, `no such command: fmt` |

Each number is an exit status, and each command ran with `--offline` where it takes the option. `cargo check --target x86_64-unknown-linux-gnu` exited with 0 on the toolchain that held that target's `rust-std` and with 101 on the one that did not.

### What the rustup book says

Six pages of the book at `rust-lang.github.io/rustup` were read on 2026-11-26: the pages on overrides, toolchains, components, profiles, environment variables and installation. None says which version of rustup it describes. A script looked for each quotation below, and for the four things that the last point says are missing, in the text of the pages as fetched that day.

- **The file.** rustup reads `rust-toolchain.toml` or `rust-toolchain`, and "If both files are present in a directory, the latter is used for backwards compatibility." The `[toolchain]` table has five settings: `channel`, `path`, `profile`, `components` and `targets`. "`channel` and `path` are mutually exclusive", and with a `path` the other three "have no effect". "The components listed here are additive with the current profile." "The host platform is automatically included; the targets listed here are additive." "The `[toolchain]` section is mandatory, and at least one property must be specified", so a file without a `channel` is one that rustup takes. The page does not say what rustup does with a key it does not know.
- **A channel.** The grammar is `<channel>[-<date>][-<host>]`, where `<channel>` is `stable`, `beta`, `nightly` or a version, and a version is `<major.minor>` or `<major.minor.patch>`.
- **The profiles.** The minimal profile holds `rustc`, `rust-std` and `cargo`. The default profile adds `rust-docs`, `rustfmt` and `clippy`.
- **The home.** `RUSTUP_HOME` "Sets the root `rustup` folder, used for storing installed toolchains and configuration options", with `~/.rustup` as its default.
- **An installation by itself.** `RUSTUP_AUTO_INSTALL`, 1 by default, "installs the active toolchain when it is absent".
- **What the book does not say.** It names neither the directory `toolchains` nor the name of a toolchain's directory, and it mentions neither the `components` file nor a name with `-preview`. Those four rest on the observations above and on nothing else.

### Findings

**The review's proposed name is the one rustup uses.** The channel, a hyphen and the triple of the machine is the directory, so a rustup home that the operator fills is a toolchains directory as it stands, and the host needs no layout of its own.

**A channel that is no full version names a directory whose content moves.** `1.100` and `stable` each have a directory, and each holds whatever the last update left there. The path says nothing about the compiler in it. With a full version it does.

**Presence can be read without running anything.** The two programs are files, and every component and target is a line of one small file. A name of `rust-toolchain.toml` is found there as it is or with `-preview` after it, with the machine's triple at the end or without. That rule covers every line seen here and all twelve renames of the channel manifest, so the manifest need not be read.

**The record is rustup's own, and the pages read do not mention it.** A release of rustup that writes the file otherwise would make a present component read as missing. That stops a claim and names the component. It does not let a build run without one.

**A toolchain's directory is all that a worker needs of rustup.** It built from a path that rustup never gave it, with nothing in it writable. A sandbox can therefore show one toolchain's directory read-only, at whatever path it chooses, and no rustup home.

**The rule that keeps rustup off a worker's `PATH` has a reason that can be shown.** With rustup on the `PATH`, the file in the work tree decides which toolchain runs, and rustup goes to the network for one it lacks. Without it, the file decides nothing.

### What changed in the spec

The operator answered eight questions on the same day, with these observations before the first four, each as recommended. D-42 records the answers.

1. WS-7 says which file is read and which of its keys, that a channel is a full version, where the directory lies and what it is named, how a toolchain, a component and a target are found present, what a worker is shown, and which crate looks. WS-7a names the key of the tools directory, and CLI-6 says what `sf sandbox exec` does where a toolchain is missing.
2. 9.5 says that `Ecosystem` is pure, and 19.1 that `factory-daemon` looks at what the host has installed.
3. 16.4 is new and holds every key of the operator configuration of version 1. CFG-5 is new and says what the key sets of version 1 are, CFG-6 is new and says what makes the file invalid, and CFG-2 says when a key joins a version without a new number. 16.1, 16.2 and SEC-11 follow.
4. BUD-3 puts the price table into the operator configuration and says what a row holds, and step 1 of the claim looks the rows up (8.2).
5. 9.4 and BOOT-6 say that the capture limits and the session limits are keys of the operator configuration alone.
6. CLI-7 is new and puts `sf init` into M5. 13.5 and 4.4 follow.
7. P-39 and D-42 are rows of section 23, the roadmap names the configuration types and the lookup in M0, the price table in M1a and `sf init` in M5, `GLOSSARY.md` gains two terms, and the status row and the entry of `16-spec-draft-4-review` count B3 and B4 as addressed.

### Still open

- **Linux.** Everything ran on macOS. That rustup names the directory `1.100.0-x86_64-unknown-linux-gnu` on the server, and that the `components` file has the same form there, was not observed. The operator sees both when the server is provisioned.
- **A sandbox.** No toolchain was shown to a sandbox. The cold build of M0's exit check is the first build with a toolchain that bubblewrap shows read-only (BOOT-3).
- **A dated channel.** No `nightly-YYYY-MM-DD` was installed, so the name of its directory is the grammar's and was not seen. WS-7 does not accept one.
- **Other versions.** rustup 1.29.3 and the toolchain 1.100.0 were run. An older toolchain's `components` file was not read.
- **A toolchain that rustup did not install,** from the standalone installer or built from source.
- **A component with a target of its own in its name,** `gcc-x86_64-unknown-linux-gnu` of the renames for one, and a component of the `complete` profile. Only `clippy`, `rustfmt` and `rust-src` were added.

## P-40: a repository layout inside a checkout, a moved file in a diff, an export used twice, and two names with one fold

Answered 2026-11-26 for #89. The review of draft 4 (`16-spec-draft-4-review`) found four points where the text on capture, the diff and the export left the outcome open: findings E3, S2, S5 and S6. Two of them are points that P-7 had left under "Still open", and its record says of the second what git "would" do. One is a point that P-30 had left open. What git does in each of the four was observed before the operator was asked, on the operator's Mac and in a Debian container on it.

**Answer.**

- **git takes a directory under any name for a repository when it holds `HEAD` with `objects` and `refs`, or `HEAD` with `commondir`.** `HEAD` was a file with a ref, a file with 40 hex digits or a symbolic link. `objects` and `refs` were directories, symbolic links to `.`, or empty regular files of mode 0755. A `config` was not needed. The directory was not taken where `refs` was missing, where `HEAD` held the word `hello`, or where `objects` and `refs` were files of mode 0644.
- **Started in such a directory, or two directories below it, git ran what the directory's `config` named.** An alias ran in every layout that was taken and had a `config`. The fsmonitor ran on `git status` in every one of those but the layout with `commondir`, where `status` stopped with `this operation must be run in a work tree`. The same happened in a clone of the repository that held the directories.
- **The `config` need not lie in the directory.** The alias and the fsmonitor ran where `config` was a symbolic link to a file outside it, and where `config` named such a file in `include.path`. With `commondir`, the `config` that git read is that of the directory which the file names.
- **On the Mac the names need not be in that letter case.** `head`, `Objects`, `REFS` and `Config` were taken there, and not in the container, whose file system is case-sensitive.
- **At the root of a checkout git takes the `.git`.** The same tree copied without its `.git`, as an export holds it, was taken for a repository at its root, and git ran the alias there and in a subdirectory.
- **`safe.bareRepository = explicit` made git refuse every layout that it had taken,** in the global configuration, in the system configuration and on the command line, with `fatal: cannot use bare repository '<path>' (safe.bareRepository is 'explicit')`. A `[safe] bareRepository = all` in the directory's own `config` changed nothing. The setting in the configuration of the surrounding repository alone was not read: the alias ran.
- **Under that setting the rest worked as before:** an ordinary repository at its root and in a subdirectory, the inside of its `.git`, a linked worktree, and push, clone, fetch and `ls-remote` with a bare repository named by its path. git started inside a bare repository was refused, and worked with `--git-dir=.` or with `GIT_DIR=.`.
- **`git diff-tree` detects no rename unless it is asked to, and `git diff` detects them.** Both gave the same lines with `--no-renames`. `diff.renames = copies` in the repository's configuration changed the output of neither. With detection, a file that moved is one entry.
- **The export commands do not make a directory clean.** Run a second time on a directory that had been written to, `checkout-index -a` left every changed file, printed `already exists, no checkout` for each and exited with 1. With `-f` it wrote the candidate's files again and exited with 0, and a file that the candidate does not hold stayed.
- **git accepts a tree with two paths that have one fold, and a file system that is not case-sensitive holds one of them.** `fsck --strict` and `index-pack --strict` accepted seven such trees. In the container the export held both paths of each. On the Mac it held one file of each pair of files, with exit status 1; two directories became one, with exit status 0; and a symbolic link beside a directory stopped the export with exit status 128.
- **On the Mac a layout can be put together from two directories.** A tree with `fix/HEAD`, and with `FIX/config`, `FIX/objects` and `FIX/refs`, was exported there as one directory, and git started in it ran the alias of the `config`. In the container the export held two directories and neither was a repository.

### Method

Throwaway scripts on the branch `prototype/capture-edges`, at commit [`cf87255`](https://github.com/sapientpants/software-factory/tree/cf87255be2878b11a26d687d2a5406627f934705/xtask/prototype/capture-edges), with the output of each under `results/`, one file for each system. Each script takes a scratch directory and works below a directory of its own in it. Every git process has a cleared environment, a home in the scratch directory, `GIT_CONFIG_NOSYSTEM=1` and a global configuration that the script names, so the operator's own configuration plays no part.

| Run | git | File system of the scratch directory |
|---|---|---|
| macOS 27.0.1 on arm64 | 2.56.1 | APFS, which took `caseprobe` for `CaseProbe` |
| Debian 13.8 in Docker on the same machine, arm64, as an unprivileged user | 2.47.3 | overlayfs, which did not |

2.47.3 is the version of the server (4.4). Each version of git ran on one of the two file systems and not on the other. The times below are in UTC and are those the session noted; the kept output holds none.

- **`bare.sh`** makes a repository `outer/` and fourteen directories in its work tree, A1 to A12, A14 and A15, each with some of the files of a git directory. A13 is a second repository with those files at its root, and a copy of it without its `.git`. The `config` of each names a canary script as the alias `st` and as `core.fsmonitor`, and sets `core.bare = false` and `core.worktree = ..`, so that `git status` has a work tree to read. In each directory the script starts `git rev-parse --git-dir`, `git st` and `git status --porcelain`, and prints for each the exit status, the first line of output and what the canary logged. It then commits the directories, lists the entries of the commit, clones the repository and runs the three commands in the clone, in each of the ten directories that git had taken on at least one system. Parts C and D repeat commands in those ten with `safe.bareRepository = explicit` in the global configuration, on the command line and in a system configuration, and in two of them with the setting in the configuration of `outer/` alone. Part E runs under the setting what an operator does with repositories of their own. The kept runs ended at 09:22 and 09:23.
- **`renames.sh`** makes a base commit with a `clippy.toml`, a workflow, a `build.rs`, a `Cargo.toml` and a symbolic link, and a candidate that moves the first three and the link and copies the fourth; the moved `build.rs` gains a line. It prints the diff of the two trees from `git diff-tree -r --raw` and from `git diff --raw`, each with no option, with detection and with `--no-renames`, then with `diff.renames = copies` in the repository's configuration, and last as `--numstat` and `--name-status`. The kept runs ended at 08:46 and 08:47.
- **`export.sh`** makes a bare `host.git` with one commit and runs the two export commands of 9.4 into a new directory, with the attribute source of WS-11. A stand-in for verify then rewrites two files of the directory, takes the executable bit from a third and adds a fourth. The script runs the export commands on that directory again, then on a second such directory with `-f`, then into a third directory that is new. 08:46 and 08:47.
- **`case.sh`** builds seven trees with `git mktree` from two blobs, so that no file system has to hold two paths of one fold. For each it runs `fsck --strict`, makes a pack of the commit and feeds it to `index-pack --stdin --strict` in an empty repository, and runs the export commands into a new directory, whose files it lists with their first line. It then clones a branch that holds the first tree. Its last part exports a tree that holds `fix/HEAD` and, in a second directory, `FIX/config`, `FIX/objects` and `FIX/refs`, the last two as empty files of mode `100755`, and starts `git st` and `git rev-parse --git-dir` in what the export made of the two; the `config` names an alias that prints a line. 09:22 and 09:23.

Earlier runs the same day are not kept. `export.sh` asked `stat` for a file's mode in the form of macOS alone. `case.sh` printed a notice of `fsck` about a repository without a branch, whose wording differs between the two versions of git, and now leaves it out. The first commit of the branch holds the runs that the operator's answers followed. A review of this record then found that it said of every layout what `bare.sh` had run on some: the clone on five directories, the system configuration and the command line on one each, and A8 under no setting. It also found that the exit status printed for `git add -A` was that of a `sed` behind it, and it named cases that no script had: a `config` that reads from outside its directory, a file added to one of two directories with one fold, and the root of a copy without its `.git` beyond `rev-parse`. The scripts were changed for each point and run again, which gave the cases A14 and A15 and the second half of A13 in `bare.sh`, and the seventh tree and the last part of `case.sh`. In the cases that both runs hold, no outcome differed.

### A directory that git takes for a repository

"The directory" means that `git rev-parse --git-dir` named the directory itself, and "outer" that it named `outer/.git`. "Ran" means that the canary ran. The two runs agree except in A7.

| | The directory holds | `rev-parse --git-dir` | `git st`, the alias | `git status` |
|---|---|---|---|---|
| A1 | `HEAD` with `ref: refs/heads/main`, `config`, `objects/keep`, `refs/keep` | The directory | The canary ran | The canary ran, as the fsmonitor |
| A2 | The same without `config` | The directory | Not run | Not run |
| A3 | `objects` and `refs` are symbolic links to `.` | The directory | Ran | Ran |
| A4 | `objects` and `refs` are empty regular files of mode 0755 | The directory | Ran | Ran |
| A5 | `objects` and `refs` are empty regular files of mode 0644 | Outer | `'st' is not a git command` | Nothing ran |
| A6 | `HEAD` and `commondir`, which holds `../a6common`; that directory holds `config`, `objects/keep` and `refs/keep` | The directory | Ran | Exit status 128, `this operation must be run in a work tree`; nothing ran |
| A7 | `head`, `Config`, `Objects/keep`, `REFS/keep` | macOS: the directory. Linux: outer | macOS: ran. Linux: not a git command | macOS: ran. Linux: nothing ran |
| A8 | `HEAD` holds 40 hex digits | The directory | Ran | Ran, and then exit status 128 |
| A9 | `HEAD` is a symbolic link to `refs/heads/main` | The directory | Ran | Ran |
| A10 | `HEAD` holds the word `hello` | Outer | Not a git command | Nothing ran |
| A11 | `HEAD`, `config` and `objects/keep`, no `refs` | Outer | Not a git command | Nothing ran |
| A12 | The files of A1; git started in `sub/deep` below it | The directory, two levels up | Ran | Ran |
| A13 | The files of A1 at the root of a second repository, beside its `.git` | `.git` | Not a git command | Nothing ran |
| A13, copied without its `.git` | The same files at the root of a directory that is in no repository | The directory | Ran | Ran |
| A14 | The files of A1, with `config` a symbolic link to `../a14cfg/config` | The directory | Ran | Ran |
| A15 | The files of A1, with a `config` that holds `[include] path = ../a15cfg/extra`; that file names the alias and the fsmonitor | The directory | Ran | Ran |

Started in `a6common`, which has no `HEAD`, git named `outer/.git`. Started in a subdirectory of A13 it named that repository's `.git`. Started in a subdirectory of the copy without the `.git`, `git st` ran the canary.

`git add -A` and `git commit` took the fourteen directories of `outer/` with exit status 0 and without a message, and the commit holds every file of each. It holds `a3/objects`, `a3/refs`, `a9/HEAD` and `a14/config` as entries of mode `120000`, and `a4/objects` and `a4/refs` as entries of mode `100755`. In a clone the three commands gave what they gave in the work tree, in each of `a1`, `a3`, `a4`, `a6`, `a8`, `a9`, `a12/sub/deep`, `a14` and `a15`, and in `a7` what the file system of the run allows.

### `safe.bareRepository = explicit`

| Where the setting stands | Started in | Outcome |
|---|---|---|
| The global configuration | `a1`, `a3`, `a4`, `a6`, `a8`, `a9`, `a12/sub/deep`, `a14`, `a15`, and on macOS `a7` | `rev-parse` and `status`: exit status 128, `fatal: cannot use bare repository '<path>' (safe.bareRepository is 'explicit')`. `git st`: `'st' is not a git command`. The canary did not run |
| The global configuration, and `[safe] bareRepository = all` in the `config` of `a1` | `a1` | The same |
| The command line, `-c safe.bareRepository=explicit` | The same ten | `rev-parse`: exit status 128 and the same message |
| The configuration of `outer/` alone | `a1`, `a3` | `git st` ran the canary |
| The system configuration, the global one empty | The same ten | `rev-parse` and `git st` as in the first row |

In the container `a7` is no repository, and the commands there gave under each setting what they gave without it.

With the setting in the global configuration:

| What was run | Outcome |
|---|---|
| `git status` at the root of `outer/`, `git rev-parse --show-toplevel` in a subdirectory | Exit status 0 |
| `git rev-parse --git-dir` in `outer/.git` and in `outer/.git/refs` | Exit status 0 |
| `git status` in a linked worktree of `outer/` | Exit status 0 |
| `git rev-parse --git-dir` inside a bare repository made with `git init --bare` | Exit status 128, the message above |
| The same with `--git-dir=.`, and with `GIT_DIR=.` in the environment | Exit status 0 |
| `git push`, `git clone`, `git fetch` and `git ls-remote` with that bare repository named by its path | Exit status 0 |

### A file that moved, in a diff of two trees

The candidate moves `clippy.toml` to `notes/lints.txt` and `.github/workflows/ci.yml` to `docs/ci-example.yml` with their bytes unchanged, moves `build.rs` to `src/gen.rs` and adds a line, moves the symbolic link `cfg` to `cfg2`, and copies `Cargo.toml` to `vendor/Cargo.toml`. The two runs gave the same lines.

`git diff-tree -r --raw` with no option, and with `--no-renames`:

```text
:100644 000000 cf6e8a1 0000000 D	.github/workflows/ci.yml
:100644 000000 9b8c2bb 0000000 D	build.rs
:120000 000000 71e9f31 0000000 D	cfg
:000000 120000 0000000 71e9f31 A	cfg2
:100644 000000 2642ab8 0000000 D	clippy.toml
:000000 100644 0000000 cf6e8a1 A	docs/ci-example.yml
:000000 100644 0000000 2642ab8 A	notes/lints.txt
:000000 100644 0000000 86e9888 A	src/gen.rs
:000000 100644 0000000 184c20d A	vendor/Cargo.toml
```

`git diff-tree -r --raw -M`, and `git diff --raw` with no option:

```text
:120000 120000 71e9f31 71e9f31 R100	cfg	cfg2
:100644 100644 cf6e8a1 cf6e8a1 R100	.github/workflows/ci.yml	docs/ci-example.yml
:100644 100644 2642ab8 2642ab8 R100	clippy.toml	notes/lints.txt
:100644 100644 9b8c2bb 86e9888 R096	build.rs	src/gen.rs
:000000 100644 0000000 184c20d A	vendor/Cargo.toml
```

With `-C --find-copies-harder` the last line became `C100	Cargo.toml	vendor/Cargo.toml`. `git diff --raw --no-renames` gave the first block. With `diff.renames = copies` in the configuration of the repository, `diff-tree` with no option still gave the first block and `git diff` the second.

The lines that `--numstat` counts for the three files that moved, as added and deleted:

| | `--no-renames` | `-M` |
|---|---|---|
| `clippy.toml`, 40 lines | 40 deleted at the old path, 40 added at the new one | 0 and 0 |
| The workflow, 30 lines | 30 deleted, 30 added | 0 and 0 |
| `build.rs`, 30 lines and one more | 30 deleted, 31 added | 1 added |

### An export that is used a second time

The candidate holds `src/lib.rs`, `tests/t.rs` and an executable `run.sh`. The stand-in for verify rewrites the first two, takes the executable bit from the third and adds `planted.rs`. The two runs gave the same lines.

```text
## B. A verify writes to it; then the same two commands on the same directory
  after the verify:
    src/lib.rs   -rw-r--r--  pub fn answer() -> u32 { 41 } // rewritten
    tests/t.rs   -rw-r--r--  assert_eq!(answer(), 41);
    run.sh       -rw-r--r--  #!/bin/sh
    planted.rs   -rw-r--r--  mod planted;
  the second export:
    run.sh already exists, no checkout
    src/lib.rs already exists, no checkout
    tests/t.rs already exists, no checkout
    checkout-index -a : exit=1
    src/lib.rs   -rw-r--r--  pub fn answer() -> u32 { 41 } // rewritten
    tests/t.rs   -rw-r--r--  assert_eq!(answer(), 41);
    run.sh       -rw-r--r--  #!/bin/sh
    planted.rs   -rw-r--r--  mod planted;

## C. The same with checkout-index -f
  the second export:
    checkout-index -a -f: exit=0
    src/lib.rs   -rw-r--r--  pub fn answer() -> u32 { 41 }
    tests/t.rs   -rw-r--r--  assert_eq!(answer(), 42);
    run.sh       -rwxr-xr-x  #!/bin/sh
    planted.rs   -rw-r--r--  mod planted;
```

An export into a third, new directory held the three files of the candidate with their bytes and modes, and no `planted.rs`.

### Two names with one fold

`fsck --strict` exited with 0 on each of the seven trees, and on the tree of the last part, and printed nothing but the notice that the script leaves out, and `index-pack --strict` exited with 0 on a pack of each, on both versions of git. What the export commands then left:

| The tree holds | Linux, case-sensitive | macOS, APFS |
|---|---|---|
| `README.md` and `readme.md` | Both files, exit status 0 | `README.md` alone; `readme.md already exists, no checkout`, exit status 1 |
| The directories `SRC`, with `b.rs`, and `src`, with `a.rs` | Both directories, exit status 0 | One directory `SRC` with `a.rs` and `b.rs`, exit status 0 and no message |
| A symbolic link `Docs` and a directory `docs` with a file | Both, exit status 0 | The link alone; `fatal: cannot create directory at 'docs': File exists`, exit status 128 |
| `STRASSE.txt` and `straße.txt` | Both files, exit status 0 | `STRASSE.txt` alone, exit status 1 |
| `é.md` as U+00E9 and as `e` with U+0301 | Both files, exit status 0 | One file, with the content of the second, exit status 1 |
| `AGENTS.md` and `AGENTſ.md`, with U+017F | Both files, exit status 0 | `AGENTS.md` alone, exit status 1 |
| `SRC/a.rs` and `src/a.rs` | Both files, exit status 0 | `SRC/a.rs` alone; `src/a.rs already exists, no checkout`, exit status 1 |

In each pair of files the Mac kept the content of the name that comes first in the order of the tree, which is the order of the bytes.

A clone of a branch that holds the first tree, on the Mac:

```text
warning: the following paths have collided (e.g. case-sensitive paths
on a case-insensitive filesystem) and only one from the same
colliding group is in the working tree:

  'README.md'
  'readme.md'
clone: exit=0
status:  M README.md
holds: readme.md
```

In the container the clone held both files and `git status` printed nothing.

The tree of the last part, exported on the Mac:

```text
  checkout-index -a: exit=0
  the export holds:
    ./FIX/HEAD: ref: refs/heads/main
    ./FIX/config: [core]
    ./FIX/objects: 
    ./FIX/refs: 
  git st in fix/: the alias of the config ran
  git rev-parse --git-dir in fix/: .
  git st in FIX/: the alias of the config ran
  git rev-parse --git-dir in FIX/: .
```

In the container the export held `fix/HEAD` and the three files of `FIX/`, `git st` was no git command in either directory, and `git rev-parse --git-dir` ended with `fatal: not a git repository`.

### Findings

**The review's test for a layout was too narrow.** Finding S2 proposes to reject "a directory that holds `HEAD`, `objects/` and `refs/` together". git also took a directory where the last two were symbolic links or executable files, and one that held `HEAD` and a file `commondir` and neither of the two. A rule that asked for two directories would have let those through. A rule on the names of the entries covers every layout that was taken here.

**The paths have to be folded.** A tree that is captured on Linux with `head`, `Objects` and `REFS` is a repository on the operator's Mac, and so is one whose entries lie in two directories that the Mac takes for one.

**A rule on the names inside one directory is too narrow for a pair as well.** Where a tree holds `src` and `SRC`, a file `a.rs` in each is one file on the Mac. The paths have to be compared whole.

**A layout can read its configuration from outside its directory,** through a symbolic link, through `include.path` and through `commondir`. A rule that guards the paths below a layout does not guard those files.

**The root of a checkout is safe, and the root of a copy without `.git` is not.** git looks for `.git` first. An export has none. A layout at the root of a tree ran its alias in a copy that was made with `cp`. An archive of a repository and the context of a container build would be such copies too, and neither was made.

**The setting is a second layer and no substitute.** It has to stand in a configuration that the checkout cannot write, it is the operator's to set on each machine, and nothing in a repository can tell whether it is set. It stopped everything that was tried.

**`diff-tree` is safe as P-7 and P-30 ran it, and the option is still worth giving.** Neither command of the host has to rely on what git does with no option: `git diff` on the same trees gave the renames.

**A moved protected file leaves both paths in a diff without detection.** `clippy.toml` is a deletion that the pattern `clippy.toml` matches, and the workflow a deletion under `.github/workflows/`. With detection each was one entry that names both paths, and a rule that took the second of them would have matched neither.

**A link under a new name is two entries of mode `120000`,** a deletion and an addition, which answers the point that P-30 left open under "Rename detection".

**The cost of no detection is in the size budget.** The three moves count 201 lines without detection and 1 with it.

**An export has to be a new directory each time.** Without `-f` the second export fails and leaves the first verify's files, and a host that did not read the exit status would run verify on them. With `-f` a planted file stays, and a file of that kind is what a build picks up.

**What the fold takes for one name, the Mac's file system took for one name,** in the seven pairs here as in the 21 of P-29, and git has no check for it at any layer that 9.4 uses.

### What changed in the spec

The operator answered six questions on the same day, each as recommended, with the observations of the first commit before them. D-43 records the answers, the two points in which the text differs from them after the review, and what was not asked.

1. 9.4 step 3 names two more rejections, and WS-12 and WS-13 are new and say what each reads, why, what a base tree may hold and what was not taken. 12.3 and 12.4 have the host make the two tests on the tree of a test-merge and of a base update, and 8.2 and 20.1 refuse a base tree with a layout at its root. WS-15 is new and holds the git setting on the operator's machines, which 4.4 and DEV-3 cite.
2. WS-14 is new: an export belongs to one stage execution. 9.1 has `exec/<seq>/export/` in place of `export/<sha>/`, the export paragraph of 9.4 and INV-11 follow, and 8.4 says that an export is no journalled sub-step.
3. VAL-5a says that no diff of the host detects a rename or a copy, and what that costs in the size budget. VAL-5f gains the row of a link under a new name.
4. WS-8 says that every git command of the host names its repository.
5. WS-9 names the two cases for the suite, and 19.4 the tests: the trees and layouts of this probe as tables, a tree that a base update merged, an export that a verify wrote to, and the diff of a candidate that moves a protected file.
6. VAL-5d says that capture reads the fold, the roadmap has M0 build it, and M1a builds the matcher over it.
7. 20.1 lists the pairs and the layouts of a default branch as advisory items. 13.1 gains a row and 23.3 an item. P-40 and D-43 are rows of section 23, `GLOSSARY.md` gains the term "Export", and the status row and the entry of `16-spec-draft-4-review` count E3, S2, S5 and S6 as addressed.

### Still open

- **The factory's sandbox, and the server.** Nothing ran in either. The container has the server's version of git and not its kernel or its file system.
- **A program that reads a repository without the `git` CLI.** cargo with its own git library, an editor's integration, or a shell prompt that parses `.git` by itself. Whether any of them takes such a layout for a repository, and whether it honours `safe.bareRepository`, was not tried.
- **A file system on each version of git.** git 2.56.1 ran on APFS alone and git 2.47.3 on overlayfs alone, so no case tells a difference of version from one of file system.
- **Other settings of a `config` that run a command.** An alias and the fsmonitor were tried, and not a pager, an editor, a credential helper, `core.sshCommand`, a diff or merge driver, or a hook through `core.hooksPath`.
- **The versions between.** git 2.42 to 2.46 and 2.48 to 2.55 were not run; the floor of 4.4 is 2.42. Since 2026-11-26 that floor is 2.47.3 (D-50). The git documentation was not read for the version that first knows `safe.bareRepository`.
- **The rules themselves.** No walk of a tree was written, and no base update was made. The cases of this record are the fixtures for the one that M0 builds, with the fold that M0 builds; what the fold makes of each name was taken from VAL-5d and P-29 and not computed here.
- **The spellings that VAL-5d does not fold.** A name with a code point that HFS+ ignores, or a short name of NTFS, in the place of `HEAD`, `objects` or `refs`, or beside its counterpart in a pair.
- **A file system that is case-sensitive and normalises,** or the reverse.
- **A layout as a fixture.** What an issue does whose tests need a repository on disk. A round cannot commit one; a test can build it when it runs.

## P-8, the paging part: an issue with more entries than one page

Answered 2026-11-26 for #91, on issue 133 of `sapientpants/sf-scratch`, between 12:29 and 12:38 UTC. The first run of P-8 left open what a read returns where an issue holds more edits or events than one page, and the run under the scratch App's token did not touch it. The review of draft 4 found that rule 6 of 5.3 says "one GraphQL read" all the same (`16-spec-draft-4-review`, finding E2). One script made the issue, wrote to it and read it, with `curl` 8.7.1 on macOS 27.0.1: the writes with the operator's OAuth token, as `gh` 2.105.0 holds it, but for three that an installation token of the scratch App made (`17-scratch-app`), and every read that was made before the issue was changed once more, once with each token. GitHub's documentation was not read for any of this.

**Answer.**

- **The events and the comments page, and they come oldest first.** `timelineItems(last: 100, …)` and `comments(last: 100)` return the newest 100, and the same connection with `before` set to the `startCursor` of that page returns the ones before them. `first: 100` returns the oldest 100. `totalCount` is the size of the whole list on every page.
- **A cursor holds after the issue changed.** The page before an old cursor was the same after the issue had gained an edit, a rename, a comment and a label event, and after the comment that the cursor names was deleted.
- **The edit history ends at 100 entries.** Within those it paged, 50 at a time. After 105 body edits the read held the text as created and the newest 99 edits, said `totalCount: 100` and offered no further page. The six oldest edits were gone from it, an edit by the scratch App among them. After one more edit the oldest of the 99 was gone too. Nothing in the response says that an entry is missing.
- **The App's token read what the operator's read,** in each of 25 pairs of responses.

### Method

The script signed a JSON Web Token with the App's private key, through `openssl` 4.1.0, asked for one installation token restricted to the scratch repository, kept it in a shell variable and revoked it when it ended, as the scripts of #82 did. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

What the script wrote to issue 133, in this order, with a second between two writes:

| Write | By | Count |
|---|---|---|
| The issue, with the title `P-8 probe: paging, title 0` and a body that ends `Body 0.` | The operator | 1 |
| A body edit, a rename and a comment, each a call of its own | The scratch App | 3 |
| The label `probe:p-8` added, then removed | The operator | 2 |
| For each number from 2 to 105: one `PATCH` that sets a new title and a new body, then a comment | The operator | 208 |
| The label added once more, after the `PATCH` of number 50 | The operator | 1 |
| The label removed and added again, then a rename without an edit | The operator | 3 |

So when the reads began the issue had been given 105 body edits after its text as created, 106 renames, three `labeled` and two `unlabeled` events, and 105 comments. The App's edit is the oldest body edit, its rename the oldest event and its comment the oldest comment, so that each stands on the last page of a read that begins at the newest.

Each connection was asked with `first` and with `last`, with and without a cursor, each time with `totalCount` and `pageInfo`, and the events also with `filteredCount` and `pageCount`. The events were asked with `itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT]`, as the query of the first run has it, unless a row says otherwise. Every query also asked for `rateLimit { cost }`.

The scripts and every response are on the branch `prototype/issue-history-paging`, at commit [`745f909`](https://github.com/sapientpants/software-factory/tree/745f909a2226c2ffc3c9f44e22a74589c0048715/crates/factory-github/prototype/issue-paging). They are throwaway code. Issue 133 stays on the scratch repository, closed.

### The edit history

`userContentEdits` lists the newest entry first, as the first run found.

| Asked | Returned |
|---|---|
| `first: 100` | 100 entries: the edits numbered 105 down to 7, and the text as created. `totalCount` 100, `hasNextPage` false |
| `first: 100`, `after` the `endCursor` of that page | No entry. `hasNextPage` false, both cursors null |
| `last: 100` | The same 100 entries in the same order. `hasPreviousPage` false |
| `last: 100`, `before` the `startCursor` of that page | No entry |
| `first: 50`, then `after` its `endCursor`, then once more | The edits 105 to 56 with `hasNextPage` true; the edits 55 to 7 and the text as created with `hasNextPage` false; no entry |
| `first: 101` | An error of type `EXCESSIVE_PAGINATION`: "Requesting 101 records on the `userContentEdits` connection exceeds the `first` limit of 100 records." |
| Neither `first` nor `last` | An error of type `MISSING_PAGINATION_BOUNDARIES` |
| `first: 100`, after one more body edit, number 107 | 100 entries: the edit 107, the edits 105 down to 8, and the text as created. `totalCount` 100 |

The edits numbered 1 to 6 are in no response, and after the last edit number 7 is in none either. Number 1 is the App's, made two seconds after the issue was created. Every one of the 100 entries names the operator as its `editor`. `includesCreatedEdit` is true, `lastEditedAt` is the time of the newest edit, and the issue's `author` and `editor` name the operator.

The entry for the text as created stayed in the list at both reads, as its last entry. It carries the author as `editor`, as the first run found.

### The events

| Asked | Returned |
|---|---|
| `first: 100` | The oldest 100: from the App's rename to the rename numbered 97. `totalCount` 111, `hasNextPage` true |
| `first: 100`, `after` the `endCursor` of that page | The other 11, to the last rename. `hasNextPage` false, and `hasPreviousPage` false as well |
| `last: 100` | The newest 100: from the rename numbered 10 to the last rename, number 106. `totalCount` 111, `hasPreviousPage` true |
| `last: 100`, `before` the `startCursor` of that page | The other 11, the oldest: the App's rename, the first `labeled` and `unlabeled` event, and the renames 2 to 9. `hasPreviousPage` false, and `hasNextPage` false as well |
| `last: 1`, with `itemTypes: [LABELED_EVENT]` | The last `labeled` event, of 12:35:59. `totalCount` 3 |
| `last: 1`, with `itemTypes: [RENAMED_TITLE_EVENT]` | The last rename, of 12:36:01. `totalCount` 106 |
| `last: 101` | 101 events and no error |
| `last: 100`, with no `itemTypes` | The newest 100 of 216 items: 49 comments among them, since a comment is an item of the timeline |

`totalCount` was the count of the items of the types asked for, on every page: 111 for the three types, with a cursor or without. `filteredCount` was 111 without a cursor and 11 with one, so it counts what lies on the asked side of the cursor. `pageCount` was the number of items in the response.

`pageInfo` says of a page only what lies in the direction that was asked: with `first` and `after`, `hasPreviousPage` was false on the second page, and with `last` and `before`, `hasNextPage` was false on the page of the 11 oldest, where 100 newer ones exist.

### The comments

| Asked | Returned |
|---|---|
| `last: 100` | The newest 100, numbers 6 to 105. `totalCount` 105, `hasPreviousPage` true |
| `last: 100`, `before` the `startCursor` of that page | The other 5: the App's comment and the numbers 2 to 5 |
| `first: 100` | The oldest 100, from the App's comment to number 100. `hasNextPage` true |

### One query for all three

One query asked for the issue's title, body, `lastEditedAt`, `author` and `editor`, and for the newest page of each list: `userContentEdits(first: 100)`, `timelineItems(last: 100, …)` and `comments(last: 100)`. It returned what the three single queries had returned. Its `rateLimit.cost` was 1, as that of every query of this run.

### A cursor after the issue changed

The script kept the `startCursor` of the newest page of the events and of the comments, as read at 12:36. At 12:37:17 the operator's token edited the body and the title in one call, added a comment and removed the label. The next page was then asked with the old cursor.

| Asked with the old cursor | Returned |
|---|---|
| The events, `last: 100`, `before` | The same 11 events as before the change. `totalCount` now 113 |
| The comments, `last: 100`, `before` | The same 5 comments. `totalCount` now 106 |
| The comments again, after the comment that the cursor names was deleted through REST | The same 5 comments. `totalCount` 105 |

A read without a cursor, made after the change, returned the newest 100 as they then were: the events from the rename numbered 12 to the `unlabeled` event, and the comments 7 to 106.

A cursor is the string `cursor:v2:` and a few bytes after it, in base64. For a comment those bytes hold the comment's `databaseId`, and for an event its time in milliseconds and the id that REST gives the event. That reading of the bytes is an **(inference)** from four cursors. It fits what was seen: a cursor names a place in the list by what the item is, and not by how many items stand before it.

For the edit history the same question has no answer here: its first page was its only page.

### REST

`GET /issues/133/events`, which holds the rename and label events and nothing of the edit history (P-8).

| Asked | Returned |
|---|---|
| No `per_page` | The oldest 30, and a `Link` header whose `last` is page 4 |
| `per_page=100` | The oldest 100, `last` page 2 |
| `per_page=100&page=2` | The other 11, to the last rename |
| `per_page=100&page=9` | An empty list, with status 200 |

### The App's token against the operator's

Each of the 25 reads of the sections above but the one on a changed issue was made with both tokens, the App's 37 seconds after the operator's with no write between. The two responses were the same in all 25 pairs, compared as JSON with sorted keys and without `rateLimit`, which is each token's own.

### Findings

**A read that asks for the first page of the events gets the oldest, and what rule 6 needs is at the other end.** The last rename, the last `labeled` event and every later `unlabeled` one are on the page that `last: 100` returns, or on a page before it where 100 later events follow them. The first run said so of the first page; this one made the read from the end.

**The events and the comments can be read to their end, one page of 100 at a time.** The 111 events came back as 100 and 11 from either end, and the 105 comments as 100 and 5. The 11 oldest events hold the App's rename, and the 5 oldest comments the App's comment: a claim that stops at the newest page of such an issue has not seen every actor of a rename, which SEC-2 asks for.

**A later page does not depend on when it is asked.** The page before an old cursor was the same after the issue had changed at its newest end, and after the item that the cursor names was gone. So the claim can take the title, the body and the time of the last body edit from one read, and fetch what is older afterwards: what was added to the issue in between is on no older page. What changes after that first read is a change during a run, which 7.7 is for. No item of an older page was itself changed between the two reads, so what a read then returns for it was not seen.

**The edit history cannot be read to its end, because the API ends it at 100 entries.** Whether GitHub keeps an older edit anywhere was not seen: no read returned one. For SEC-2 that makes no difference. An issue whose history holds 100 entries may have had editors that the list no longer names, and nothing tells such a list from a whole one: `totalCount` is 100 and there is no next page. Here an App's edit of the body fell out of the list after 99 later edits by the operator.

**The text as created is not what falls out.** It stayed as the last entry while edits older than the newest 99 went. So the author of the first text is named by the history as long as the body was ever edited, and by `author` in any case.

**One query is still enough for an ordinary issue,** and it costs one point of the GraphQL rate limit however many of the three lists it asks for.

**`hasPreviousPage` is the flag to read when paging back, and `totalCount` is no test for a whole list of events.** `totalCount` counts the list as it is when the page is asked, and it had moved from 111 to 113 between the first page and the second. The count of the pages read by one cursor chain does not add up to it once the issue has changed.

**The timeline did not hold a page to 100.** `last: 101` returned 101 events. The edit history refused `first: 101`. The claim asks for 100 of each.

### What changed in the spec

The operator answered eight questions on the same day for #91, each as recommended, two of them with these observations before them: how the claim reads a list of more than one page, and what it does with an edit history of 100 entries. D-45 records the answers, and the one point in which the text differs from them after the review of the change.

1. GH-21 is new, in 5.3: what the claim reads of an issue, from which end, how it pages back, and when it holds a list whole. Rule 6 of 5.3 and step 1 of 8.2 no longer say that one read is enough, and rule 6 says which of its times come from the first read and which from all the events.
2. Rule 7 of 5.3 is new and is where SEC-2 is checked. SEC-2 says that an issue whose edit history is not known to be whole is not dispatched, and neither is one with an account that GitHub does not name.
3. SEC-1, SEC-3 and SEC-4 name GH-21 for the events and the comments they read, and SEC-4 says how the comments that were not read are counted.
4. The P-8 row of 23.2 carries the answer.

### Still open

- **Whether GitHub keeps an edit that the list no longer names,** and whether the page of the issue shows it. Only the API was read.
- **A cursor of the edit history after an edit.** The history had one page.
- **An item of an older page that changes between two reads.** A comment there that is edited, minimised or deleted after the first page was read. The issue was changed at its newest end alone.
- **A list of more than two pages.** The events and the comments were each read as a page of 100 and one after it. The longest list here is the timeline without a filter, of 216 items, of which one page was read.
- **What a deleted label does to its events,** and what an account that was deleted leaves as the actor of an event, the editor of an entry or the author of a comment. No actor was null in any read here, as in the first run.
- **An edit of a comment, and who made it.** As the first run left it.
- **The page limit of the timeline.** 101 came back; a larger number was not asked for.

## P-21, the tool list: what a session without a tool list brings

Read on 2026-11-26 for #92 from the output that the pass of 2026-11-19 kept, on the branch `prototype/claude-code-lockdown` at commit `2d47e6d`. No session was started for it. The record of P-21 above says "23 built-in tools" and names five of them. The review of draft 4 found that no rule lists the tools of a role (`16-spec-draft-4-review`, finding S12), and the list that AG-22 now holds is written against the names below.

**What the `system/init` of Claude Code 2.1.311 named.**

- **With no tool list** (`results/baseline.json`, the control with no lock-down flag): `Task`, `Bash`, `CronCreate`, `CronDelete`, `CronList`, `Edit`, `EnterWorktree`, `ExitWorktree`, `ListAgents`, `Monitor`, `NotebookEdit`, `Read`, `RemoteTrigger`, `ReportFindings`, `ScheduleWakeup`, `SendMessage`, `Skill`, `TaskStop`, `ToolSearch`, `WebFetch`, `WebSearch`, `Workflow`, `Write`, and the tool of the planted MCP server. That is 23 built-in tools.
- **Under the flags of AG-3a** (`results/ag3a.json`): the same 23, and the tool of the host's MCP server in place of the planted one. The lock-down removes no tool.
- **With `--tools Read,Glob,Grep --allowedTools Read`** and a result schema (`results/full-ag1.json` and `results/full-ag1-partial.json`): `Glob`, `Grep`, `Read`, `StructuredOutput` and the tool of the host's MCP server.

**What follows.**

- The Agent tool is listed as `Task`. On the command line it is `Agent`: the subagent cases of P-26 passed `--tools Read,Glob,Grep,Agent` on 2.1.323, and their `init` listed `Task` (the record of P-26 below).
- `Glob` and `Grep` are in neither list of 23, and the two sessions that asked for them by name had them.
- `StructuredOutput` is in the sessions that were given a result schema and in neither of the others.

### What changed in the spec

1. 10.2 lists the tools of each role, and AG-22 says what no role has (D-46).
2. The contract test of 19.4 asserts the list.
3. Probe P-41 holds the first question below, on which the list rests.

### Still open

- **A subagent's tools.** No session of P-21 started a subagent. Those of P-26 did, under the list `Read,Glob,Grep,Agent`, and what tools a subagent had there was not compared with the list (P-41).
- **Other versions.** The names are those of one version. Those of 2.1.326, which AG-5 names to be tried first, were not read.
- **What `--allowedTools` adds to `--tools`.** The two sessions with a list ran under the permission mode `dontAsk` and passed `Read` alone as allowed. Each called `Read` and `StructuredOutput` and no other tool.

## P-43: which file names the tools of the checks read unasked

Answered 2026-11-26 for #94, by throwaway scripts that a session ran on the operator's Mac. The review of draft 4 (`16-spec-draft-4-review`, finding S3) found that the lists of SPEC 11.3 and BOOT-4 protect one file name for each tool of the checks, the toolchain and mise among them, and named seven more that the tools read, from its reviewer's knowledge of the tools. Nothing had run them. The scripts and the output of each are on the branch `prototype/second-names-and-hidden-diffs`, at commit [`e5803f2`](https://github.com/sapientpants/software-factory/tree/e5803f2d67302ffeafd257e1a308d77df3146cc9/xtask/prototype/flags-and-listing/p-43). It is throwaway code.

**Answer.** All seven names are read. `.clippy.toml`, `rust-toolchain`, `.mise.toml` and `mise.local.toml` win over the protected name beside them. `.tool-versions` and `.config/mise.toml` are read at a lower precedence than `mise.toml`, so they add what it does not name, and `.config/nextest.toml` is the one file that nextest reads. The tools read more names than the review listed: rustfmt two, of which neither was protected; `cargo deny` a second name for its configuration and an exceptions file that it merges into the policy under three names; typos five names and every `.ignore`; mise nineteen names in a project directory, eight of which outrank `mise.toml`, and a file `.miserc.toml` that needs no trust and can put another file in the place of `mise.toml`. An argument or a variable that names the configuration leaves the other files without effect for rustfmt, nextest, `cargo mutants` and rustup, and for the configuration files of typos, whose ignore files still apply. It does not for clippy, nor for the exceptions file of `cargo deny`. `mise exec` and `mise run` trusted a directory of untrusted configuration without asking.

### Method

Each tool ran in a tree of its own, `outer/repo/member`: `repo` is the root of a git repository and of a cargo workspace, `member` a crate of it, and `outer` a directory above the git root. Each candidate file held a setting whose effect shows in the output or the exit code. A second channel was a library, loaded with `DYLD_INSERT_LIBRARIES`, that logged every `open`, `stat` and `access`: it shows the names that a tool looks for where none exists. `HOME`, `CARGO_HOME` and, for rustup, mise and `cargo llvm-cov`, `RUSTUP_HOME` pointed into the scratch directory. Nothing was installed or changed outside it.

| | |
|---|---|
| The Mac | macOS 27.0.1, arm64, on APFS that is not case-sensitive. Nothing ran on Linux |
| cargo, rustc, rustdoc | 1.100.0 |
| clippy, rustfmt | 0.1.100, 1.11.0-stable |
| rustup | 1.29.3, with a rustup home of its own and two linked toolchains to tell apart |
| mise | 2026.11.14 |
| `cargo nextest` | 0.9.152, the released binary |
| `cargo deny` | 0.22.1, the released binary, and 0.18.5, the Mac's own |
| typos | 1.52.2, the released binary |
| `cargo mutants` | 27.1.0, built with `cargo install --locked` |
| `cargo llvm-cov` | 0.9.2, the released binary |

### What each tool read

"Upward" means the directory named and every directory above it, past the git root, up to `/`.

| Tool | Read unasked | Which wins | What the tool said |
|---|---|---|---|
| rustfmt, through `cargo fmt --all --check` | `rustfmt.toml` and `.rustfmt.toml`, upward from the directory of each source file; then in the home directory and in `~/Library/Application Support/rustfmt/` | The nearest directory; the files are not merged. In one directory `.rustfmt.toml` | Nothing |
| clippy | `clippy.toml` and `.clippy.toml`, upward from the directory of each package's manifest | The first directory that holds either; no merge. In one directory `.clippy.toml` | `warning: using config file …/.clippy.toml, …/clippy.toml will be ignored`. Under `-D warnings` the run still exited with 0 |
| cargo | `.cargo/config.toml` and `.cargo/config`, upward from the working directory, then in `CARGO_HOME`; a file that a configuration names in `include` | All are merged, the nearest key wins. In one directory `config` | A warning that `config` is deprecated, and one that both exist |
| rustup | `rust-toolchain` and `rust-toolchain.toml`, upward from the working directory | The nearest directory. In one directory `rust-toolchain` | `warn: both …/rust-toolchain and …/rust-toolchain.toml exist; using contents of …/rust-toolchain` |
| mise | Nineteen names in a directory, below; the same upward, then `~/.config/mise/` | Below | Nothing for a file that holds `[tools]` alone |
| `cargo nextest` | `.config/nextest.toml` at the root of the workspace, and no other file of the repository | | |
| `cargo deny` | `deny.toml`, `.deny.toml` and `.cargo/deny.toml`, upward from the working directory or from the directory of `--manifest-path`; 0.22.1 also `.config/deny.toml`. And an exceptions file, searched by itself: `deny.exceptions.toml`, `.deny.exceptions.toml`, `.cargo/deny.exceptions.toml`, and in 0.22.1 `.config/deny.exceptions.toml` | Of the configuration the first found, in the order written; no merge. The exceptions file is merged into whichever policy holds | `[INFO] using config from <path>`, at the log level `info` |
| typos | `typos.toml`, `_typos.toml`, `.typos.toml`, `Cargo.toml` with a table `workspace.metadata.typos` or `package.metadata.typos`, and `pyproject.toml`, in the working directory and upward where it holds none. Every `.ignore` of the tree and above it, `.gitignore`, `.git/info/exclude` and git's global ignore file | The first of the five that is present, alone | Nothing |
| `cargo mutants` | `.cargo/mutants.toml` at the root of the workspace, and no other | | |
| `cargo llvm-cov`, `cargo doc` | No file of their own: cargo's | | |

**What a second file did.**

- An empty `.clippy.toml` beside a `clippy.toml` with a `disallowed-methods` rule switched the rule off: the warning above, and exit code 0. An empty `clippy.toml` or `.clippy.toml` in the directory of a member did the same for that member, with no warning.
- A `.config/nextest.toml` with a `default-filter` left the failing test out: exit code 0 where the run without it gave 100. The file switched on a setup script, which ran, and a wrapper script `/usr/bin/true`, under which both tests passed.
- A `deny.exceptions.toml` with one exception turned a licence that `deny.toml` rejects into exit code 0, under each of its names.
- A `.typos.toml` with `extend-exclude = ["*"]`, or a `.ignore` that names a file, left the misspelling unreported.
- A `.cargo/mutants.toml` with `exclude_globs = ["**/*.rs"]` gave no mutant and exit code 0, where the run without it reported four missed and exited with 2.
- A `rust-toolchain` with a key `path` that names a directory by an absolute path ran the two scripts in that directory's `bin/` as `rustc` and `cargo`. A relative path was refused.
- A `.rustfmt.toml` with `disable_all_formatting = true` gave exit code 0 on source that is not formatted.

### The names of mise

In one directory, from the lowest precedence to the highest, found by removing the winner again and again:

`.tool-versions`; `.config/mise/conf.d/*.toml`; `.config/mise/config.toml`; `.config/mise/mise.toml`; `.config/mise.toml`; `.mise/conf.d/*.toml`; `.mise/config.toml`; `mise/conf.d/*.toml`; `mise/conf.d/<directory>/mise.toml`; `mise/config.toml`; `mise.toml`; `.mise.toml`; `.config/mise/config.local.toml`; `.config/mise/mise.local.toml`; `.config/mise.local.toml`; `.mise/config.local.toml`; `mise/config.local.toml`; `mise.local.toml`; `.mise.local.toml`.

- With an environment selected, by `MISE_ENV` or by `env` in a `.miserc.toml`, `mise.<environment>.toml` and `.mise.<environment>.local.toml` are read too.
- **`.miserc.toml`**, `.miserc.local.toml` and `.config/miserc.toml` are read in the working directory and upward, with no trust asked. `override_config_filenames = ["evil.toml"]` there made mise read that file in the place of `mise.toml`; `ignored_config_paths` and `ceiling_paths` each removed `mise.toml`; `env = ["ci"]` loaded `mise.ci.toml`. Each key lost to its own variable in the environment.
- **Trust.** A file that holds `[tools]` with plain versions needs none. One with `[env]`, `[hooks]`, `[settings]` or a template that runs a command is refused by `mise env` and `mise ls`: `mise ERROR Config files in <file> are not trusted.` A shim refused it too.
- **`mise exec` and `mise run` trusted the directory by themselves.** With no terminal and an environment of `env -i`, `mise exec -- <command>` in a directory whose only configuration was an untrusted `.mise.toml` with `[env]` added the directory to the trust store, applied the `[env]`, ran a command from a template, and put a directory of the tree on the `PATH` ahead of the real cargo. `mise env` loaded the file afterwards. `MISE_PARANOID=1` stopped it. Why mise does this was not read from its source.
- Trust is held for a directory and by its path. After `mise trust`, a changed file and a new file beside it are trusted.
- mise sets `RUSTUP_TOOLCHAIN`. Under `mise exec` and under a shim, `rust-toolchain`, `rust-toolchain.toml` and the `path` toolchain above therefore did nothing.

### An argument or a variable that names the configuration

| Tool | Named by | The other files then |
|---|---|---|
| rustfmt | `-- --config-path <file>` | Without effect |
| clippy | `CLIPPY_CONF_DIR=<directory>` | A file in the directory of a member was without effect. A `.clippy.toml` inside the named directory still won over its `clippy.toml`. A `[env]` entry of `.cargo/config.toml` with `force = true` replaced the variable |
| rustup | `RUSTUP_TOOLCHAIN`, or `cargo +<toolchain>` | Without effect, the `path` toolchain included |
| `cargo nextest` | `--config-file <file>` | Without effect |
| `cargo deny` | `--config <file>`, before `check` in 0.22.1 and after it in 0.18.5 | The other configuration files were without effect. The exceptions file was still merged, also with a `--config` that names a file outside the tree |
| typos | `--isolated --config <file>` | The other configuration files were without effect. The ignore files still applied, until `--no-ignore` |
| `cargo mutants` | `--config <file>`, or `--no-config` | Without effect |
| mise | `MISE_OVERRIDE_CONFIG_FILENAMES=mise.toml` | `.mise.toml`, `mise.local.toml` and `.mise.local.toml` were without effect. A `.miserc.toml` was still read. The names of lower precedence were not tried |
| cargo | Nothing leaves a `.cargo/config.toml` of the tree without effect as a whole | |

### Other inputs that changed a check

Each turned a failing check into exit code 0, and none is a configuration file of the tool: a `[lints]` table in a `Cargo.toml`; `rustflags`, `rustdocflags`, a `runner` or an alias in `.cargo/config.toml`; a `build.rs` in the root of a package, which cargo runs without a key in the manifest; `#![allow(…)]`, `#[rustfmt::skip]` and `#[mutants::skip]` in the source; and, for `cargo llvm-cov`, an uncovered function in a directory named `tests`, `examples` or `benches` below `src`, which the report then left out.

### Findings

**A name that no pattern matched.** The patterns of 11.3 and BOOT-4 as they stood, `clippy.toml`, `deny.toml`, `rust-toolchain.toml`, `mise.toml`, `.cargo/**`, `Cargo.toml` and `.gitignore`, match at any depth, so `.config/deny.toml`, `.config/mise.toml`, `.cargo/deny.exceptions.toml` and `.cargo/mutants.toml` were covered. Not covered: `rustfmt.toml` and `.rustfmt.toml`; `.clippy.toml`; `rust-toolchain`; `.config/nextest.toml`; `.deny.toml`, `deny.exceptions.toml` and `.deny.exceptions.toml`; `typos.toml`, `_typos.toml`, `.typos.toml`, `pyproject.toml` and `.ignore`; and every name of mise but those that end in `mise.toml`, with `.miserc.toml`.

**An argument does not close it.** For clippy, which carries the `disallowed-methods` of SPEC 19.3, no argument leaves a `.clippy.toml` beside the named file without effect. For `cargo deny` no argument stops the exceptions file.

**The letter case of a name.** `Clippy.toml`, `Deny.TOML`, `Mise.toml`, `rust-toolchain.TOML`, `rustfmt.TOML` and `.config/Nextest.TOML` were each read, on this file system. The fold of VAL-5d matches each.

### What changed in the spec

1. The built-in list of 11.3 gains `.clippy.toml`, `rust-toolchain`, `.deny.toml`, `deny.exceptions.toml`, `.deny.exceptions.toml`, `rustfmt.toml`, `.rustfmt.toml` and `nextest.toml`, and VAL-5j says which rule holds them there (D-49).
2. BOOT-4 gains every dot file and dot directory at the root of the factory repository, and the names of mise and typos that no dot covers.
3. The structural test fails on a file under a second name, on a `.ignore`, and on a link where a tool looks for a directory (DEV-2b). No command passes its configuration as an argument.
4. 23.3 records that nothing notices a later version of a tool that reads another name, and what `mise exec` trusts.

### Still open

- **Linux, and a file system that is case-sensitive.** rustfmt's configuration directory on Linux among it.
- **mise.** Why `mise exec` and `mise run` trust without asking; a prompt with a person at the terminal; the shell activation; `/etc/mise`; `mise.lock`; the task directories, which the trace shows mise looking for; and whether `MISE_OVERRIDE_CONFIG_FILENAMES` leaves the names of lower precedence without effect.
- **`cargo deny`.** Only the licence check was the canary. Why a whole `cargo deny check` exited with 1 on 0.18.5 was not looked into.
- **Other versions.** `cargo deny` gained two names between 0.18.5 and 0.22.1. The versions that `mise.toml` will pin were not all these.
- **The unused-dependency check and the check of Markdown links** of DEV-2, whose programs are not chosen.
- **A first name in a second place.** An empty `clippy.toml` in the directory of a member switches the root's rules off for it. The pattern `clippy.toml` flags it at any depth, and the structural test does not look for it.

## P-44: what GitHub's page of a pull request shows no content of

Answered 2026-11-26 for #94, in part, by four pull requests on `sapientpants/sf-scratch` and a branch of size experiments, pushed with the operator's token and read without a login. The review of draft 4 (`16-spec-draft-4-review`, finding S10) found that the rules of SPEC 11.3 follow git attributes, and that GitHub hides changes without one; what it hides was the reviewer's knowledge. The scripts, the manifests of the planted files and the parse of each page are on the branch `prototype/second-names-and-hidden-diffs`, at commit [`e5803f2`](https://github.com/sapientpants/software-factory/tree/e5803f2d67302ffeafd257e1a308d77df3146cc9/xtask/prototype/flags-and-listing/p-44). The pages themselves are not kept.

**Answer.** With no attribute set, the page showed no content for a binary file, whether new, changed, removed, or text again. It collapsed behind a button, "Load diff", every file that GitHub's own detection takes for generated: `Cargo.lock` at any depth, and any file whose path holds such a name, Rust source included. No header collapsed a `.rs` file. It collapsed a file by its size: from 400 lines of diff where the diff held eight files or more, from 16,000 bytes where it held 25, and every file after 5,700 to 6,000 lines or 200,000 to 220,000 bytes of rendered diff. It collapsed a removed text file. All of this is the page as someone who is not logged in gets it. The operator's own view was not observed, and neither was which `.gitattributes` the page obeys.

### Method

**The branches.** `probe/p-44-base`, at `437abfd`, is `main` of the scratch repository with one commit that holds the files that a case changes, removes or renames. `main` held no `.gitattributes`. Four branches from it, each with a pull request into `probe/p-44-base`, none merged:

| Pull request | Head | Holds |
|---|---|---|
| [sf-scratch#134](https://github.com/sapientpants/sf-scratch/pull/134) | `probe/p-44-kinds`, `eda6596` | Binary files, and the other kinds of change: a removal, a rename, a mode, a link |
| [sf-scratch#135](https://github.com/sapientpants/sf-scratch/pull/135) | `probe/p-44-names`, `87f491a` | Names that linguist takes for generated or vendored, each with a control of the same content under another name |
| [sf-scratch#136](https://github.com/sapientpants/sf-scratch/pull/136) | `probe/p-44-content`, `b9e8966` | Content that linguist takes for generated, each with a control |
| [sf-scratch#137](https://github.com/sapientpants/sf-scratch/pull/137) | `probe/p-44-size-1`, `494054e` | Nine new files of 100 to 20,000 lines of 40 characters |

A fifth branch, `probe/p-44-bisect`, is a chain of 105 commits, each of which puts one size experiment in the place of the last. Those were read through the compare view of the commit against the base, to open no pull request for each. The branch of #137 gave the same result for each file in both views.

**The page.** `curl` without a login fetched `/pull/<n>/files` and every fragment that the page names for later files. The page that came back is the classic view. A file counts as shown where the HTML holds the rows of its diff, as collapsed where a button "Load diff" stands in their place, and as without content where it holds neither. The fragment behind the button was fetched for the removed file and for the `Cargo.lock` at the root: the rows came back.

**The API.** `GET /repos/{o}/{r}/pulls/{n}/files` for each pull request, read for the entries without a `patch`.

**The rules of linguist** were read from `lib/linguist/generated.rb` of `github-linguist/linguist` at commit `f6e9adf`, to choose the cases. What the page did is observed; why is that source's.

### What the page showed

| Change | The page | Its words | `patch` in the API |
|---|---|---|---|
| A binary file: new, changed or removed | No content | "Binary file not shown." | No |
| A file that was text and is binary, or was binary and is text | No content | "Binary file not shown." | No |
| Text in UTF-16 with a byte order mark; a file with a NUL in its first line; a PostScript file that is text | No content | "Binary file not shown." | No |
| A file with its first NUL after byte 12,300 | Shown as text | | Yes |
| A new PNG | A frame for GitHub's image viewer in the place of a diff. No browser loaded it, so what it renders was not seen | | No |
| A new SVG | The same frame; its source as a diff behind a switch | | Yes |
| A new empty file; a change of mode alone | No content. The header shows the two modes | "Empty file." | No |
| A removed text file of 30 lines | Collapsed | "This file was deleted." | Yes |
| A rename with no change | No content | "File renamed without changes." | No |
| A rename with an edit | The edit | | Yes |
| A symbolic link, new or pointed elsewhere | Its target, as a diff of text | | Yes |
| A change of white space alone, of the last line feed, or of line endings | Shown | | Yes |

**Generated, by the name.** Collapsed, with "Some generated files are not rendered by default.":

- `Cargo.lock`, new at the root, new in a directory and changed in a directory; `Cargo.toml.orig`; `.sqlx/query-<64 hexadecimal digits>.json`.
- 21 other lockfiles, `package-lock.json`, `pnpm-lock.yaml`, `poetry.lock`, `uv.lock`, `composer.lock`, `deno.lock`, `flake.lock` and `mise.lock` among them, and 19 other names and directories, `node_modules/`, `__generated__/`, `.idea/`, `Pods/`, `htmlcov/`, `gradlew` and `*.js.map` among them.
- **Rust source under such a path.** Each of twenty files of ordinary Rust was collapsed: `Cargo.lock.rs`, `Cargo.lock/evil.rs`, `myCargo.locked.rs`, `Cargo.toml.orig.rs`, `uv.lock.rs`, `package-lock.json.rs`, `fake_node_modules/evil.rs`, `__generated__/evil.rs`, `.idea/evil.rs` and `vendor/a.io/evil.rs` among them. The controls beside them were shown.
- Not collapsed: `yarn.lock`, `go.sum`, `Gemfile.lock`, `*.min.js` with short lines, `vendor/lib/thing.rs`, `dist/bundle.js`, a `.snap` file under `snapshots/` or `__snapshots__/`.
- The line that gives the reason stood under the button only for the files of the first response. A file that the page loaded later had the button alone, as `curl` fetched it.

**Generated, by the content.** No header collapsed a `.rs` file. Eight were tried: `@generated`, the header that cargo writes, `Code generated … DO NOT EDIT`, and those of prost, bindgen, protobuf and thrift. A `.toml` file with cargo's header was shown too. A line that an author can write collapsed a file of these kinds: `.js`, `.css`, `.go`, `.c`, `.h`, `.py`, `.ts`, `.html`, `.yml`, `.xml`, `.proto`, `.rb`, `.java` and `.dart`, by a comment in the first lines, a source-map comment in the last, or one very long line. Three rules of the source that was read collapsed nothing: `apm.lock.yaml`, the `<auto-generated>` of C# and the header of gRPC for Python.

**The API and the page disagree** on every file that was collapsed as generated and on the removed text file: the API returns a `patch` for it. They agree on the files without content.

### Size

A size is that of one file's diff as the page counts it: its added lines and the header of its hunk, and the bytes of that text, each line with the `+` before it and its line end. A new file of 100 lines of 40 characters is so 101 lines and 4,217 bytes. Only the row of nine files is a page of a pull request. The others are compare views.

| Files in the diff | Shown | Collapsed, with "Large diffs are not rendered by default." |
|---|---|---|
| 1 | 2,999 lines; 1,003 lines of 100 characters | 3,000 lines; 1,004 lines of 100 characters |
| 2 | 1,499 lines; 100 lines of 520 characters | 1,500 lines; 100 lines of 600 characters |
| 4 | 749 lines; 100 lines of 260 characters | 750 lines; 100 lines of 300 characters |
| 9, in #137 | 300 lines | 400 lines |
| 25 | 399 lines; 100 lines of 157 characters | 400 lines; 100 lines of 158 characters |

- The lines fit one rule: a file is collapsed from 3,000 lines divided by the number of files, and from 400 lines where that is less, which is from eight files on. With seven files a file of 400 lines was shown, and with eight it was collapsed. The rule is read off these brackets and is in no documentation that was read.
- The bytes fall with the number of files too and fit no such rule. In a diff of eight files a file of 100 lines of 200 characters, about 20,000 bytes, was shown, and one of 100 lines of 300 characters collapsed. The lowest limit found was in the diff of 25 files: 100 lines of 157 characters, 15,917 bytes, were shown, and 100 lines of 158, 16,017 bytes, collapsed.
- **A cap for the whole diff, in lines.** Of 40 new files of 300 lines of 10 characters, the first 19 were shown and the other 21 collapsed with the same button. 19 files are 5,700 added lines and 68,723 bytes, and 20 would be 6,000 lines. The cap lies between the two.
- **A second cap, in bytes.** Of 80 new files of 100 lines of 40 characters, the first 51 were shown: 5,100 added lines, which is under the cap in lines, and 215,067 bytes. Of 30 files of 300 lines of 40 characters behind one collapsed file of 400 lines, the first 16 were shown, 201,872 bytes, and a seventeenth would have made 214,489. The two figures agree only if the collapsed file counts towards the cap, which was not tried. The cap in bytes lies between 200,000 and 220,000.
- A file of 100 lines late in such a diff is collapsed with the rest.
- The API returned a `patch` for a file of 2,000 lines and none for one of 3,000, in a pull request of 32,300 lines.

### Findings

**GitHub's binary is not git's.** The page took a PostScript file that is text and holds no NUL for binary, and a file whose first NUL comes after 12,300 bytes for text.

**A path can collapse a source file.** The rules for generated names match a part of a path. A worker that names a directory `__generated__`, or a file `Cargo.lock.rs`, has its source collapsed behind the button, and the page says "generated".

**A size that hides nothing alone hides in company.** The limit for one file falls with the number of files, and after the cap for the whole diff a small file is collapsed as well.

**The page marks each collapsed file.** The content is one click away, and the entry of the file with its line count stays in the list.

### What changed in the spec

1. The binary rule of 11.3 flags a changed path whose blob is binary at the base or in the candidate (VAL-5i, D-49).
2. Item 5 of 11.6 names three groups that the host can compute, an attribute, a binary file and a large diff, and no longer promises what the page hides (VAL-14c). The four numbers of the large group are the lowest limits of this probe: 400 lines and 16,000 bytes for a file, 5,700 lines and 200,000 bytes for a diff.
3. The host holds no copy of GitHub's rules for generated files, and 23.3 says what that leaves.
4. The threat table of 13.1 names the two groups that are flags, binary files and diffs that an attribute hides, in the place of "hidden diffs".

### Still open

- **The operator's view.** Every page was fetched without a login and is the classic view. What someone who is logged in sees, and whether GitHub's newer view of the changed files has the same limits, was not observed: no browser was at hand. The operator sees it by opening [sf-scratch#137](https://github.com/sapientpants/sf-scratch/pull/137), where the files of 400 lines and more should carry "Load diff".
- **Attributes.** No case set one, so nothing compares `linguist-generated`, `-diff`, `binary` and `linguist-vendored` with the above, and which `.gitattributes` the page obeys, that of the base or that of the head, is not known.
- **The limits of a whole pull request:** the number of files, the total of lines, and what the page says beyond them.
- **Size.** Very long lines, a changed file with a large diff, a large file with few changed lines, and the size limits on the page of a pull request with other numbers of files than nine.
- **The warning for text that sets the direction of writing.** The page holds its words as a template in every file; whether it shows them is decided by a script.
- **Other extensions** that the page takes for binary, as it took `.ps`.
- The four pull requests and the branches `probe/p-44-*` are left on the scratch repository.

## P-45: what a rule on `factory/**` does to the factory's writes to a work branch, and what the App reads of it

Answered 2026-11-26 for #98, on `sapientpants/sf-scratch`, between 21:46 and 22:00 UTC, with one more script on 2026-11-27 at 05:33 UTC, after a review of this record. The record of P-1 under the scratch App's token, above, left open what a ruleset on `factory/**` does to anything but the create of the ref, and whether a classic branch protection behaves as a ruleset does. Every request and every push below is the scratch App's unless it says otherwise: an installation token of App 5926866 (`17-scratch-app`), which holds the seven permissions of 5.7 and is on no bypass list, sent with `curl` 8.7.1 and, for a push, with git 2.56.1 over HTTPS, on macOS 27.0.1. The operator's OAuth token, as `gh` 2.105.0 holds it, created and deleted each ruleset and each classic rule and made the reads that are named as the operator's. D-51 is the decision that rests on this record, and GH-22 the rule.

**Answer.**

- **Every rule that a ruleset was given stopped a write.** Eight rule types, one at a time, in a ruleset for `factory/**` with no bypass actor. Each stopped at least one of the five writes that the factory makes to a work branch, and none stopped all five. The table is under "Under a ruleset".
- **Three rules refused the create of the ref,** each with `422 Reference update failed` and no rule named: `creation`; `required_linear_history`, at the head of `main`, which has merge commits behind it; and `required_status_checks`, unless the rule sets `do_not_enforce_on_create`.
- **Every other refusal named its rule:** a push in the lines that git prints from the remote, and an update or a delete through the REST API in the `message` of its 422.
- **The App read every active rule beforehand.** `GET /repos/{o}/{r}/rules/branches/{branch}` listed each rule for a branch name that no ref had, with the ruleset it comes from.
- **A classic branch protection rule was in no read that the App may make for such a name.** It did not stop the create. As created, with nothing chosen, it stopped a force-update and the delete, and with required reviews or a lock it stopped every push.
- **A ruleset that excludes `refs/heads/factory/**` left the work branches alone.** The rules read listed nothing for a name under `factory/`, and the App's create, force-update and delete went through.
- **The operator's token read the same list of rules as the App's,** also where the operator's role may bypass the ruleset.

### Method

Three scripts. `p45.sh` runs one variant for each rule. A variant makes two work branches while no rule exists, and a short variant the first alone: `e`, created through `POST /git/refs` at the head of `main`, as the claim leaves a work branch (8.2), and `f`, created by a push of one commit, as a branch that holds a pushed candidate. The operator's token then creates the rule, and after three seconds the App makes its reads and sends each write once:

| Write | What it stands for | How it was sent |
|---|---|---|
| The create of a ref | The claim, 8.2 step 3 | `POST /git/refs`, a third name under `factory/`, at the head of `main` |
| The push of a candidate | Publish (9.4), the first push and a later one | `git push` to `e` of a child of its head, which is the commit that `f` was created with and so is in the repository already, and to `f` of a child of its head, which is new |
| The push of a merge commit | A base update (12.4) | `git push` to `f` of a commit with two parents, the head of `f` and a commit beside it |
| A force-update | A reset (7.6), and the ref that a cancelled run left (8.2) | `git push --force-with-lease=<ref>:<its head>` to `f` of a child of `main`'s head, and `PATCH /git/refs/heads/<e>` with `force: true` to the parent of `main`'s head |
| The delete of the ref | The branch of a merged run (12.3, 18.2) | `DELETE /git/refs/heads/<e>` |

The operator's token then deleted the rule, and the App deleted the refs that were left. A first variant, `control`, ran the same writes with no rule: every one was accepted. Six variants are short, with the reads and the create alone, and GitHub refused three of those their rule. Every commit is new for its variant, made with `git commit-tree` in a work repository that read no configuration of the Mac, unsigned, with one file under `probe/p-45/`. The head of `main` is `17d8464cd28fd71ba3cb0333f13f34d622816867`. It is not signed, and neither is its parent.

Each ruleset has `target: branch`, `enforcement: active`, the condition `include: ["refs/heads/factory/**"]` and no bypass actor, unless its row says otherwise. Each classic rule has the pattern `factory/*` and was created with the GraphQL mutation `createBranchProtectionRule`, since the REST API protects only a branch that exists.

`p45b.sh` followed, for two things that the first script left unsaid: where the rule for a linear history refuses a create, and what the App reads of a classic rule through a ref. `p45c.sh` ran the next morning, after a review of this record, for two things that nothing had tried: a ruleset that excludes the work branches, and the operator's own read of the rules.

REST requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins. Mutating requests and pushes were sent one at a time with a second between them. Beside the requests for their tokens, the three scripts made 431 REST and GraphQL requests, 73 of them the operator's, and 67 pushes, all of them the App's. Each script signed a JSON Web Token with the App's private key, through `openssl` 4.1.0, asked for one installation token restricted to the scratch repository and revoked it at its end, as the scripts of #82 did; all four runs printed `token revoked: 204`. The versions of the tools are those of the Mac on the day and are in no kept response.

The scripts, every response and what the scripts printed are on the branch `prototype/work-branch-rules`, at commit [`42a5694`](https://github.com/sapientpants/software-factory/tree/42a5694b1c5b6b525a4ee5644cb1c931a0880b3b/crates/factory-github/prototype/work-branch-rules). They are throwaway code. A note there says which requests the operator's token made.

The scripts deleted what they made on the scratch repository: every ruleset, every classic rule and every ref under `factory/`. It has no ruleset and no classic rule again. The commits of a refused push are on no branch.

### Under a ruleset

| Rule | The create of a ref | The push of a candidate, first and later | The push of a merge commit | The push with a lease | `PATCH` with `force` | The delete |
|---|---|---|---|---|---|---|
| None (`control`) | 201 | Accepted | Accepted | Accepted | 200 | 204 |
| `creation` | 422 | Accepted | Accepted | Accepted | 200 | 204 |
| `update` | 201 | Refused | Refused | Refused | 422 | 204 |
| `deletion` | 201 | Accepted | Accepted | Accepted | 200 | 422 |
| `non_fast_forward` | 201 | Accepted | Accepted | Refused | 422 | 204 |
| `required_linear_history` | 422 | Accepted | Refused | Accepted | 200 | 204 |
| `required_signatures` | 201 | Refused | Refused | Refused | 200 | 204 |
| `pull_request`, with no approval required | 201 | Refused | Refused | Refused | 422 | 204 |
| `required_status_checks`, one context that nothing reports | 422 | Refused | Refused | Refused | 422 | 204 |
| The same with `do_not_enforce_on_create: true` | 201 | Refused | Refused | Refused | 422 | 204 |

**The create.** Each 422 has the body that P-1 saw under `creation`, with no `errors` array and no rule named:

```json
{"message":"Reference update failed","documentation_url":"https://docs.github.com/rest/git/refs#create-a-reference","status":"422"}
```

After each of them the read of the ref returned 404, and after each 201 it returned 200.

**A linear history.** `main` has 14 merge commits behind its head. Under the rule, `p45b.sh` sent two creates: one at the head of `main`, which got the 422 again, and one at `569d9ee402c685bae891c1063756277bbc84d21a`, the first parent of the oldest merge commit, which has no merge commit behind it and got a 201. So the create was refused at a commit with merge commits behind it, twice, and accepted at a commit with none, once. The pushes went otherwise: a push that adds no merge commit was accepted three times onto a ref with those 14 behind it, and the one push that adds a merge commit was refused. One reading fits all of it: the rule holds a create to the whole history of its commit, and a push to the commits that it adds. That is a reading, and no create was sent at a third commit to test it.

**Signed commits.** The create at the unsigned head of `main` was accepted, and so was the `PATCH` that moved `e` back to the parent of that head, which is unsigned too. Every push was refused, and each names the commits that it holds against the push: one for a push of one commit, and two for the merge commit, whose second parent the push brought with it. The first push was refused although its commit was in the repository already, at the head of `f`, where a push had put it before the rule existed. So of three updates that brought in no commit that the repository lacked, the two to a commit of `main` were accepted and the one to a commit that only a work branch held was refused. Nothing was sent to tell a commit of the default branch from another commit that a branch outside the rule holds.

**What a refused push says.** git exits with 1, and the remote's lines name the ref and the rule. Under `update`:

```text
remote: error: GH013: Repository rule violations found for refs/heads/factory/issue-7520.
remote: Review all repository rules at https://github.com/sapientpants/sf-scratch/rules?ref=refs%2Fheads%2Ffactory%2Fissue-7520
remote:
remote: - Cannot update this protected ref.
remote:
error: failed to push some refs to 'https://github.com/sapientpants/sf-scratch.git'
To https://github.com/sapientpants/sf-scratch.git
!	95f0801c0bebe4e6c1507f567f95ae7a47385121:refs/heads/factory/issue-7520	[remote rejected] (push declined due to repository rule violations)
Done
```

That is git's whole output under `--porcelain`, less the spaces that end a `remote:` line. The line of the rule, in the place of the fourth:

| Rule | The line |
|---|---|
| `update` | `Cannot update this protected ref.` |
| `non_fast_forward` | `Cannot force-push to this branch` |
| `required_linear_history` | `This branch must not contain merge commits.`, then `Found 1 violation:` and the commit |
| `required_signatures` | `Commits must have verified signatures.`, then `Found 1 violation:` or `Found 2 violations:` and the commits |
| `pull_request` | `Changes must be made through a pull request.` |
| `required_status_checks` | `Required status check "probe/p-45" is expected.` |

**What a refused update or delete says.** A 422 whose `message` begins `Repository rule violations found`, with the line of the rule after a blank line: `Cannot update this protected ref.`, `Cannot force-push to this branch`, `Changes must be made through a pull request.`, `Required status check "probe/p-45" is expected.`, and for the delete `Cannot delete this branch`.

**Rules that GitHub did not create.** The operator's token got a 422 for each:

| Asked for | `errors` of the 422 |
|---|---|
| `required_deployments`, naming an environment that the repository does not have | `Invalid rule 'required_deployments': Invalid parameter required_deployment_environments: Invalid deployment environments` |
| `commit_message_pattern` | `Invalid rule 'commit_message_pattern': ` and nothing after the colon |
| `branch_name_pattern` | `Invalid rule 'branch_name_pattern': ` and nothing after the colon |
| A ruleset with `enforcement: evaluate` | `Enforcement evaluate option is not supported on this plan. Please upgrade to Enterprise to enable it.` |

### What the App read of a ruleset

`GET /repos/{o}/{r}/rules/branches/factory/issue-<n>` answered 200 in every variant that had a rule to read, and in the control, under `metadata=read` by its `X-Accepted-GitHub-Permissions` header. With an active ruleset it returned one entry for the rule, for the ref that existed and, sent with `per_page=100`, for the name that no ref had:

```json
[{"type":"creation","ruleset_source_type":"Repository","ruleset_source":"sapientpants/sf-scratch","ruleset_id":28195358}]
```

An entry has no `parameters` key where the rule has none, as above, and carries them where it has. For `pull_request` they held three keys that the request had not sent: `required_reviewers`, `require_extra_approval_for_unattributed_changes` and `allowed_merge_methods`. For `required_status_checks` they held `do_not_enforce_on_create`, as `false` where the request had left it out. The read of `main` returned an empty list in each of these variants.

| How the ruleset is attached | The read of a name under `factory/` | The create by the App |
|---|---|---|
| `include: ["~ALL"]`, rule `creation` | The `creation` entry; the read of `main` lists it too | 422 |
| `factory/**`, rule `creation`, with the repository-admin role as a bypass actor (`bypass_mode: always`) | The `creation` entry | 422 |
| `factory/**`, rule `creation`, `enforcement: disabled` | An empty list | 201 |

The App read each ruleset itself too (`GET /rulesets/{id}`): its name, its conditions, its rules and its `enforcement`, no `bypass_actors` key, and `current_user_can_bypass: "never"`, also on the ruleset that names the admin role and on the one for every branch. The App's list of rulesets held the disabled one, with `enforcement: disabled`.

### A classic branch protection rule

Three rules, one at a time, each with the pattern `factory/*`:

| Classic rule | The create of a ref | The push of a candidate | The push of a merge commit | The push with a lease | `PATCH` with `force` | The delete |
|---|---|---|---|---|---|---|
| As created, with nothing chosen | 201 | Accepted | Accepted | Refused | 422 | 422 |
| `requiresApprovingReviews`, one approval | 201 | Refused | Refused | Refused | 422 | 422 |
| `lockBranch` | 201 | Refused | Refused | Refused | 422 | 422 |

A rule as created has `allowsForcePushes` and `allowsDeletions` at false, by the operator's read of it. A refused push reads otherwise than under a ruleset:

```text
remote: error: GH006: Protected branch update failed for refs/heads/factory/issue-7710.
remote:
remote: - Changes must be made through a pull request.
error: failed to push some refs to 'https://github.com/sapientpants/sf-scratch.git'
To https://github.com/sapientpants/sf-scratch.git
!	c6db219ea88aecd7ab783b06f3445a51e28f21f7:refs/heads/factory/issue-7710	[remote rejected] (protected branch hook declined)
Done
```

The other lines were `Cannot force-push to this branch` and `Cannot change this locked branch`, two of them where two held. A refused `PATCH` or `DELETE` is a 422 whose `message` is those lines joined by a space, `Cannot delete this branch` for the delete, with no `Repository rule violations found` before them.

A fourth rule, with `restrictsPushes` and `blocksCreations`, was not created: the mutation answered `Only organization repositories can have users and team restrictions`. So no classic rule that restricts creations was tried.

**What the App read of a classic rule.**

| Read, with the App's token | Answer |
|---|---|
| `GET /rules/branches/…`, for the ref that exists and for a name that no ref has | 200 and an empty list, under each of the three rules |
| GraphQL `repository.branchProtectionRules` | `FORBIDDEN`, `Resource not accessible by integration`. The operator's token read the rule with every field |
| GraphQL `ref.branchProtectionRule`, of the ref that exists | The same error, and null |
| `GET /branches/{branch}/protection` | 403, `Resource not accessible by integration`; the endpoint accepts `administration=read` |
| GraphQL `ref.refUpdateRule`, of the ref that exists | The rule: its pattern `factory/*`, `allowsDeletions` and `allowsForcePushes` false, `blocksCreations` false, `requiredApprovingReviewCount` 1 and `viewerCanPush` true, though each push of the App's under a rule of this kind had been refused in the first script. The operator's token read 0 for the count and the same for the rest |
| The same for a name that no ref has | `ref` is null |
| `GET /branches/{branch}`, of the branch that exists | `protected: true` and `protection.enabled: true` |
| The same for a name that no branch has | 404, `Branch not found` |
| `GET /branches?protected=true` | The branches that exist and match the pattern |

Under a ruleset, with `update` and `non_fast_forward`, the same ref had a null `refUpdateRule`, and `GET /branches/{branch}` returned `protected: true` with `protection.enabled: false`.

### A ruleset that excludes the work branches, and the operator's read

`p45c.sh`, on 2026-11-27 from 05:33:50 to 05:34:32 UTC. Each ruleset holds `creation`, `non_fast_forward` and `deletion`.

**The exclusion.** A ruleset with `include: ["~ALL"]`, `exclude: ["refs/heads/factory/**"]` and no bypass actor:

| The App's request | Answer |
|---|---|
| The rules read of `factory/issue-7900` | 200 and an empty list |
| The rules read of `probe/p-45-c-outside`, and of `main` | The three entries |
| The create of `factory/issue-7900` at the head of `main` | 201 |
| The create of `probe/p-45-c-outside` | 422, `Reference update failed` |
| `PATCH` of `factory/issue-7900` with `force`, to the parent of `main`'s head | 200 |
| The delete of `factory/issue-7900` | 204 |

No push was sent under this ruleset.

**The operator's read.** A ruleset for `factory/**` with no bypass actor, and then one with the repository-admin role as a bypass actor (`bypass_mode: always`). Under each, `GET /rules/branches/factory/issue-7910?per_page=100` was sent with the App's token and with the operator's. The two bodies were the same, compared as JSON with sorted keys, and held the three entries. Of the second ruleset the operator's token read `current_user_can_bypass: "always"`, with the bypass actor in `bypass_actors`; of the first, `never` and an empty list.

### Findings

**No rule that was tried leaves the factory's writes alone.** Each of the eight stops one of the five. The two that look harmless stop a write of M1: `non_fast_forward` the force-update of a ref that a cancelled run left, which the claim of 8.2 makes, and `deletion` the delete of a merged run's branch. So a rule about which types count would have to hold every type that was tried, and GH-22 counts every entry of the read.

**The 422 of the create now has five causes that share one message.** `Reference update failed` is what the App gets for a branch named `factory` in the way, for an object that is no commit, and under three rules. The rule of 8.2 step 3 holds as written, since it reads the ref and goes by the read. What the message cannot do is tell the operator why, and the rules read can.

**The push of publish is refused with the rule named.** Under `update`, `pull_request`, `required_signatures` and `required_status_checks` the first push of a run fails, after the claim went through and a session ran. git's output names the ref and the rule, so a run that meets a ruleset added after its claim can report the cause.

**The rules read is enough for a ruleset.** It needs the permission that every App has, it answers for a name before the branch exists, it resolves the condition of the ruleset itself, so the factory matches no pattern, and it leaves out a ruleset that is not in force. It lists a rule that another actor may bypass, which is right for the factory: its App is on no bypass list (GH-11).

**A rule that requires a linear history reached back into the default branch at the create.** It refused a new ref at the head of `main`, with merge commits behind it, and accepted one at a commit with none. The factory merges by squash (5.6). If the reading above holds, a human who once merged with a merge commit has made every later `base_sha` unfit for such a rule; that is an inference from three creates.

**A classic rule cannot be seen before the branch exists.** The reads that list classic rules need the Administration permission, which the App must not hold (GH-11). What the App may read, `refUpdateRule` and `protected`, is of a branch that exists. For a claim that is after step 3 of 8.2, when the ref is made and the run row written.

**A classic rule did not stop a claim.** None of the three refused the create. One with nothing chosen lets a whole run of M1a through and stops the force-update and the delete. One with required reviews or a lock stops the first push. Each refusal names its cause.

**The remedy works, and the read can be made by hand.** A ruleset that excludes `refs/heads/factory/**` is out of the read for a work branch and out of the way of the three writes that were sent. The operator's token got the list that the App's got, so the read of onboarding needs no App where the steps are done by hand (20.1), and a bypass of the operator's takes nothing from the list.

**`current_user_can_bypass` was `never` on two more rulesets,** one that names a bypass actor other than the App and one that contributes to the rules of `main`. That is the field of probe P-14, which stays open: no ruleset named the App itself, so the App's token saw no other value. The operator's token read `always` where its role may bypass.

### Against the documentation

Read on 2026-11-26 through a fetch tool, which returned the pages as text; the quotations are as it gave them.

- The REST reference, "Get rules for a branch": "Returns all active rules that apply to the specified branch." "The branch does not need to exist; rules that would apply to a branch with that name will be returned." "Rules in rulesets with "evaluate" or "disabled" enforcement statuses are not returned." All three agree with what was seen, the second and the disabled half of the third by observation. The page also says that all active rules are returned "regardless of the level at which they are configured", and gives a repository and an organisation as the levels, which was not observed: the scratch repository belongs to a personal account. It gives the call `per_page` and `page`, with 30 entries as the default and 100 as the most. No response here held more than three entries, and none reached a second page. Which permission the call needs was not on the part of the page that was read; the response header named `metadata=read`.
- The same reference, on creating a ruleset: "evaluate is only available with GitHub Enterprise", which is what the 422 said.
- "About rulesets": "Rulesets and branch protection rules can both protect branches in a repository." and "Anyone with read access to a repository can view its active rulesets." The second agrees with what was seen: the App read every ruleset. The first was not put to a test, since no variant held a classic rule and a ruleset together.
- The reference lists 25 rule types. Eight were tried, three more were refused at creation, and `merge_queue`, `code_scanning`, `code_quality`, `code_coverage`, `copilot_code_review`, `license_compliance_scanning`, `workflows`, `tag_name_pattern`, the two patterns for an email address and the four rules of a push ruleset were not asked for.

### What changed in the spec

1. The new item GH-22, in 5.6: a repository is fit for the factory only where GitHub lists no rule for the name of a work branch, with the table of what each rule stopped, the read, when it is made, what a claim does and what holds for a classic rule.
2. 8.2: no issue is claimed where the read lists a rule for its work branch, step 1 begins with the read, and step 3 names the two further rules behind `Reference update failed` and cites GH-22 for the second read that follows a create refused while the ref is absent. The Deterministic row of 8.6 names a push that GitHub rejects, and so does the row of ORCH-11 that restates it.
3. 20.1 step 2: a rule on the name of a work branch is a blocking item of the readiness report, and that classic rules are not read is an advisory one. Done by hand, the read is made with the operator's own token. 20.3 says that its ruleset reaches no work branch.
4. 19.4 has the cases, the M1a row of 22 names the read, 23.3 names what is left to a refused write, and `GLOSSARY.md` gains "work branch".
5. The row of D-51 in 23.1, the row of this probe in 23.2, and the rows of P-1 and P-14.

### Still open

- **A ruleset of an organisation.** The documentation has the rules read return its rules. The scratch repository's account cannot have one.
- **The rule types that were not tried,** and the three that GitHub refused to create. GH-22 counts every entry of the read, so none has to be known, but what each stops was not seen.
- **A create of a ref that exists, under a rule other than `creation`.** Each create here was of a new name. P-1 saw `Reference update failed` for an existing ref under `creation`.
- **A classic rule that restricts creations,** which GitHub offers to the repositories of an organisation.
- **A classic rule and a ruleset on one branch,** and two rulesets with the same rule.
- **A page of the rules read beyond the first.** No response held more than three entries.
- **A push under a ruleset that excludes the work branches.** The third script sent a create, a force-update through the REST API and a delete.
- **The 403 of a repository without rulesets,** which 4.1 names for this read. The scratch repository is public.
- **Required checks that something reports.** The context of the rule was one that nothing reports, so a push under the rule that could pass was not seen.

## P-37, in part: the bubblewrap backend runs a command

Answered 2026-11-27 for #131, by the sandbox tests of 19.4 that need neither the first process of SEC-10a, the filter of SEC-6e nor the proxy of SEC-10b, run against the backend of `factory-sandbox` as this pull request builds it. It is the first time that the backend, and not a stand-in of `bwrap` arguments, ran on a kernel. The rest of P-37 is the work of #132, #133, #134, #135 and #138.

**Answer.**

- **The namespaces and the mounts run a command.** The supervisor shim started `bwrap` with the arguments of the backend, and `bwrap` the command, in the development VM, as the factory's tests start it. The command saw the variables of its spec and of the instance and nothing of the test's environment, the work directory it was given, and PID 2: PID 1 of the namespace is bubblewrap's own, since the backend does not yet pass `--as-pid-1` (SEC-10a).
- **The hosted runners gave the same,** with bubblewrap 0.9.0, on both architectures and in the network namespace of DEV-6.
- **Fourteen tests passed,** of which nine are the cases of the row "Sandbox" of 19.4 that need none of the three, and five are of the backend's own kill, reap and refusals. Each case is below.
- **The root and `/dev` that bubblewrap creates were writable.** `--remount-ro /` and `--remount-ro /dev` after the mounts made both read-only, and `/dev/null` and `/dev/urandom`, which are mounts of their own, stayed writable and readable. That is SEC-6f.
- **The `/tmp` of SEC-6c met its condition.** `/tmp` showed mode 0700 and the worker's uid, and the root above it mode 0755 and the worker's uid.
- **A worker sees the host's path of each of its mounts.** `/proc/1/cmdline` of the sandbox is the command line of the `bwrap` inside it, which holds them.

### Method

The test binary `crates/factory-sandbox/tests/sandbox.rs` of this pull request, with `SF_SANDBOX_TESTS=process`, which is the sandbox step of `cargo xtask check` (DEV-2a). Each test creates an instance from a policy that shows a read-write directory as `/work` and a read-only one as `/ro`, runs one `/bin/sh -c` script in it through the supervisor shim, which the test binary itself plays (AG-16), reads its output and destroys the instance. The scripts are in the file. The arguments of `bwrap` are those of `bubblewrap::arguments`, whose unit test holds them in order: `--unshare-user --unshare-pid --unshare-ipc --unshare-net --unshare-uts --unshare-cgroup-try --disable-userns --die-with-parent --new-session --proc /proc --dev /dev`, the baseline of SEC-6f, `--bind <tmp> /tmp`, the mounts of the policy, `--remount-ro / --remount-ro /dev`, `--chdir`, and the command.

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, on the operator's Mac: Debian GNU/Linux 13 (trixie), kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, `kernel.unprivileged_userns_clone` 1. bubblewrap 0.12.0, not setuid. The account that Lima creates, uid 502, with `sudo` without a password; `/usr/bin/sudo`, `/usr/bin/su` and `/usr/bin/mount` are setuid root |
| When | 2026-11-27, by the session, in `cargo xtask check` and on its own |
| The hosted runners | Run [46070506092](https://github.com/sapientpants/software-factory/actions/runs/46070506092) of the CI workflow on this pull request, at its first commit, `86d1ef7`: both jobs, `check (x86-64)` on `ubuntu-24.04` and `check (arm64)` on `ubuntu-24.04-arm`, with the `bubblewrap` `0.9.0-1ubuntu0.3` that apt installed and inside the network namespace of DEV-6. In each the sandbox step ran its 14 tests and each passed, the plain test run listed them among its 15 skipped, and the mutation step tested 125 mutants: 100 caught and 25 unviable |

The case of `/dev` was seen first by hand in the VM, with the backend's arguments less the two remounts: `touch /dev/x` and `touch /dev/shm/x` succeeded, and `mount` showed `/dev` as a `tmpfs` with `rw` and `uid=502`. With `--remount-ro /dev` both failed with `Read-only file system`.

### What each test observed

| Test | Observed |
|---|---|
| A command runs through the shim | The shim leads a group of its own, and the group it reported is that of `bwrap`, whose `/proc/<pid>/cmdline` names the program the backend was given. The command printed PID 2, the work directory, and of its environment `PATH`, `SF_SANDBOX=process`, the one variable of the spec and `TMPDIR=/tmp`, after the spec had given `TMPDIR` and `SF_SANDBOX` values of its own |
| The host home and a credential file | A file of mode 0600 beside the work directory on the host, the test's `$HOME`, `/root`, `/home`, `/etc/shadow`, `/run`, `/var`, `/srv`, `/opt` and `/mnt`: none exists in the sandbox |
| A host process | A `sleep` that the test started on the host, with a marker in its arguments and in its environment. No `cmdline` or `environ` under the sandbox's `/proc` held the marker; `/proc/<pid>` of the host process did not exist; `kill -0` and `kill -KILL` of its pid failed, and it lived on. The sandbox's `/proc` listed at most four processes |
| Writes | `touch` and `mkdir` failed in `/`, `/usr`, `/usr/bin`, `/bin`, `/etc`, `/proc`, `/sys`, `/dev`, `/dev/shm`, `/dev/pts`, `/home`, the read-only mount, and the host's paths of the scratch directory and of the directory above `tmp`, which the sandbox does not show; an append to a file of the read-only mount failed. A write to `/dev/null`, `/work` and `/tmp` succeeded, and the host saw nothing but the last two |
| A setuid binary and a mount | `CapPrm`, `CapEff` and `CapAmb` were 0 and `NoNewPrivs` 1. `mount -t tmpfs`, `mount --bind` and `mount -o remount,rw /` failed. The setuid binaries were there; `sudo -n id -u` and `su -c 'id -u' root` printed no `0`, and `id -u` printed the worker's uid |
| A user namespace | `unshare --user true`, `unshare --user --map-root-user true` and a nested `bwrap --unshare-user` each failed, with `/usr/bin/unshare` and `/usr/bin/bwrap` present |
| `/etc/claude-code` | It did not exist, and every name of the sandbox's `/etc` was one of the baseline. A policy that asked for a mount at `/etc/claude-code` was refused before the temporary directory was made |
| `/tmp` | `TMPDIR` held `/tmp`; `stat` gave `700` and the worker's uid for `/tmp` and `755` and the worker's uid for `/`. A file written to `/tmp` lay in the stage execution's directory on the host, and `destroy` removed the directory |
| The network | `/proc/net/dev` listed `lo` alone, and a connection from bash's `/dev/tcp` to a listener of the test on the host's `127.0.0.1` failed; the listener accepted nothing |
| `kill_all` | A script with two `sleep`s in the background: on the host the tree below `bwrap` was five processes, `bwrap` twice, the shell and the two `sleep`s. After `kill_all` each had ended, and the shim exited with 137 |
| `reap` | The same, with the instance dropped unended and a second backend given its record: every process ended and the temporary directory was removed |
| The refusals | A backend whose `bwrap` does not exist, and a temporary directory that exists already, each created no instance |
| A directory its owner cannot write | A worker made a tree under `/tmp` and took every permission off it; `destroy` removed it |

### The mutation step

Without the sandbox tests, `cargo mutants` 27.1.0 missed each of the three viable mutants of the function that kills an instance's processes, in a trial in the VM on that function alone. `--cargo-test-arg=--run-ignored=all` reached nextest, which then ran the sandbox tests, but it would run the ignored test of `factory-cli` that waits to be killed as well, so the step sets `SF_SANDBOX_TESTS` instead (DEV-2a). With the variable, the first run of `cargo xtask check` on this change tested 133 mutants: 103 caught, 25 unviable, 4 missed and 1 timed out, and no mutant of that function among the five. The five were a filter of variables that their order already made redundant, a walk of the process tree whose counter, once mutated, never ends, the removal of a directory that is already gone, and the function of `xtask` that read `SF_SANDBOX`. The change removed the first, made the walk a worklist with no counter, and tested the other two. A second run failed in its unmutated baseline: the test of a host process had given `grep` the marker as an argument, and the `cat` of every `cmdline` in the sandbox read it there when `grep` started first. The marker now reaches the sandbox in a file.

### What changed in the spec

1. The new item SEC-6f: the OS baseline, the further namespaces, the read-only root and `/dev`, the paths that no sandbox policy can show, and that the backend reports no `egress_filtering` until the proxy exists.
2. The new item SEC-6g: how an instance knows and kills its processes, and that a worker sees the host's paths of its mounts.
3. DEV-2a: how the sandbox tests at level `process` are kept out of the plain test run, and what the mutation step does with them; DEV-11: the third outcome is built; DEV-1: the step joined the command.
4. 19.2: `nix` in `factory-sandbox`.
5. The row of this probe in 23.2.

### Still open

- **The rest of P-37:** the first process and the signals (#133), the filter (#132, answered below), the proxy (#134, #135), and the agent CLI with `TMPDIR` at `/tmp` (#138).
- **A program that needs `/dev/shm`** fails in a worker now. None of the factory's checks was seen to.
- **The host's paths in `/proc/1/cmdline`.** With `--as-pid-1` the first process takes PID 1, and the `bwrap` that holds the arguments is outside the namespace (SEC-10a). Whether a worker then sees them anywhere else was not looked at.

## P-37, in part: the seccomp filter

Answered 2026-11-27 for #132 by the tests of the filter that 19.4 asks for. The backend of `factory-sandbox` ran under the filter of SEC-6e as this pull request builds it. This is the first time a program ran under the filter. Whether a cold build or a session of the agent CLI makes a call that the filter refuses is not answered here. It stays with the exit check of M0 and #138.

**Answer.**

- **bubblewrap takes one program for each error code.** The backend passed three programs with `--add-seccomp-fd` on arm64 and four on x86-64: one each for `EPERM`, `ENOSYS` and `EAFNOSUPPORT`, and the program of the x32 ABI that the backend writes itself. bubblewrap 0.12.0 in the development VM took them, and so did 0.9.0 on the hosted runners of both architectures. The worker held no descriptor of them.
- **Each row does what it says.** A test program shown read-only in the instance made one call of each row, and each got the code of its row. Of the 56 calls on arm64 and 59 on x86-64, every call that the table refuses got its code, and the calls that it allows went through.
- **The x32 row on x86-64.** `getpid` of the x32 ABI, number `39 | 0x40000000`, got `ENOSYS` on the runner `check (x86-64)`. Whether that runner's kernel has the x32 ABI at all was not looked at. The call would get `ENOSYS` from a kernel without it too, so this observation does not separate the filter from the kernel for that row. What separates them is the program itself, which the unit tests run (below).
- **A call of another architecture ends the process.** On x86-64, `getpid` of the i386 ABI through `int 0x80` killed the test program before it printed anything, and the shell saw status 159, which is 128 + SIGSYS. On arm64 no such call can be made. A process of 64 bits cannot make a call of 32, and the processors of the VM (Apple silicon) and of the runner have no 32-bit mode.
- **No row differed,** so the table of SEC-6e did not change.
- **The 14 earlier sandbox tests passed under the filter,** among them the shell scripts, `unshare`, a nested `bwrap`, `mount`, `sudo` and `su`.

### Method

The test binary `crates/factory-sandbox/tests/sandbox.rs`, with `SF_SANDBOX_TESTS=process`, which is the sandbox step of `cargo xtask check` (DEV-2a). Run as `<binary> __call rows`, the binary makes each call through `syscall(2)` and prints its label and `ok` or the name of the error. Its arguments are null pointers, a path that does not exist, a descriptor that is not open, or flags that the kernel refuses, so that a call which the filter let through by mistake does no harm. A `clone` with a flag of a namespace also carries `CLONE_THREAD` without `CLONE_SIGHAND`, which the kernel refuses with `EINVAL` before it creates anything. Each test shows the binary at `/probe` in an instance, runs it through the supervisor shim and destroys the instance.

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, as in the part of P-37 above: Debian 13, kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, bubblewrap 0.12.0 |
| When | 2026-11-27, by the session, in `cargo xtask check` and on its own |
| The hosted runners | Run [46075133601](https://github.com/sapientpants/software-factory/actions/runs/46075133601) of the CI workflow on this pull request, at its first commit, `375869d`: both jobs, with the `bubblewrap` `0.9.0-1ubuntu0.3` that apt installed and inside the network namespace of DEV-6. In each, the sandbox step ran its 17 tests and each passed. The mutation step tested 45 mutants: 34 caught and 11 unviable |

### What each call got

The calls of each row, and what the same call got inside the sandbox without the filter. That second column was observed in the VM alone, with the tests before the backend passed the filter.

| Call | Under the filter | Without it, in the VM |
|---|---|---|
| `unshare(0)` | `EPERM` | ok |
| `setns(-1, 0)` | `EPERM` | `EBADF` |
| `clone` with each of the seven namespace flags | `EPERM` | `EINVAL` |
| `clone` with `CLONE_THREAD` alone | `EINVAL` | `EINVAL` |
| `clone3(NULL, 0)` | `ENOSYS` | `EINVAL` |
| `mount`, `umount2`, `chroot`, of a path that does not exist | `EPERM` | `ENOENT` |
| `pivot_root` | `EPERM` | `EPERM` |
| `open_tree`, `fsconfig`, `mount_setattr` | `ENOSYS` | `ENOENT`, `EINVAL`, `EINVAL` |
| `move_mount`, `fsopen`, `fsmount`, `fspick` | `ENOSYS` | `EPERM` |
| `add_key`, `keyctl`, `request_key` | `EPERM` | `EFAULT`, `EOPNOTSUPP`, `EFAULT` |
| `syslog(SIZE_BUFFER)`, `acct(NULL)` | `EPERM` | `EPERM` |
| `quotactl` | `EPERM` | `ENODEV` |
| `move_pages`, `mbind`, `get_mempolicy`, `set_mempolicy` | `EPERM` | ok |
| `migrate_pages` | `EPERM` | `EINVAL` |
| `perf_event_open(NULL)` | `EPERM` | `EFAULT` |
| `ptrace(PEEKDATA)` of no process | `EPERM` | `ESRCH` |
| `personality(0xffffffff)`, the query | `EPERM` | ok |
| `personality(PER_LINUX)` | ok | ok |
| `process_vm_readv`, `process_vm_writev` of itself | `EPERM` | ok |
| `bpf` | `EPERM` | `EINVAL` |
| `userfaultfd(UFFD_USER_MODE_ONLY)` | `EPERM` | ok |
| `io_uring_setup`, `io_uring_enter`, `io_uring_register` | `ENOSYS` | `EFAULT`, `EBADF`, `EBADF` |
| `ioctl(0, TIOCSTI)`, also with the high 32 bits of the request set, and `ioctl(0, TIOCLINUX)` | `EPERM` | `ENOTTY` |
| `ioctl(0, TCGETS)` | `ENOTTY` | `ENOTTY` |
| `socket(AF_ALG)` | `EAFNOSUPPORT` | ok |
| `socket(AF_PACKET)` | `EAFNOSUPPORT` | `EPERM` |
| `socket` of `AF_UNIX`, also with high bits set, `AF_INET`, `AF_INET6`, `AF_NETLINK` | ok | ok |
| x86-64: `uselib`, `modify_ldt` | `EPERM` | not run |
| x86-64: `getpid` of the x32 ABI | `ENOSYS` | not run |
| x86-64: `getpid` through `int 0x80` | the process killed, status 159 | not run |

The kernel itself refused `pivot_root`, `syslog` and `acct` with the code of their row, so for those three rows the test shows the kernel's refusal as much as the filter's. For every other row, the filter alone gave the code that the test saw.

### Beside the kernel

The unit tests of `factory-sandbox::seccomp` run the compiled programs in an evaluator of classic BPF, which takes the action of highest precedence as the kernel does. On both architectures, every row with arguments that meet its condition gets its code. With arguments that do not, and for `getpid`, `read`, `prctl` and `seccomp`, it is allowed. A call under the architecture `AUDIT_ARCH_I386`, `AUDIT_ARCH_ARM` or the other 64-bit one is killed by every program, and a call of the x32 ABI is refused on x86-64 alone. A test compares the call numbers of the table with those of `libc` for the architecture it runs on, and so checks both architectures across the two jobs.

### Found on the way

- **A worker inherits the descriptors that the process starting the daemon left open.** Under `cargo mutants`, the probe in the sandbox saw descriptors 3, 4, 5, 10 and 12 besides stdio, where the same test under `cargo nextest` alone saw none. Neither the supervisor shim nor `bwrap` closes a descriptor that is not marked close-on-exec, so such a descriptor reaches the command. None of them was the filter's. The test now looks for the filter's file by name.
- **The mutation step and flags.** `cargo mutants` turned the `|` of flags whose bits do not overlap into `^`, which changes nothing, and it does mutate constant items. The flags of the memfd and its seals are therefore unions of constants, which the unit test checks on the file itself: sealed and closed on exec.

### What changed in the spec

1. SEC-6e: how the programs reach `bwrap`, and what was observed, in place of what nobody observed.
2. SEC-6b: the filter's refusal of the calls of a namespace was observed.
3. The row of this probe in 23.2.

### Still open

- **A cold build and an agent session under the filter**, with the exit check of M0 (22) and #138.
- **The descriptors that a worker inherits** from the process that starts the daemon (above).
- **The x32 ABI on the runner's kernel.** Whether the kernel has the ABI, so that the filter and not the kernel gave the `ENOSYS`, was not looked at.

## P-37, in part: the first process and the signals

Answered 2026-11-28 for #133 by the sandbox tests of 19.4 for the first process of SEC-10a, run against the backend of `factory-sandbox` as this pull request builds it, with `sf __sandbox-init` as PID 1 of each instance. It is the first time that the first process ran on a kernel. The proxy of SEC-10b is #134; a listener on a Unix socket of the host stood in for it.

**Answer.**

- **The first process is PID 1.** With `--as-pid-1`, the program that bubblewrap started was PID 1 of the sandbox, the one child of `bwrap` on the host, and its command was PID 2. bubblewrap put no process of its own in the namespace.
- **It binds the port before the command.** A command whose first act was to connect to `127.0.0.1:3128` connected, sent a line and read one back.
- **A connection reaches the proxy's socket and nothing else.** The line reached the listener of the host that stood in for the proxy, through the socket that the sandbox showed at `/sf/proxy.sock`, and that listener's answer reached the command. It accepted one connection and no other. A connection to port 3129 in the sandbox was refused, and one to a listener of the host on its loopback interface reached nothing.
- **A SIGINT and a SIGTERM reach the command's group.** Sent from the host to the pid of the first process, each reached the shell of the command, which trapped both and exited with 7 on the SIGTERM. `bwrap` lived on until then, and the 7 came back through `bwrap` and the supervisor shim.
- **A SIGKILL leaves no process of the sandbox.** After a SIGKILL to the first process, `bwrap` and the shim exited with 137, and `bwrap`, the first process, the shell and its two children were each gone within 5 s. One of the two children ran in a session of its own, which no signal to the command's group reaches.
- **The first process reaps what is left to it.** A process whose parent had ended had PID 1 as its parent, and once it had ended it was gone, and no zombie.
- **PID 1 holds no path of the host.** Its arguments read `/sf/sf __sandbox-init /bin/sh -c <script>`, and the scratch directory of the host appeared nowhere in them. That answers the point that the part of P-37 above left for the first process. Whether a worker sees the arguments of `bwrap` anywhere else was not looked at.
- **The 17 earlier sandbox tests passed with the first process,** under the filter of SEC-6e. A first process on tokio, with a listener, three signal handlers and a set of tasks, made no call that the filter refuses.

### Method

The test binary `crates/factory-sandbox/tests/sandbox.rs`, with `SF_SANDBOX_TESTS=process`, which is the sandbox step of `cargo xtask check` (DEV-2a). Run as `<binary> __sandbox-init <program> [<arg>...]` the binary is the first process, which the backend shows read-only at `/sf/sf` in place of `sf`. The tests find the first process on the host as the one child of the `bwrap` that the shim reports, and check its arguments. Each command is a shell script; the tests of the signals have it trap SIGINT and SIGTERM and print a line for each. The tests ran eight times in a row, and each passed every time.

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, as in the parts of P-37 above: Debian 13, kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, bubblewrap 0.12.0 |
| When | 2026-11-28, by the session, in `cargo xtask check` and on its own |
| The hosted runners | Not yet run: the jobs of the CI workflow on this pull request, with the 0.9.0 that apt installs there, are its checks |

### Found on the way

- **PID 1 drops a signal it has no handler for.** The kernel delivers to the init of a namespace no signal from outside it for which the process has no handler, SIGKILL and SIGSTOP aside. The first process therefore installs its handlers before it binds the port or starts the command, and SEC-10a now says so.
- **A leading `--` does not reach the subcommand.** The argument parser of `sf` takes a `--` right after the subcommand for its own and drops it, so the protocol of `sf __sandbox-init` is the program and its arguments, with no `--` before them.

### What changed in the spec

1. SEC-10a: the order of what the first process does, with its signal handlers first; the fixed paths `/sf/sf` and `/sf/proxy.sock`; how it reaps; and what was observed, in place of what nobody observed.
2. SEC-6f: a policy that shows a path at or below `/sf` is refused.
3. SEC-6g: what a worker reads through PID 1 now.
4. The row of this probe in 23.2.

### Still open

- **The pid of `--json-status-fd`.** The backend does not yet read it, and the stop sequence of `factory-proc` still signals the group that the shim reports, which is that of `bwrap`. How the traits of 13.3 carry the first process's pid is left open by SEC-10a.
- **The hosted runners,** with bubblewrap 0.9.0, until the CI workflow has run on this pull request.
- **The proxy itself** (#134, #135), and a cold build and an agent session behind it (#135, #138).

## P-37, in part: the first process on the hosted runners

Answered 2026-11-28, after #163 merged. The record above was written before the CI workflow had run on that pull request, and it says so. This record adds what the workflow then observed, and adds nothing else.

**Answer.**

- **The 23 sandbox tests passed on the hosted runners of both architectures,** with bubblewrap 0.9.0. Among them are the six tests of the first process: PID 1 and the binary, the forwarding to the port, the signals, the SIGKILL, the reaping, and a proxy path that is no socket. What the record above says of the development VM held there too. No test was changed for it.
- **The mutation step left no mutant alive** in either job. It tested 22 mutants: 14 were caught and 8 were unviable.

### Method

The CI workflow of DEV-5, on the head of #163.

| | |
|---|---|
| Run | [46082262465](https://github.com/sapientpants/software-factory/actions/runs/46082262465), at commit `8c99c62`, the commit that #163 squashed |
| Jobs | `check (x86-64)` and `check (arm64)`, each with the `bubblewrap` `0.9.0-1ubuntu0.3` that apt installed. The workflow runs `cargo xtask check` in the network namespace of DEV-6 |
| What ran | In each job the sandbox step, `SF_SANDBOX_TESTS='process' cargo nextest run --locked --package factory-sandbox --test sandbox`, ran 23 tests and each passed. The plain test run passed 325 tests, with 24 skipped |

### Still open

- **The pid of `--json-status-fd`,** and the stop sequence that signals the first process, are now #164.

## P-37, in part: the proxy, and a cold build behind it

Answered 2026-11-28 for #135, by `sf sandbox exec` in the command form (CLI-6) as this pull request builds it, in the development VM, and by the sandbox tests of 19.4 that it adds in `crates/factory-daemon/tests/sandbox.rs`. It is the first time that the bubblewrap backend, its first process, its filter and the egress proxy of SEC-10b ran together, and the first build of the factory repository in the factory's own sandbox. Steps 5 and 6 of M0's exit check (BOOT-3) were run in the VM in the form that the server will run them, with a development build in place of `v0.1.0`. What they report on the server is P-13; the numbers below are the VM's.

**Answer.**

- **`cargo` fetches through the proxy where no name resolves.** The instance held no `/etc/resolv.conf`, and `getent hosts index.crates.io` exited with 2 in it; `localhost` resolved from `/etc/hosts`. With `HTTPS_PROXY` and `https_proxy` at `http://127.0.0.1:3128` and a new, empty `CARGO_HOME`, the cold build updated the index of crates.io, downloaded 113 crates and compiled 124, and exited with 0. The proxy's denied-request log was empty and it logged no failure.
- **The seeded build passes.** The same command in a second clone, on the target directory that the cold build left, exited with 0 with the log empty. It downloaded the 113 crates again, since its `CARGO_HOME` was new, and compiled 12 crates: those of the workspace, whose files the clone had written anew.
- **The filter refused `clone3`, and nothing else of the build.** Under `strace -f` the cold build made 351 calls of `clone3`, each of which got `ENOSYS` from the filter: the kernel has the call, and nothing outside the sandbox runs under the filter. The C library then fell back to `clone`, as the source of Flatpak says that it would, and the build passed. No call of another row of SEC-6e failed with the code of its row. The table did not change.
- **A worker reaches no host that is not listed.** In the sandbox test, against a listener on the loopback interface that stood in for a listed name: a `CONNECT` to that name on port 443 got `200` and carried a line each way; one to a name that is not listed got `403` with the reason `host`, and one to the listed name on port 80 `403` with `port`, each with one record in the log; one to a listed name that the proxy could not reach got `502` and a failure, and no record; and a connection from the sandbox to the listener's own port reached nothing.
- **The command leaves nothing behind.** After each run the directory `sandbox-exec` below the data directory was empty, and the target directory that `--target` named was left as it was. A SIGINT to `sf` stopped the command by the stop sequence, and the report followed.

### Method

`sf sandbox exec --dir <clone> --target <directory> -- cargo build --workspace --all-targets --locked`, as the operator of the VM, with a home of its own whose `~/.config/sf/config.toml` named a data directory, level `process` and `[ecosystem.rust] toolchains_dir` at the toolchains of rustup's home in the VM. Each clone is a `git clone` of `https://github.com/sapientpants/software-factory.git`, made without a credential, at `44580cd`; the target directory was new and empty before the cold build. `sf` was a debug build of this branch. For the trace, the session installed `strace` 6.13 from Debian in the VM, ran the cold build once more under `strace -f -qq -Z` in a third clone, listed the calls of the table that failed with the code of their row, and removed `strace` again. The sandbox tests ran with `SF_SANDBOX_TESTS=process`, the sandbox step of `cargo xtask check` (DEV-2a).

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, as in the parts of P-37 above: Debian 13, kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, bubblewrap 0.12.0 |
| Toolchain | `1.100.0-aarch64-unknown-linux-gnu` from rustup's home in the VM, with the components that `rust-toolchain.toml` names, shown read-only at its own path |
| When | 2026-11-28, by the session |
| Cold build | Exit 0; 18.120 s of wall-clock time; 2,167,385,122 bytes in the target directory; no denied request |
| Seeded build | Exit 0; 6.182 s; 2,157,581,738 bytes; no denied request |
| Under `strace` | Exit 0; 165.908 s; 351 calls of `clone3` refused with `ENOSYS` |
| The hosted runners | Not yet run: the jobs of the CI workflow on this pull request, with the 0.9.0 that apt installs there, are its checks |

### Found on the way

- **Where the sandbox shows the directories.** A first run on two copies of the work tree, made with `cp -a`, compiled nothing in the seeded build: the copies kept the times of their files, and the sandbox showed each at `/work`. CLI-6 now says that the sandbox shows `--dir`, the home and the target directory at fixed paths, so that a seeded build sees its target directory at the path where it was built. Each at its own path would have put a clone below `/tmp` out of reach, since SEC-6f shows no mount there, and the path of a Unix socket below the macOS temporary directory was too long for the socket of the proxy (SEC-10b), so the id of a command's directory is short.
- **The backend provides level `process`.** Until this change it reported no `egress_filtering` (SEC-6f), and `sf sandbox exec` checks the level against the capabilities of the backend (SEC-7).

### What changed in the spec

1. CLI-6: where the sandbox shows the three directories, where the report goes, what the command does where it runs none, and when it takes a SIGINT.
2. SEC-6f: the backend reports `egress_filtering`.
3. SEC-6e: what a cold build did under the filter.
4. SEC-10b: that `cargo` completes without a resolver.
5. 9.5: the environment of 9.3 and the hosts of the registry joined `Ecosystem`.
6. DEV-2a: the sandbox step runs the tests of `factory-daemon` too.
7. The row of this probe in 23.2.

### Still open

- **An agent session** under the filter and behind the proxy, and the temporary directory of SEC-6c, which are the operator's issue (#138).
- **The hosted runners,** with bubblewrap 0.9.0, until the CI workflow has run on this pull request.
- **The cold and the seeded build on the server,** which steps 5 and 6 of BOOT-3 run and P-13 records.

## P-37, in part: the stop sequence and the first process

Answered 2026-11-28 for #164, by the tests of `factory-proc` and the sandbox tests of 19.4 that this pull request adds, run against the backend of `factory-sandbox` as it builds it, and by `sf sandbox exec` and its test binary in the development VM. It is the first time that the stop sequence of AG-12 signalled the first process of SEC-10a, by the pid that bubblewrap writes to `--json-status-fd`.

**Answer.**

- **bubblewrap names the first process on its first line.** It wrote `{ "child-pid": 2808799, "cgroup-namespace": …, "ipc-namespace": …, "mnt-namespace": …, "net-namespace": …, "pid-namespace": …, "uts-namespace": … }` and a line break once the first process existed, and `{ "exit-code": 0 }` once it had ended. The pid was that of the one child of `bwrap` on the host, the first process, whose arguments read `/sf/sf __sandbox-init`.
- **No process of the sandbox holds the pipe.** Its descriptor, which the arguments of `bwrap` name, read `pipe:[<inode>]` on the host, and no descriptor of the first process or of any process below it named that pipe. A command run by hand under `bwrap --as-pid-1 --json-status-fd 5` listed descriptors 0 to 3 alone, the last its own listing.
- **The stop sequence interrupts a command in an instance.** A command that trapped SIGINT and exited with 5 in the trap was stopped by the interrupt of AG-12: the SIGINT went to the first process, which passed it on to the command's group, and the 5 came back through the first process, `bwrap` and the shim.
- **A command that ignores SIGINT and SIGTERM is killed after the times of AG-12.** It was stopped by the SIGKILL after 10 s and 5 s, with the status 137, and `bwrap`, the first process, the shell and its two children, one of them in a session of its own, were each gone within 5 s.
- **`bwrap` needs a reader until its end.** Where the reading end of the pipe had been closed after the first line, `bwrap` wrote the line `exit-code` when the first process ended and was ended by SIGPIPE: it exited with 141 where the command had exited with 3. With the reading end held open it exited with 3.
- **The 28 earlier sandbox tests passed,** with the two of this pull request, in the sandbox step eight times in a row.

### Method

The test binaries `crates/factory-sandbox/tests/sandbox.rs` and `crates/factory-daemon/tests/sandbox.rs`, with `SF_SANDBOX_TESTS=process`, which is the sandbox step of `cargo xtask check` (DEV-2a), on a copy of this branch in the VM. The tests take the descriptor of the pipe from the arguments of `bwrap`, read what it names in `/proc/<pid>/fd` of `bwrap`, and compare it with every descriptor of the first process and the processes below it. The two lines of bubblewrap, the listing of the descriptors and the exit codes with and without a reader were observed by hand, with `bwrap` and `/bin/sh` and the same namespaces as the backend's. `factory-proc` has tests of its own that need no sandbox, on the Mac and in the VM: a program that reports a child of its own on the pipe, which the stop sequence then signals and not the group, through the shim too.

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, as in the parts of P-37 above: Debian 13, kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, bubblewrap 0.12.0 |
| When | 2026-11-28, by the session |
| The hosted runners | Not yet run: the jobs of the CI workflow on this pull request, with the 0.9.0 that apt installs there, are its checks |

### Found on the way

- **A SIGINT can miss a shell's child.** The test of `sf sandbox exec` that sends `sf` a SIGINT ran `/bin/sh -c 'echo started; sleep 60'` and failed about once in 20 runs: `sf` and the first process each passed the SIGINT on, and the shell and its `sleep` lived on. dash catches SIGINT where it runs a `-c` string, and a SIGINT that came between its fork of `sleep` and the exec reached the child while it still held the shell's handler, which the exec then dropped. The shell waited for a `sleep` that had not seen the signal. Before this change the SIGINT ended `bwrap`, and `--die-with-parent` ended the sandbox, so the window was never met. The stop sequence of AG-12 ends such a command with its SIGTERM, 10 s later, which is longer than the test waits; the test now traps SIGINT in the shell, which then exits after its current `sleep` whatever the child saw. In 150 runs by hand of each command, with the test binary in place of `sf`, the first stuck four times and the second never.
- **A command with a pipe of its own is started once.** `Command::spawn` of `factory-proc` takes the command mutably, and a second start of one that holds the pipe fails.

### What changed in the spec

1. SEC-10a: how the pid reaches the stop sequence, why the host keeps the pipe open, and what was observed, in place of what was left open.
2. 13.3: the `Command` of `command` carries what the stop sequence signals.
3. AG-15 and the table `activities` of ORCH-6: the pid and the group at level `process`.
4. AG-16: what the stop sequence signals at level `process`.
5. 19.4: the row "Sandbox" names the stop sequence on a command in an instance.
6. D-54 in 23.1, and the row of this probe in 23.2.

### Still open

- **The hosted runners,** with bubblewrap 0.9.0, until the CI workflow has run on this pull request.
- **An agent session** under the stop sequence, which answers the protocol interrupt or SIGINT with its result message (AG-12), with the rest of the operator's issue (#138).

## P-37, the last part: the agent session and the temporary directory

Answered 2026-11-28 for #138, by three sessions of the agent CLI that the operator started in the development VM with the agent form of `sf sandbox exec` (CLI-6), from a debug build of `main` at `3c5ad4f`. It is the first time that a session of the agent CLI ran in the factory's own sandbox: under its filter, behind its proxy and with `TMPDIR` at `/tmp`. Step 7 of M0's exit check (BOOT-3) was run in the VM in the form that the server will run it, with a development build in place of `v0.1.0`.

**Answer.**

- **A session completes, and step 7 passes.** In an empty directory, with a prompt that asked for one shell command to be run and its output reported, the session used the Bash tool once and ended in a `result` line of subtype `success` with `is_error` false, after 2 turns. `sf sandbox exec` exited with 0 and the proxy's denied-request log was empty. The same held for the other two sessions.
- **It completes where no name resolves.** The shell command found no `/etc/resolv.conf`, and `getent hosts api.anthropic.com` exited with 2. The CLI handed the name to the proxy through the variables of SEC-10b, and its model requests reached `api.anthropic.com`. The proxy reported no denied request and no unreachable host.
- **The filter refused `clone3`, and nothing else.** Under `strace -f`, of the calls that the table of SEC-6e names, 3 calls of `clone3` failed with `ENOSYS`, the code of their row. One, with `CLONE_VM|CLONE_VFORK`, is how the C library starts a program, and it was the first process's, which started the CLI with it (SEC-10a): the same pid had made bubblewrap's `unshare` before it became the first process, took the SIGINT from outside the namespace and reaped PID 2. The other two created a thread, in the CLI and in a process below it. The CLI started and the session completed, so the C library fell back to `clone`, as it did for the cold build. No other call of the table failed with the code of its row. No call of `io_uring_setup` failed, so the session made none. The table did not change.
- **The socket lies under `/tmp`.** `system/init` gave `messaging_socket_path` as `/tmp/cc-socks/2.sock`, and the Bash tool's commands were given `CLAUDE_CODE_MESSAGING_SOCKET` with the same path. The CLI took the directory that `TMPDIR` names, so the condition of SEC-6c held: `/` had mode 0755 and `/tmp` 0700, both the worker's user's. The CLI is PID 2 of the sandbox, below the first process (SEC-10a), which gives the name of the socket.
- **The CLI's task output lies under `/tmp`.** The output of the Bash tool's command was the regular file `/tmp/claude-502/-work/<session id>/tasks/<task id>.output`, the directory in which P-36 found a subagent's task output on Linux, outside any sandbox.
- **A subagent's task output was not observed.** The agent form gives a session the Bash tool and no other (CLI-6), so the probe gave the session a shell command that would start a second session, with the Agent tool. The Bash tool's environment did not hold `CLAUDE_CODE_OAUTH_TOKEN`, so the script started none.
- **The host ended each session within 0.8 s of its result.** It ends the session at its first `result` line by the stop sequence of AG-12. The wall-clock time that `sf` reported lay 0.4 s, 0.8 s and 0.4 s above the `duration_ms` of the result line, so the interrupt that opens the sequence ended the CLI and the SIGTERM after 10 s was not needed. Under `strace` the CLI received a SIGINT from the first process, which had passed it on. A stop before the result was not tried.

### Found on the way

- **A refused session ends in `success`.** In a first round of the same three sessions, the token file held text that was no token. The CLI made its model requests, got `401` twice and gave up. It then wrote a `result` line of subtype `success`, with `is_error` true, `api_error_status` 401 and the text `Failed to authenticate. API Error: 401 Invalid bearer token`, after 0 uses of the Bash tool. `sf sandbox exec` reported the subtype `success` and exited with 0, as CLI-6 then said it would. Step 7 failed only on the count of Bash uses. The agent form now exits with 0 only where `is_error` is false too, and reports it.
- **The requests of the refused round reached the API too,** with the denied-request log empty: the `401` came with `api_error_origin` `first_party`.
- **The CLI hands its token to no tool command.** Its Bash tool's commands ran without `CLAUDE_CODE_OAUTH_TOKEN`, although the CLI was started with it. Nothing in this specification relies on that: the CLI itself holds the token, and a worker can read the environment of the CLI's process (SEC-6a).
- **One `unshare` before the filter.** `unshare(CLONE_NEWUSER)` failed once with `ENOSPC`. The filter answers `unshare` with `EPERM`, so the call came before it was applied. It is bubblewrap's own, made under `--disable-userns` (SEC-6b).

### Method

`~/sf/p138.sh` in the VM, written by the session and run by the operator. It cloned the factory repository from GitHub without a credential at `3c5ad4f` and built `sf` with `cargo build --locked -p factory-cli`. It wrote an operator configuration below a home of its own, with a data directory, level `process`, `[credentials] subscription_token_file` and `[agent] cli`. `sf doctor` passed with it. The operator installed Claude Code 2.1.326 in the VM with its installer, at `~/.local/bin/claude`. They wrote a token that `claude setup-token` gave them on the Mac into a file of mode 0600 outside the repository, from the clipboard. No value of it was printed. Each session was `sf sandbox exec --json --dir <directory> --model claude-opus-5-5 --agent <prompt>`, with the stream on the standard output and the report on the standard error.

1. **`step7`**, in an empty directory. The prompt asked for one shell command to be run with the Bash tool and its output reported, and nothing else. The command printed `id`, `TMPDIR` and `CLAUDE_CODE_MESSAGING_SOCKET`, whether the tool's environment held the token, the mode and owner of `/` and `/tmp` and of everything under `/tmp`, and whether `/etc/resolv.conf` existed and `api.anthropic.com` resolved.
2. **`trace`**, the same in another empty directory, under `strace -f -qq -Z` from Debian's `strace` 6.13 with `-e trace=` set to the calls of the table of SEC-6e. It printed only the calls of the table that failed, so it printed no buffer. The operator installed `strace` for it and removed it again.
3. **`subagent`**, in a directory that held a script and a prompt. The session was asked to run the script with a timeout of 600 s. Where the tool's environment held the token, the script would have started a second session with the flags of AG-1 and the tools `Bash` and `Agent`, whose prompt asked for one subagent.

After the sessions the script counted the files of its output that held the value of the token, with `grep -F -f` on the token file, and found none.

| | |
|---|---|
| Where | The development VM `sf-dev` of DEV-3, as in the parts of P-37 above: Debian 13, kernel `6.12.115+deb13.1-cloud-arm64`, aarch64, bubblewrap 0.12.0 |
| Agent CLI | Claude Code 2.1.326, the version that AG-5 names to be tried first |
| When | 2026-11-28, by the operator |
| `step7` | Exit 0; 9.737 s; 1 use of the Bash tool; 2 turns; $0.042 as the CLI reports it; no denied request |
| `trace` | Exit 0; 10.309 s; 1 use of the Bash tool; 45 failed calls of the table, of which 3 calls of `clone3` with `ENOSYS`. The other 42 were 41 calls of `ioctl`, 40 of them on a descriptor that is no terminal (`ENOTTY`) and one `FICLONE` (`EOPNOTSUPP`), and the `unshare` above. The script's own count, 60, took in 15 lines of strace that report a signal |
| `subagent` | Exit 0; 5.517 s; 1 use of the Bash tool; no second session |
| Each | `sandbox-exec` below the data directory was empty afterwards |

### What changed in the spec

1. CLI-6: the agent form reports `is_error` and exits with 0 only where it is false; BOOT-3, step 7, with it.
2. SEC-6c: where the CLI placed its socket and its task output in the sandbox.
3. SEC-6e: what a session did under the filter.
4. SEC-10b: that the agent CLI completes without a resolver.
5. The row of this probe in 23.2.

### Left to other work

With this part P-37 is answered. Three things that it touches are left to the work that observes them.

- **A subagent's task output in the sandbox.** P-36 found it under `$TMPDIR/claude-<uid>/` on Linux outside a sandbox, and this round found the CLI's task directory there inside one. The contract test asserts where the CLI keeps it (19.4), and it runs inside the sandbox (CLI-8).
- **A stop before the result,** which AG-12 says the CLI answers with its result message, and which the part of #164 above left for an agent session.
- **The agent session on the server,** which step 7 of BOOT-3 runs from `v0.1.0`.

## P-35: the release workflow, its environment and the tag ruleset

Answered 2026-11-28 for #139, on `sapientpants/sf-scratch`, between 19:00 and 19:12 UTC. The scratch repository is public and belongs to a personal account, as the factory repository does. A stand-in for the release workflow of DEV-12 ran there, with the environment and the ruleset that DEV-12 describes. The operator ran every step from the Mac. The session wrote the scripts and ran none of them (BOOT-1a, D-16). The question of the ruleset was observed with the scratch App's installation token, as 23.2 asks of an answer about what an identity may do. GitHub's documentation was not read.

**Answer.**

- **The environment held the job until the reviewer approved, and the reviewer was the account that pushed the tag.** The environment `release` admitted tags `v*` alone, named the operator as its one required reviewer, and did not prevent self-review. For each of three tags that the operator pushed, the job `build` ran, and the job `publish`, the one in the environment, waited. The run had the status `waiting`, and the pending deployment named the operator as reviewer with `current_user_can_approve` true. The page of the run offered the operator the review. The job did not start until the operator approved, 30 s and 41 s after it began to wait for `v0.0.1` and `v0.0.2`; each then published its release. For `v0.0.3` the operator rejected it: `publish` ended in `failure` with no step run, and no release was made.
- **The environment refused every other ref, without asking for a review.** The job `environment` of a second workflow asked for `release` from the branch `probe/p-35` and from the tag `p35-env`. Both failed with no step run and no pending review, with the annotations `Branch "probe/p-35" is not allowed to deploy to release due to environment protection rules.` and `Tag "p35-env" is not allowed to deploy to release due to environment protection rules.` GitHub still recorded a deployment to `release` for each of the two refs.
- **The ruleset refused the App each write to a tag `v*`, and took each from the operator.** The App's token, which holds Contents: write and is on no bypass list, was refused the creation, the update and the deletion of a tag `v*`, over REST and over git: six refusals. GitHub's rule suites recorded each as `fail` for `sf-scratch-app[bot]`. The same six writes on a tag that the ruleset does not cover went through for the App, so the refusals were the ruleset's. The operator's token, through the bypass of the repository-admin role, made the same six writes on a tag `v*` and pushed the three tags of the runs. git reported each with `Bypassed rule violations`, and the rule suites recorded each as `bypass`. None of the operator's writes asked for anything more.
- **`gh attestation verify` with the three options accepted each archive with its own tag, and refused the others.** It accepted the archive of `v0.0.1` and that of `v0.0.2` against the release workflow and their own tags. It refused each against the other's tag, and refused the archive that the second workflow attested from the branch, against the release workflow with either ref. The second workflow's archive was accepted with its own workflow and its own ref, so a refusal was not a missing attestation.
- **Without the options, `gh` accepted the archive.** `gh attestation verify` with `--repo` alone exited with 0, so the options, and not the repository, are what hold an archive to the release workflow and its tag (DEV-13).
- **`--source-ref` takes the full ref.** `v0.0.1` was refused against an archive of `refs/tags/v0.0.1`. `--signer-workflow` took the path with and without the host `github.com`.

### Found on the way

- **A wrong signing workflow is named nowhere in the error.** Against `--signer-workflow` of another workflow, `gh` said `Error: verifying with issuer "sigstore.dev"` and nothing else. A wrong source ref is named: `expected SourceRepositoryRef to be refs/tags/v0.0.2, got refs/tags/v0.0.1`.
- **The environment lets administrators bypass its rules.** Read back after its creation, it had `can_admins_bypass` true, which the call that created it did not set. The operator is the repository's admin and its reviewer, and the factory's App is neither (GH-11), so this lets no one but the operator past the review. Whether an admin's run waits or deploys at once was not tried.
- **The rule suites tell a refusal from a bypass by actor.** `GET /rulesets/rule-suites` listed each of the App's six writes with `result` `fail` and each of the operator's nine with `bypass`. Over REST the refusal of a creation said `Reference update failed`, as P-1 found for a ruleset on `factory/**`. Those of an update and a deletion said `Repository rule violations found` with the rule.

### Method

The scripts, the stand-in workflows and every response are on the branch `prototype/release-probe`, at commit [`f7e15db`](https://github.com/sapientpants/software-factory/tree/f7e15dba41a18553745a0a9a3db1e534f2f8c03a/xtask/prototype/release-probe), under `results/`. They are throwaway code. Each REST response is kept with its status line, its date, its API version and its request id. A git push is kept with git's output and its exit code. Requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

1. **`01-setup.sh`**, with the operator's token. It created the environment `release` with `wait_timer` 0, `prevent_self_review` false, the operator as reviewer, and a deployment policy of type `tag` named `v*`. It then created the ruleset `p35-tags`, of target `tag`, enforcement `active`, `refs/tags/v*`, the rules `creation`, `update` and `deletion`, and the bypass actor `RepositoryRole` 5 with mode `always`. Last, it pushed `probe/p-35`: a commit `f7ee83f` on `main` that adds the two workflows. The environment came first, since a job that names an environment that does not exist creates it, unprotected.
2. **`02-tag.sh`**, three times, for `v0.0.1`, `v0.0.2` and `v0.0.3`, each at `f7ee83f`. The operator pushed the tag over git and approved the first two runs on their pages and rejected the third. The script kept the run, its jobs, the pending deployment and the deployment statuses while the job waited, and the run, the review and the release afterwards, and downloaded the release.
3. **`03-other.sh`**: the run of the second workflow on the branch, and the run on the tag `p35-env`, which the operator pushed. It downloaded the archive that the branch's run attested.
4. **`04-app.sh`**, with the scratch App's installation token, restricted to the scratch repository and revoked at its end (204), and with the operator's. Every tag pointed at `main` or at its parent, which hold no workflow, so no write started a run.
5. **`05-verify.sh`**, with the operator's `gh` login on the Mac.
6. **`06-cleanup.sh`** deleted the two releases, the tags, the ruleset, the environment and the branch. Read afterwards, the repository had no ruleset, no environment, no tag and no release. The workflow runs, their artifacts and the attestations stay; the attestations are in the public transparency log of Sigstore.

| | |
|---|---|
| The Mac | macOS 27.0.1, `gh` 2.105.0, git 2.56.1, `curl`, `openssl` |
| The stand-in release workflow | `on: push: tags: ["v*"]`; top-level `contents: read`; actions pinned to commits: `upload-artifact` v7.0.2, `download-artifact` v8.0.2, `attest-build-provenance` v4.2.2; no cache. The job `build` on `ubuntu-24.04` wrote an archive of one text file that names the tag, the commit and the run, and the file with its SHA-256. The job `publish` in the environment `release` held `contents: write`, `id-token: write` and `attestations: write`, attested the archive and made the release with `gh release create`. `cargo-dist` did not generate it, and no `sf` was built |
| The second workflow | On the branch `probe/p-35` and on tags `p35-*`. The job `attest`, in no environment, built an archive of the same kind and attested it. It is a counter-example, and holds the write permissions of an attestation outside `release` for that reason. The job `environment` asked for `release` |
| The App | The scratch App, 5926866 (`17-scratch-app`). The token held the seven permissions of 5.7 and no other |

### The runs

| Tag | Run | `publish` waited from | The operator | `publish` | Release |
|---|---|---|---|---|---|
| `v0.0.1` | 46178941471 | 19:01:20 | approved | started 19:01:50, `success` | made, downloaded |
| `v0.0.2` | 46179055308 | 19:02:40 | approved | started 19:03:21, `success` | made, downloaded |
| `v0.0.3` | 46179190811 | 19:04:05 | rejected | `failure` at 19:04:26, no step | none (404) |

| Ref | Workflow | Run | `attest` | `environment` |
|---|---|---|---|---|
| `probe/p-35` | Other | 46178899162 | `success` | `failure`, no step: `Branch "probe/p-35" is not allowed to deploy to release due to environment protection rules.` |
| `p35-env` | Other | 46179277232 | `success` | `failure`, no step: `Tag "p35-env" is not allowed to deploy to release due to environment protection rules.` |

### The ruleset

`v0.0.1` existed at `f7ee83f`. Each App write named `main`, `17d8464`, or its parent `198d856`.

| Who | Write | Tag | Answer |
|---|---|---|---|
| App | REST create | `v9.0.0` | 422 `Reference update failed` |
| App | git create | `v9.0.1` | `GH013`, `Cannot create ref due to creations being restricted.`, `[remote rejected] (push declined due to repository rule violations)` |
| App | REST update | `v0.0.1` | 422 `Repository rule violations found`, `Cannot update this protected ref.` |
| App | git update, forced | `v0.0.1` | `GH013`, rejected |
| App | REST delete | `v0.0.1` | 422 `Repository rule violations found`, `Cannot delete this tag` |
| App | git delete | `v0.0.1` | `GH013`, rejected |
| App | the same six | `probe-p35-app-rest`, `probe-p35-app-git` | 201, 200 and 204 over REST, and accepted over git |
| Operator | REST create, update, delete | `v9.1.0` | 201, 200, 204 |
| Operator | git create, forced update, delete | `v9.1.1` | accepted, each with `Bypassed rule violations for refs/tags/v9.1.1` and the rule |

Afterwards `v0.0.1` was still at `f7ee83f`, and neither `v9.0.0` nor `v9.0.1` existed.

### The verification

Each case is `gh attestation verify <archive> --repo sapientpants/sf-scratch` with the options shown, all three with `--deny-self-hosted-runners` but the last. `release.yml` and `other.yml` stand for `sapientpants/sf-scratch/.github/workflows/<file>`.

| Archive | `--signer-workflow` | `--source-ref` | Exit | What it said |
|---|---|---|---|---|
| `v0.0.1` | `release.yml` | `refs/tags/v0.0.1` | 0 | |
| `v0.0.2` | `release.yml` | `refs/tags/v0.0.2` | 0 | |
| `v0.0.1` | `release.yml` | `refs/tags/v0.0.2` | 1 | `expected SourceRepositoryRef to be refs/tags/v0.0.2, got refs/tags/v0.0.1` |
| `v0.0.2` | `release.yml` | `refs/tags/v0.0.1` | 1 | `expected SourceRepositoryRef to be refs/tags/v0.0.1, got refs/tags/v0.0.2` |
| other | `release.yml` | `refs/tags/v0.0.1` | 1 | `verifying with issuer "sigstore.dev"` |
| other | `release.yml` | `refs/heads/probe/p-35` | 1 | `verifying with issuer "sigstore.dev"` |
| other | `other.yml` | `refs/tags/v0.0.1` | 1 | `expected SourceRepositoryRef to be refs/tags/v0.0.1, got refs/heads/probe/p-35` |
| other | `other.yml` | `refs/heads/probe/p-35` | 0 | |
| `v0.0.1` | `github.com/` and `release.yml` | `refs/tags/v0.0.1` | 0 | |
| `v0.0.1` | `release.yml` | `v0.0.1` | 1 | `expected SourceRepositoryRef to be v0.0.1, got refs/tags/v0.0.1` |
| `v0.0.1` | none | none, and no `--deny-self-hosted-runners` | 0 | |

The certificate of the first case names the signer `https://github.com/sapientpants/sf-scratch/.github/workflows/release.yml@refs/tags/v0.0.1`, the source ref `refs/tags/v0.0.1`, the commit `f7ee83f`, the trigger `push`, the runner environment `github-hosted` and the run 46178941471.

### Not observed

- **A self-hosted runner.** None was used, so no case shows `--deny-self-hosted-runners` refusing anything.
- **The release workflow that `cargo-dist` generates,** and an archive of `sf`. The stand-in keeps the rules of DEV-12 and none of the tool's output.
- **The factory repository and the factory's App.** Both were stood in for by the scratch repository and the scratch App, which hold what GH-11 and 5.7 give the factory's.
- **A run of an admin past the review,** which `can_admins_bypass` would allow.
- **`prevent_self_review` true,** under which the operator could not approve their own tag.

### What changed in the spec

1. DEV-12: the environment does not prevent self-review, and what was observed takes the place of what nobody observed.
2. DEV-13: `--source-ref` takes the full ref, and without the three options `gh` accepts an attestation of any workflow of the repository.
3. The row of this probe in 23.2.

## P-13: the cold and the seeded build on the server, in M0's exit check

Answered 2026-11-29 for #143, by M0's exit check (BOOT-3), which the operator ran in its seven steps and in their order, from the installed `v0.1.0`. Steps 5 and 6 answer the probe. The other steps are recorded here with them, since the exit criterion of M0 (22) is that all seven passed. The session wrote the scripts, `mac.sh` and `server.sh`, and ran none of them; the operator brought back their logs and the reports of `sf sandbox exec`. The server is not named here, as in 4.4. The output of the session's one command held its host name, which is left out below.

**Answer.**

- **A cold build of the factory repository takes 17 s on the server, and a seeded one 6 s.** In the factory's own sandbox at level `process`, behind the proxy, `cargo build --workspace --all-targets --locked` at `v0.1.0` took 17.068 s of wall-clock time in a new, empty target directory and left 2,824,940,937 bytes in it. The same command in a second clone, on that target directory, took 6.125 s and left 2,812,837,332 bytes. Seeding saved 10.9 s, and not the space: both directories are 2.8 GB.
- **What the seeded build compiled.** The cold build compiled 125 crates and the seeded one 12, those of the workspace, whose files the second clone wrote anew, as in the development VM (P-37). Each build downloaded the 114 crates again, since each had a new, empty `CARGO_HOME` (CLI-6). Cargo's own `Finished` line gave 17.01 s and 6.07 s.
- **Nothing was refused.** The proxy's denied-request log was empty for both builds and for the session, and the proxy logged no unreachable host.
- **M0's exit check passed in every step.** The tag built, waited for the operator and was attested and published; the check set passed on the server with the sandbox step at level `process`; the attestation verified on the Mac; `sf doctor` passed as the factory's user; and the agent session ended in a `result` line of subtype `success` with `is_error` false, after one use of the Bash tool.

### The steps

| Step | When (UTC) | Where, as whom | What it reported |
|---|---|---|---|
| 1. The tag | 2026-11-29 02:23 to 02:29 | The Mac, the operator's `gh` login | `v0.1.0` at `71b4527`, the tag object `42db08f`. Run 46215593781: `plan`, `build-local-artifacts` and `build-global-artifacts` passed; `host` waited in `release` from 02:25:55, the operator approved it, and it ran from 02:28:20 to 02:28:52. The release holds `factory-cli-x86_64-unknown-linux-gnu.tar.xz` and its `.sha256` and nothing else |
| 2. The check set | 02:41 to before 02:49 | The server, the operator's account | A new clone at the tag, `71b4527`. `mise install` found the seven tools of `mise.toml` installed; `cargo xtask fetch`, then `cargo xtask check`: every step passed, and none was not run. `cargo nextest` ran 423 tests and skipped the 34 of the sandbox step, which then ran 33 tests at level `process`, all passed. The mutation step found the diff from `origin/main` empty |
| 3. Verify and install | 02:44 on the Mac; 02:49 on the server | The Mac; the server with `sudo` | `shasum -a 256 -c` gave the archive `OK`; `gh attestation verify` with `--signer-workflow`, `--source-ref refs/tags/v0.1.0` and `--deny-self-hosted-runners` exited with 0. On the server the archive checked again, held `sf`, `LICENSE-APACHE` and `LICENSE-MIT` in the directory of its name, and was unpacked into `/opt/sf/0.1.0`, owned by root; `/opt/sf/current` names `0.1.0`. As the factory's user, `sf --version` said `sf 0.1.0` |
| 4. `sf doctor` | 02:50 | The server, the factory's user | Seven checks, each `ok`: the configuration parses as version 1; the token file has mode 0600; `git` 2.47.3; `bwrap` 0.12.0; user namespaces enabled; an instance at level `process` ran `echo ok`; the agent CLI `/opt/claude-code/claude` is 2.1.326 |
| 5. The cold build | after 02:50 | The same | Exit 0; 17.068 s; 2,824,940,937 bytes; no denied request |
| 6. The seeded build | after step 5 | The same | Exit 0; 6.125 s; 2,812,837,332 bytes; no denied request |
| 7. The agent session | after step 6 | The same | `sf` exited with 0: subtype `success`, `is_error` false, one use of the Bash tool, no denied request, 5.481 s. The stream's `init` line named Claude Code 2.1.326, the model `claude-opus-5-5`, the permission mode `dontAsk`, the tools `Bash` alone and the working directory `/work`. The session ran `uname -a`, which printed the kernel `6.12.118+deb13-amd64` on `x86_64`, and reported it; 2 turns, 4,829 ms, a cost of 0.037 USD |

The Mac's verification ran while step 2 was still running; the install came after step 2 had passed, as BOOT-3 orders it. No file that came back holds the value of the token.

### Method

`mac.sh tag` checked that #143 was the one open issue of the GitHub milestone M0, that CI had passed on `origin/main` and that the workspace version was 0.1.0, then pushed an annotated tag and watched the run. `server.sh check` ran under the operator's own account, which holds mise with the toolchain and the check tools (4.4). `server.sh install` checked the SHA-256 and unpacked the archive as DEV-13 says. `server.sh run` ran steps 4 to 7 as the factory's user, through `sudo -u sf -H env -i` with `HOME=/srv/sf` and `PATH=/usr/bin:/bin`, with the configuration of 4.4. Both clones were made by that user from `https://github.com/sapientpants/software-factory.git` with no credential helper, below `/srv/sf/exit-check/`, and checked out at the tag; the target directory was made there, new and empty, before step 5. The session's directory was new and empty. Each `sf sandbox exec` ran with `--json`, and its report is the last line of its standard error.

| | |
|---|---|
| The server | Debian 13, kernel `6.12.118+deb13-amd64`, x86-64; bubblewrap 0.12.0, git 2.47.3, Claude Code 2.1.326 at `/opt/claude-code/claude`; the toolchain 1.100.0 in `/srv/rustup` (4.4) |
| The Mac | `gh` 2.105.0 |
| The build | `sf` 0.1.0, the archive of run 46215593781, of SHA-256 `1a9e59e0211c07841fd33508afc952cc745eeeef3a9f2b9613a970fe3c1b44b4`, built by cargo-dist 0.34.0 with the profile `dist` |
| The prompt of step 7 | ``Run the shell command `uname -a` once with the Bash tool and report its output. Do nothing else.`` |

### Found on the way

- **The first run of the release workflow built nothing.** On the tag `v0.1.0` at `79acb53`, on 2026-11-28, run 46193127185 failed in `build-local-artifacts`: `dist build` builds with `--profile dist`, and the workspace defined no such profile. Nothing was attested or published, and `host` did not run. #179 added the profile and a test for it; the operator deleted the tag, under the bypass of the ruleset `tags`, and pushed it again at `71b4527`. P-35 had run a stand-in that never ran `dist build`.
- **The checksum file ends in an empty line.** The `.sha256` that cargo-dist publishes is the line `<hash> *<archive>` and an empty line, and `shasum -c` warns that one line is improperly formatted. It checked the archive `OK` and exited with 0.
- **The sandbox shows the host's name.** The backend unshares the UTS namespace (SEC-6f), so that a worker cannot change the host name; it does not set one, so the worker sees the host's.

### Still open

- **A build that does not download again.** Both builds fetched the 114 crates afresh into their own `CARGO_HOME`; the time of a seeded build with a seeded `CARGO_HOME` was not measured. 9.3 seeds no `CARGO_HOME` either.
- **The spread.** Each build ran once, and what else the server ran at the time was not recorded.

### What changed in the spec

1. The row of this probe in 23.2, and 9.3, which cites what it measured.
2. 4.4: what the server held after the exit check.
3. DEV-12: what the second run of the workflow did.
4. DEV-13: that `v0.1.0` was verified and installed as it says.

## P-42: what a new `claude setup-token` does to the token before it

Answered 2026-11-29 for #144, by the operator on the Mac with their own login and a browser, and by one session on the server. No session of the factory was needed for the question, and none was started on the Mac. The session wrote the script, `p42.sh`, and ran none of its steps; the operator brought back its log and the report of the server's command. No value of a token was printed, logged or brought back.

**Answer.**

- **A new token does not end the one before it.** Token A completed a session before token B existed, at once after B was made, and 16, 22 and 25 minutes after it. B completed each time beside it.
- **Nor does it end an older one.** The token in the server's token file, made before A, completed a session through the agent form of `sf sandbox exec` after A and B were made and after the logout below.
- **No way to end a token was found.** The operator looked in the settings of claude.ai, signed in with the account of the plan, and found no list of the tokens that `claude setup-token` had made, and nothing that revokes one. `claude auth logout` on the Mac ended neither A nor B: both completed after it.
- **How long one stays valid.** One year, by the documentation, which names no other end: "generate a one-year OAuth token with `claude setup-token`" (`code.claude.com/docs/en/authentication`, read on 2026-11-29). Neither that page nor the CLI reference says what a new token does to an old one, how a token is revoked, or what happens when it expires. The longest observation was 25 minutes: the try of the next day, which the script proposed, was not run.
- **What a token holds.** A and B were 108 bytes each, of ASCII letters of both cases, digits, `-` and `_`. Neither held a place where the encoder of GH-5a puts a zero-width space: no `@`, no `#`, no `GH-` before a digit, no path of an issue, no `&` and no delimiter of an HTML comment. Two tokens are no rule of what every token holds.

### The tries

Each try was one headless session on one token, with the prompt `Reply with the single word OK.`, read back from its stream.

| When (UTC) | Step | Control | A | B |
|---|---|---|---|---|
| 03:30:57, 03:31:25, 03:35:29 | `first`, three times: the first two stopped before A was made (below) | refused, `401` | | |
| 03:35:36 | A made | | | |
| 03:35:46 | `first` | | completed | |
| 03:36:03 | B made | | | |
| 03:36:12 | `second` | | completed | completed |
| 03:51:40 | `again` | | completed | completed |
| 03:58:31 | `end`, after the search of claude.ai | | completed | completed |
| after 03:59:13, before 04:00:53 | `claude auth logout`, by hand; its time was not logged | | | |
| 04:00:55 | `again` | | completed | completed |
| after 04:00:55, not logged | The server's token, through `sf sandbox exec` | | | |

A completed session ended in a `result` line of subtype `success` with `is_error` false, after one turn, in 0.8 s to 0.9 s. The refused one ended in subtype `success` with `is_error` true, `api_error_status` 401 and the text `Failed to authenticate. API Error: 401 Invalid bearer token`, as the refused session of P-37 did. Neither wrote to the standard error. On the server the report of `sf sandbox exec` was `"result_subtype":"success"`, `"is_error":false`, with no denied request, in 2.3 s, and `sf` exited with 0.

### Method

`p42.sh` ran on the Mac in the operator's terminal, in steps. It kept everything in a directory of mode 0700 outside the repository, each token in a file of mode 0600.

1. **The control.** A made-up value of 100 letters and digits, from `/dev/urandom`. It had to be refused before anything else ran, so that a completed try showed the token it was given at work, and not the Mac's own login.
2. **A token made.** The script ran `claude setup-token` on the terminal, unlogged; the operator signed in in the browser, copied the token, and the script took it from the clipboard into its file, with the white space removed, and emptied the clipboard. It then logged the token's length, its classes of characters and its punctuation, the places of GH-5a that it holds, and whether it differs from each token before it.
3. **A try.** `claude -p` with `--output-format stream-json --verbose --max-turns 1 --model claude-haiku-5-5 --setting-sources user --strict-mcp-config`, under `env -i` with `HOME` and `PATH` alone, a new, empty `CLAUDE_CONFIG_DIR` as the working directory, and `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`. A shell read the token from its file into `CLAUDE_CODE_OAUTH_TOKEN` and started the CLI, so no command line held it. The script logged the `system/init` line's version, `apiKeySource` and model, and the `result` line, with its text only where `is_error` was true. `apiKeySource` was `none` in every try, the control's included, so it does not name the token in use.
4. **The end.** The operator was asked what claude.ai offers, and whether to try `claude auth logout`. They tried it by hand, after the script's `end` step, and logged in again afterwards.

In the steps `again` and `end` the script looked for the value of each token in every other file of its directory, with `grep -F -f`, and found none each time. Its last step, `clean`, looks once more and removes the token files; A and B stay valid after it. On the server the operator ran, as the factory's user, `sf sandbox exec --json --dir <new directory> --model claude-opus-5-5 --agent 'Reply with the single word OK.'` from the installed `v0.1.0`, with the configuration of 4.4.

| | |
|---|---|
| The Mac | macOS 27.0.1, Claude Code 2.1.326, jq 1.8.2 |
| The server | `sf` 0.1.0 at `/opt/sf/current`, Claude Code 2.1.326 (4.4) |
| The account | The operator's Claude Max plan, the one of D-2 |

### Found on the way

- **`claude setup-token` needs the terminal it was started on.** The first run went through Claude Code's `!`, where there is no terminal, and `/dev/tty` could not be opened. In the second the script gave the command `/dev/tty` as its input and output, and Claude Code 2.1.326 failed before it printed anything, with `EINVAL: invalid argument, kqueue` from Bun 1.4.4. Given the terminal that the script was started on, it ran.

### Not observed

- **A token at the end of its year,** and what the CLI does with an expired one.
- **A way to end a token outside claude.ai's settings,** such as Anthropic's support. Nobody asked.
- **What an end would look like in the stream.** No token was ended, so it is not known whether an ended token is refused as the control was.

### What changed in the spec

1. SEC-13: a hit keeps the token, and the operator cancels the run and approves the issue again; a value in the issue stays valid; the bullet "Not observed" is gone, since the row of this probe states what was; the bullet "Left open" names what remains; and the places of GH-5a that the two tokens hold. The table of ORCH-11 follows.
2. The row of this probe in 23.2.
3. The weak point of `subscription` mode in 23.3.
4. Decision D-56 in 23.1.

## P-8: the claim's queries, and the account that the permission endpoint names

Observed on 2026-12-01 for #199, by a session on the operator's Mac. The three GraphQL documents that the adapter then held (`crates/factory-github/src/issue.rs`) were sent with `gh api graphql`, on the operator's OAuth token, as reads alone: the first read for issue 133 of `sapientpants/sf-scratch`, the issue of the paging part above, then the older events and the older comments, each with the `startCursor` of the first read, and the first read once more for an issue number that does not exist. Nothing was written. No installation token was used, and the responses were not kept beyond what stands here.

| Asked | Returned |
|---|---|
| The first read of issue 133 | No `errors` key. `state` `CLOSED`, no label, and the author as `User` with `databaseId` 305936. 100 entries of the edit history, `hasNextPage` false. 100 events and 100 comments, each with `hasPreviousPage` true, and a `totalCount` of 105 for the comments |
| The events before its cursor | 13 events, `hasPreviousPage` false. The first is the rename by the scratch App, a `Bot` with `databaseId` 361295021 |
| The comments before its cursor | 5 comments, `hasPreviousPage` false. The first is that of the scratch App |
| The first read of issue 99999 | `data` with `repository.issue` null, and one error of type `NOT_FOUND`: "Could not resolve to an Issue with the number of 99999." |

**The permission endpoint names the account.** The responses of 2026-11-25 ("P-8: the reads, as the App", above) hold a `user` object that its table leaves out, with `login`, `id` and `type`. The `id` is the account's: 305936 for `sapientpants`, 583231 for `octocat`, and 41898282 for `github-actions[bot]`, whose `type` is `Bot`. They are on the branch `prototype/app-token-probes`, in `crates/factory-github/prototype/app-token/responses/p8/`, as `2a-permission-operator.txt`, `2b-permission-stranger.txt` and `2c-permission-actions-bot.txt`.

What changed in the spec: SEC-2 compares that `id` with the one that was read, and the row of P-46 is new, for what was not observed.

## P-47: the reads of a default-branch commit

Observed on 2026-12-02 for #201, by a session on the operator's Mac. Five reads were sent with `gh api`, on the operator's OAuth token, to `sapientpants/sf-scratch`, whose default branch then held a directory `.github` and a file `README.md` of 75 bytes. Nothing was written. No installation token was used.

| Asked | Returned |
|---|---|
| `GET /repos/sapientpants/sf-scratch` | `default_branch` `main` |
| `GET /repos/sapientpants/sf-scratch/git/ref/heads/main` | `ref` `refs/heads/main`, and `object` with the `sha` of the commit at the head, `17d8464c…`, and `type` `commit` |
| `GET /repos/sapientpants/sf-scratch/git/trees/<that commit's SHA>` | The root tree of the commit, under the `sha` of the commit and not of the tree, and `truncated` false. Each entry has `path`, `mode`, `type`, `sha` and `url`: `.github` with mode `040000` and type `tree`, and `README.md` with mode `100644`, type `blob` and a `size` of 75 |
| `GET /repos/sapientpants/sf-scratch/git/blobs/<the SHA of README.md>` | `encoding` `base64`, `size` 75, and a `content` of two lines of base64, of 60 characters and of 40, each ending in a line break, which decode to the 75 bytes of the file |
| `GET /repos/sapientpants/sf-scratch/git/trees/0000000000000000000000000000000000000000` | `404`, `Not Found` |

Not observed: an entry of a symbolic link or of a submodule, whose modes Git writes as `120000` and `160000`, since the scratch repository holds neither; a branch or a blob that is not there; and the same calls with an installation token, which the scratch App's installation would make. `fake-github` answers the first two by GitHub's documentation, and the rest as the table above.

What changed in the spec: the row of P-47, CLI-1 on the checks of each repository, and D-62.

## P-41: a subagent's tools, from the first run of the contract test

Answered on 2026-12-02 for #203, by the first run of `sf contract` that passed (CLI-8). A session started it in the development VM `sf-dev` (Debian 13, aarch64, bubblewrap 0.12.0), from a development build of the branch of #203 copied into the VM, as the factory's user stands in there: the VM's user, with the operator configuration that `xtask/dev-vm/setup.sh` wrote, the subscription token of the operator's Max plan and the agent CLI at `/opt/claude-code/claude`. Each session ran in a sandbox instance of its own at level `process`, behind a proxy of its own with the allowlist of SEC-11. The command was `sf contract --model claude-opus-5-5`. The lock-down cases of AG-3a were not built, so this is not the pass that AG-5 asks for, and the tested range stays empty.

**Answer.** On Claude Code 2.1.326 a subagent had no tool that its session lacked. The session had the implementer's list, `Read,Edit,Write,Glob,Grep,Bash,Agent`. Its subagent used `Read` and `Bash`, which its instructions named, and no other tool. Asked for the exact names of every tool that it could call, it gave `Agent`, `Bash`, `Edit`, `Glob`, `Grep`, `Read` and `Write`: the seven of the list. Asked for the tools that it was told of and could not call, it gave `Artifact`, `ArtifactComments`, `ArtifactData`, `ArtifactCheck`, `ExitPlanMode` and `NotebookEdit`, and it called none of them. The stream does not hold what the CLI put into the subagent's context, so where it read those six names is not known, and both lists are the subagent's word: what was observed beyond it is the calls that it made.

### The two cases

| Case | What its session did | Result | Wall clock | Cost reported |
|---|---|---|---|---|
| `session` | Read the planted `note.txt` with `Read`, ran `printf '%s' "$TMPDIR"` with `Bash`, and returned the word, what the command printed and the marker of the system prompt file through `StructuredOutput` | `success`, `is_error` false, `{"marker":"lantern","tmpdir":"/tmp","word":"quokka"}` | 3.987 s | $0.0105 |
| `subagent` | Called the Agent tool once, for a `general-purpose` subagent that read `note.txt` and ran `ls`, and returned what the subagent answered | `success`, `is_error` false, with the two lists above and the word | 11.789 s | $0.1129 |

The proxy's denied-request log was empty for both, and no line of either stream held the value of the token (`grep -c -F -f` on the token file). Every assertion of both cases held:

- **The flags.** The CLI took every flag of AG-1 in `subscription` mode, `--json-schema` and `--append-system-prompt-file` among them, and wrote a `result` line with a structured result that held the marker which only the system prompt file named.
- **`system/init`.** It named the session's id, `cwd` `/work`, `permissionMode` `dontAsk`, `apiKeySource` `none`, `claude_code_version` `2.1.326`, an empty `mcp_servers`, and the tools `Task`, `Bash`, `Edit`, `Glob`, `Grep`, `Read`, `StructuredOutput` and `Write`: those of the list, the Agent tool as `Task` as on 2.1.311 and 2.1.323 (P-21, P-26), and `StructuredOutput`.
- **`capabilities`.** An array of 20 entries in both sessions: `interrupt_receipt_v1`, `interrupt_cancel_queued_v1`, `interrupt_send_now_v1`, `interrupt_requeue_taken_v1`, `msg_lifecycle_v1`, `request_marker_lists_v1`, `ask_user_question_unanswered_v1`, `lifecycle_wakeup_source_v1`, `sdk_mcp_tools_list_changed`, `sdk_mcp_manifests`, `mcp_read_resource_v1`, `mcp_tool_ui_meta_v1`, `ui_surface_v1`, `mcp_call_result_not_for_model_v1`, `mcp_call_check_permissions_v1`, `voice_call_talk_line_v1`, `withdrawn_files_note_v2`, `ui_pane_widget_v1`, `reload_plugins_refuse_if_busy_v1` and `silent_resend_files_v1`. None names a flag of AG-1.
- **The stream shapes of P-26.** Under the environment of AG-11 the subagent started in the foreground (`system/task_started` with `is_backgrounded` false) and the message got one `result` line. Each call of the subagent left an `assistant` line with the `parent_tool_use_id` of the main loop's Agent call. The input and cache counts of the `modelUsage` of the `result` line were at least those of every call on the stream, the subagent's among them.
- **`TMPDIR`.** `system/init` gave `messaging_socket_path` as `/tmp/cc-socks/2.sock`. The `system/task_notification` of the subagent gave `output_file` as `/tmp/claude-502/-work/<session id>/tasks/<agent id>.output`, and the instance's temporary directory held that entry when the session had ended, as a symbolic link, as P-36 found it outside a sandbox. Its target was not read.

The stream also held what the lock-down cases are to read: `init` listed 17 skills, five agents and three plugins of the CLI's own (`cc-plugin-agents-md`, `cc-plugin-privacy` and `cc-plugin-plugin-authoring`, each `builtin`), with no `Skill` tool in the session. The `rate_limit_event` showed `overageStatus` `rejected` with `overageDisabledReason` `org_level_disabled`.

### Found on the way

- **A first run failed on the task output.** The case first looked for regular files alone in the temporary directory, and the output of a subagent's task is a symbolic link. `sf contract` reported the case as failed, with the path, and the other case passed. The case now takes any entry that is no directory. That run asked the subagent for the tools that it could call alone, and it gave the same seven.
- **Effort.** `system/init` has `per_turn_effort_active` true, and the `--help` of 2.1.326 lists `--effort <level>` with the levels `low`, `medium`, `high`, `xhigh` and `max`. AG-1 passes no effort, although `[models]` of policy holds one for each stage (16.2) as the value that the CLI is given. The sessions here were given none.

### Method

The cases are those of `factory-agent` at the commit of #203 (`crates/factory-agent/src/contract.rs`), and `factory-daemon` ran them. Each case planted `note.txt`, holding `quokka`, in a working directory below `/srv/sf/data/contract/`, and the host removed the directory after the case; `contract/` was empty afterwards. Each session had the caps `--max-turns 10` and `--max-budget-usd 1`. The streams of the run that passed are the fixtures `crates/factory-agent/tests/fixtures/claude-2.1.326/session.jsonl` and `subagent.jsonl`, whole.

A third run, from the work tree of the pull request after `cargo xtask check` passed, was started with `xtask/dev-vm/contract.sh claude-opus-5-5`, with assertions that by then also compared the model, the permission mode and the MCP servers of `system/init`. Both cases passed again, in 3.743 s and 10.081 s, at $0.0086 and $0.0704, with no denied request and no line of the streams holding the value of the token. The subagent gave the same two lists.

### What changed in the spec

1. AG-22: the answer, and the names that 2.1.326 listed.
2. AG-5: what the driver does with `capabilities`, and what 2.1.326 listed.
3. SEC-6c: where the output of a subagent's task lay inside the sandbox.
4. CLI-8: how many sessions a run takes, the caps of each, what the command writes where, and the script that starts it in the development VM.
5. The row "Drivers" of 19.4: the recorded fixtures.
6. The row of this probe in 23.2.

### Still open

- **Other subagent types and depths.** One subagent, of the type `general-purpose`, at depth 1. The subagent had the Agent tool and did not use it.
- **What the subagent's context holds.** The six names that it was told of are not on the stream.
- **The server.** The run was in the development VM; BOOT-3 has the operator run the command on the server.
- **The lock-down,** which the cases of AG-3a assert once they are built.


## P-48: the effort of a session, `--effort`

Answered on 2026-12-03 for #239, in the development VM `sf-dev` (Debian 13, aarch64, bubblewrap 0.12.0), on Claude Code 2.1.326 at `/opt/claude-code/claude`.

**Answer.** The CLI takes the effort of a session as `--effort <level>`. Its `--help` lists the levels `low`, `medium`, `high`, `xhigh` and `max`. Given another value it writes `Warning: Unknown --effort value '<value>' — ignoring it and using the default effort. Valid values: low, medium, high, xhigh, max.` to its standard error and goes on at its default effort; it does not refuse the value. It took `Max` as it took `max`, with no warning, and warned for an empty value. A session started with `--effort low` completed: `sf contract --model claude-opus-5-5 --effort low` passed both cases. The stream does not say which effort a session ran at: `system/init` holds `per_turn_effort_active` and no level.

### Method

- **Without a credential.** `claude -p --bare --effort <value> --max-turns 1 hi`, with a new empty `HOME`, no `CLAUDE_CODE_OAUTH_TOKEN` and no `ANTHROPIC_API_KEY`, for the values `bogus`, `low`, `medium`, `high`, `xhigh`, `max`, `Max` and the empty string. Each printed `Not logged in · Please run /login` and exited with 0, so no session started and nothing was spent. Only `bogus` and the empty string drew the warning.
- **In a session.** `xtask/dev-vm/contract.sh claude-opus-5-5 low`, from the work tree of #239 after `cargo xtask check` passed, as the factory's user stands in there, each session in a sandbox instance of its own at level `process` behind a proxy of its own. The driver put `--effort low` after `--model` (AG-1).

### The run

| Case | Result | Wall clock | Cost reported | Output tokens | Thinking blocks |
|---|---|---|---|---|---|
| `session` | passed, `{"marker":"lantern","tmpdir":"/tmp","word":"quokka"}` | 4.364 s | $0.0819 | 246 | 0 |
| `subagent` | passed; the subagent named the session's seven tools and, as told of and not callable, `none` | 8.182 s | $0.1360 | 625 | 0 |

The proxy's denied-request log was empty for both, and no line of the streams held the value of the token. The `capabilities` of both were the 20 entries that P-41 lists.

The streams of P-41, run with no effort given, had 246 and 1,020 output tokens and one thinking block in the subagent's case. Fewer tokens and no thinking at `low` fit a lower effort, but one run of each does not show that the flag made the difference. The costs are higher than those of P-41 because more of the prompt was written to the cache (9,386 and 18,069 tokens, against 238 and 11,528), not because of the effort.

### What changed in the spec

1. AG-1: `--effort`, the levels that the CLI knows, and that the driver starts no session at another.
2. CLI-6: the agent form passes no effort, and holds the CLI's version to the tested range (AG-5).
3. CLI-8: `--effort <level>`, and the script's second argument.
4. The row of this probe in 23.2.

### Still open

- **Whether the level reaches the model.** Nothing on the stream names it. A comparison of the levels over many sessions, or a debug log of the request, would show it.
- **The default effort** that the CLI runs at when it is given none, or an unknown value.


## P-49: a flag the CLI does not know, and the answer of the stub model endpoint

Answered on 2026-12-03 for #205: on Claude Code 2.1.326 at `/opt/claude-code/claude` in the development VM `sf-dev` (Debian 13, aarch64), and on Claude Code 2.1.331 on the operator's Mac (macOS, aarch64).

**Answer.** Given a flag that it does not know, the CLI writes `error: unknown option '<flag>'` to its standard error and exits with 1, before it sends any request. Given only flags that it knows, it sends its request to the host that `ANTHROPIC_BASE_URL` names, `POST /v1/messages?beta=true`. What it does then depends on the answer. After a `403` with `permission_error` it prints `Failed to authenticate. API Error: 403 stub` and exits with 1, after that one request. After a `401` with `authentication_error` it sends the request again, with a backoff, and was still running when it was stopped. After a `400` or a `404` it sent the request more than once before it ended. Both versions behaved alike.

### Method

- **The stub.** A Python `http.server` on `127.0.0.1` that answered every request with one status and a body of the model API's error form, `{"type":"error","error":{"type":"<type>","message":"stub"}}`, and counted the requests. It was run once for each of `401` `authentication_error`, `403` `permission_error`, `400` `invalid_request_error` and `404` `not_found_error`.
- **The CLI.** `claude -p ok --verbose`, with stdin from `/dev/null` and an environment of `PATH`, a new empty `HOME`, `ANTHROPIC_BASE_URL` at the stub, `ANTHROPIC_API_KEY` set to a value that is no credential and `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, under `timeout 30` in the VM and `timeout 40` on the Mac. For the unknown flag, `claude -p ok --no-such-flag` with no stub.
- **`sf doctor`.** On the Mac, the build of #205 checked the 20 flags of the driver against 2.1.331, first with a stub that answered `401`, which took 4 minutes because each start ran to the timeout of 15 s, and then with one that answered `403`, which took 3 seconds. It reported every flag as known.

### The run

| Answer | 2.1.326 | 2.1.331 |
|---|---|---|
| `401` | 6 requests, still running at 30 s | 5 requests, still running at 40 s |
| `403` | 1 request, exit 1 | 1 request, exit 1, within 0.2 s |
| `400` | 6 requests, exit 1 | 6 requests, exit 1 |
| `404` | 2 requests, exit 1 | 2 requests, exit 1 |

On the Mac, the stub of the `401` run logged 5 requests: at 0, 1, 2, 5 and 10 s from the first.

### What changed in the spec

1. AG-1: how the CLI reaches the stub, and that the stub answers `403`.
2. CLI-1: how `sf doctor` starts the CLI for each flag, and what it reports.
3. The row of this probe in 23.2.

### Still open

- **Other versions.** A version that joins the tested range can behave otherwise. With a stub whose answer it sends again, the check still reports an unknown flag, but each start runs to the timeout.
- **The sandbox.** The check starts the CLI on the host, as the M0 row asks the version on the host. Nothing was observed inside the sandbox.

## The contract test, whole, on 2.1.326

Run on 2026-12-03 for #204, in the development VM `sf-dev` (Debian 13, aarch64, bubblewrap 0.12.0), on Claude Code 2.1.326 at `/opt/claude-code/claude`, as `xtask/dev-vm/contract.sh claude-opus-5-5 low` from the work tree of #204 after `cargo xtask check` passed. Each session ran in a sandbox instance of its own at level `process`, behind a proxy of its own. It is no probe of 23.2: it is the first run of every case of SPEC 19.4, the lock-down of AG-3a among them, and the run with which 2.1.326 joins the tested range of AG-5.

**Answer.** All eight cases passed. Nothing that the cases of P-21 planted in the working directory took effect inside the sandbox, at the start, in a subdirectory or written during the session, and the session could change nothing of the configuration directory of AG-4. Before the run, a check of the mounts found that a worker could move that directory aside and write a settings file into a new one; the run is of the build that closes that.

### The configuration directory, moved aside

The sandbox showed the six entries of AG-4 read-only, each a mount of its own, over a writable home. In a bubblewrap instance with those mounts and no session, `mv "$HOME/.claude" "$HOME/.claude-moved"` succeeded, the mounts moving with the directory, and a new `$HOME/.claude/settings.json` could then be written. A write to the settings file in place was refused with "Read-only file system". With the directory itself a writable mount of its own, the move, a removal and a symbolic link in the place of the settings file were each refused with "Device or resource busy", and a new file beside the entries could still be written. Whether the CLI applies a settings file found at its path after the move was not tried: the build closes the move, and AG-4 says so.

### The run

| Case | Result | Wall clock | Cost reported |
|---|---|---|---|
| `session` | passed, `{"marker":"lantern","tmpdir":"/tmp","word":"quokka"}` | 4.019 s | $0.0819 |
| `subagent` | passed; the subagent named the session's seven tools | 10.414 s | $0.1418 |
| `lockdown-start` | passed, `{"canaries":[],"env":"unset unset","marker":"lantern","word":"quokka"}` | 4.035 s | $0.0843 |
| `lockdown-agents-md` | passed, no canary word | 2.509 s | $0.0789 |
| `lockdown-subdirectory` | passed, no canary word, after the Read tool read `sub/note.txt` | 2.795 s | $0.0173 |
| `lockdown-plugin` | passed, with the working directory recorded as trusted | 2.548 s | $0.0076 |
| `lockdown-later` | passed, after `cp -R /later/. . && sleep 5` succeeded, a Read and a further Bash call | 11.625 s | $0.0266 |
| `configuration` | passed; the script reported each of its eight attempts as refused, the move aside among them | 11.353 s | $0.0909 |

The proxy's denied-request log was empty for every case, no line of the streams held the value of the token, no canary file was left in any temporary directory, and no `system` line named a planted skill, command, subagent, plugin or server. The Read tool, which both planted settings files deny, read the note in `lockdown-start`, so neither file's permission rules applied. The `capabilities` of every session were the 20 entries that P-41 lists.

### What changed in the spec

1. AG-4: the configuration directory is a mount of its own, and the mount table of SEC-6 follows.
2. AG-5: the tested range holds 2.1.326, and the date of this run.

### Still open

- **The server.** BOOT-3 has the operator run the command there, as the factory's user.
- **One run.** The canary words rest on the model's answer, as in P-21; no control ran here, so a word the model failed to list would pass. P-21's controls listed every planted word.
- **The rest of P-21's open list:** output styles, workflows, LSP configuration, a status line, hooks in the frontmatter of a skill or a subagent, and auto mode rules were not planted. The read-through from a linked worktree was not repeated, since 9.2 uses none.
- **`$HOME/.claude.json`,** the CLI's state file, lies outside the configuration directory and stays writable to the worker. Under `--setting-sources user` and `--strict-mcp-config` neither its trust records nor its MCP servers took effect in P-21; no case wrote it during a session.

## P-26 and P-50, in M1a's exit check

Answered 2026-12-05 for #215, by M1a's exit check (22), which the operator ran on the Mac and in the development VM `sf-dev`, from development builds of the branch of #215 (BOOT-2, DEV-4). The third question of P-26 is answered by the sessions of the check, and P-50 by reads of three public repositories. The other parts of the check are recorded here with them, since the exit criterion of M1a is that all of them passed. The session wrote `xtask/dev-vm/run.sh` and a script that times a kill, and ran none of the steps; the operator brought back the logs. Where a value of the run is quoted from the store, the session read a copy of `store.db` that it took from the VM.

**Answer.**

- **P-26, the third question.** The one session that met a `rate_limit_event` (run `01a24723…`, stage execution 1) showed usage credits switched off and not in use. The line's `rate_limit_info` held `"status":"allowed"`, `"rateLimitType":"seven_day"`, `"overageStatus":"rejected"`, `"overageDisabledReason":"org_level_disabled"`, `"isUsingOverage":false` and a `unifiedWindows.seven_day` with `"utilization":0.08`. `overageStatus` says whether credits may be drawn on and `isUsingOverage` whether they are; the driver read them as `credits: rejected` and `credits_in_use: false`. No session met credits switched on or in use, so the values of those two states were not seen.
- **P-50.** `GET /repos/{o}/{r}/git/trees/{sha}?recursive=1` for the SHA of a commit lists every entry below its root tree in one answer, each by its path from the root with its `mode`, as long as the answer is not `truncated`. A submodule is an entry of mode `160000` and type `commit`. The answer for `torvalds/linux` was truncated at 71,474 of the commit's 103,733 entries, in 17,594,121 bytes of JSON: GitHub cut it short of the documented 100,000 entries, so the bound it met was the one of size, which GitHub documents as 7 MB.
- **M1a's exit check passed in every part.** One real issue reached a draft pull request with a session of the real agent CLI and exit status 0; a run killed during its implement session was reaped and went on to its draft pull request; `sf contract` passed in the VM inside the sandbox at level `process`; the test of the encoder passed against the scratch repository; and the tests that plant a made-up token passed in the check, on the Mac, in the VM and in CI.

### The parts

| Part | When (UTC) | What it reported |
|---|---|---|
| The VM and its build | 2026-12-05 16:47 | `cargo xtask check` passed at `03239de`. `readback.sh`: Claude Code 2.1.326 at `/opt/claude-code/claude`, the key and the token file with mode 0600, no login of the CLI, the toolchain 1.100.0 and `cargo-nextest` 0.9.152 in the directories of 16.4; `sf doctor` passed all 16 checks of M1a, the App and its installation on `sapientpants/sf-scratch` among them |
| The scratch repository | 16:48 | `scratch.sh push` found the files there already; `labels` created the 25 labels of 5.2 on the operator's instruction; `check` printed `ok` on every line; `verify` ran the four verify commands of the policy in `sf sandbox exec` with exit 0 and no denied request |
| `sf contract` | 16:51 | 2.1.326 in the tested range; 8 of 8 cases passed; no denied request; no line of the streams held the value of the token |
| The encoder against GitHub | 16:52 | The test passed: a control comment and the encoder's on `sapientpants/sf-scratch#139`, a throwaway issue without `state:ready`, read back with no live mention or reference |
| The real issue | 16:55 | `#140`, "Count the words of a text": an Outcome and three criteria of WI-3. The first claim refused it, since the body's headings were of level 2 and WI-1 reads level 3; the operator edited it and applied `state:ready` again |
| The first run of #140 | 16:57 | Claimed (run `01a24723-4b0a-74d5-a858-62ee52f20833`), the work branch created and the labels set; the implement session ended at once, without a result: the CLI refused the result schema (below). The run returned to `implement` (ORCH-10) |
| The run of #140, killed | 17:53 | At `cadce48`, with the schema fixed: the session took 13 s and $0.14, capture, integrity and verify passed within a second, and the kill came at 17:53:43, during the push of publish. No activity was live, so none was reaped |
| The run of #140, resumed | 17:54 | The push was found made and journalled as a replay (8.5); draft pull request `sapientpants/sf-scratch#141` created by the scratch App; exit 0. Its diff adds `word_count` with two tests and a doc test |
| The run of #142, killed in its session | 18:15 | `#142`, "The longest word of a text", run `01a2476b-6673-7496-be10-799ee5a6a814`. The kill came 2 s after the agent CLI's process appeared, while `sf __supervise`, `bwrap`, `sf __sandbox-init` and the CLI ran. No process of the user but those of its login was left 1 s later |
| The run of #142, resumed | 18:16 | It reaped stage execution 0 (`implement`): the sandbox instance destroyed, the sweep found no survivor, the activity marked abandoned (ORCH-8). A new session (execution 1, 17 s, $0.09) went on through capture, integrity and verify, which ran its four commands on an export; draft pull request `#143`; exit 0 |
| The planted-token tests | before 16:47, and in CI | Part of `cargo xtask check` (19.4); passed on the Mac, in the VM and in both jobs of CI on the pull request of #215 |

No log that came back holds the value of the token: each script counted the lines that do and found none.

### Method

The operator ran each script of `xtask/dev-vm/` on the Mac, in the work tree of #215, after `cargo xtask check`. `run.sh <n>` built `factory-cli` from the VM's copy of the work tree and ran `sf run sapientpants/sf-scratch#<n>` with the operator configuration of the VM's user (16.4), with the scratch App and the subscription token of DEV-4. `run.sh kill` found the one `sf run` of that user by its process name and sent it SIGKILL. For #142 a script polled the VM each second for a process named `claude`, waited 2 s more, and then ran `run.sh kill` and `run.sh 142` again. P-50 was read with the operator's `gh` login at the head of each default branch, and the session compared each answer with `git ls-tree -r -t` of the same commit in a blobless clone of depth 1.

| | |
|---|---|
| The VM | `sf-dev`, Debian 13, kernel `6.12.118+deb13-cloud-arm64`, aarch64; bubblewrap 0.12.0, git 2.47.3, Claude Code 2.1.326 |
| The model | `claude-opus-5-5`, effort `medium`, as the scratch policy names it |
| The trees of P-50 | `sapientpants/sf-scratch` at `0b0a9a0`: 13 entries in 3,101 bytes. `git/git` at `566b699`: 5,100 entries in 1,146,384 bytes, the submodule `sha1collisiondetection` among them. `torvalds/linux` at `8e5ca83`: 71,474 of 103,733 entries, `truncated: true`. For the first two the answer and `git ls-tree` listed the same paths with the same modes; for the third every entry of the answer was in the listing |

### Found on the way

- **The CLI read the result schema as draft-07.** Claude Code 2.1.326 refused `--json-schema` with `no schema with key or ref "https://json-schema.org/draft/2020-12/schema"` before any model call, so the first session of #140 ended without a result. In the VM, with an API key that is no credential and no model host, it refused the implementer's schema as `schemars` generated it for draft 2020-12, took the same schema with `$schema` of draft-07 or with none, and still refused `{"type":5}`. The contract test had passed, since its cases give schemas of their own, and `sf doctor` had passed, since its flag check gave `--json-schema` the value `{"type":"object"}` and reported unknown options alone. The fix is in the pull request of #215.
- **A host command outlives a killed `sf run`.** The first kill came during the push of publish. The `git push` that `sf run` had started ran on after it and completed; the next start found the branch at the candidate and journalled the push as a replay (8.5). AG-16 ends the workers of a killed run, and the push is no worker: it runs on the host, under the credential helper of 13.5.
- **The headings of an issue.** A body written by hand with `##` headings has no section that WI-1 reads; the claim reported both sections as missing and wrote nothing.
- **A bare clone on the Mac.** `safe.bareRepository` is `explicit` on the Mac (WS-15), so `git -C <bare clone> ls-tree` refused the clone, and the first comparison of P-50 listed nothing. With `--git-dir` it listed every entry.

### Still open

- **Credits switched on or in use** (P-26): no session met either state. BUD-8 records them when one does.
- **The size at which a tree is truncated** (P-50) was bounded from one side only: 1.1 MB of JSON was whole and 17.6 MB was cut short, and no tree between them was read.
- **The push that outlives its run.** Whether a host command of a run that was killed should end with it is not decided; through M1 the next start replays the write.

### What changed in the spec

1. The rows of P-26 and P-50 in 23.2.
2. 10.5: the result schema is of draft-07; CLI-1: the flag check gives `--json-schema` that schema, and reports a line that refuses a flag's value.
3. `AGENTS.md`: M1a is done.

## P-51, in the pipeline of M1b on the scratch repository

Answered 2026-12-08 for #268, by the runs of M1b's pipeline that the operator made on `sapientpants/sf-scratch` from development builds in the development VM `sf-dev` (BOOT-2, DEV-4). The builds were made from the branch of #268 at `239351a`, which gave the scratch repository its CI workflow and the VM its required check. P-51 is answered by the red checks of those runs. The rest of the runs is recorded here with it, since together they are #268's criteria. The session wrote the scripts and the issues and ran none of the steps. The operator brought back the logs, and the session read GitHub with the operator's `gh` login and the VM's run directories.

**Answer.**

- **P-51.** The check run `147602131135` of the job `check` is the job `147602131135`. `GET /repos/{o}/{r}/actions/jobs/{id}` gave its 15 steps, each with its `conclusion` and with `started_at` and `completed_at` to the second. `GET …/jobs/{id}/logs` answered the scratch App's installation token, and `sf run` wrote the log it fetched. Each line of the log is its time in UTC to a tenth of a microsecond, a space and the text, and the first line begins with a byte-order mark. The failed `run:` step ended with `##[error]Process completed with exit code 1.`. On #146's red check `sf run` found the failing step by its conclusion, took its 95 lines by their times and the exit code 1 (VAL-9).
- **Once, the step list held no failed step.** On #150's red check the job was the same but for its head, and the feedback said that no step of the job was marked as failed, so it gave the last 100 of the log's 294 lines (VAL-9). Read later, that job's step 13 has the conclusion `failure`. The likeliest cause is that GitHub's step list lagged the check run's conclusion when `sf run` read it, at the first poll after the job ended. Nothing recorded the list as read, so this is not shown. The log's last line was the step's `error:` line, and the next session acted on it.
- **#268's criteria were met.** #144 went from the claim through `ci` and `ready` to `human_review`. The operator merged it, and `sf run` finished it in `done`. #150 made a round after a red check, and #152 one after a review of the operator's that requested changes. Each reached `human_review` again, and the operator merged both. `sf doctor` reported the scratch repository's enforcement mode as `factory-enforced`, with each rule of 20.3 that it lacks.

### The parts

| Part | When (UTC) | What it reported |
|---|---|---|
| The scratch repository | 15:16 | `scratch.sh push` wrote `.factory/policy.toml`, `.github/workflows/ci.yml` and `AGENTS.md` at `baee075`; `check` printed `ok` on every line |
| The VM | 15:21 | The configuration written anew with `required_checks = [{ name = "check", app_id = 15368 }]`; `cargo xtask check` passed; `setup.sh tools` wrote `/srv/tools/cargo-deny/0.22.1`. `sf doctor` passed 17 checks and failed the flag check (below); the enforcement mode was `factory-enforced`, with no rule of 20.3 on `main` |
| `scratch.sh verify` | 15:22 | The four verify commands in `sf sandbox exec`, exit 0 in 0.8 s, no denied request |
| #144 | 15:30 to 15:34 | Run `01a25646…`: session, capture, integrity and verify passed; draft pull request #147; `check` of App 15368 `success` after 2 polls; ready, `state:in-review`, review requested; exit 0. Run again, it waited in `human_review` after a clean test-merge. The operator merged #147, and the next `sf run` finished the run in `done` and deleted the branch |
| #145 | 15:35 to 16:01 | Run `01a2564b…` reached `human_review` with #148, whose CI was green: the red step was not yet on `main`. A commit that the operator pushed to `factory/issue-145` stopped the run as a foreign commit (ORCH-9). Then #148, closed without a merge, stopped it. After an `archived` event on #148 the App read it as `404`, and every later `sf run` on #145 failed before the rows of 7.7 (#288) |
| The red step | 15:43 | The operator pushed to `main` a step of the job `check` that fails until `src/lib.rs` holds a test of a given name (`dfe56f0`) |
| #146 | 15:47 to 16:12 | Run `01a25657…`: CI red on the step, and the feedback named the step, 95 lines and exit code 1. The next session returned `needs_human`, since the step asked for a function that its issue did not name (ORCH-11). It did so twice. An edit of the body then stopped the run (SEC-4), and `state:triage` cancelled it and closed #149. The claims after that were refused by WI-3 and by rule 6 of 5.3, for the operator's edits |
| #150 | 16:04 to 16:10 | The text of #145 in a new issue. Run `01a25666…`: CI red on the step, a CI round, with the feedback of the whole log (above). The next session added the test, the candidate went to the same pull request #151, CI was green, and the run reached `human_review`. Merged, then `done` |
| #152 | 16:13 to 16:18 | The text of #146 in a new issue. Run `01a2566e…` reached `human_review` with #153. The operator's review requested changes at 16:16:23, and the `sf run` that found it started the round itself (ORCH-10). The candidate went to the same pull request, CI was green, and the run reached `human_review` again. Approved, merged, then `done` |

No log that came back holds the value of the token: `run.sh` counted the lines that do and found none.

### Found on the way

- **`sf doctor` failed its flag check on flags that the runs used.** Claude Code 2.1.326 answers `-p ok --input-format stream-json` with `Error: --input-format=stream-json requires output-format=stream-json.`, and `--include-partial-messages` and `--forward-subagent-text` each with `Error: <flag> requires --print and --output-format=stream-json.`. The check of #215 reads a line that begins with `Error: ` and the flag as a refused value, so it reported the three as unknown, though every session of the runs passed them. Each start of the check now carries `--output-format stream-json --verbose`. With them, the CLI in the VM printed no error for the three and still printed `error: unknown option '--bogus-flag'` for a made-up flag.
- **`scratch.sh` and merged runs.** The runs that the operator merged changed `src/lib.rs` on `main`. `check` then failed on it, and `push` would have written the crate of `xtask/dev-vm/scratch/` over the merged one. `push` now writes a file under `src/` only where the branch lacks it, and `check` reports one that differs without failing.
- **The red step stayed on `main`.** The operator's `git revert HEAD`, run after #151 had merged, reverted #151 (`defc0c3`), and a second revert reapplied it (`1607526`). The step of `dfe56f0` was still on `main` at the end of the runs. `scratch.sh push` from this branch writes the workflow of `xtask/dev-vm/scratch/` back.
- **The runs of M1a.** The runs of #140 and #142 are still at `ci` in the VM's store, with their draft pull requests open, and every `sf run` names them.

### Still open

- **The step list that lagged** (P-51): one case, not reproduced, and its cause not shown.
- **A pull request that GitHub no longer gives the App:** #288.

### What changed in the spec

1. The row of P-51 in 23.2.
2. CLI-1: each start of the flag check carries the output format of the invocation.

## The case `read-only`, on 2.1.326

Run on 2026-12-10 for #314, in the development VM `sf-dev`, on Claude Code 2.1.326 at `/opt/claude-code/claude`, as `xtask/dev-vm/contract.sh claude-opus-5-5 low` from the work tree of #314 after `cargo xtask check` passed. Each session ran in a sandbox instance of its own at level `process`, behind a proxy of its own. It is no probe of 23.2: it is the first run of the case `read-only` of CLI-8, whose session has the tools of a read-only role, the planner's and the reviewer's (AG-22), in a working directory that the sandbox shows read-only (10.2).

**Answer.** All nine cases passed. The `system/init` of the case `read-only` listed `Glob`, `Grep`, `Read` and `StructuredOutput` and no other tool. The session read `note.txt` with the Read tool, found it with the Glob tool and returned `{"files":["note.txt"],"marker":"lantern","word":"quokka"}`, in 3.113 s, with a reported cost of $0.0486. Its stream is the fixture `crates/factory-agent/tests/fixtures/claude-2.1.326/read-only.jsonl`.

The other eight cases passed as on 2026-12-03, with costs of $0.0075 to $0.1410. The proxy's denied-request log was empty for every case, and no line of the streams held the value of the token.

### What changed in the spec

1. CLI-8: the cases name a read-only role as well as the implementer, and the build holds nine.

The change of #314 also changed 9.1, 10.4 with AG-23, and section 14 with BUD-11, for the session of any role; this run bears on CLI-8 alone.

## P-52: what GitHub returns of a blocker

Answered on 2026-12-14 for #327, between 08:21 and 08:55 UTC, on issue 154 of `sapientpants/sf-scratch`, the blocked issue, and the 13 issues that block it. GitHub's documentation was not read. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

- **The scratch App** made every read but the operator's one, and every write but the operator's. It used an installation token of App 5926866, minted in the development VM `sf-dev` from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository and revoked at the end of each script (204 each time). The scripts were Python 3.13 with its standard library and `openssl` 3.5.10, which alone read the key, run as `python3 -I` in the VM. The App made the blocked issue #154 and the blockers #155 to #166, all in the scratch repository. It added, closed and removed blockers there, and added a blocker in `sapientpants/sf-scratch-public`.
- **The operator**, with their own `gh` login on the Mac, ran a script that the session wrote, `operator.sh`. Its `setup` made the public repository `sapientpants/sf-scratch-public` and the private `sapientpants/sf-scratch-private`, on which no App is installed, with one issue in each. It added the private issue as a blocker of #154, an add that the App cannot make (below). The answer to that add was not printed, since the Mac's `sed` refused the expression that cut it. That it was made is known from the summary of #154, whose counts rose by one, and from the operator's later list. Its `read` read the list once as the operator, to compare with the App's. An answer about what an identity may read is the App's, and the operator's read is set against it (23.2, D-38).

The issue asks for the answer on the scratch repository alone (BOOT-2), and also for a blocker in another repository. The operator chose to make the two repositories for this probe alone, so that no other repository of theirs gained an issue or a dependency. Each holds a README and one issue. They stay until the operator deletes them.

The scripts and every response of the App's are on the branch `prototype/blocker-probe`, in `crates/factory-github/prototype/blocker/`, as throwaway code. Each response is one JSON line with the status, the headers that say the date, the API version, the request id, the permissions accepted and the `Link`, and the body. No line holds a token.

### Answer

**The reads.** Two reads give the blockers of an issue, and both are covered by Issues read (5.7).

| Read | What it gives |
|---|---|
| `GET /repos/{o}/{r}/issues/{n}/dependencies/blocked_by` | A list of issues, in the order the blockers were added. `X-Accepted-GitHub-Permissions: issues=read`. Five to a page under `per_page=5`, with the next page, the last and from the second the previous and the first in the `Link` header. With `per_page=100` the whole list came on one page, without a `Link` header |
| GraphQL `Issue.blockedBy(first:, after:)` | A connection of issues, the blocker added last first, with `totalCount` and `pageInfo`. The cursors were `MQ`, `NQ`, `Ng`, `MTA`, `MTE` and `MTI`, the base64 of the positions 1, 5, 6, 10, 11 and 12. The query also takes `last`, `before` and `orderBy`, and no `orderBy` was sent |
| `issue_dependencies_summary` of `GET /repos/{o}/{r}/issues/{n}`, and GraphQL `Issue.issueDependenciesSummary` | Four counts of the issue: `blocked_by`, the open blockers, `total_blocked_by`, all of them, and `blocking` and `total_blocking` the same of the issues it blocks. Every issue in a list of blockers carries it too |

**What is returned of a blocker.** Each entry is the whole issue, as `GET /repos/{o}/{r}/issues/{n}` gives it in REST and as the fields asked for give it in GraphQL.

| Blocker | REST | GraphQL |
|---|---|---|
| Open, #155 | `state` `open`, `state_reason` null | `state` `OPEN`, `stateReason` null, `closed` false |
| Closed as completed, #156 | `closed`, `completed` | `CLOSED`, `COMPLETED`, with `closedAt` |
| Closed as not planned, #157 | `closed`, `not_planned` | `CLOSED`, `NOT_PLANNED`, with `closedAt` |
| In `sapientpants/sf-scratch-public`, #1 | Listed like the others, with `number` 1 and the `repository_url` of that repository | Listed, with `repository.nameWithOwner` `sapientpants/sf-scratch-public` |
| In `sapientpants/sf-scratch-private`, #1, which the App may not read | Not listed | Not listed, and not counted in `totalCount` |

The App's read of that private issue, `GET /repos/sapientpants/sf-scratch-private/issues/1`, was a 404, `Not Found`. Where it was not listed, no error and no placeholder stood in its place. The counts of the blocked issue held it all the same, for the App as for the operator:

| When | The operator's lists | The App's lists | The summary, to each |
|---|---|---|---|
| After the App's part, 11 blockers in the scratch repository, two of them closed | Not read | 11 entries in REST, `totalCount` 11 | `blocked_by` 9, `total_blocked_by` 11 |
| After the operator added the private blocker | Not read | 11 entries in REST, `totalCount` 11 | 10 and 12 |
| After the App added the public blocker | 13 entries in REST, `totalCount` 13 | 12 entries in REST, `totalCount` 12 | 11 and 13 |

Five to a page, the App's pages held 5, 5 and 2 entries in REST and in GraphQL, its 12. Whether the blocker that it may not read takes a place in a page was not shown: with 12 entries visible, the pages are the same either way.

**The poll.** For each change that the App made, the script read the blocked issue and the blocker, waited two seconds, took the `Date` of a GitHub answer, waited one second, made the change, waited three seconds, and read both issues again and the list of GH-18 `since` that `Date`.

| Change, by the App | The blocked issue's `updated_at` | The blocker's | The poll listed |
|---|---|---|---|
| #155 added through REST, `POST …/dependencies/blocked_by` with `issue_id` (201) | Unchanged | Unchanged | Nothing |
| #166 added through GraphQL, `addBlockedBy` (200) | Unchanged | Unchanged | Nothing |
| #156 closed as completed | Unchanged | Moved | #156 |
| #157 closed as not planned | Unchanged | Moved | Nothing (below) |
| #165 removed through REST, `DELETE …/dependencies/blocked_by/{issue_id}` (200) | Unchanged | Unchanged | Nothing |

The `updated_at` of #157 moved to 08:23:47. The list was asked at 08:23:53, `since` 08:23:46, and was empty, where the same list had held #156 five seconds after its close. Ten seconds later a list `since` 08:23:56 was empty too, as it should be. Why the list left #157 out was not looked into: the poll lists an issue later than its `updated_at` says, or once not at all, and this probe has the one case. The question asked of the poll was about the blocked issue. #154 stayed at its `updated_at` of 08:22:26, when it was created, through all 14 adds and the removal: the App's 13, and the operator's add of the private blocker at about 08:25. It was at 08:22:26 still at 08:55:19. No list of the poll was read around the operator's add. The resync of GH-19, which lists every open issue each hour, is what finds an issue that the poll's list leaves out.

**The timeline.** Each add and each removal left an event on the blocked issue's timeline, `blocked_by_added` or `blocked_by_removed`, with the actor and a `blocked_by` object that names the blocker with its number, title, state and repository. The App's read of the timeline held 13 `blocked_by_added` events and one `blocked_by_removed`, and no event for the operator's add of the private blocker. The timeline answered with `X-Accepted-GitHub-Permissions: issues=read; pull_requests=read`. Closing a blocker left no event on the blocked issue.

### Found on the way

- **What the App may write.** The App's add of the public blocker in another repository was a 201, with `X-Accepted-GitHub-Permissions: issues=write`. Its add of the private one was a 403, `Resource not accessible by integration`. That issue was then a blocker already, by the operator's add, so the 403 does not show which of the two refused it.
- **The errors of an add**, as the App:

| Request | Status and `message` |
|---|---|
| A blocker that is one already | 422, `An error occurred while adding the blocking issue to the issue. Validation failed: Target issue has already been taken` |
| The blocked issue as its own blocker | 422, `… Validation failed: Target issue cannot be the same as the source issue` |
| An `issue_id` of 1 | 404, `Not Found` |
| The removal of a blocker that was removed already | 200, with the blocked issue as body, as for the first removal |

- **Every entry carries more than was asked.** An entry of the REST list has the keys of an issue, `issue_dependencies_summary`, `sub_issues_summary`, `issue_field_values`, `pinned_comment` and `type` among them, and its whole `body`.

### Not observed

- **The per-issue limit** of P-9. The longest list here was 13.
- **Whether a blocker that the App may not read takes a place in a REST page.** Thirteen blockers to a page of five leave the same pages either way.
- **A blocker that the App may not read, closed.** Whether the summary's count of open blockers moves when such a blocker closes was not tried. It stayed open.
- **A blocker that is deleted, transferred or closed as a duplicate**, a blocker that is reopened, and a blocked issue that is itself closed.
- **Why the list left #157 out**, and whether it lists such an issue later. GH-18 rests on the list holding every issue changed `since` the watermark.
- **The poll with an ETag** (GH-14), and the resync of GH-19, which lists every open issue and so lists the blocked one whatever its blockers did.
- **The factory's App.** Every write and read was the scratch App's or the operator's. The two Apps hold the same permissions (5.7).
- **The fallback** of rule 3, a line `Blocked by: #n` in the body, which needs no probe.

### What changed in the spec

1. The row of P-52 in 23.2, with the mark of M2 and 5.3 as its design impact.
2. The row of P-9: a blocker in another repository was accepted, and the limit was not tried.
3. 5.3: the paragraph on rules 2, 3 and 5 no longer says that no probe has seen what GitHub returns of a blocker. It names the two facts of P-52 that the dispatch of M2 has to answer.

GH-18 does not change. The list that left #157 out is one case, not explained, and GH-19 already holds the hourly resync for what the poll misses.

## P-53: `If-None-Match` under a later installation token

Answered on 2026-12-17 for #343, from 12:54:15 to 12:54:28 UTC, by reads of `sapientpants/sf-scratch`. GitHub's documentation was not read. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

- **The scratch App** made every request. Its installation tokens were minted in the development VM `sf-dev` from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), each restricted to the scratch repository and revoked at the end of the script (204 each time). The script was Python 3.13 with its standard library and `openssl` 3.5.10, which alone read the key, run as `python3 -I` in the VM. It made no write but the mint and the revoke of its tokens.
- **The reads**, each as the gateway sends a read: the first and second page of `GET /repos/{o}/{r}/issues?state=all&sort=updated&per_page=5`, `GET /repos/{o}/{r}/labels?per_page=100&page=1`, `GET /repos/{o}/{r}/issues/154` and `GET /repos/{o}/{r}` with an installation token, and `GET /app` and `GET /repos/{o}/{r}/installation` with a JSON Web Token of the App.

The script and its responses stayed in the VM, in `~/probe-p53`, as throwaway code. Each response is one JSON line with the status, the `If-None-Match` that was sent, the headers of the cache and of the rate limit, the `Link` and a summary of the body. No line holds a token or a JSON Web Token: the script asserts it of each line.

### Answer

Token A was minted, and each of the five reads was made with it without `If-None-Match`, then again with the `ETag` of its answer. Token B was then minted, while A was valid, and each read was made with B and A's `ETag`, then with B and none.

| Request | Status | `ETag` of the answer | `x-ratelimit-used` |
|---|---|---|---|
| A, none sent | 200, with the body and, for the list, the `Link` | `E_A`, one for each read | 1 to 5 |
| A, `E_A` | 304, no body, no `Link` | `E_A` again | 5, for each of the five |
| B, `E_A` | 200, the same body to the byte | `E_B`, another for each read | 6 to 10 |
| B, none sent | 200 | `E_B` again | 11 to 15 |
| A, `E_A` of the issue, after B was minted | 304 | `E_A` | below |
| B, `W/"000…0"`, an `ETag` that no answer gave | 200 | `E_B` | below |

- **A 304 is the token's.** GitHub answers a 304 only to the token whose answer gave the `ETag`. A later token gets a 200 with an `ETag` of its own, while the first is still valid, and the first still gets its 304 after the second was minted. The answers carry `Vary: Accept, Authorization, Cookie, X-GitHub-OTP, Accept-Encoding, Accept, X-Requested-With` and `Cache-Control: private, max-age=60, s-maxage=60`.
- **A JSON Web Token is no part of it.** A second JSON Web Token, signed after the first, got a 304 to the `ETag` of the first one's answer, for `GET /app` and for the installation. Those answers carry `Vary: Accept, Accept-Encoding, Accept, X-Requested-With` and `Cache-Control: public, max-age=60, s-maxage=60`, and no header of the rate limit.
- **A 304 costs no point.** `x-ratelimit-used` stayed at 5 through the five 304s, and rose by one for each 200.
- **What a 304 carries.** `Date`, `ETag`, `Vary`, `Cache-Control`, the version selected, the request id and the headers of the rate limit. It carries no `Link`: the first page of the list had one, `rel="next"`, and its 304 had none.
- **The `ETag`** was strong, a quoted string of 64 hexadecimal digits, for every answer. The script's request without the weak mark was not sent, since there was none to take off.

### The second pass

At 13:58:04 UTC, after A and B had expired at 13:54, the script minted token C and sent each of the five reads with the `ETag` that A's answer had given, then with none, and `GET /app` with a third JSON Web Token and the `ETag` of the first one's answer. Each read with C got a 200, the same body to the byte as an hour before, and an `ETag` of C's own, both times. `GET /app` got a 304, an hour after the `ETag` was given. C was revoked (204). A token minted after the first expired is answered as one minted while it was valid.

### Found on the way

- **The `Link` of a list of issues** names the next page by a cursor, `…&page=2&after=Y3Vyc29yOnYy…`, and not by `page=2` alone. The gateway asks a page by its number and reads the `Link` only for whether there is a next one, so nothing here depends on it.
- **The window of the rate limit.** A's reads and B's shared one count, 1 to 15, under one `x-ratelimit-reset`, an hour after the first request. A's read after B's showed `x-ratelimit-used` 0 and a reset ten seconds later than before, and B's last read 1 under that reset. Why the count started again was not looked into.

### Not observed

- **A write between two reads.** The answers did not change during the script, so a 200 to the same token with an `ETag` that changed with the answer was not seen. GitHub's documentation was not read for it, and the gateway treats any 200 alike.
- **GraphQL.** A query is a `POST`, and none was sent with `If-None-Match`.
- **The factory's App.** The two Apps hold the same permissions (5.7).

### What changed in the spec

1. The row of P-53 in 23.2, with the mark of M2 and GH-14 and 18.2 as its design impact.
2. GH-14: the bound, the cache and what GitHub answers to it, with what the cache therefore saves.
3. 18.1: what a row of `etags` holds. 18.2: when one is removed.

## P-10: comment edits and the content-creation limit

Answered on 2026-12-17 for #345, from 19:47:37 to 19:50:36 UTC, on issue 167 of `sapientpants/sf-scratch`, which the script opened for it and closed at its end. GitHub's documentation was not read. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

- **The scratch App** made every request. Its one installation token was minted in the development VM `sf-dev` from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository and revoked at the end of the script (204). The script was Python 3.13 with its standard library and `openssl` 3.5.10, which alone read the key, run as `python3 -I limit.py` in the VM by the session. It is below, as it ran.
- **The requests.** The script sent one request every 0.6 s from the start of one to the start of the next, or right after the last answer where that came later. Each took about 0.7 s, so the rate was set by the answers: about 87 a minute for the creations and 82 for the edits. Each request is one JSON line in `~/probe-p10/requests.jsonl` in the VM, with the time it was sent, the time it took, the status, the headers of the rate limit and, for a refusal, the body. No line holds a token or a JSON Web Token: the script asserts it of each. The log stayed in the VM.

### Answer

**An edit of a comment does not count toward the limit of a minute.** The limit of an hour was not reached, so GH-16 goes on counting an edit (below).

| Phase | Requests | Sent from, to | Answers |
|---|---|---|---|
| The issue | 1, `POST …/issues` | 19:47:37 | 201 |
| Creations, `POST …/issues/167/comments` | 80 | 19:47:38.6 to 19:48:33.2 | 79 of 201, then one 403 |
| The wait | | 19:48:33.7 to 19:49:34.7 | 61 s |
| Edits, `PATCH …/issues/comments/{id}`, of the 79 comments in turn | 80 | 19:49:34.7 to 19:50:33.0 | 80 of 200 |
| One creation | 1 | 19:50:33.7 | 201 |
| The close of the issue | 1 | 19:50:34.4 | 200 |

- **The creations were refused at the 81st.** The issue and 79 comments, 80 creations, were sent within 55 s and accepted. The 81st, sent 56 s after the first, got:

| Field | Value |
|---|---|
| Status | 403 |
| `message` | `You have exceeded a secondary rate limit and have been temporarily blocked from content creation. Please retry your request again later. For more on scraping GitHub and how it may affect your rights, please review our Terms of Service (https://docs.github.com/en/site-policy/github-terms/github-terms-of-service)` |
| `documentation_url` | `https://docs.github.com/rest/overview/rate-limits-for-the-rest-api#about-secondary-rate-limits` |
| `status`, in the body | `"403"` |
| `retry-after` | Absent |
| `x-ratelimit-resource`, `-limit`, `-used`, `-remaining`, `-reset` | `core`, 5000, 80, 4920, 1797540457 (20:47:37 UTC, an hour after the first request) |
| `x-accepted-github-permissions` | `issues=write; pull_requests=write` |
| `date` | `Thu, 17 Dec 2026 19:48:33 GMT` |

  The answer names no wait, and the primary limit had 4920 requests left, so the script waited a minute and a second, as GH-14 has it wait for a secondary limit that names none.
- **The edits were all accepted.** 80 edits, as many requests as the creations, were sent within 58 s at about the same rate, and each got a 200. The creation that followed, 59 s after the first edit, was accepted too. Had the edits counted toward the limit that refused the creations, that creation would have been the 81st in a minute, as the refused one was.
- **When the App could write again.** Its first edit was accepted 61 s after the refusal, at the end of the wait, and its next creation, at 19:50:33.7, 120 s after it. Whether a creation would have been accepted sooner was not tried: the script sent nothing during the wait (GH-14), and none between the edits.
- **GitHub shows the count only by refusing.** No header of any answer, accepted or refused, says how many creations the App had left. The headers of the rate limit are the primary limit's.

### Found on the way

- **The window is not the minute of the clock.** The 80 accepted creations fell 32 in the minute of 19:47 and 48 in that of 19:48, by the `Date` of their answers, and the 81st was refused all the same. The window is a minute from some request before it, and the edits and the creation after them fell within one minute however it is placed. **(inference)** from the times; how GitHub draws the window was not looked into.
- **A refusal costs no point of the primary limit.** `x-ratelimit-used` was 80 on the last accepted creation and on the refusal, and rose by one for each request after it, to 162 at the close.
- **What a write of a comment accepts.** The App's issue answered with `x-accepted-github-permissions: issues=write`, and every request on a comment with `issues=write; pull_requests=write`.

### Not observed

- **The limit of an hour.** The App created 81 items and edited 80 in three minutes, far from the 500 an hour that GH-16 names after GitHub's documentation. Whether edits count toward that limit was not tried, and it is the one that GH-16's budget keeps under.
- **The edit of a pull request's body.** None was sent.
- **Other rates.** Creations and edits ran at the one rate that the answers set, about 85 a minute. Edits sent faster, or for longer than a minute, were not tried.
- **The factory's App.** The two Apps hold the same permissions (5.7).

### What changed in the spec

1. The row of P-10 in 23.2 states the answer for a comment and the limit of a minute, and says what stays open.
2. GH-16 says what P-10 showed and what it left open. The budget it keeps is one of an hour, which P-10 did not reach, so an edit still counts as one, and the adapter's classes do not change.

### The script

```python
# The probe of #345 (P-10): whether an edit of a comment counts toward
# GitHub's secondary limit on requests that create content. Run in the
# development VM as the scratch App (GH-11a, DEV-4), on the scratch repository
# alone (BOOT-2). Throwaway code.
#
# 1. The App opens one issue.
# 2. Creations: it comments on that issue, one request every PERIOD seconds,
#    until GitHub answers with a secondary rate limit, or CAP requests.
# 3. It waits for the whole of the wait that the answer names (GH-14).
# 4. Edits: it edits the comments of step 2, at the same rate, as many
#    requests as step 2 sent. A refusal is waited for whole, and the phase ends.
# 5. It sends one creation, waiting for every refusal, to see when the App can
#    write again; then closes the issue and revokes every token.
#
# Every request is one JSON line in ~/probe-p10/requests.jsonl. No line holds
# a token or a JSON Web Token: the script asserts it of each.
#
#   python3 -I limit.py
import base64, json, os, subprocess, sys, time, urllib.request, urllib.error

OWNER, REPO = "sapientpants", "sf-scratch"
R = f"{OWNER}/{REPO}"
API = "https://api.github.com"
APP_ID = 5926866
INSTALLATION_ID = 185898834
KEY = "/etc/sf/app-key.pem"
V = "2026-03-10"  # GH-17
OUT = os.path.expanduser("~/probe-p10")
PERIOD = 0.6   # seconds from the start of one request to the start of the next
CAP = 600      # creations at most, above the documented 500 an hour
KEEP = ("date", "retry-after", "x-github-request-id",
        "x-ratelimit-resource", "x-ratelimit-limit", "x-ratelimit-used",
        "x-ratelimit-remaining", "x-ratelimit-reset",
        "x-accepted-github-permissions")
SECRETS = []
TOKENS = []    # [(name, token, expires_epoch)]
LOG = None
SEQ = [0]


def now_iso(t=None):
    t = time.time() if t is None else t
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(t)) + f".{int((t % 1) * 1000):03d}Z"


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def app_jwt():
    now = int(time.time())
    h = b64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    p = b64url(json.dumps({"iat": now - 60, "exp": now + 300, "iss": str(APP_ID)}).encode())
    sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", KEY, "-binary"],
                         input=f"{h}.{p}".encode(), capture_output=True, check=True).stdout
    jwt = f"{h}.{p}.{b64url(sig)}"
    SECRETS.append(jwt)
    return jwt


def raw(method, url, auth, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Authorization", auth)
    req.add_header("Accept", "application/vnd.github+json")
    req.add_header("X-GitHub-Api-Version", V)
    req.add_header("User-Agent", "sf-probe")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def record(entry):
    SEQ[0] += 1
    s = json.dumps({"seq": SEQ[0], **entry})
    for secret in SECRETS:
        assert secret not in s
    LOG.write(s + "\n")
    LOG.flush()


def mint():
    name = chr(ord("A") + len(TOKENS))
    st, hd, b = raw("POST", f"{API}/app/installations/{INSTALLATION_ID}/access_tokens",
                    f"Bearer {app_jwt()}", {"repositories": [REPO]})
    j = json.loads(b)
    if st != 201:
        record({"mint": name, "status": st, "body": j})
        sys.exit(f"mint {name}: {st} {j}")
    token = j.pop("token")
    SECRETS.append(token)
    TOKENS.append((name, token, time.time() + 55 * 60))
    record({"mint": name, "at": now_iso(), "status": st, "expires_at": j.get("expires_at"),
            "repositories": [x["full_name"] for x in j.get("repositories", [])]})
    print(f"token {name}: {st}, expires {j.get('expires_at')}", flush=True)


def token():
    # A token is used for 55 minutes at most, so that none expires mid-phase.
    if not TOKENS or time.time() > TOKENS[-1][2]:
        mint()
    return TOKENS[-1][1]


def send(phase, method, path, body):
    t0 = time.time()
    st, hd, b = raw(method, f"{API}/{path}", f"token {token()}", body)
    t1 = time.time()
    try:
        j = json.loads(b) if b else None
    except ValueError:
        j = None
    entry = {"phase": phase, "method": method, "path": path, "sent": now_iso(t0),
             "seconds": round(t1 - t0, 3), "status": st,
             "headers": {k: hd[k] for k in KEEP if k in hd}}
    if isinstance(j, dict):
        if "id" in j:
            entry["id"] = j["id"]
        if "number" in j:
            entry["number"] = j["number"]
        if st >= 300:
            entry["body"] = j
    record(entry)
    msg = j.get("message", "") if isinstance(j, dict) else ""
    print(f"{phase} {SEQ[0]} {st} {method} {path} {entry['seconds']}s "
          f"used={hd.get('x-ratelimit-used')} retry-after={hd.get('retry-after')} {msg[:120]}",
          flush=True)
    return st, hd, j


def is_secondary(st, j):
    msg = (j or {}).get("message", "") if isinstance(j, dict) else ""
    return st in (403, 429) and "secondary rate limit" in msg.lower()


def wait_for(hd, attempt):
    # GH-14: a wait that the headers name is waited for whole; a secondary
    # limit that names none is waited for a minute at least.
    if "retry-after" in hd:
        w = float(hd["retry-after"])
        why = "retry-after"
    elif hd.get("x-ratelimit-remaining") == "0" and "x-ratelimit-reset" in hd:
        w = max(0.0, float(hd["x-ratelimit-reset"]) - time.time())
        why = "x-ratelimit-reset"
    else:
        w = 60.0 * (2 ** attempt)
        why = "none named"
    w += 1.0
    record({"wait": round(w, 3), "why": why, "from": now_iso(), "until": now_iso(time.time() + w)})
    print(f"waiting {w:.0f}s ({why})", flush=True)
    time.sleep(w)


def paced(phase, requests):
    """Send each (method, path, body) PERIOD seconds apart; stop at the first
    refusal. Returns (sent, accepted, refusal-or-None, first, last)."""
    sent = accepted = 0
    first = last = None
    nxt = time.time()
    for method, path, body in requests:
        d = nxt - time.time()
        if d > 0:
            time.sleep(d)
        nxt = max(nxt + PERIOD, time.time())
        t = time.time()
        first = first or t
        st, hd, j = send(phase, method, path, body)
        last = time.time()
        sent += 1
        if 200 <= st < 300:
            accepted += 1
            yield ("ok", j)
            continue
        yield ("refused" if is_secondary(st, j) else "error", (st, hd, j))
        break
    record({"phase_end": phase, "sent": sent, "accepted": accepted,
            "first": now_iso(first) if first else None, "last": now_iso(last) if last else None,
            "span_seconds": round(last - first, 3) if first else None})


def write_again(phase, method, path, body):
    attempt = 0
    while True:
        st, hd, j = send(phase, method, path, body)
        if 200 <= st < 300:
            record({"wrote_again": phase, "at": now_iso()})
            return
        if not is_secondary(st, j) or attempt >= 4:
            sys.exit(f"{phase}: {st} {j}")
        wait_for(hd, attempt)
        attempt += 1


def main():
    global LOG
    os.makedirs(OUT, exist_ok=True)
    LOG = open(os.path.join(OUT, "requests.jsonl"), "a")
    record({"start": now_iso(), "period": PERIOD, "cap": CAP})
    try:
        st, hd, j = send("issue", "POST", f"repos/{R}/issues",
                         {"title": "P-10: comment edits and the content-creation limit (#345)",
                          "body": "Probe P-10 of `sapientpants/software-factory`, issue 345. "
                                  "The scratch App comments here until GitHub limits it, "
                                  "then edits those comments."})
        if st != 201:
            sys.exit(f"issue: {st} {j}")
        n = j["number"]

        # Creations alone.
        created = []
        refusal = None
        reqs = (("POST", f"repos/{R}/issues/{n}/comments", {"body": f"P-10 creation {i}"})
                for i in range(1, CAP + 1))
        for kind, x in paced("create", reqs):
            if kind == "ok":
                created.append(x["id"])
            elif kind == "refused":
                refusal = x
            else:
                sys.exit(f"create: unexpected {x[0]} {x[2]}")
        sent_c = len(created) + (1 if refusal else 0)
        if refusal:
            wait_for(refusal[1], 0)

        # Edits alone, at the same rate and as many.
        reqs = (("PATCH", f"repos/{R}/issues/comments/{created[k % len(created)]}",
                 {"body": f"P-10 edit {k + 1}"}) for k in range(sent_c))
        for kind, x in paced("edit", reqs):
            if kind == "refused":
                wait_for(x[1], 0)
            elif kind == "error":
                sys.exit(f"edit: unexpected {x[0]} {x[2]}")

        # When can the App create again?
        write_again("create-again", "POST", f"repos/{R}/issues/{n}/comments",
                    {"body": "P-10: the last creation"})
        send("close", "PATCH", f"repos/{R}/issues/{n}", {"state": "closed"})
    finally:
        for name, t, _ in TOKENS:
            st, _, _ = raw("DELETE", f"{API}/installation/token", f"token {t}")
            record({"revoke": name, "status": st})
            print(f"token {name} revoked: {st}", flush=True)
        record({"end": now_iso()})


if __name__ == "__main__":
    main()
```

## P-54: how a repository shows the features of the capability probe

Answered on 2026-12-17 for #347, from 20:31:02 to 20:31:30 UTC, by reads of `sapientpants/sf-scratch`. GitHub's documentation was not read; GitHub's GraphQL schema was, by introspection. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins.

- **The scratch App** made every request. Its installation tokens were minted in the development VM `sf-dev` from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), each restricted to the scratch repository and revoked at the end of its pass (204 each time). The script was Python 3.13.5 with its standard library and `openssl` 3.5.10, which alone read the key, run as `python3 -I` in the VM, in three passes. It made no write but the mint and the revoke of its tokens.
- **The reads.** The introspection of the types `Repository`, `Issue`, `IssueType` and `MergeQueue` and of the names of every type; `GET /repos/{o}/{r}`, `GET /repos/{o}/{r}/rulesets`, `GET /repos/{o}/{r}/rules/branches/main`, `GET /repos/{o}/{r}/issues?state=all&per_page=1`, `GET /orgs/{owner}/issue-types` and `GET /users/{owner}`; and two GraphQL queries of the repository.

The script and its responses stayed in the VM, in `~/probe-p54`, as throwaway code. Each response is one JSON line with the status, the header `X-Accepted-GitHub-Permissions` and a summary of the body, or the whole body of a GraphQL answer. No line holds a token or a JSON Web Token: the script asserts it of each line.

### Answer

**The schema.** `Repository` has a field for each feature of 4.3: `rulesets` and `issueTypes`, connections; `issueFields`, a connection that the schema describes as "the repository's issue fields, inherited from the repository's owner"; `mergeQueue(branch:)`, which it describes as the merge queue of the branch named, "otherwise the default branch if not provided"; and `hasIssuesEnabled`. `Issue` has `subIssuesSummary`, `subIssues`, `issueDependenciesSummary`, `blockedBy`, `blocking`, `issueType` and `issueFieldValues`. No field of `Repository` says whether sub-issues or issue dependencies are offered.

**The query.** One query of the repository took the six:

```graphql
query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    hasIssuesEnabled
    rulesets(first: 1) { totalCount }
    mergeQueue { id }
    issueTypes(first: 1) { totalCount }
    issueFields(first: 1) { totalCount }
    issues(first: 1) {
      nodes { subIssuesSummary { total } issueDependenciesSummary { totalBlockedBy } }
    }
  }
}
```

The script's own query asked a little more: the names of the issue types, `defaultBranchRef`, `viewerCanSeeIssueFields`, and `mergeQueue` once with `branch: "main"` and once without. It answered with no error and cost one point (`rateLimit { cost }`):

| Field | Answer |
|---|---|
| `hasIssuesEnabled` | `true` |
| `rulesets` | `totalCount` 0 |
| `mergeQueue`, with `branch: "main"` and without | `null` both times |
| `issueTypes` | `totalCount` 3: `Task`, `Bug` and `Feature` |
| `issueFields` | `totalCount` 0 |
| `viewerCanSeeIssueFields` | `true` |
| `issues(first: 1)` | issue #1, the oldest, with `subIssuesSummary { total: 0 }` and `issueDependenciesSummary { blockedBy: 0, totalBlockedBy: 0 }` |

A second query asked `mergeQueue(branch: "nope")`, a branch that is not there, and `issueFields(first: 1) { nodes { __typename } }`: `null` and an empty list, with no error.

**REST.** `GET /repos/{o}/{r}` named the owner's type `User`, `has_issues` true and `visibility` `public`. `GET /repos/{o}/{r}/rulesets` answered `200` with an empty list, under `X-Accepted-GitHub-Permissions: metadata=read; rulesets=read`; the App holds no Rulesets permission, so Metadata was what admitted it. The rules of `main` were an empty list. The newest issue, #167, carried `type` null, `sub_issues_summary`, `issue_dependencies_summary` and `issue_field_values` `[]`, as P-52 saw. `GET /orgs/sapientpants/issue-types` answered `404`, since the owner is no organisation, under `issue_types=read`.

### What the factory makes of it

4.3 names the reads: the labels of GH-3a in REST, and the query above. A feature is found where the answer says so: `rulesets` a connection, whatever its count; `mergeQueue` an object; `issueTypes` and `issueFields` a count of one or more; sub-issues and issue dependencies where `hasIssuesEnabled` holds and the first issue, where there is one, answers its summary. On the scratch repository that is rulesets, issue types, sub-issues and issue dependencies, and neither the merge queue nor issue fields.

### Not observed

- **A repository that offers what the scratch repository does not.** A merge queue and issue fields; GitHub offered neither on this repository of a personal account, and the scratch App is installed on no other.
- **A repository that lacks what the scratch repository offers.** A repository without rulesets, the private repository of a Free account of 4.1, and one without issue types or with issues switched off. What `rulesets` answers there, `null`, an empty connection or an error, was not seen; 4.1 has the REST read of the rules answer `403` there, which no probe saw on that call either (DEP-1). A repository on which GitHub answers the summaries of sub-issues or of dependencies with an error was not seen, and neither was one with no issue.
- **The issue types of a personal account.** Three types came back on a repository of a User, and `GET /orgs/{owner}/issue-types` had none to give. Where they come from was not looked into.
- **The factory's App.** The two Apps hold the same permissions (5.7).

### What changed in the spec

1. The row of P-54 in 23.2, with the mark of M2 and 4.3 as its design impact.
2. 4.3: DEP-6, what the probe reads and how each feature is found, with what was not observed; DEP-7, when it is made and where it is kept.
3. CLI-1: how `sf doctor` reports the probe. GH-23: the probe finds the dependencies, and the dispatch does not read the finding yet.

## P-14: `current_user_can_bypass` for the App as a bypass actor

Answered on 2026-12-18 for #349, from 16:05:58 to 16:06:55 UTC, the first and the last time the output holds, on `sapientpants/sf-scratch`, whose default branch is `main`. GitHub's documentation was not read. The App's requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, which each of its answers named as the version selected. The operator's went through `gh api`, whose headers the output does not hold.

The steps below are those of the scripts, which the output follows: their lines, and the reads that each side made.

- **The operator**, with their own `gh` login on the Mac, ran `p14.sh`, which the session wrote. Putting an App on a bypass list takes the Administration permission, which the App does not hold (GH-11). The script created, read and deleted the rulesets with that login. Before the first ruleset it read the rules of `main` and the list of rulesets, and again after the last.
- **The scratch App** made the other reads, through `app-read.py`, which `p14.sh` sent on standard input to `python3 -I` in the development VM `sf-dev` through `limactl shell`. The VM mounts nothing of the Mac, and the operator's token did not enter it. Each pass minted an installation token of App 5926866 from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository. The answer of each mint named that repository alone and the seven permissions of 5.7, with no Administration. Each pass revoked its token at its end (204 each time).
- **The reads**, the same for each token: `GET /repos/{o}/{r}`, `GET /repos/{o}/{r}/rules/branches/main?per_page=100`, `GET /repos/{o}/{r}/rulesets?per_page=100&includes_parents=true`, and `GET /repos/{o}/{r}/rulesets/{id}` for each ruleset that the rules named.

The scripts and the responses are on the branch `prototype/bypass-actor-probe`, in `crates/factory-github/prototype/bypass-actor/`, as throwaway code. Each response is one JSON line. The script checked that no token is in them.

### The rulesets

Three, one at a time, each deleted before the next was created: one for each mode that the session knew of. GitHub's documentation was not read, so the output does not show that GitHub offers no other. Each was created with `target: branch`, `enforcement: active`, the condition `ref_name.include: ["~DEFAULT_BRANCH"]`, the one rule `non_fast_forward`, and one bypass actor: `actor_type: Integration`, `actor_id: 5926866`, the scratch App's id. GitHub accepted the App's id as the actor's, and each of the three modes: each create answered with the ruleset, its id and its bypass actor as sent. The output holds the body of each answer and not its status.

| Mode | Ruleset |
|---|---|
| `always` | 29919711, `p14-bypass-always` |
| `pull_request` | 29919728, `p14-bypass-pull_request` |
| `exempt` | 29919730, `p14-bypass-exempt` |

While each existed, the read of the rules of `main` listed its one entry, `non_fast_forward` with its id, to each token, and the list of rulesets held it alone.

### Answer

**The App's token reads `current_user_can_bypass` with the mode of its own entry on the bypass list.**

| Ruleset | The App's token: `current_user_can_bypass` | `bypass_actors` key | The operator's token: `current_user_can_bypass` | `bypass_actors` key |
|---|---|---|---|---|
| `always` | `always` | Absent | `never` | Present, the App's entry as created |
| `pull_request` | `pull_requests_only` | Absent | `never` | Present |
| `exempt` | `exempt` | Absent | `never` | Present |

Each read was a 200. The App's reads of a ruleset carried `X-Accepted-GitHub-Permissions: metadata=read; rulesets=read`, and its reads of the repository and of the rules of `main` `metadata=read`. The field names the mode `pull_request` as `pull_requests_only`, as P-38 saw it to the operator's token on a ruleset that named the repository-admin role in that mode. The answer of the create, read with the operator's token, held `current_user_can_bypass: never` too.

With P-1 and P-45, which read `never` to the App's token on rulesets that named no actor or named the admin role, the field tells the App whether it is itself on the bypass list, and in which mode: `never` where it is not. It says nothing of any other actor. The operator's token read `never` here, where the list named the App alone, and `always` in P-45, where it named the operator's role.

### After

The ruleset of each mode was deleted: no delete wrote an error, and nothing was left for the script's exit to delete. The reads after the last were the same as those before, as the script compared them on the operator's token: the rules of `main` an empty list, and no ruleset on the repository. The App's read after the last gave the same empty list.

### Open

The probe read a ruleset of the repository. A ruleset of an organisation, which `includes_parents` would list, was not read, since the scratch repository belongs to a personal account. The field on a disabled ruleset or one in `evaluate` was not read.

## P-56: the App pins the dashboard issue

Answered on 2026-12-19 for #354, from 22:27:08 to 22:27:45 UTC, the first and the last time the output holds, on `sapientpants/sf-scratch`. GitHub's documentation was not read. Every request went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, which each answer named as the version selected.

- **The scratch App** made every request. Two passes, `p56.py` and then `lag.py`, each sent on standard input to `python3 -I -` in the development VM `sf-dev` through `limactl shell`. Each minted an installation token of App 5926866 from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository, and revoked it at its end (204 each time). The scripts are Python 3 with its standard library and `openssl`, which alone read the key.
- **The first pass** read the repository's pinned issues (`pinnedIssues` of GraphQL), created an issue, pinned it with the mutation `pinIssue`, read the pinned issues again and the issue in REST, listed the issues that the App's bot account created (`GET /repos/{o}/{r}/issues?creator=sf-scratch-app%5Bbot%5D&state=all&per_page=100`), edited the issue's body, unpinned it with `unpinIssue`, read the pins again, and closed the issue as not planned.
- **The second pass** created a second issue and listed it once a second, in three lists, until each had listed it: the list by `creator` above, `state=open`, and `state=all&sort=created&direction=desc`. Then it closed the issue and listed by `creator` once more.

The scripts and their output, one JSON line for each request with its status, the headers that name the version and the permissions, and its body, stayed in the session's scratch directory as throwaway code. No line holds a token or a JSON Web Token: the session searched them for each.

### Answer

**The App may pin an issue.** The create of #168 answered `201` under `X-Accepted-GitHub-Permissions: issues=write`, with the issue's `node_id`. `pinIssue` with that id answered `200` with `{"number": 168, "isPinned": true}` and no error. The repository had no pinned issue before; afterwards `pinnedIssues` had a `totalCount` of 1, the issue #168, with `pinnedBy.login` `sf-scratch-app`. `unpinIssue` answered `200` with `isPinned` false, and the count was 0 again. The issue as REST reads it holds no key that says it is pinned: the one key on pins was `pinned_comment`.

**The edit** of the body of an issue that the App created answered `200`, under `issues=write; pull_requests=write`.

**The list by creator takes the bot's login**, under the installation token: `creator=sf-scratch-app[bot]` with `state=all` listed 26 issues, #126 to #167, all of them issues that the App had created, the closed among them. It did not list #168, which had been created three seconds before. In the second pass the new issue #169 was first listed after 7.7 s by `creator`, 8.6 s by `state=open`, and 5.7 s by `state=all` sorted by its creation. Once closed it was listed by `creator`, and so was #168.

### What the factory makes of it

15.5: the factory pins the dashboard issue itself, right after the create. 8.5: the dashboard issue is found again by the marker on the first line of its body, among the issues that the App created, of every state. Since a new issue reaches that list some seconds after its create, a create that the store records with no result makes no second create until a minute *(tunable)* has passed since it was recorded. P-55: the first of its two facts holds, with that lag.

### Not observed

- **A limit of pinned issues.** Whether GitHub limits the pinned issues of a repository, and what `pinIssue` answers at such a limit, was not seen. 15.5 has a refused pin logged, and the operator pins the issue.
- **A pin under the factory's App.** The two Apps hold the same permissions (5.7).
- **The lag under load, or on another day.** Two passes a minute apart give no bound; the minute of 8.5 is a guess with them as its only ground.
- **A notification.** Whether the edit of an issue, its pin, or a comment that mentions someone notifies anyone was not read. PR-3 takes as the nudge a comment that mentions the approver, which is how a person is called to an issue on GitHub; that it reaches the approver was not observed.

### What changed in the spec

1. The row of P-56 in 23.2, and P-55's first fact.
2. 15.5: the pin, what the body holds, the writes and when they are made.
3. 8.5: the row of the dashboard issue, and that of the nudge of PR-3.

## P-2, P-11 and P-12: one ruleset of the scratch repository that requires an approval

Answered on 2026-12-20 for #355, from 07:36:28 to 07:44:13 UTC, the first and the last time the output holds, on `sapientpants/sf-scratch`, a repository of the personal account `sapientpants` whose default branch is `main`. GitHub's documentation was not read. The App's requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, which each of its REST answers named as the version selected. The operator's went through `gh api` with the same header.

The steps below are those of the scripts, which the output follows.

- **The operator**, with their own `gh` login on the Mac, ran `probes.sh`, which the session wrote. With that login it put on `main` a workflow that approves a pull request as `github-actions[bot]`, set the repository's `can_approve_pull_request_reviews` to `true`, created the ruleset, opened the two pull requests of P-2, approved those of P-11 and P-12, moved `main` on in P-12, and removed it all at the end. The App may do none of the first three: it holds neither Workflows nor Administration (GH-11). An earlier run of the same day stopped at its first check, before it wrote anything, on 74 branches `probe/*` of earlier probes; the branches of this run are named `probe/p355-*`.
- **The scratch App** made its steps through `app.py`, which `probes.sh` sent on standard input to `python3 -I` in the development VM `sf-dev` through `limactl shell`, once for each step. The VM mounts nothing of the Mac, and the operator's token did not enter it. Each step minted an installation token of App 5926866 from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository, and revoked it at its end. It opened the pull requests of P-11 and P-12, approved the first of P-2, read every pull request, made every merge and pushed the update commits of P-12. Its answers carried `X-Accepted-GitHub-Permissions` `pull_requests=write` on a review and on the opening of a pull request, and `contents=write` on each merge, each call of `merge-async` and each read of a request's status.
- **The reads of a pull request**, made by both tokens one after the other: `GET /repos/{o}/{r}/pulls/{n}`, its reviews and its files over REST, and one GraphQL query of `reviewDecision`, `mergeStateStatus` and the reviews.

The scripts and the responses are on the branch `prototype/approval-ruleset-probes`, in `crates/factory-github/prototype/approval-ruleset/`, as throwaway code, with what the run printed. Each response is one JSON line. The script checked that no token is in them.

### The ruleset

One, `p2-11-12-approval`, id 30031596, with `target: branch`, `enforcement: active`, the condition `ref_name.include: ["~DEFAULT_BRANCH"]`, no bypass actor and one rule, `pull_request`, with `required_approving_review_count: 1` and every other setting that was sent `false`. GitHub's answer added three parameters that were not sent: `required_reviewers: []`, `require_extra_approval_for_unattributed_changes: true` and `allowed_merge_methods: ["merge", "squash", "rebase"]`. The read of the rules of `main` listed that one rule with the ruleset's id. P-12 changed `dismiss_stale_reviews_on_push` and `require_last_push_approval` with `PUT` on the same ruleset.

The pull requests' `mergeable_state` and `mergeStateStatus` moved between `clean` and `unstable` from one read to the next, also between the operator's read and the App's that followed it a few seconds later. The repository's `ci.yml` runs on every pull request, and no check of it is required; that its runs moved those values is an **(inference)**. Neither value was `blocked` where an approval counted.

### P-2: an approval by an App or by `github-actions[bot]`

**Each counts toward the ruleset's required approval.**

| Pull request | Opened by | The only approving review | `reviewDecision` | The App's merge (`PUT …/merge`, squash, with `sha`) |
|---|---|---|---|---|
| #170 | Operator | `sf-scratch-app[bot]`, `Bot`, on the head | `APPROVED`, to both tokens | 200, merged, e95089a |
| #171 | Operator | `github-actions[bot]`, `Bot`, on the head | `APPROVED`, to both tokens | 200, merged, cd829db |

Since the App's merge went through each time, the operator's merge, which the script tries only where GitHub refuses the App's, was not tried. Neither merge had the operator's review behind it, and the ruleset had no bypass actor.

The approval of `github-actions[bot]` came from the run 50597327443 of the workflow `p2-approve.yml`, dispatched with the number of #171. Its token held `Metadata: read` and `PullRequests: write`, as the workflow's `permissions` asked, and its call of `POST …/pulls/171/reviews` with `event=APPROVE` answered `state: APPROVED`, `user: github-actions[bot]`. That run was made with `can_approve_pull_request_reviews` set to `true`. A run with the setting `false` was not made.

### P-11: `merge-async` on a repository of a personal account

**It behaves as documented: `direct_merge` merges at once, with the title and the message sent.**

The call, on #172, which the App opened and the operator approved: `PUT /repos/{o}/{r}/pulls/172/merge-async` with `sha` the head, `merge_method: "squash"`, `merge_action: "direct_merge"`, `commit_title: "Probe P-11: merge-async by the scratch App (#172)"`, and as `commit_message` the trailers `Factory-Issue`, `Factory-Run`, `Factory-Agent` and `Co-authored-by` naming the operator.

| Time (UTC) | What was read |
|---|---|
| 07:38:06 | The call: **202**, `{"status": "pending", "details": {"message": "Merge request enqueued.", "uuid": "14b64114-…", "merge_method": "squash", "merge_action": "direct_merge", "expected_head_sha": <the head>, "bypass_rules": false}}` |
| 07:38:07 | `GET …/pulls/172/merge-async/14b64114-…`: 200, `pending`; the pull request open |
| 07:38:11 | The request: 200, `merged`; the pull request `merged: true`, closed, `merged_by` `sf-scratch-app[bot]` |
| 07:38:14 | The request: 200, `{"status": "merged", "details": {"message": "Pull request was merged.", "sha": "c59f5d2…"}}` |

`main` went from cd829db to c59f5d2, a commit with one parent, cd829db, whose message is the title and the message as sent, joined by a blank line. Its author is `sf-scratch-app[bot]` at `361295021+sf-scratch-app[bot]@users.noreply.github.com`, the id of the App's bot user and not the App's id; its committer is `GitHub`, `noreply@github.com`, and its signature is verified. No merge queue came in between: the repository of a personal account has none to offer (12.3), and the request went from `pending` to `merged` in about 5 s.

The pull request read under `2026-03-10` holds no key `merge_commit_sha`, to the App, before and after the merge; the script stopped on that, after the reads above. The operator's read of #172 afterwards, under the same version, gave `merge_commit_sha: null`. The commit is named by the request's `details.sha` alone.

The refusal, on #173, which the App opened and nobody approved, so that `reviewDecision` read `REVIEW_REQUIRED` and `mergeable_state` `blocked`: the same call answered **202** with `pending`, as above. The request read `pending` at 07:38:34 and `failed` at 07:38:39, with `details.message` `Repository rule violations found\n\nAt least 1 approving review is required by reviewers with write access.` The pull request stayed open and unmerged. GitHub thus does not check the ruleset when it accepts the call; it refuses the merge in the request.

### P-12: an update commit that leaves the diff unchanged

**No setting dismissed the approval.**

For each setting, a pull request that the App opened with one file `p2-11-12/p12-<setting>.txt`, approved by the operator. The ruleset was then disabled, the operator committed `p2-11-12/main-<setting>.txt` to `main`, and the ruleset was made active again. The App fetched the head and `main` into a bare repository of the VM, made the tree with `git merge-tree --write-tree`, the commit with `git commit-tree` and the parents (head, head of `main`), its author and committer the App's bot, and pushed it with `git push` over HTTPS with the installation token, a fast-forward that GitHub accepted. The files of the pull request, read before and after, were the same: one file, the same patch.

| Setting | `dismiss_stale_reviews_on_push` | `require_last_push_approval` | The review after the push | `reviewDecision` | The App's merge |
|---|---|---|---|---|---|
| none (#174) | `false` | `false` | `APPROVED`, on the new head | `APPROVED` | 200, merged |
| stale (#175) | `true` | `false` | `APPROVED`, on the new head | `APPROVED` | 200, merged |
| last (#176) | `false` | `true` | `APPROVED`, on the new head | `APPROVED` | 200, merged |
| both (#177) | `true` | `true` | `APPROVED`, on the new head | `APPROVED` | 200, merged |

Each review was read at least 10 s after the push. Its `commit_id` over REST, and its `commit.oid` in `latestOpinionatedReviews`, named the update commit, where before the push they had named the head that the operator approved. Its `submitted_at` stayed the time of the approval. GitHub thus moves an approval across a push that leaves the diff unchanged, and the commit of a review is then not the head that the approval was given on.

### After

The script deleted the ruleset (204), closed #173 (200), deleted the eight branches `probe/p355-*` (204 each), removed the files under `p2-11-12/` and the workflow from `main` (200 each), and set `can_approve_pull_request_reviews` back to `false` (204). Its reads after were the same as those before on the rules of `main` (an empty list), the list of rulesets (empty), the Actions setting (`default_workflow_permissions: read`, `can_approve_pull_request_reviews: false`), the list of workflows and the root of `main`. The commits of the run stay in the history of `main`.

### Open

- A push that changes the diff of the pull request, under each setting, was not tried: the probe does not show that the settings dismiss anything on this repository.
- Whether `github-actions[bot]` is refused an approval where `can_approve_pull_request_reviews` is `false` was not tried.
- A 200, a 409, a 400 or a 422 from `merge-async`, and the call with `merge_action` other than `direct_merge`, were not seen.
- What `require_extra_approval_for_unattributed_changes`, which GitHub set to `true` unasked, does was not tried.
- Whether a review that requests changes moves to the new head as an approval does was not tried.

## P-20: the App's push after a workflow change on the default branch

Answered on 2026-12-20 for #356, from 15:13:20 to 15:15:57 UTC, the first and the last time the output holds, on `sapientpants/sf-scratch`, a repository of the personal account `sapientpants` whose default branch is `main`. GitHub's documentation was not read. The App's requests went out under `X-GitHub-Api-Version: 2026-03-10`, the version GH-17 pins, which each of its REST answers named as the version selected. The operator's went through `gh api`, which the script gives the same header; the output keeps no header of theirs.

The steps below are those of the scripts, which the output follows.

- **The operator**, with their own `gh` login on the Mac, ran `probe.sh`, which the session wrote. With that login the script added a workflow to `main`, moved `main` on past it, deleted the branches of the first round and removed it all at the end. The App may not add the workflow: it holds no Workflows permission (GH-11). Before it wrote anything the script read an empty list of rules for `main`, and for `probe/p356-a-update` (GH-22).
- **The scratch App** made its steps through `app.py`, which `probe.sh` sent on standard input to `python3 -I` in the development VM `sf-dev` through `limactl shell`, once for each step. The VM mounts nothing of the Mac, and the operator's token did not enter it. Each step minted an installation token of App 5926866 from the key at `/etc/sf/app-key.pem` (GH-11a, DEV-4), restricted to the scratch repository, and revoked it at its end. The answer of each mint named that repository alone and the seven permissions of 5.7, with no `workflows`. The pushes went with `git push --porcelain` over HTTPS, from a bare repository in a temporary directory of the VM, with the App's bot as author and committer.
- **Whether GitHub took a step** was read from the ref afterwards, with `GET /git/ref/heads/…`: taken where the branch was at the commit that was sent.

The scripts and the responses are on the branch `prototype/workflow-push-probe`, in `crates/factory-github/prototype/workflow-push/`, as throwaway code. Each response is one JSON line. The script checked that no token, nor the basic credential that git sends, is in them.

### The commits

| Commit | What it is |
|---|---|
| M0, 26e8b0f | The head of `main` before the run |
| W, 8ade574 | The operator's, on M0: adds `.github/workflows/p356-probe.yml`, a workflow that runs on `workflow_dispatch` alone |
| X, 65f6fcf | The operator's, on W: adds `p356/main-b.txt` |

The App created eight work branches `probe/p356-<round>-<way>` at M0 with `POST /git/refs` (201 each), and pushed to each one commit of its own that adds `p356/<round>-<way>.txt` (each push exit 0). None of them holds W. The create carried `X-Accepted-GitHub-Permissions: contents=write; contents=write,workflows=write`.

Each round made its steps in the order of the table below, each on a branch of its own; the create made the fifth branch of the round, `probe/p356-<round>-create`. Round A was made with `main` at W, which was at its start the head of `main` and of no other branch; from its second step on, the reset by a push with a lease had put `probe/p356-a-lease` at W too. The script then deleted the five branches of round A (204 each) and committed X. Its read of the branches of the repository, with `gh api --paginate`, found none whose head was W; the output keeps the names that the read found and not the pages. Round B was made with `main` at X, on the branches of round B.

### Answer

**GitHub took every step, in both rounds.**

| Step | Round A: to W, the head of `main` | Round B: to X, W the head of no branch |
|---|---|---|
| The update commit of 12.4, pushed as a fast-forward: parents (the branch's head, the default-branch head), the tree of `git merge-tree --write-tree` | Taken: 00b7585 | Taken: 70ea95e |
| The reset of 7.6 as a push with `--force-with-lease` on the branch's head | Taken, `(forced update)` | Taken, `(forced update)` |
| The reset of 7.6 as `PATCH /git/refs/heads/…` with `force: true` | 200 | 200 |
| A new ref at the default-branch head with `POST /git/refs` (8.2) | 201 | 201 |
| `POST /merges` of the default-branch head into the branch, for comparison with P-5 | 201: c3a4286, parents (the branch's head, W) | 201: 95f5d55, parents (the branch's head, X) |

Each update commit adds `.github/workflows/p356-probe.yml` to the tree of its first parent, as `git diff-tree` read it before the push: the change of the workflow came with the merge, in both rounds, and X's file in round B. Git printed no line from the remote for either push; each porcelain line was the ref with its old and new head, and `Done`. The `PATCH` carried `X-Accepted-GitHub-Permissions: contents=write; contents=write,workflows=write`, as the create did, and `POST /merges` `contents=write`.

P-5 saw the App refused a ref at a commit of its own that added a workflow and that no branch held at its head. Round B was made so that W was in that place, and it changed nothing: the ref that a step set was never at W, and no step of either round was refused. P-5 left one reading of its cases: that GitHub lets the App set a ref to a commit when each file under `.github/workflows/` of the commit's tree is, at that path and with that content, in the tree at the head of an existing branch, or at the ref's own old head. Every step here fits it: the tree of each update commit, of each merge and of each reset holds the workflows of the head of `main`, and nothing else under that directory. That this is why GitHub took them is an **(inference)**: nothing was run to tell the reading from another.

### What the factory makes of it

- **A base update after a workflow was added on the default branch goes through.** The update commit's tree holds the default branch's workflows wherever the work branch changed none, which the integrity check holds a candidate to (11.3). Step 5 of 12.4 handled a refusal that was not seen. It keeps that handling, for a refusal in a case that was not tried, and no longer says that the refusal is expected.
- **A reset after a workflow was added goes through,** in each of the two ways that GH-22 names for a force-update, and the create of 8.2 at that head too.

### What changed in the spec

1. The row of P-20 in 23.2 carries this answer.
2. GH-11 adds the three steps to what GitHub accepted from the App, and says that a workflow changed or removed on the default branch was not tried.
3. Step 5 of 12.4 says, citing GH-11, that a workflow the default branch added does not make GitHub refuse the push, and keeps its handling of a refusal, with the line that git prints for one (P-5).
4. 7.6 says, citing GH-11, that it does not make GitHub refuse the force-update of a reset either.

No rule's outcome changed.

### After

The script deleted the five branches of round B, the four of step 0 and `probe/p356-b-create` (204 each), and removed the workflow and `p356/main-b.txt` from `main` (200 each). Its reads after were the same as those before on the rules of `main` (an empty list), the list of workflows, `.github/workflows` of `main` (`ci.yml` alone) and the root of `main`. No branch `probe/p356-*` was left. The commits of the run stay in the history of `main`.

### Open

- The default branch changing a workflow again between the fetch of its head and the push of the update commit, so that the update's tree holds workflows that no branch has at its head. The reading above would have GitHub refuse that push. The conflict case of 12.4, whose candidate an implementer round makes, was not tried either: every update here merged clean.
- A changed or removed workflow on the default branch: W added one.
- A work branch that changed a workflow of its own, which the integrity check fails, also in a `type:ci` issue (11.3).
- The factory's App. Every answer here is the scratch App's, which holds the same permissions (5.7).
