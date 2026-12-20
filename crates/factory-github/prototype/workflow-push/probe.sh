#!/usr/bin/env bash
# P-20 (#356): the App's push after a workflow change on the default branch.
# Throwaway code.
#
# The operator runs it on the Mac, with their own gh login:   bash probe.sh
#
# Against sapientpants/sf-scratch alone (BOOT-2). The scratch App's steps run in
# the development VM (app.py, sent through `limactl shell`, DEV-4); the
# operator's token stays on the Mac. The App holds no Workflows permission
# (GH-11), so the change of the workflow on the default branch is the operator's.
#
#   0. The App creates eight work branches probe/p356-<round>-<way> at the head
#      M0 of main (POST /git/refs, 8.2) and pushes one commit of its own to each.
#   1. The operator adds .github/workflows/p356-probe.yml to main: commit W. The
#      workflow runs on workflow_dispatch alone, so it starts nothing.
#   A. With main at W, W the head of a branch, the App tries:
#        update  the update commit of 12.4, parents (head, W), with `git push`
#        lease   the reset of 7.6 as a push with --force-with-lease, to W
#        patch   the reset of 7.6 as PATCH /git/refs with force, to W
#        create  a new ref at W with POST /git/refs (8.2)
#        merges  POST /merges of W into the branch, which P-5 saw accepted
#   2. The operator deletes the branches of round A, so that none is at W, and
#      commits p356/main-b.txt to main: commit X, whose parent is W. The script
#      checks that no branch has W at its head.
#   B. The same five with X, on the branches of round B, which hold M0 and not W.
#
# On exit, also after a failure: the branches probe/p356-* are deleted, the
# workflow and p356/ are removed from main, and the rules of main, the workflows,
# .github/workflows and the root of main are read again and compared with the
# first read. The commits stay in the history of main.
#
# Needs gh logged in as the operator with the scope `workflow`, jq, limactl, and
# the VM sf-dev started (`limactl start sf-dev`) with the scratch App's key at
# /etc/sf/app-key.pem. Every response is kept under $OUT; no token is in them.
# Bring back everything the script prints, and the directory $OUT if asked for it.
set -eu

R=sapientpants/sf-scratch
V=2026-03-10
VM=${SF_DEV_VM:-sf-dev}
WF=.github/workflows/p356-probe.yml
PREFIX=probe/p356-
WAYS="update lease patch create merges"
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${PROBE_OUT:-$HOME/probe-356/$(date -u +%Y%m%dT%H%M%SZ)}
mkdir -p "$OUT"

for t in gh jq limactl; do
  command -v "$t" >/dev/null || { echo "$t is not on PATH" >&2; exit 1; }
done
limactl list --format '{{.Name}} {{.Status}}' | grep -qx "$VM Running" ||
  { echo "the VM $VM is not running: limactl start $VM" >&2; exit 1; }
gh auth status 2>&1 | grep -q "'workflow'" ||
  { echo "the gh login lacks the scope workflow: gh auth refresh -s workflow" >&2; exit 1; }

say() { echo "$*" | tee -a "$OUT/terminal.txt"; }
now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# op <label> <method> <path> [body as JSON]: one request as the operator. The body
# of the answer goes to $OUT/op-<label>.json, its status to STATUS, and one JSON
# line to op.jsonl.
op() {
  local label=$1 method=$2 path=$3 body=${4:-}
  local raw="$OUT/op-$label.raw"
  local a=(api -i -X "$method" -H "X-GitHub-Api-Version: $V" "$path")
  if [ -n "$body" ]; then
    printf '%s' "$body" >"$OUT/op-$label.sent.json"
    a+=(--input "$OUT/op-$label.sent.json")
  fi
  gh "${a[@]}" >"$raw" 2>"$raw.err" || true
  STATUS=$(head -1 "$raw" | awk '{print $2}')
  [ -n "$STATUS" ] || STATUS=$(grep -o 'HTTP [0-9]*' "$raw.err" | head -1 | cut -c6-)
  STATUS=${STATUS:-0}
  awk 'f {print} /^\r?$/ {f = 1}' "$raw" >"$OUT/op-$label.json"
  jq -c -n --arg label "$label" --arg at "$(now)" --arg method "$method" --arg path "$path" \
    --argjson status "$STATUS" --arg sent "$body" --rawfile body "$OUT/op-$label.json" \
    '{who: "op", $label, $at, $method, $path, $status,
      sent: ($sent | try fromjson catch null), body: ($body | try fromjson catch .)}' >>"$OUT/op.jsonl"
  rm -f "$raw" "$raw.err"
}
B() { cat "$OUT/op-$1.json"; }

