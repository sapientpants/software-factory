#!/usr/bin/env bash
# P-2, P-11 and P-12 (#355) under one ruleset of the scratch repository. Throwaway code.
#
# The operator runs it on the Mac, with their own gh login:   bash probes.sh
#
# Against sapientpants/sf-scratch alone (BOOT-2). The operator's login makes the
# setup that the App may not make (GH-11): a workflow on the default branch that
# approves a pull request as github-actions[bot], the repository's setting that
# lets Actions approve, and a ruleset for the default branch that requires a pull
# request and one approval, with no bypass actor. The scratch App's steps run in
# the development VM (app.py, sent through `limactl shell`, DEV-4); the operator's
# token stays on the Mac.
#
#   P-2   #A opened by the operator, approved by the scratch App alone; #B opened
#         by the operator, approved by github-actions[bot] alone. For each: what
#         GitHub reports (mergeable_state, reviewDecision, mergeStateStatus), then
#         a merge by the App, and where GitHub refuses it a merge by the operator.
#   P-11  #C opened by the App, approved by the operator: the call of step 3 of
#         12.3 by the App, its request's status until merged, and the commit on the
#         default branch. #D opened by the App, with no approval: the same call,
#         which the ruleset should refuse.
#   P-12  For each setting of the ruleset (none, stale, last, both): a pull request
#         opened by the App and approved by the operator; the default branch moves
#         on (the ruleset is disabled for that one commit of the operator); the App
#         pushes an update commit of 12.4 that leaves the diff unchanged; what
#         GitHub then reports, and a merge by the App.
#
# On exit, also after a failure: the ruleset is deleted, every pull request still
# open is closed, the branches probe/p355-* and the files p2-11-12/* are removed, the
# workflow is removed and the Actions setting is put back. The rules of the
# default branch, the list of rulesets, the Actions setting and the workflows are
# then read again and compared with the first read.
#
# Needs gh logged in as the operator with the scope `workflow`, jq, limactl, and
# the VM sf-dev started (`limactl start sf-dev`) with the scratch App's key at
# /etc/sf/app-key.pem. Every response is kept under $OUT; no token is in them.
# Bring back everything the script prints, and the directory $OUT if asked for it.
#   P12_CONFIGS   the settings of P-12 to run (default: none stale last both)
#   P11_POLL_SECS how long to poll a merge request (default 600)
set -eu

R=sapientpants/sf-scratch
V=2026-03-10
VM=${SF_DEV_VM:-sf-dev}
CONFIGS=${P12_CONFIGS:-none stale last both}
POLL=${P11_POLL_SECS:-600}
WF=.github/workflows/p2-approve.yml
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${PROBE_OUT:-$HOME/probe-355/$(date -u +%Y%m%dT%H%M%SZ)}
mkdir -p "$OUT"
RULESET=
SETUP_DONE=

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

