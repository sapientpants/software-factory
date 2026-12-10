# 23 - M1b's exit check

Recorded 2026-12-09. Resolves issue #270: M1b's exit criterion (22), five real issues on this repository merged by the operator from factory pull requests, run from the installed `v0.2.0` (BOOT-3, #269), with the ruleset of 20.3 created beside that of DEV-8, and the first measurement of rounds, spend and session limits that ORCH-10 and section 14 name.

Method: a session wrote the steps, the script and the ruleset of section 5, and ran none of the steps on the server and none of the writes to the rulesets. At the operator's request it also wrote the five issues, which #270 gives to the operator: it created them with the operator's `gh` login and no label. The operator read each, applied `state:ready`, ran each step, reviewed and merged each pull request, and brought back the output. Section 6 holds that output, with the lines that name a coverage file cut (section 4). No line of it holds a value of the subscription token or of the App's key: a search of every file for `sk-ant-` and for a PEM private-key header found nothing.

## 1. Answer

| Criterion of #270 | Observed |
|---|---|
| Once the factory has reported its three check runs on this repository, the ruleset of 20.3 is created beside that of DEV-8, which stays as it is, and `sf doctor` reports the mode `enforced` (4.1, DEP-5) | The ruleset `factory`, id 29142734, created at 21:28:21Z with the operator's credential, after the five runs and not after the first (section 4). Read back through `GET /repos/{o}/{r}/rules/branches/main`: its `pull_request` rule with one approval, stale approvals dismissed, the approval of the last push and code-owner review; `required_status_checks` with `factory/integrity`, `factory/verify` and `factory/review` from App 6124145 and `check (x86-64)` and `check (arm64)` from App 15368, not strict; `non_fast_forward`; `deletion`. The ruleset `main`, 27671324, lists the rules it held before. `sf doctor` then reported `enforcement mode: enforced (bypass list unverified)`, the most that `v0.2.0` reports (DEP-4) |
| Five issues that the operator approved are merged from factory pull requests, each run by `sf run` from the installed build and finished in `done` | #298 to #302, merged from #303 to #307, each run by `/opt/sf/current/sf` 0.2.0 as the factory's user, and each `runs` row at `done` (section 6, `record`) |
| The rounds, the spend and the session limits of the five runs are recorded, as the first measurement that ORCH-10 and section 14 name | Section 3 |
| Every row of 23.2 with the mark of M1b has its answer in `docs/research/probes.md` | P-28, P-43, P-44 and P-51 each have their section there from earlier work. None of the five runs observed more of them. P-44 stays answered in part: the view of someone logged in, which `.gitattributes` the page obeys and the limits of a whole pull request are not observed |
| `AGENTS.md` says that M1b is done; the pull request that records this closes the issue, and M2 is cut (BOOT-1a) | This pull request. M2 is cut after its merge, as M1b was after M1a's (#252) |

## 2. The runs

All five ran on the server on 2026-12-09, one after another, each started detached from the ssh session and followed from its log. Each claim held the mode `factory_enforced`, since the ruleset of 20.3 came after the last of them.

| Issue | Change | Pull request | Claim → ready | CI wait | Merged | Finished |
|---|---|---|---|---|---|---|
| #298 | `sf run --help`: the wait at `ci` and the outcomes that exit with 0 | #303, +6 −4 | 19:07:45Z → 19:27:45Z | 24 polls | 19:31:53Z | 19:32:11Z |
| #299 | `sf doctor --help`: the checks of M1a and M1b | #304, +7 −4 | 19:32:59Z → 19:52:22Z | 23 polls | 19:52:35Z | 19:56:25Z |
| #300 | The summary of the module `run` | #305, +5 −2 | 20:10:07Z → 20:31:36Z | 27 polls | 20:31:49Z | 21:27:44Z |
| #301 | `AGENTS.md`: the checks of the DEV-2 set | #306, +1 −1 | 20:37:00Z → 20:54:28Z | 20 polls | 20:54:38Z | 20:55:17Z |
| #302 | A `README.md` | #307, +9 −0 | 21:01:30Z → 21:18:47Z | 20 polls | 21:18:56Z | 21:21:15Z |

- **The pipeline.** Each run made one implementer session, one capture, one integrity check and one verify, published a draft pull request with the three factory checks, waited at `ci` until both required checks were `success`, made `ready` and stood at `human_review`. A later `sf run` after the merge finished it: the branch deleted and the run in `done` (ORCH-9, 12.3). For #298 the operator ran `sf run` once between the two, which made the test-merge and reported the run waiting for the human's merge.
- **The checks.** On every head `factory/integrity` was `neutral`, `factory/verify` `success` and `factory/review` `skipped`; `check (x86-64)` and `check (arm64)` `success`.
- **The integrity flags.** Every candidate was flagged under `protected path` and `binary`: the change itself under `crates/**` or `AGENTS.md` and the instruction set, and some 44 coverage files under `crates/**` (section 4). Each pull request carried `factory:protected-change`.
- **The sessions' work.** Each session's summary says what it changed and that its stop condition did not apply, and each ran `cargo xtask check`, which reported the sandbox step as not run in a worker (DEV-11).

## 3. The measurement

**Rounds (ORCH-10).** None. Every counter of every run is 0: `verify`, `ci`, `human` and `merge_conflict`, and `size_strikes`. No run returned to `implement` and none stopped: the store holds no event of a limit, a return or a failure. No review requested changes.

**Spend (BUD-4).** One `implement` session per run, `claude-opus-5-5` at effort `medium`, priced at the API-equivalent rates of the price table:

