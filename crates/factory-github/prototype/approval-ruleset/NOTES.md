# Probes P-2, P-11 and P-12 (#355): one ruleset of the scratch repository that requires an approval

Throwaway code, on a branch that is never merged. The record will be
`docs/research/probes.md`, "P-2", "P-11" and "P-12", written from what the
operator brings back, in the pull request that closes #355.

- `probes.sh` is the operator's: it runs on the Mac with their own `gh` login,
  `bash probes.sh`, against `sapientpants/sf-scratch` alone (BOOT-2). The ruleset,
  the workflow and the Actions setting take that login: the App holds neither
  Administration nor Workflows (GH-11).
- `app.py` makes the scratch App's steps. `probes.sh` sends it on standard input
  to `python3 -I -` in the development VM `sf-dev` through `limactl shell`, once
  for each step, since the VM mounts nothing of the Mac. Each run mints one
  installation token of the scratch App from `/etc/sf/app-key.pem`, restricted to
  the scratch repository, and revokes it at its end (GH-11a, DEV-4, D-38). The
  operator's token never enters the VM. The update commit of P-12 is pushed with
  `git push` over HTTPS, as the factory publishes (5.6), from a bare repository
  in a temporary directory of the VM, with the author and committer address
  that GitHub forms from the bot user's id.
- `p2-approve.yml` is the workflow that approves a pull request as
  `github-actions[bot]`. `probes.sh` puts it on `main` before the ruleset exists,
  and sets `can_approve_pull_request_reviews`, which is `false` on the scratch
  repository and without which GitHub refuses Actions an approval.
- Before anything else the script reads the rules of `main`, the list of
  rulesets, the Actions setting, the workflows and the root of `main`, and stops
  if a rule is on `main`, if the workflow, `p2-11-12/` or a branch `probe/p355-*` is
  there already, or if the default branch is not `main`: the cleanup removes
  those paths and branches, and the probes want their rule alone. Nothing that
  the scratch pull requests, commits and reviews say links to an issue: each
  names "factory issue 355" in plain text.
- The ruleset `p2-11-12-approval` targets `~DEFAULT_BRANCH` with one rule,
  `pull_request`, one approval, and no bypass actor. P-12 changes its two
  settings, `dismiss_stale_reviews_on_push` and `require_last_push_approval`,
  in turn: neither (a control), each alone, both.
- The pull requests, each on a branch `probe/p355-<tag>` with one file
  `p2-11-12/<tag>.txt`:
  - P-2: `p2-app` and `p2-actions`, opened by the operator, since an author cannot
    approve their own pull request. The one is approved by the scratch App, the
    other by the workflow. A merge by the App follows, and where GitHub refuses
    it, a merge by the operator, who is no bypass actor.
  - P-11: `p11-approved`, opened by the App and approved by the operator, then
    the call of step 3 of 12.3 by the App, with `sha`, `merge_method: "squash"`,
    `merge_action: "direct_merge"`, a title and a message with trailers (5.6).
    The request's status and the pull request are read every 3 s until it is
    merged or the request failed, at most `P11_POLL_SECS` (600). `p11-refused`,
    opened by the App with no approval, gets the same call, polled 180 s at most.
  - P-12: `p12-<setting>`, opened by the App and approved by the operator. The
    ruleset is then disabled for one commit of the operator to `main` and made
    active again, so that the default branch moves on, and the App pushes an
    update commit of 12.4: parents (head, head of `main`), the tree of
    `git merge-tree --write-tree`. The files of the pull request are read before
    and after, to show that its diff did not change. A merge by the App ends each
    setting.
  - Every read of a pull request is made by both: `mergeable_state` and the
    reviews over REST, `reviewDecision` and `mergeStateStatus` over GraphQL.
- On exit, also after a failure, the script deletes the ruleset, closes the
  pull requests on `probe/p355-*` that are still open, deletes those branches,
  removes `p2-11-12/` and the workflow from `main`, puts the Actions setting
  back, reads again what it read first and compares the two. The commits on
  `main` stay; its tree is the one before the run.
- Every response is kept under `~/probe-355/<time>/`: `op.jsonl` and
  `app.jsonl`, one JSON line per request, `op-<label>.json` and
  `app-<label>.json`, the run and the log of the workflow, and `terminal.txt`.
  The script checks that no token is in them.
- The operator ran `probes.sh` twice on 2026-12-20. The first run, at 07:29:58
  UTC, stopped at the check of the branches `probe/*`: the scratch repository
  held 74 of earlier probes, and it changed nothing. The branches of this run
  were then given the prefix `probe/p355-`. The second ran from 07:36:28 to
  07:44:13 UTC and went to its end. `responses/` is its output directory without
  the files that it left empty, and `printed.txt` is what it printed.
- In the second run `app.py merge-async` on #172 stopped with
  `KeyError: 'merge_commit_sha'` after the request read `merged`: the pull
  request read under `2026-03-10` has no such key. Its last poll and its read of
  the request are in `app-p11-approved-async.jsonl`. The commit on `main`,
  c59f5d2, was read afterwards by the session with the operator's token, which
  reads `merge_commit_sha: null` on the same pull request. The script is kept
  as it ran.