# read_pr <label> <n>: what GitHub reports of pull request n, as the operator and as the App.
read_pr() {
  local label=$1 n=$2
  op "$label-pr" GET "repos/$R/pulls/$n"
  op "$label-reviews" GET "repos/$R/pulls/$n/reviews?per_page=100"
  op "$label-gql" POST graphql "$(jq -n --arg n "$n" '{query: "query($n: Int!) { repository(owner: \"sapientpants\", name: \"sf-scratch\") { pullRequest(number: $n) { number state merged headRefOid reviewDecision mergeStateStatus mergeable reviews(first: 50) { nodes { author { login __typename } state commit { oid } submittedAt } } latestOpinionatedReviews(first: 50) { nodes { author { login __typename } state commit { oid } } } } } }", variables: {n: ($n | tonumber)}}')"
  say "[$label] op: #$n mergeable_state=$(B "$label-pr" | jq -r .mergeable_state) reviewDecision=$(B "$label-gql" | jq -r '.data.repository.pullRequest.reviewDecision // "null"') mergeStateStatus=$(B "$label-gql" | jq -r '.data.repository.pullRequest.mergeStateStatus // "null"') reviews=$(B "$label-reviews" | jq -c '[.[] | [.user.login, .user.type, .state, .commit_id[0:12]]]')"
  app "$label-read" read "$n"
}

# op_open_pr <tag>: a pull request of the operator: branch probe/p355-<tag> at the head of
# the default branch, one commit adding p2-11-12/<tag>.txt. Sets PR and HEAD.
op_open_pr() {
  local tag=$1 base
  op "$tag-base" GET "repos/$R/git/ref/heads/main"
  base=$(B "$tag-base" | jq -r .object.sha)
  op "$tag-ref" POST "repos/$R/git/refs" "$(jq -nc --arg t "$tag" --arg s "$base" '{ref: "refs/heads/probe/p355-\($t)", sha: $s}')"
  op "$tag-file" PUT "repos/$R/contents/p2-11-12/$tag.txt" "$(jq -nc --arg t "$tag" \
    '{message: "Probe \($t): a file of the pull request of the operator", branch: "probe/p355-\($t)",
      content: ("P-2, P-11, P-12 (factory issue 355): \($t), by the operator\n" | @base64)}')"
  op "$tag-open" POST "repos/$R/pulls" "$(jq -nc --arg t "$tag" \
    '{title: "Probe \($t) (factory issue 355)", head: "probe/p355-\($t)", base: "main",
      body: "Opened by the operator for probes P-2, P-11 and P-12 of issue 355 of the factory repository. Throwaway."}')"
  PR=$(B "$tag-open" | jq -r .number)
  HEAD=$(B "$tag-open" | jq -r .head.sha)
  say "[$tag] op: opened #$PR at $HEAD ($STATUS)"
}

app_open_pr() {
  local tag=$1
  app "$tag-open" open-pr "$tag"
  PR=$(jq -r '.number // empty' <<<"$RESULT")
  HEAD=$(jq -r '.head // empty' <<<"$RESULT")
  [ -n "$PR" ] || { say "[$tag] app: no pull request: $RESULT"; return 1; }
}

op_approve() {
  op "$1-approve" POST "repos/$R/pulls/$2/reviews" '{"event": "APPROVE", "body": "An approval by the operator (factory issue 355)."}'
  say "[$1] op: approve #$2: $STATUS $(B "$1-approve" | jq -r '.state // .message')"
}

op_merge() {
  op "$1-op-merge" PUT "repos/$R/pulls/$2/merge" "$(jq -nc --arg s "$3" --arg n "$2" \
    '{sha: $s, merge_method: "squash", commit_title: "Probe merge of #\($n) by the operator (#\($n))", commit_message: "Factory-Issue: 355"}')"
  say "[$1] op: merge #$2: $STATUS $(B "$1-op-merge" | jq -c .)"
}

# merge_without_review <label> <n> <sha>: the App merges; where GitHub refuses, the operator.
merge_without_review() {
  app "$1-app-merge" merge "$2" "$3"
  if [ "$(jq -r .status <<<"$RESULT")" = 200 ]; then
    say "[$1] the App's merge of #$2 went through: the operator's is not tried"
  else
    op_merge "$1" "$2" "$3"
  fi
}

# ruleset_body <enforcement> <dismiss stale> <last push>
ruleset_body() {
  jq -nc --arg e "$1" --argjson stale "$2" --argjson last "$3" \
    '{name: "p2-11-12-approval", target: "branch", enforcement: $e,
      conditions: {ref_name: {include: ["~DEFAULT_BRANCH"], exclude: []}},
      rules: [{type: "pull_request", parameters: {
        required_approving_review_count: 1, dismiss_stale_reviews_on_push: $stale,
        require_last_push_approval: $last, require_code_owner_review: false,
        required_review_thread_resolution: false}}],
      bypass_actors: []}'
}