| Issue | Minutes | Model calls | Spend | Input | Output | Cache read | Cache write |
|---|---|---|---|---|---|---|---|
| #298 | 4.6 | 7 | $0.362267 | 14 | 2,300 | 161,934 | 35,478 |
| #299 | 4.5 | 5 | $0.125886 | 10 | 1,860 | 95,989 | 8,681 |
| #300 | 4.6 | 7 | $0.189463 | 14 | 3,103 | 144,094 | 12,316 |
| #301 | 4.2 | 5 | $0.133698 | 10 | 1,880 | 96,730 | 9,589 |
| #302 | 4.2 | 4 | $0.175256 | 8 | 1,600 | 66,521 | 16,240 |

The five issues spent $0.99 in all. A model call is a row of `spend` of the kind `call`: a call of the main loop, which BUD-6 counts as a turn, and no turn of a subagent, which the store does not count apart. Each verify took 2.0 to 2.1 minutes, and each capture under a second.

**Session limits (section 14, BUD-7).** The operator configuration holds no `[limits.session]`, so the defaults applied: 200 turns, 90 minutes and $20 for an `implement` session. The largest values were 7 model calls, 4.6 minutes and $0.36: 3.5 % of the turns, 5 % of the wall clock and 1.8 % of the spend, and no limit was reached. The five changes were documentation of 1 to 10 lines each, so the measurement says what such a change costs and nothing of a larger one; the values of D-22 keep their mark.

## 4. What happened on the way

- **216 coverage files reached `main`.** Each session ran `cargo xtask check` in its workspace, as `AGENTS.md` asks. The coverage step's instrumented `sf` binary, started by the tests through `factory-proc`, which clears the environment of what it starts, wrote `default_%m_%p.profraw` into the directory of each crate. Capture lists untracked paths with the workspace's own `.gitignore` alone (9.4), which ignored `/target` and nothing more, so each candidate held some 44 of them, 41 MiB over the five. The integrity check flagged each under `protected path` and `binary`, and the pull request bodies listed them; a flag decides no merge (VAL-3). The size budget did not count them, since a binary file has no changed lines. #308 and its pull request #309 removed the files, ignored `*.profraw` and made the coverage step remove what its run leaves (DEV-2a). They stay in the history of `main`.
- **The reviews.** #304 to #307 were merged 9 to 13 seconds after `sf run` reported them ready for review, and #303 four minutes after. The coverage files were in each pull request's diff and in its integrity listing.
- **The ruleset came after the runs.** The steps handed over placed it after the first run, once its pull request showed the three factory checks. It was created after the fifth, so no run claimed in `enforced (bypass list unverified)`; `sf doctor` alone reports that mode.
- **#300 was finished last.** Its `sf run` after the merge was left out, and the run stood at `human_review` for 56 minutes after its pull request was merged. The runs of #301 and #302 each named it at their start as not terminal (ORCH-12). The `sf run` at 21:27:38Z found the merge and finished it.
- **The first pull request of the operator's under 20.3.** #309, which a session wrote with the operator's `gh` login, was blocked with `REVIEW_REQUIRED` once both checks were green. GitHub refuses an author's approval of their own pull request, so no account could give the approval the ruleset asks. The operator merged it through the repository-admin bypass of 20.3, which does not reach the checks of DEV-8. A factory pull request is the App's: the operator's approval of #303 to #307 counted.
- **Commands with placeholders.** Two commands of the hand-over held a placeholder, `<time>` and `PASTE`, which the shell read as a redirection and as a path; the bundle was copied once the real path was in them. The first bundle was removed on the server.

## 5. The script and the ruleset

The operator copied the script to `/srv/sf/m1b-exit/` on the server, owned by `sf` with mode 0750, and ran its steps as the header says. `ruleset` and `rules` ran on the Mac with the operator's own `gh` login.