# app <label> <command> [argument ...]: app.py in the VM. Its lines go to app.jsonl
# and its result to $OUT/app-<label>.json and RESULT.
app() {
  local label=$1
  shift
  limactl shell --workdir=/ "$VM" -- python3 -I - "$label" "$@" <"$HERE/app.py" \
    >"$OUT/app-$label.jsonl" 2> >(tee -a "$OUT/terminal.txt" >&2) || say "[$label] app.py exited $?"
  cat "$OUT/app-$label.jsonl" >>"$OUT/app.jsonl"
  tail -1 "$OUT/app-$label.jsonl" | jq -c '.result // {error: "no result"}' >"$OUT/app-$label.json" ||
    echo '{"error": "no result"}' >"$OUT/app-$label.json"
  RESULT=$(cat "$OUT/app-$label.json")
}

main_head() {
  op "$1" GET "repos/$R/git/ref/heads/main"
  B "$1" | jq -r .object.sha
}

# branches_at <label> <sha>: the names of the branches whose head is <sha>, every page.
branches_at() {
  gh api --paginate -H "X-GitHub-Api-Version: $V" "repos/$R/branches?per_page=100" \
    --jq ".[] | select(.commit.sha == \"$2\") | .name" >"$OUT/op-$1.txt" 2>>"$OUT/terminal.txt" || echo "READ FAILED" >>"$OUT/op-$1.txt"
  cat "$OUT/op-$1.txt"
}

delete_refs() {
  op "$1-refs" GET "repos/$R/git/matching-refs/heads/$2"
  for ref in $(B "$1-refs" | jq -r '.[].ref'); do
    op "$1-ref-${ref##*/}" DELETE "repos/$R/git/$ref"
    say "$1: delete $ref: $STATUS"
  done
}

state_read() {
  local label=$1
  op "$label-rules" GET "repos/$R/rules/branches/main?per_page=100"
  op "$label-workflows" GET "repos/$R/actions/workflows?per_page=100"
  op "$label-wfdir" GET "repos/$R/contents/.github/workflows?ref=main"
  op "$label-tree" GET "repos/$R/contents?ref=main"
  say "[$label] rules of main: $(B "$label-rules" | jq -c '[.[] | [.type, .ruleset_id]]')  workflows: $(B "$label-workflows" | jq -c '[.workflows[] | [.path, .state]]')  .github/workflows of main: $(B "$label-wfdir" | jq -c '[.[]? | [.name, .sha[0:12]]]')"
}

# round <round> <base>: the five ways on the branches of the round, to <base>.
round() {
  local r=$1 base=$2
  for way in $WAYS; do
    app "$r-$way" "$way" "$r-$way" "$base"
    say "[$r-$way] $(jq -c '{accepted, status, message, head_after, remote: (.push.remote // null), error}' <<<"$RESULT")"
    sleep 2
  done
}

