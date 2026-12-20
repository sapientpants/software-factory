# Probe P-20 (#356): the App's push after a workflow change on the default branch

Throwaway code, on a branch that is never merged. The record will be
`docs/research/probes.md`, "P-20", written from what the operator brings back,
in the pull request that closes #356, with what the answer makes of step 5 of
12.4, of 7.6 and of GH-11.

- `probe.sh` is the operator's: it runs on the Mac with their own `gh` login,
  `bash probe.sh`, against `sapientpants/sf-scratch` alone (BOOT-2). The change of
  the workflow on `main` takes that login: the App holds no Workflows permission
  (GH-11).
- `app.py` makes the scratch App's steps. `probe.sh` sends it on standard input
  to `python3 -I -` in the development VM `sf-dev` through `limactl shell`, once
  for each step, since the VM mounts nothing of the Mac. Each run mints one
  installation token of the scratch App from `/etc/sf/app-key.pem`, restricted to
  the scratch repository, and revokes it at its end (GH-11a, DEV-4, D-38). The
  operator's token never enters the VM. Pushes go with `git push` over HTTPS, as
  the factory publishes (5.6), from a bare repository in a temporary directory
  of the VM.
- `p356-probe.yml` is the workflow that the operator adds to `main`. It runs on
  `workflow_dispatch` alone, so the probe starts no run of it.
- Before anything else the script reads the rules of `main`, the rules that
  GitHub lists for `probe/p356-a-update` (GH-22), the workflows, `.github/workflows`
  and the root of `main`, and stops if a rule is listed for either name, if the
  default branch is not `main`, or if the workflow, `p356/` or a branch
  `probe/p356-*` is there already: the cleanup removes those.
- The steps:
  0. The App creates eight work branches `probe/p356-<round>-<way>` at the head
     M0 of `main` with `POST /git/refs` (8.2), and pushes one commit of its own
     to each, adding `p356/<round>-<way>.txt`.
  1. The operator adds the workflow to `main` through the contents API: commit W.
  A. With `main` at W, the App tries five things, each on its own branch:
     - `update`: the update commit of 12.4, parents (head of the branch, W), the
       tree of `git merge-tree --write-tree`, pushed as a fast-forward;
     - `lease`: the reset of 7.6 as a push of W with `--force-with-lease` on the
       branch's head;
     - `patch`: the reset of 7.6 as `PATCH /git/refs/heads/...` with `force`;
     - `create`: a new ref at W with `POST /git/refs` (8.2);
     - `merges`: `POST /merges` of W into the branch, which P-5 saw accepted,
       for comparison.
     `lease` and `patch` are the two ways of a force-update that GH-22 names.
  2. The operator deletes the branches of round A, so that no branch is at W,
     and commits `p356/main-b.txt` to `main`: commit X, whose parent is W. The
     script stops if a branch is still at W.
  B. The same five with X, on the branches of round B, which hold M0 and a
     commit of the App and not W. W is then the head of no branch, which is
     where P-5 saw a refusal.
- Whether GitHub took a step is read from the ref afterwards: a push or an
  update counts as taken where the branch is at the commit that was sent. For a
  refused push, the lines that git printed from the remote are kept; for a
  refused call, its status and message.
- On exit, also after a failure, the script deletes the branches
  `probe/p356-*`, removes the workflow and `p356/` from `main`, reads again what
  it read first and compares the two. The commits stay in the history of `main`.
- Every response is kept under `~/probe-356/<time>/`: `op.jsonl` and
  `app.jsonl`, one JSON line per request and per git command, `op-<label>.json`
  and `app-<label>.json`, and `terminal.txt`. The script checks that no token,
  nor the basic credential that git sends, is in them.
- The operator ran `probe.sh` once, on 2026-12-20 from 15:13:20 to 15:15:57 UTC,
  and it went to its end: every step of the App was taken, and the reads after
  the cleanup were the same as those before. `responses/` is its output
  directory without the files that it left empty, and `printed.txt` is what it
  printed.