```sh
#!/usr/bin/env bash
# M1b's exit check (#270): the steps the operator runs. Nothing here writes
# to the store; `run` is the only step that starts work.
#
# On the server, as the factory's user:
#   sudo -u sf -H bash m1b-exit.sh doctor          # CLI-1, enforcement mode
#   sudo -u sf -H bash m1b-exit.sh run <n>         # one `sf run` on issue #n
#   sudo -u sf -H bash m1b-exit.sh start <n>       # the same, detached
#   sudo -u sf -H bash m1b-exit.sh follow <n>      # its log, until it ends
#   sudo -u sf -H bash m1b-exit.sh record          # rounds, spend, sessions
#   sudo bash m1b-exit.sh bundle                   # root: the outputs, as a tarball
# Each server step also writes its output under /srv/sf/m1b-exit.
# On the Mac, with the operator's own gh login:
#   bash m1b-exit.sh ruleset <ruleset-20.3.json>   # create the ruleset of 20.3
#   bash m1b-exit.sh rules                         # read back the rules of main
set -u -o pipefail

repo=sapientpants/software-factory
sf=/opt/sf/current/sf
store=/srv/sf/data/store.db
out=/srv/sf/m1b-exit

say() { printf '\n== %s\n' "$*"; }
fail() { echo "m1b-exit: $*" >&2; exit 1; }
stamp() { date -u +%Y%m%dT%H%M%SZ; }
keep() { mkdir -p "$out"; exec > >(tee "$out/$1-$(stamp).out") 2>&1; }
as_sf() { test "$(id -un)" = sf || fail "$1 runs as the factory's user"; }

sql() {
  # Read-only. sqlite3 where it is there; Python's module otherwise.
  if command -v sqlite3 >/dev/null; then
    sqlite3 -header -column "file:$store?mode=ro" "$1"
  else
    python3 -I - "$store" "$1" <<'PY'
import sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
cur = db.execute(sys.argv[2])
print("\t".join(d[0] for d in cur.description))
for row in cur:
    print("\t".join("" if v is None else str(v) for v in row))
PY
  fi
}

case "${1:-}" in
doctor)
  as_sf doctor
  keep doctor
  say "sf --version"; "$sf" --version
  say "sf doctor"; "$sf" doctor
  ;;
run)
  as_sf run
  n=${2:?issue number}
  mkdir -p "$out"
  log="$out/run-$n-$(stamp).log"
  say "sf run $repo#$n -> $log"
  date -u +"start %FT%TZ" | tee "$log"
  "$sf" run "$repo#$n" 2>&1 | tee -a "$log"
  status=${PIPESTATUS[0]}
  date -u +"end %FT%TZ exit $status" | tee -a "$log"
  exit "$status"
  ;;
start)
  # `run`, detached from the ssh session, so that a dropped connection
  # does not end it. Its output goes to the log alone; `follow` shows it.
  as_sf start
  n=${2:?issue number}
  mkdir -p "$out"
  setsid nohup bash "$0" run "$n" >/dev/null 2>&1 </dev/null &
  sleep 2
  log=$(ls -t "$out"/run-"$n"-*.log 2>/dev/null | head -1)
  test -n "$log" || fail "no log of issue $n yet"
  echo "started: $log"
  ;;
follow)
  # The newest log of issue <n>, from its start, until its `end` line.
  as_sf follow
  n=${2:?issue number}
  log=$(ls -t "$out"/run-"$n"-*.log 2>/dev/null | head -1)
  test -n "$log" || fail "no log of issue $n"
  tail -n +1 -f "$log" & tailer=$!
  until grep -q '^end .* exit ' "$log"; do sleep 5; done
  sleep 1; kill "$tailer"
  ;;
record)
  as_sf record
  keep record
  test -f "$store" || fail "no store at $store"
  say "runs"
  sql "SELECT issue, status, stage, attempt, enforcement_mode AS mode,
              pull_request AS pr, rounds_verify AS r_verify, rounds_ci AS r_ci,
              rounds_human AS r_human, rounds_merge_conflict AS r_conflict,
              size_strikes, spend_micro_usd / 1e6 AS usd,
              spend_input_tokens AS in_tok, spend_output_tokens AS out_tok,
              spend_cache_read_tokens AS cache_r, spend_cache_write_tokens AS cache_w,
              datetime(claimed_at / 1000, 'unixepoch') AS claimed
         FROM runs ORDER BY claimed_at"
  say "sessions and other activities"
  sql "SELECT r.issue, a.seq, a.kind, a.model, a.state, a.outcome,
              round((a.ended_at - a.started_at) / 60000.0, 1) AS minutes,
              (SELECT count(*) FROM spend s WHERE s.run_id = a.run_id
                 AND s.activity_seq = a.seq AND s.kind = 'call') AS model_calls,
              a.micro_usd / 1e6 AS usd
         FROM activities a JOIN runs r ON r.run_id = a.run_id
        ORDER BY r.claimed_at, a.seq"
  say "events of each run, by kind"
  sql "SELECT r.issue, e.kind, count(*) AS n
         FROM events e JOIN runs r ON r.run_id = e.run_id
        GROUP BY r.issue, e.kind ORDER BY r.issue, min(e.seq)"
  say "events that name a limit, a return or a failure"
  sql "SELECT r.issue, e.seq, datetime(e.at / 1000, 'unixepoch') AS at, e.kind, e.detail
         FROM events e JOIN runs r ON r.run_id = e.run_id
        WHERE e.kind LIKE '%limit%' OR e.kind LIKE '%return%' OR e.kind LIKE '%fail%'
        ORDER BY e.seq"
  say "session limits in force"
  sed -n '/^\[limits.session\]/,/^\[/p' /srv/sf/.config/sf/config.toml
  ;;
bundle)
  test "$(id -u)" = 0 || fail "bundle runs as root"
  test -d "$out" || fail "nothing under $out"
  to=/tmp/m1b-exit-$(stamp).tar.gz
  tar -C "$(dirname "$out")" -czf "$to" "$(basename "$out")"
  chown "${SUDO_USER:-root}" "$to"
  tar -tzf "$to"
  echo "bundle: $to"
  ;;
ruleset)
  file=${2:?ruleset JSON}
  say "rulesets before"
  gh api "repos/$repo/rulesets" --jq '.[] | "\(.id)\t\(.name)\t\(.enforcement)"'
  say "create"
  gh api -X POST "repos/$repo/rulesets" --input "$file" --jq '"\(.id)\t\(.name)\t\(.enforcement)\t\(.updated_at)"'
  ;;
rules)
  say "rules of main, by ruleset"
  gh api "repos/$repo/rules/branches/main?per_page=100" \
    --jq '.[] | "\(.ruleset_id)\t\(.type)\t\(.parameters // {} | tostring)"'
  ;;
*)
  sed -n '2,15p' "$0"; exit 2
  ;;
esac
```

The ruleset, as `ruleset` posted it to `POST /repos/{o}/{r}/rulesets`:

```json
{
  "name": "factory",
  "target": "branch",
  "enforcement": "active",
  "conditions": { "ref_name": { "include": ["~DEFAULT_BRANCH"], "exclude": [] } },
  "bypass_actors": [
    { "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "pull_request" }
  ],
  "rules": [
    { "type": "pull_request", "parameters": {
        "required_approving_review_count": 1,
        "dismiss_stale_reviews_on_push": true,
        "require_last_push_approval": true,
        "require_code_owner_review": true,
        "required_review_thread_resolution": false } },
    { "type": "required_status_checks", "parameters": {
        "strict_required_status_checks_policy": false,
        "required_status_checks": [
          { "context": "factory/integrity", "integration_id": 6124145 },
          { "context": "factory/verify",    "integration_id": 6124145 },
          { "context": "factory/review",    "integration_id": 6124145 },
          { "context": "check (x86-64)",    "integration_id": 15368 },
          { "context": "check (arm64)",     "integration_id": 15368 } ] } },
    { "type": "non_fast_forward" },
    { "type": "deletion" }
  ]
}
```