cleanup() {
  set +e
  say "=== cleanup"
  delete_refs cleanup "$PREFIX"
  op cleanup-wf GET "repos/$R/contents/$WF?ref=main"
  if [ "$STATUS" = 200 ]; then
    op cleanup-wf-delete DELETE "repos/$R/contents/$WF" "$(B cleanup-wf | jq -c '{message: "Remove the workflow of probe P-20 (factory issue 356)", sha}')"
    say "cleanup: remove $WF from main: $STATUS"
  fi
  op cleanup-files GET "repos/$R/contents/p356?ref=main"
  if [ "$STATUS" = 200 ]; then
    B cleanup-files | jq -c '.[] | {path, sha}' | while read -r f; do
      p=$(jq -r .path <<<"$f")
      op "cleanup-file-${p##*/}" DELETE "repos/$R/contents/$p" "$(jq -c '{message: "Remove \(.path) of probe P-20 (factory issue 356)", sha}' <<<"$f")"
      say "cleanup: remove $p from main: $STATUS"
    done
  fi

  say "=== after"
  state_read after
  op after-refs GET "repos/$R/git/matching-refs/heads/$PREFIX"
  say "[after] branches $PREFIX*: $(B after-refs | jq -c '[.[].ref]')"
  local same=yes
  rules='[.[] | {type, ruleset_id, parameters}] | sort_by(.ruleset_id, .type)'
  wfs='[.workflows[] | {path, state}] | sort_by(.path)'
  for x in "rules|$rules" "workflows|$wfs" "wfdir|[.[]? | {path, sha}]" "tree|[.[] | {path, sha}]"; do
    k=${x%%|*} f=${x#*|}
    if [ "$(B "before-$k" | jq -cS "$f")" != "$(B "after-$k" | jq -cS "$f")" ]; then
      same=no
      say "after differs from before in $k:"
      diff <(B "before-$k" | jq -S "$f") <(B "after-$k" | jq -S "$f") | tee -a "$OUT/terminal.txt"
    fi
  done
  [ $same = yes ] && say "after = before: rules of main, workflows, .github/workflows of main and the root of main are as they were"

  say "=== summary"
  for f in "$OUT"/app-[ab]-*.json; do
    [ -e "$f" ] || continue
    say "$(basename "$f" .json): $(jq -c '{accepted, status, message, remote: (.push.remote // null), error}' "$f" | cut -c1-900)"
  done
  if grep -l 'ghs_\|gho_\|ghp_\|github_pat_\|eC1hY2Nlc3MtdG9rZW46' "$OUT"/*; then
    say "A TOKEN IS IN THE FILES ABOVE: do not share them"
    exit 1
  else
    say "no token in $OUT"
  fi
}

say "date: $(now)  operator: $(gh api user --jq .login)  out: $OUT"
state_read before
op before-repo GET "repos/$R"
[ "$(B before-repo | jq -r .default_branch)" = main ] || { say "the default branch is not main: stopping"; exit 1; }
if [ "$(B before-rules | jq length)" != 0 ]; then
  say "the scratch repository has a rule on main, which the operator's commits would meet: stopping"
  exit 1
fi
op before-branch-rules GET "repos/$R/rules/branches/${PREFIX}a-update?per_page=100"
if [ "$STATUS" != 200 ] || [ "$(B before-branch-rules | jq length)" != 0 ]; then
  say "GitHub lists a rule for ${PREFIX}a-update (GH-22), which would answer before the workflow rule: stopping. $STATUS $(B before-branch-rules | jq -c .)"
  exit 1
fi
op before-wf GET "repos/$R/contents/$WF?ref=main"
[ "$STATUS" = 404 ] || { say "$WF already exists: stopping"; exit 1; }
op before-files GET "repos/$R/contents/p356?ref=main"
[ "$STATUS" = 404 ] || { say "p356/ already exists on main: stopping"; exit 1; }
op before-refs GET "repos/$R/git/matching-refs/heads/$PREFIX"
[ "$(B before-refs | jq length)" = 0 ] ||
  { say "branches $PREFIX* exist already, which the cleanup would delete: stopping. $(B before-refs | jq -c '[.[].ref]')"; exit 1; }
trap cleanup EXIT

say "=== 0. the work branches, at the head of main"
M0=$(main_head m0)
tags=
for r in a b; do for way in $WAYS; do [ "$way" = create ] || tags="$tags $r-$way"; done; done
# shellcheck disable=SC2086
app branches branches "$M0" $tags
say "[branches] at $M0: $(jq -c 'to_entries | map({(.key): (.value.head // .value.error)}) | add' <<<"$RESULT")"
for t in $tags; do
  [ "$(jq -r --arg t "$t" '.[$t].push.exit // 1' <<<"$RESULT")" = 0 ] || { say "the work branch $t was not made: stopping"; exit 1; }
done

say "=== 1. the operator changes a workflow on main"
op wf PUT "repos/$R/contents/$WF" "$(jq -nc --rawfile y "$HERE/p356-probe.yml" \
  '{message: "The workflow of probe P-20 (factory issue 356)", content: ($y | @base64)}')"
W=$(B wf | jq -r '.commit.sha // empty')
say "main: $M0 -> W $W ($STATUS)"
[ "$STATUS" = 201 ] && [ -n "$W" ] || exit 1
op wf-commit GET "repos/$R/commits/$W"
say "W: parents $(B wf-commit | jq -c '[.parents[].sha]') files $(B wf-commit | jq -c '[.files[] | [.filename, .status]]')"
sleep 5
say "branches at W: $(branches_at a-at-w "$W" | tr '\n' ' ')"

say "=== A. main at W, which is the head of main"
round a "$W"

say "=== 2. main moves on past W, and no branch is left at W"
delete_refs a-done "${PREFIX}a-"
op x PUT "repos/$R/contents/p356/main-b.txt" "$(jq -nc \
  '{message: "Probe P-20: main moves on past the workflow change (factory issue 356)", content: ("P-20 (factory issue 356)\n" | @base64)}')"
X=$(B x | jq -r '.commit.sha // empty')
say "main: $W -> X $X ($STATUS)"
[ "$STATUS" = 201 ] && [ -n "$X" ] || exit 1
op x-commit GET "repos/$R/commits/$X"
say "X: parents $(B x-commit | jq -c '[.parents[].sha]') files $(B x-commit | jq -c '[.files[] | [.filename, .status]]')"
sleep 5
at_w=$(branches_at b-at-w "$W")
say "branches at W: [$(tr '\n' ' ' <<<"$at_w")]"
[ -z "$at_w" ] || { say "a branch is at W: round B would not ask its question. Stopping."; exit 1; }

say "=== B. main at X, and W the head of no branch"
round b "$X"