state_read() {
  local label=$1
  op "$label-rules" GET "repos/$R/rules/branches/main?per_page=100"
  op "$label-rulesets" GET "repos/$R/rulesets?per_page=100&includes_parents=true"
  op "$label-actions" GET "repos/$R/actions/permissions/workflow"
  op "$label-workflows" GET "repos/$R/actions/workflows?per_page=100"
  op "$label-tree" GET "repos/$R/contents?ref=main"
  say "[$label] rules of main: $(B "$label-rules" | jq -c '[.[] | [.type, .ruleset_id]]')  rulesets: $(B "$label-rulesets" | jq -c '[.[] | [.id, .name]]')  actions: $(B "$label-actions" | jq -c .)  workflows: $(B "$label-workflows" | jq -c '[.workflows[] | [.path, .state]]')"
}

cleanup() {
  set +e
  say "=== cleanup"
  if [ -n "$RULESET" ]; then
    op cleanup-ruleset DELETE "repos/$R/rulesets/$RULESET"
    say "cleanup: delete ruleset $RULESET: $STATUS"
  fi
  op cleanup-open GET "repos/$R/pulls?state=open&per_page=100"
  for n in $(B cleanup-open | jq -r '.[] | select(.head.ref | startswith("probe/p355-")) | .number'); do
    op "cleanup-close-$n" PATCH "repos/$R/pulls/$n" '{"state": "closed"}'
    say "cleanup: close #$n: $STATUS"
  done
  op cleanup-refs GET "repos/$R/git/matching-refs/heads/probe/p355-"
  for ref in $(B cleanup-refs | jq -r '.[].ref'); do
    op "cleanup-ref-${ref##*/}" DELETE "repos/$R/git/$ref"
    say "cleanup: delete $ref: $STATUS"
  done
  op cleanup-files GET "repos/$R/contents/p2-11-12?ref=main"
  if [ "$STATUS" = 200 ]; then
    B cleanup-files | jq -c '.[] | {path, sha}' | while read -r f; do
      p=$(jq -r .path <<<"$f")
      op "cleanup-file-${p##*/}" DELETE "repos/$R/contents/$p" "$(jq -c '{message: "Remove \(.path) of probes P-2, P-11, P-12 (factory issue 355)", sha}' <<<"$f")"
      say "cleanup: remove $p from main: $STATUS"
    done
  fi
  op cleanup-wf GET "repos/$R/contents/$WF?ref=main"
  if [ "$STATUS" = 200 ]; then
    op cleanup-wf-delete DELETE "repos/$R/contents/$WF" "$(B cleanup-wf | jq -c '{message: "Remove the workflow of probe P-2 (factory issue 355)", sha}')"
    say "cleanup: remove $WF: $STATUS"
  fi
  if [ -n "$SETUP_DONE" ]; then
    op cleanup-actions PUT "repos/$R/actions/permissions/workflow" "$(B before-actions | jq -c '{default_workflow_permissions, can_approve_pull_request_reviews}')"
    say "cleanup: Actions setting put back: $STATUS"
  fi

  say "=== after"
  state_read after
  local same=yes
  rules='[.[] | {type, ruleset_id, parameters}] | sort_by(.ruleset_id, .type)'
  sets='[.[] | {id, name, source, enforcement}] | sort_by(.id)'
  wfs='[.workflows[] | {path, state}] | sort_by(.path)'
  for x in "rules|$rules" "rulesets|$sets" "actions|." "workflows|$wfs" "tree|[.[] | {path, sha}]"; do
    k=${x%%|*} f=${x#*|}
    if [ "$(B before-$k | jq -cS "$f")" != "$(B after-$k | jq -cS "$f")" ]; then
      same=no
      say "after differs from before in $k:"
      diff <(B before-$k | jq -S "$f") <(B after-$k | jq -S "$f") | tee -a "$OUT/terminal.txt"
    fi
  done
  [ $same = yes ] && say "after = before: rules of main, rulesets, Actions setting, workflows and the root of main are as they were"

  say "=== summary"
  for f in "$OUT"/app-*-read.json "$OUT"/app-*-merge*.json "$OUT"/app-*-update.json "$OUT"/app-p11-*-async.json; do
    [ -e "$f" ] || continue
    say "$(basename "$f" .json): $(jq -c 'del(.answer._links?) | del(.files_before?, .files_after?)' "$f" | cut -c1-900)"
  done
  if grep -l 'ghs_\|gho_\|ghp_\|github_pat_' "$OUT"/*; then
    say "A TOKEN IS IN THE FILES ABOVE: do not share them"
    exit 1
  else
    say "no token in $OUT"
  fi
}

say "date: $(now)  operator: $(gh api user --jq .login)  out: $OUT"
op me GET user
OP_ID=$(B me | jq -r .id) OP_LOGIN=$(B me | jq -r .login)
state_read before
op before-repo GET "repos/$R"
[ "$(B before-repo | jq -r .default_branch)" = main ] || { say "the default branch is not main: stopping"; exit 1; }
[ "$(B before-actions | jq -r 'has("can_approve_pull_request_reviews")')" = true ] ||
  { say "the Actions setting was not read: stopping"; exit 1; }
if [ "$(B before-rules | jq length)" != 0 ]; then
  say "the scratch repository already has a rule on main: the probes want theirs alone. Stopping."
  exit 1
fi
op before-wf GET "repos/$R/contents/$WF?ref=main"
[ "$STATUS" = 404 ] || { say "$WF already exists: stopping"; exit 1; }
op before-files GET "repos/$R/contents/p2-11-12?ref=main"
[ "$STATUS" = 404 ] || { say "p2-11-12/ already exists on main: stopping"; exit 1; }
op before-refs GET "repos/$R/git/matching-refs/heads/probe/p355-"
[ "$(B before-refs | jq length)" = 0 ] ||
  { say "branches probe/p355-* exist already, which the cleanup would delete: stopping. $(B before-refs | jq -c '[.[].ref]')"; exit 1; }
trap cleanup EXIT

say "=== setup"
op setup-wf PUT "repos/$R/contents/$WF" "$(jq -nc --rawfile y "$HERE/p2-approve.yml" \
  '{message: "The workflow of probe P-2 (factory issue 355): approve a pull request as github-actions[bot]", content: ($y | @base64)}')"
say "setup: push $WF to main: $STATUS $(B setup-wf | jq -r '.commit.sha // .message')"
[ "$STATUS" = 201 ] || exit 1
SETUP_DONE=1
op setup-actions PUT "repos/$R/actions/permissions/workflow" '{"default_workflow_permissions": "read", "can_approve_pull_request_reviews": true}'
say "setup: Actions may approve pull requests: $STATUS"
op setup-ruleset POST "repos/$R/rulesets" "$(ruleset_body active false false)"
RULESET=$(B setup-ruleset | jq -r '.id // empty')
say "setup: ruleset $RULESET: $STATUS $(B setup-ruleset | jq -c '.rules // .message')"
[ -n "$RULESET" ] || exit 1
op setup-rules GET "repos/$R/rules/branches/main?per_page=100"
say "setup: rules of main: $(B setup-rules | jq -c .)"

say "=== P-2, the scratch App's approval"
op_open_pr p2-app
P2A=$PR P2A_HEAD=$HEAD
app p2-app-approve approve "$P2A"
read_pr p2-app "$P2A"
merge_without_review p2-app "$P2A" "$P2A_HEAD"

say "=== P-2, github-actions[bot]'s approval"
op_open_pr p2-actions
P2B=$PR P2B_HEAD=$HEAD
since=$(date -u -v-2M +%Y-%m-%dT%H:%M:%SZ) # two minutes early, for the clock of the Mac
ok=
for _ in 1 2 3 4 5 6; do
  if gh workflow run p2-approve.yml -R "$R" --ref main -f pr="$P2B" 2>>"$OUT/terminal.txt"; then ok=1; break; fi
  sleep 10
done
[ -n "$ok" ] || say "[p2-actions] the workflow could not be dispatched"
run=
for _ in $(seq 1 30); do
  run=$(gh run list -R "$R" --workflow p2-approve.yml --event workflow_dispatch --json databaseId,createdAt \
    --jq "[.[] | select(.createdAt >= \"$since\")] | .[0].databaseId // empty" 2>/dev/null) || run=
  [ -n "$run" ] && break
  sleep 5
done
if [ -n "$run" ]; then
  for _ in $(seq 1 60); do
    [ "$(gh run view "$run" -R "$R" --json status --jq .status 2>/dev/null || true)" = completed ] && break
    sleep 5
  done
  gh run view "$run" -R "$R" --json databaseId,status,conclusion,event,headSha,jobs >"$OUT/p2-actions-run.json" || true
  gh run view "$run" -R "$R" --log >"$OUT/p2-actions-run.log" 2>&1 || true
  say "[p2-actions] run $run: $(jq -c '{status, conclusion}' "$OUT/p2-actions-run.json")"
  grep -i 'approv\|error\|not permitted' "$OUT/p2-actions-run.log" | cut -c1-300 | tee -a "$OUT/terminal.txt" || true
else
  say "[p2-actions] no run of the workflow was found"
fi
read_pr p2-actions "$P2B"
merge_without_review p2-actions "$P2B" "$P2B_HEAD"

say "=== P-11, merge-async with the operator's approval"
if app_open_pr p11-approved; then
P11=$PR
op_approve p11-approved "$P11"
read_pr p11-approved "$P11"
op p11-main-before GET "repos/$R/git/ref/heads/main"
app p11-approved-async merge-async "$P11" "$HEAD" "$POLL" "$OP_ID" "$OP_LOGIN"
op p11-main-after GET "repos/$R/git/ref/heads/main"
say "[p11-approved] main: $(B p11-main-before | jq -r .object.sha) -> $(B p11-main-after | jq -r .object.sha)"
fi

say "=== P-11, merge-async that the ruleset refuses"
if app_open_pr p11-refused; then
P11R=$PR
read_pr p11-refused "$P11R"
app p11-refused-async merge-async "$P11R" "$HEAD" "$(( POLL < 180 ? POLL : 180 ))" "$OP_ID" "$OP_LOGIN"
read_pr p11-refused-after "$P11R"
fi

for cfg in $CONFIGS; do
  case $cfg in
    none) stale=false last=false ;;
    stale) stale=true last=false ;;
    last) stale=false last=true ;;
    both) stale=true last=true ;;
    *) say "unknown setting $cfg"; continue ;;
  esac
  say "=== P-12, $cfg: dismiss_stale_reviews_on_push=$stale require_last_push_approval=$last"
  op "p12-$cfg-set" PUT "repos/$R/rulesets/$RULESET" "$(ruleset_body active $stale $last)"
  say "[p12-$cfg] ruleset: $STATUS $(B "p12-$cfg-set" | jq -c '.rules[0].parameters // .message')"
  app_open_pr "p12-$cfg" || continue
  n=$PR
  op_approve "p12-$cfg" "$n"
  read_pr "p12-$cfg-approved" "$n"
  op "p12-$cfg-off" PUT "repos/$R/rulesets/$RULESET" "$(ruleset_body disabled $stale $last)"
  op "p12-$cfg-main" PUT "repos/$R/contents/p2-11-12/main-$cfg.txt" "$(jq -nc --arg c "$cfg" \
    '{message: "Probe p12-\($c): the default branch moves on (factory issue 355)", content: ("P-12 (factory issue 355): \($c)\n" | @base64)}')"
  say "[p12-$cfg] main moves on: $STATUS $(B "p12-$cfg-main" | jq -r '.commit.sha // .message')"
  op "p12-$cfg-on" PUT "repos/$R/rulesets/$RULESET" "$(ruleset_body active $stale $last)"
  say "[p12-$cfg] ruleset disabled for that commit and active again: $(B "p12-$cfg-on" | jq -r '.enforcement // .message')"
  app "p12-$cfg-update" update "$n"
  sleep 10
  read_pr "p12-$cfg-updated" "$n"
  head=$(B "p12-$cfg-updated-pr" | jq -r .head.sha)
  app "p12-$cfg-app-merge" merge "$n" "$head"
done