## 6. Output

### `doctor`, as the factory's user, before the ruleset

The last line only; the 21 lines before it are those of the run after the ruleset, with the policy at `7682b98`.

```text
ok    sapientpants/software-factory: enforcement mode: factory-enforced: no `pull_request` rule asks for one approval or more, dismisses stale approvals, asks for the approval of the last push and for code-owner review; no `required_status_checks` rule requires `factory/integrity`, `factory/verify` and `factory/review` from App 6124145, `check (x86-64)` from App 15368 and `check (arm64)` from App 15368
```

### `run 298`, `run-298-20261209T190745Z.log`

```text
start 2026-12-09T19:07:45Z
sf run: capture of run 01a25c34-7833-7d14-9941-49d14cd00622 of sapientpants/software-factory#298 built the candidate 7d504fb2412ba69ec7573826152e5f9916078f71 (stage execution 1), journalled before any push (8.5).
sf run: the integrity check of the candidate 7d504fb2412ba69ec7573826152e5f9916078f71 of run 01a25c34-7833-7d14-9941-49d14cd00622 flagged it, which the pull request shows (VAL-3).
  flagged by the rule `protected path`:
    crates/** (45)
    [18 lines that name a `*.profraw` path cut]
    crates/factory-cli/src/main.rs (crates/**)
    [26 lines that name a `*.profraw` path cut]
  flagged by the rule `binary`:
    [44 lines that name a `*.profraw` path cut]
sf run: verify of the candidate 7d504fb2412ba69ec7573826152e5f9916078f71 of run 01a25c34-7833-7d14-9941-49d14cd00622 passed: 4 commands on its export (stage execution 2).
  tree: a3fcad8bf5242f218acff2208431ebe25412e431
  export: /srv/sf/data/runs/01a25c34-7833-7d14-9941-49d14cd00622/exec/2/export
  passed: cargo fmt --all --check
  passed: cargo clippy --workspace --all-targets --locked -- -D warnings
  passed: cargo nextest run --workspace --locked
  passed: cargo test --doc --workspace --locked
  summary: Rewrote the doc comment of `Command::Run` in `crates/factory-cli/src/main.rs`, which clap shows as `sf run --help`. It now says that once the head is published, `sf run` waits in the foreground at `ci` for the head\'s required checks (ORCH-12). It exits with 0 in three cases: the run enters `human_review`, the run waits in `human_review` for the human\'s merge, or `sf run` finishes or cancels the run (ORCH-9). Every other outcome exits with a failure. The old line saying it exits with 0 once the draft pull request is published is gone. Before writing this I checked `Report::succeeded` against CLI-3 and ORCH-12, and they agree, so the stop condition did not apply. `cargo xtask check` passed.
  session: 453ff905-5602-439a-a497-2cb0fd77e364 (stage execution 0)
  events: /srv/sf/data/runs/01a25c34-7833-7d14-9941-49d14cd00622/events.jsonl
  stderr: /srv/sf/data/runs/01a25c34-7833-7d14-9941-49d14cd00622/logs/0-implement.stderr.log
  denied requests: 0 (the log is /srv/sf/data/runs/01a25c34-7833-7d14-9941-49d14cd00622/logs/denied.jsonl)
sf run: run 01a25c34-7833-7d14-9941-49d14cd00622 of sapientpants/software-factory#298 is published: the candidate is pushed to `factory/issue-298`, and the draft pull request #303 is created (9.4).
  pull request: https://github.com/sapientpants/software-factory/pull/303
  head: 7d504fb2412ba69ec7573826152e5f9916078f71
sf run: the required checks of 7d504fb2412ba69ec7573826152e5f9916078f71 after 24 poll(s) (VAL-8):
  - `check (x86-64)` of the App 15368: satisfied, `success`
  - `check (arm64)` of the App 15368: satisfied, `success`
Every required check is satisfied (VAL-8), the pull request is ready for review, its issue carries `state:in-review`, and review is requested from sapientpants (VAL-14, 7.2, 4.2). `sf run` waits for no review: run it again once the pull request is reviewed or merged (ORCH-12). The run stands at the stage `human_review`.
end 2026-12-09T19:27:45Z exit 0
```

### `run 298`, `run-298-20261209T193013Z.log`

```text
start 2026-12-09T19:30:13Z
sf run: run 01a25c34-7833-7d14-9941-49d14cd00622 of sapientpants/software-factory#298 waits in `human_review`: the pull request #303 is ready for review and not merged, and its test-merge into 7682b984a750b595a4ba411ea1f8fef4cbe2c2fd is clean (12.3). The human merges it; run `sf run` again once it is merged, which finishes the run (ORCH-12).
  pull request: https://github.com/sapientpants/software-factory/pull/303
  head: 7d504fb2412ba69ec7573826152e5f9916078f71
end 2026-12-09T19:30:18Z exit 0
```

### `run 298`, `run-298-20261209T193205Z.log`

```text
start 2026-12-09T19:32:05Z
sf run: the pull request #303 of run 01a25c34-7833-7d14-9941-49d14cd00622 of sapientpants/software-factory#298 is merged, and the run is done (7.7, ORCH-9).
  merged head: 7d504fb2412ba69ec7573826152e5f9916078f71
  deleted: the branch `factory/issue-298` (12.3, 18.2)
end 2026-12-09T19:32:11Z exit 0
```

### `run 299`, `run-299-20261209T193259Z.log`

```text
start 2026-12-09T19:32:59Z
sf run: capture of run 01a25c4b-92ef-7c47-b51b-b8dd91575535 of sapientpants/software-factory#299 built the candidate cac52d296787c60d0a0610d3673892a943c0b18e (stage execution 1), journalled before any push (8.5).
sf run: the integrity check of the candidate cac52d296787c60d0a0610d3673892a943c0b18e of run 01a25c4b-92ef-7c47-b51b-b8dd91575535 flagged it, which the pull request shows (VAL-3).
  flagged by the rule `protected path`:
    crates/** (45)
    [18 lines that name a `*.profraw` path cut]
    crates/factory-cli/src/main.rs (crates/**)
    [26 lines that name a `*.profraw` path cut]
  flagged by the rule `binary`:
    [43 lines that name a `*.profraw` path cut]
sf run: verify of the candidate cac52d296787c60d0a0610d3673892a943c0b18e of run 01a25c4b-92ef-7c47-b51b-b8dd91575535 passed: 4 commands on its export (stage execution 2).
  tree: a7064421485c51db1307899078e25eab13cf3216
  export: /srv/sf/data/runs/01a25c4b-92ef-7c47-b51b-b8dd91575535/exec/2/export
  passed: cargo fmt --all --check
  passed: cargo clippy --workspace --all-targets --locked -- -D warnings
  passed: cargo nextest run --workspace --locked
  passed: cargo test --doc --workspace --locked
  summary: I rewrote the doc comment of `Command::Doctor` in `crates/factory-cli/src/main.rs`, which clap shows as the `sf doctor --help` text. It now names every check that the module documentation of `factory_daemon::doctor` lists: the operator configuration, the credential files and the subscription token\'s length, git, bubblewrap, user namespaces, a sandbox instance, the agent CLI with its tested-range version and its flags, the App\'s permissions and those of its installation, and for each repository the policy, the toolchain, the check tools, the price-table row and the enforcement mode. It still says the command exits with 0 only where every check passes (CLI-1). The module documentation matches the checks that `doctor::main` makes, so the stop condition did not apply. `cargo xtask check` passed, except one step it reported as not run in the sandbox.
  session: f5ef5c79-2aae-4561-bd30-e5c8e93c2e87 (stage execution 0)
  events: /srv/sf/data/runs/01a25c4b-92ef-7c47-b51b-b8dd91575535/events.jsonl
  stderr: /srv/sf/data/runs/01a25c4b-92ef-7c47-b51b-b8dd91575535/logs/0-implement.stderr.log
  denied requests: 0 (the log is /srv/sf/data/runs/01a25c4b-92ef-7c47-b51b-b8dd91575535/logs/denied.jsonl)
sf run: run 01a25c4b-92ef-7c47-b51b-b8dd91575535 of sapientpants/software-factory#299 is published: the candidate is pushed to `factory/issue-299`, and the draft pull request #304 is created (9.4).
  pull request: https://github.com/sapientpants/software-factory/pull/304
  head: cac52d296787c60d0a0610d3673892a943c0b18e
sf run: the required checks of cac52d296787c60d0a0610d3673892a943c0b18e after 23 poll(s) (VAL-8):
  - `check (x86-64)` of the App 15368: satisfied, `success`
  - `check (arm64)` of the App 15368: satisfied, `success`
Every required check is satisfied (VAL-8), the pull request is ready for review, its issue carries `state:in-review`, and review is requested from sapientpants (VAL-14, 7.2, 4.2). `sf run` waits for no review: run it again once the pull request is reviewed or merged (ORCH-12). The run stands at the stage `human_review`.
end 2026-12-09T19:52:22Z exit 0
```

### `run 299`, `run-299-20261209T195619Z.log`

```text
start 2026-12-09T19:56:19Z
sf run: the pull request #304 of run 01a25c4b-92ef-7c47-b51b-b8dd91575535 of sapientpants/software-factory#299 is merged, and the run is done (7.7, ORCH-9).
  merged head: cac52d296787c60d0a0610d3673892a943c0b18e
  deleted: the branch `factory/issue-299` (12.3, 18.2)
end 2026-12-09T19:56:25Z exit 0
```

### `run 300`, `run-300-20261209T201007Z.log`

```text
start 2026-12-09T20:10:07Z
sf run: capture of run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of sapientpants/software-factory#300 built the candidate 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7 (stage execution 1), journalled before any push (8.5).
sf run: the integrity check of the candidate 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7 of run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 flagged it, which the pull request shows (VAL-3).
  flagged by the rule `protected path`:
    crates/** (44)
    [24 lines that name a `*.profraw` path cut]
    crates/factory-daemon/src/run.rs (crates/**)
    [19 lines that name a `*.profraw` path cut]
  flagged by the rule `binary`:
    [43 lines that name a `*.profraw` path cut]
sf run: verify of the candidate 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7 of run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 passed: 4 commands on its export (stage execution 2).
  tree: 763e4585db9958420e61a58b0238756243dfc051
  export: /srv/sf/data/runs/01a25c6d-92b0-71b1-8d00-31f0a20828f6/exec/2/export
  passed: cargo fmt --all --check
  passed: cargo clippy --workspace --all-targets --locked -- -D warnings
  passed: cargo nextest run --workspace --locked
  passed: cargo test --doc --workspace --locked
  summary: I rewrote the opening paragraph of the module documentation of `factory_daemon::run` (`crates/factory-daemon/src/run.rs`, lines 1–7). It still names the start of ORCH-8, the claim with its status comment, M1a\'s stages to `publish` and the wait at `ci`. It now also names the stage `ready` (7.3), the wait at `human_review` with the test-merge of 12.3 and the return of a review that requests changes (ORCH-10), and the finish in `done` of a run whose pull request is merged (ORCH-9). No other paragraph and no code was changed. `cargo doc --workspace --no-deps --locked` passed with `RUSTDOCFLAGS=-D warnings`, and `cargo xtask check` passed, apart from one step that the sandbox does not run.
  session: 99d2bd70-4f5b-442c-b83a-bee2192f2064 (stage execution 0)
  events: /srv/sf/data/runs/01a25c6d-92b0-71b1-8d00-31f0a20828f6/events.jsonl
  stderr: /srv/sf/data/runs/01a25c6d-92b0-71b1-8d00-31f0a20828f6/logs/0-implement.stderr.log
  denied requests: 0 (the log is /srv/sf/data/runs/01a25c6d-92b0-71b1-8d00-31f0a20828f6/logs/denied.jsonl)
sf run: run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of sapientpants/software-factory#300 is published: the candidate is pushed to `factory/issue-300`, and the draft pull request #305 is created (9.4).
  pull request: https://github.com/sapientpants/software-factory/pull/305
  head: 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7
sf run: the required checks of 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7 after 27 poll(s) (VAL-8):
  - `check (x86-64)` of the App 15368: satisfied, `success`
  - `check (arm64)` of the App 15368: satisfied, `success`
Every required check is satisfied (VAL-8), the pull request is ready for review, its issue carries `state:in-review`, and review is requested from sapientpants (VAL-14, 7.2, 4.2). `sf run` waits for no review: run it again once the pull request is reviewed or merged (ORCH-12). The run stands at the stage `human_review`.
end 2026-12-09T20:31:36Z exit 0
```

### `run 300`, `run-300-20261209T212738Z.log`

```text
start 2026-12-09T21:27:38Z
sf run: the pull request #305 of run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of sapientpants/software-factory#300 is merged, and the run is done (7.7, ORCH-9).
  merged head: 159c7350df2e78f74d5d2f2d073cbf89ad1a92c7
  deleted: the branch `factory/issue-300` (12.3, 18.2)
end 2026-12-09T21:27:44Z exit 0
```

### `run 301`, `run-301-20261209T203700Z.log`

```text
start 2026-12-09T20:37:00Z
sf run: run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of issue #300 of repository 1463276662 is not terminal; its stage is `human_review`
sf run: capture of run 01a25c86-2e17-7fd7-adef-548c7e5415c9 of sapientpants/software-factory#301 built the candidate c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd (stage execution 1), journalled before any push (8.5).
sf run: the integrity check of the candidate c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd of run 01a25c86-2e17-7fd7-adef-548c7e5415c9 flagged it, which the pull request shows (VAL-3).
  flagged by the rule `protected path`:
    AGENTS.md (1)
    [instruction-set] (1)
    crates/** (44)
    AGENTS.md (AGENTS.md)
    AGENTS.md ([instruction-set])
    [44 lines that name a `*.profraw` path cut]
  flagged by the rule `binary`:
    [43 lines that name a `*.profraw` path cut]
sf run: verify of the candidate c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd of run 01a25c86-2e17-7fd7-adef-548c7e5415c9 passed: 4 commands on its export (stage execution 2).
  tree: 1853c8858f2a4698e786ba7c74abf690dac9c6ab
  export: /srv/sf/data/runs/01a25c86-2e17-7fd7-adef-548c7e5415c9/exec/2/export
  passed: cargo fmt --all --check
  passed: cargo clippy --workspace --all-targets --locked -- -D warnings
  passed: cargo nextest run --workspace --locked
  passed: cargo test --doc --workspace --locked
  summary: I changed the first bullet of \"How work is done here\" in `AGENTS.md`. It now says that `cargo xtask check` \"runs the checks of the SPEC 19.5 set (DEV-2)\", without \"that are built\", and I removed the sentence \"The rest of that set is still M0 work; add each here when it exists.\" I did not change any other text. Before editing, I compared DEV-2\'s list against `steps` in `xtask/src/check.rs`. Every check DEV-2 names is a step there: fmt, typos, links, references, deny, shear, clippy, nextest, the sandbox step, the doc tests, cargo doc, mutants and llvm-cov. The structural test runs within nextest. So the stop condition does not apply. `cargo xtask references` passes, and `cargo xtask check` passes with the sandbox step reported as not run.
  session: de6de9c0-3770-4f06-8c74-8e6c164f7885 (stage execution 0)
  events: /srv/sf/data/runs/01a25c86-2e17-7fd7-adef-548c7e5415c9/events.jsonl
  stderr: /srv/sf/data/runs/01a25c86-2e17-7fd7-adef-548c7e5415c9/logs/0-implement.stderr.log
  denied requests: 0 (the log is /srv/sf/data/runs/01a25c86-2e17-7fd7-adef-548c7e5415c9/logs/denied.jsonl)
sf run: run 01a25c86-2e17-7fd7-adef-548c7e5415c9 of sapientpants/software-factory#301 is published: the candidate is pushed to `factory/issue-301`, and the draft pull request #306 is created (9.4).
  pull request: https://github.com/sapientpants/software-factory/pull/306
  head: c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd
sf run: the required checks of c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd after 20 poll(s) (VAL-8):
  - `check (x86-64)` of the App 15368: satisfied, `success`
  - `check (arm64)` of the App 15368: satisfied, `success`
Every required check is satisfied (VAL-8), the pull request is ready for review, its issue carries `state:in-review`, and review is requested from sapientpants (VAL-14, 7.2, 4.2). `sf run` waits for no review: run it again once the pull request is reviewed or merged (ORCH-12). The run stands at the stage `human_review`.
end 2026-12-09T20:54:28Z exit 0
```

### `run 301`, `run-301-20261209T205511Z.log`

```text
start 2026-12-09T20:55:11Z
sf run: run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of issue #300 of repository 1463276662 is not terminal; its stage is `human_review`
sf run: the pull request #306 of run 01a25c86-2e17-7fd7-adef-548c7e5415c9 of sapientpants/software-factory#301 is merged, and the run is done (7.7, ORCH-9).
  merged head: c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd
  deleted: the branch `factory/issue-301` (12.3, 18.2)
end 2026-12-09T20:55:17Z exit 0
```

### `run 302`, `run-302-20261209T210130Z.log`

```text
start 2026-12-09T21:01:30Z
sf run: run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of issue #300 of repository 1463276662 is not terminal; its stage is `human_review`
sf run: capture of run 01a25c9c-9bb2-74b6-889d-b936a6105bb2 of sapientpants/software-factory#302 built the candidate 936b80511b5c5f9700165c1c786d3e50994cbd66 (stage execution 1), journalled before any push (8.5).
sf run: the integrity check of the candidate 936b80511b5c5f9700165c1c786d3e50994cbd66 of run 01a25c9c-9bb2-74b6-889d-b936a6105bb2 flagged it, which the pull request shows (VAL-3).
  flagged by the rule `protected path`:
    crates/** (44)
    [44 lines that name a `*.profraw` path cut]
  flagged by the rule `binary`:
    [43 lines that name a `*.profraw` path cut]
sf run: verify of the candidate 936b80511b5c5f9700165c1c786d3e50994cbd66 of run 01a25c9c-9bb2-74b6-889d-b936a6105bb2 passed: 4 commands on its export (stage execution 2).
  tree: c82ee90bbe727740ff5124c5fc53488c206abdcc
  export: /srv/sf/data/runs/01a25c9c-9bb2-74b6-889d-b936a6105bb2/exec/2/export
  passed: cargo fmt --all --check
  passed: cargo clippy --workspace --all-targets --locked -- -D warnings
  passed: cargo nextest run --workspace --locked
  passed: cargo test --doc --workspace --locked
  summary: Added README.md at the repository root. It has one paragraph that says what `sf` is, using the terms of GLOSSARY.md (operator, control plane, worker, work item, stage, sandbox). After it come links to SPEC.md, which it calls the single source of truth for the design and its rules, to GLOSSARY.md and to AGENTS.md. It states no requirement, cites no id and says nothing about the milestone or the state of the build. `cargo xtask links` passes, and so does `cargo xtask check`. The check reported only the sandbox step at level `process` as not run.
  session: c357ff72-5da5-4e64-a042-de887c316e6c (stage execution 0)
  events: /srv/sf/data/runs/01a25c9c-9bb2-74b6-889d-b936a6105bb2/events.jsonl
  stderr: /srv/sf/data/runs/01a25c9c-9bb2-74b6-889d-b936a6105bb2/logs/0-implement.stderr.log
  denied requests: 0 (the log is /srv/sf/data/runs/01a25c9c-9bb2-74b6-889d-b936a6105bb2/logs/denied.jsonl)
sf run: run 01a25c9c-9bb2-74b6-889d-b936a6105bb2 of sapientpants/software-factory#302 is published: the candidate is pushed to `factory/issue-302`, and the draft pull request #307 is created (9.4).
  pull request: https://github.com/sapientpants/software-factory/pull/307
  head: 936b80511b5c5f9700165c1c786d3e50994cbd66
sf run: the required checks of 936b80511b5c5f9700165c1c786d3e50994cbd66 after 20 poll(s) (VAL-8):
  - `check (x86-64)` of the App 15368: satisfied, `success`
  - `check (arm64)` of the App 15368: satisfied, `success`
Every required check is satisfied (VAL-8), the pull request is ready for review, its issue carries `state:in-review`, and review is requested from sapientpants (VAL-14, 7.2, 4.2). `sf run` waits for no review: run it again once the pull request is reviewed or merged (ORCH-12). The run stands at the stage `human_review`.
end 2026-12-09T21:18:47Z exit 0
```

### `run 302`, `run-302-20261209T212109Z.log`

```text
start 2026-12-09T21:21:09Z
sf run: run 01a25c6d-92b0-71b1-8d00-31f0a20828f6 of issue #300 of repository 1463276662 is not terminal; its stage is `human_review`
sf run: the pull request #307 of run 01a25c9c-9bb2-74b6-889d-b936a6105bb2 of sapientpants/software-factory#302 is merged, and the run is done (7.7, ORCH-9).
  merged head: 936b80511b5c5f9700165c1c786d3e50994cbd66
  deleted: the branch `factory/issue-302` (12.3, 18.2)
end 2026-12-09T21:21:15Z exit 0
```

### The rules of `main` after the ruleset, on the Mac

```text

== rules of main, by ruleset
29142734	pull_request	{"allowed_merge_methods":["merge","squash","rebase"],"dismiss_stale_reviews_on_push":true,"require_code_owner_review":true,"require_extra_approval_for_unattributed_changes":true,"require_last_push_approval":true,"required_approving_review_count":1,"required_review_thread_resolution":false,"required_reviewers":[]}
29142734	required_status_checks	{"do_not_enforce_on_create":false,"required_status_checks":[{"context":"factory/integrity","integration_id":6124145},{"context":"factory/verify","integration_id":6124145},{"context":"factory/review","integration_id":6124145},{"context":"check (x86-64)","integration_id":15368},{"context":"check (arm64)","integration_id":15368}],"strict_required_status_checks_policy":false}
29142734	non_fast_forward	{}
29142734	deletion	{}
27671324	pull_request	{"allowed_merge_methods":["merge","squash","rebase"],"dismiss_stale_reviews_on_push":false,"require_code_owner_review":false,"require_extra_approval_for_unattributed_changes":true,"require_last_push_approval":false,"required_approving_review_count":0,"required_review_thread_resolution":false,"required_reviewers":[]}
27671324	non_fast_forward	{}
27671324	deletion	{}
27671324	required_status_checks	{"do_not_enforce_on_create":false,"required_status_checks":[{"context":"check (x86-64)","integration_id":15368},{"context":"check (arm64)","integration_id":15368}],"strict_required_status_checks_policy":false}
```

### `doctor`, as the factory's user, after the ruleset

```text

== sf --version
sf 0.2.0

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
ok    sapientpants/software-factory: policy: `.factory/policy.toml` at e8ff83fed0004d158caa8f8955d685b4af3d379b is valid
ok    sapientpants/software-factory: toolchain: found at /srv/rustup/toolchains/1.100.0-x86_64-unknown-linux-gnu
ok    sapientpants/software-factory: check tool cargo-deny 0.22.1: found at /srv/tools/cargo-deny/0.22.1
ok    sapientpants/software-factory: check tool cargo-llvm-cov 0.9.2: found at /srv/tools/cargo-llvm-cov/0.9.2
ok    sapientpants/software-factory: check tool cargo-mutants 27.1.0: found at /srv/tools/cargo-mutants/27.1.0
ok    sapientpants/software-factory: check tool cargo-nextest 0.9.152: found at /srv/tools/cargo-nextest/0.9.152
ok    sapientpants/software-factory: check tool cargo-shear 1.14.1: found at /srv/tools/cargo-shear/1.14.1
ok    sapientpants/software-factory: check tool typos 1.52.2: found at /srv/tools/typos/1.52.2
ok    sapientpants/software-factory: price of implement: the price table has a row for `claude-opus-5-5`, the model of `implement`
ok    sapientpants/software-factory: enforcement mode: enforced (bypass list unverified)
```

### `record`, as the factory's user, after the last run

The section "session limits in force" is empty: the operator configuration holds no `[limits.session]`, so the defaults of section 14 applied.

```text

== runs
issue	status	stage	attempt	mode	pr	r_verify	r_ci	r_human	r_conflict	size_strikes	usd	in_tok	out_tok	cache_r	cache_w	claimed
298	done	done	1	factory_enforced	303	0	0	0	0	0	0.362267	14	2300	161934	35478	2026-12-09 19:07:52
299	done	done	1	factory_enforced	304	0	0	0	0	0	0.125886	10	1860	95989	8681	2026-12-09 19:33:06
300	done	done	1	factory_enforced	305	0	0	0	0	0	0.189463	14	3103	144094	12316	2026-12-09 20:10:14
301	done	done	1	factory_enforced	306	0	0	0	0	0	0.133698	10	1880	96730	9589	2026-12-09 20:37:07
302	done	done	1	factory_enforced	307	0	0	0	0	0	0.175257	8	1600	66521	16240	2026-12-09 21:01:37

== sessions and other activities
issue	seq	kind	model	state	outcome	minutes	model_calls	usd
298	0	implement	claude-opus-5-5	ended	succeeded	4.6	7	0.362267
298	1	capture		ended	captured:7d504fb2412ba69ec7573826152e5f9916078f71	0.0	0	0.0
298	2	verify		ended	succeeded	2.1	0	0.0
299	0	implement	claude-opus-5-5	ended	succeeded	4.5	5	0.125886
299	1	capture		ended	captured:cac52d296787c60d0a0610d3673892a943c0b18e	0.0	0	0.0
299	2	verify		ended	succeeded	2.1	0	0.0
300	0	implement	claude-opus-5-5	ended	succeeded	4.6	7	0.189463
300	1	capture		ended	captured:159c7350df2e78f74d5d2f2d073cbf89ad1a92c7	0.0	0	0.0
300	2	verify		ended	succeeded	2.0	0	0.0
301	0	implement	claude-opus-5-5	ended	succeeded	4.2	5	0.133698
301	1	capture		ended	captured:c45d9ae8201dd3d27fd0bbf5dffb934c2678d9dd	0.0	0	0.0
301	2	verify		ended	succeeded	2.0	0	0.0
302	0	implement	claude-opus-5-5	ended	succeeded	4.2	4	0.175256
302	1	capture		ended	captured:936b80511b5c5f9700165c1c786d3e50994cbd66	0.0	0	0.0
302	2	verify		ended	succeeded	2.0	0	0.0

== events of each run, by kind
issue	kind	n
298	claim	1
298	write_attempted	1
298	write_completed	24
298	activity_started	3
298	activity_spawned	2
298	usage_batch	5
298	activity_ended	3
298	integrity_checked	1
298	checks_concluded	1
298	test_merge	1
298	done	1
299	claim	1
299	write_attempted	1
299	write_completed	23
299	activity_started	3
299	activity_spawned	2
299	usage_batch	5
299	activity_ended	3
299	integrity_checked	1
299	checks_concluded	1
299	done	1
300	claim	1
300	write_attempted	1
300	write_completed	23
300	activity_started	3
300	activity_spawned	2
300	usage_batch	7
300	activity_ended	3
300	integrity_checked	1
300	checks_concluded	1
300	done	1
301	claim	1
301	write_attempted	1
301	write_completed	23
301	activity_started	3
301	activity_spawned	2
301	usage_batch	5
301	activity_ended	3
301	integrity_checked	1
301	checks_concluded	1
301	done	1
302	claim	1
302	write_attempted	1
302	write_completed	23
302	activity_started	3
302	activity_spawned	2
302	usage_batch	5
302	activity_ended	3
302	integrity_checked	1
302	checks_concluded	1
302	done	1

== events that name a limit, a return or a failure
issue	seq	at	kind	detail

== session limits in force
```
