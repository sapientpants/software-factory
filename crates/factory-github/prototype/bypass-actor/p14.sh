#!/usr/bin/env bash
# P-14 (#349): is `current_user_can_bypass` populated for an installation token on a
# ruleset that names the App itself as a bypass actor? Throwaway code.
#
# The operator runs it on the Mac, with their own gh login, from this directory or
# any other:   bash p14.sh
#
# Against sapientpants/sf-scratch alone (BOOT-2). For each bypass mode, one after
# the other: it creates with the operator's login a ruleset for the default branch
# (`~DEFAULT_BRANCH`, one rule, `non_fast_forward`) that names the scratch App as
# its only bypass actor; reads the rules of the default branch and each ruleset
# they name, first as the scratch App from the development VM (app-read.py, sent
# through `limactl shell`, DEV-4) and then as the operator; and deletes the
# ruleset. Before the first mode and after the last it reads the rules of the
# default branch and the list of rulesets as the operator, and compares the two.
# A ruleset that this script created and did not delete is deleted on exit.
#
# Needs gh logged in as the operator, jq, limactl, and the VM sf-dev started
# (`limactl start sf-dev`) with the scratch App's key at /etc/sf/app-key.pem.
# The operator's token stays on the Mac: nothing sends it into the VM. Every
# response is kept under $OUT; no token is in them. Bring back everything the
# script prints, and the directory $OUT if asked for it.
set -eu

R=sapientpants/sf-scratch
APP_ID=5926866
MODES=${P14_MODES:-always pull_request exempt}
VM=${SF_DEV_VM:-sf-dev}
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${P14_OUT:-$HOME/probe-p14/$(date -u +%Y%m%dT%H%M%SZ)}
mkdir -p "$OUT"
: >"$OUT/created"

for t in gh jq limactl; do
  command -v "$t" >/dev/null || { echo "$t is not on PATH" >&2; exit 1; }
done
limactl list --format '{{.Name}} {{.Status}}' | grep -qx "$VM Running" ||
  { echo "the VM $VM is not running: limactl start $VM" >&2; exit 1; }

say() { echo "$*" | tee -a "$OUT/terminal.txt"; }

# op_get <label> <path>: one GET as the operator, kept as one JSON line in op.jsonl
# in the form of app-read.py's lines. The body goes to $BODY_FILE.
op_get() {
  label=$1 path=$2
  BODY_FILE=$(mktemp "$OUT/body.XXXXXX")
  if gh api "$path" >"$BODY_FILE" 2>"$BODY_FILE.err"; then
    status=200
  else
    status=$(grep -o 'HTTP [0-9]*' "$BODY_FILE.err" | head -1 | cut -c6-)
    status=${status:-0}
  fi
  jq -c -n --arg label "$label" --arg path "$path" --argjson status "$status" \
    --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --rawfile body "$BODY_FILE" \
    '{who: "op", $label, $at, method: "GET", $path, $status,
      body: ($body | try fromjson catch .)}' >>"$OUT/op.jsonl"
  rm -f "$BODY_FILE.err"
}

# op_read <label> [ruleset id ...]: what app-read.py reads, as the operator.
op_read() {
  label=$1
  shift
  op_get "$label" "repos/$R"
  branch=$(jq -r .default_branch "$BODY_FILE")
  op_get "$label" "repos/$R/rules/branches/$branch?per_page=100"
  cp "$BODY_FILE" "$OUT/op-$label-rules.json"
  say "[$label] op: rules of $branch: $(jq -c '[.[] | [.type, .ruleset_id]]' "$BODY_FILE")"
  ids=$( (jq -r '.[].ruleset_id' "$BODY_FILE"; for i in "$@"; do echo "$i"; done) | awk '!seen[$0]++')
  op_get "$label" "repos/$R/rulesets?per_page=100&includes_parents=true"
  cp "$BODY_FILE" "$OUT/op-$label-rulesets.json"
  for i in $ids; do
    op_get "$label" "repos/$R/rulesets/$i"
    say "[$label] op: ruleset $i $(jq -r '"\(.name | tojson): current_user_can_bypass=\(if has("current_user_can_bypass") then (.current_user_can_bypass | tojson) else "<absent>" end), bypass_actors key \(if has("bypass_actors") then "present: \(.bypass_actors | tojson)" else "absent" end)"' "$BODY_FILE" 2>/dev/null || cat "$BODY_FILE")"
  done
  rm -f "$OUT"/body.*
}

# app_read <label> [ruleset id ...]: app-read.py in the VM, its lines into app.jsonl.
app_read() {
  label=$1
  shift
  limactl shell --workdir=/ "$VM" -- python3 -I - "$label" "$@" <"$HERE/app-read.py" \
    >>"$OUT/app.jsonl" 2> >(tee -a "$OUT/terminal.txt" >&2) ||
    say "[$label] app: app-read.py failed: $?"
}

cleanup() {
  while read -r id; do
    [ -n "$id" ] || continue
    if gh api -X DELETE "repos/$R/rulesets/$id" >/dev/null 2>&1; then
      say "cleanup: deleted ruleset $id"
    fi
  done <"$OUT/created"
}
trap cleanup EXIT

say "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)  operator: $(gh api user --jq .login)  out: $OUT"
op_read before
app_read before

for mode in $MODES; do
  say "=== mode $mode"
  if ! gh api -X POST "repos/$R/rulesets" --input - >"$OUT/op-create-$mode.json" 2>"$OUT/op-create-$mode.err" <<EOF
{"name": "p14-bypass-$mode", "target": "branch", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
 "rules": [{"type": "non_fast_forward"}],
 "bypass_actors": [{"actor_id": $APP_ID, "actor_type": "Integration", "bypass_mode": "$mode"}]}
EOF
  then
    say "[$mode] create refused: $(cat "$OUT/op-create-$mode.err") $(cat "$OUT/op-create-$mode.json")"
    continue
  fi
  id=$(jq -r .id "$OUT/op-create-$mode.json")
  echo "$id" >>"$OUT/created"
  say "[$mode] created ruleset $id: bypass_actors $(jq -c .bypass_actors "$OUT/op-create-$mode.json"), current_user_can_bypass $(jq -c .current_user_can_bypass "$OUT/op-create-$mode.json")"
  app_read "$mode" "$id"
  op_read "$mode" "$id"
  if gh api -X DELETE "repos/$R/rulesets/$id" >/dev/null 2>"$OUT/op-delete-$mode.err"; then
    say "[$mode] deleted ruleset $id"
    grep -vx "$id" "$OUT/created" >"$OUT/created.new" || true
    mv "$OUT/created.new" "$OUT/created"
  else
    say "[$mode] delete of $id failed: $(cat "$OUT/op-delete-$mode.err")"
  fi
done

say "=== after"
op_read after
app_read after

rules='[.[] | {type, ruleset_id, parameters}] | sort_by(.ruleset_id, .type)'
sets='[.[] | {id, name, source, enforcement, updated_at}] | sort_by(.id)'
if [ "$(jq -cS "$rules" "$OUT/op-before-rules.json")" = "$(jq -cS "$rules" "$OUT/op-after-rules.json")" ] &&
  [ "$(jq -cS "$sets" "$OUT/op-before-rulesets.json")" = "$(jq -cS "$sets" "$OUT/op-after-rulesets.json")" ]; then
  say "after = before: the rules of the default branch and the list of rulesets are as they were"
else
  say "after differs from before:"
  diff <(jq -S "$rules" "$OUT/op-before-rules.json") <(jq -S "$rules" "$OUT/op-after-rules.json") | tee -a "$OUT/terminal.txt" || true
  diff <(jq -S "$sets" "$OUT/op-before-rulesets.json") <(jq -S "$sets" "$OUT/op-after-rulesets.json") | tee -a "$OUT/terminal.txt" || true
fi

say "=== summary: label, who, ruleset, name, current_user_can_bypass, bypass_actors key"
cat "$OUT/app.jsonl" "$OUT/op.jsonl" | jq -r '
  select(.path? // "" | test("/rulesets/[0-9]+$")) |
  [.label, .who, (.path | split("/") | last), (.body.name? // "-"),
   (if (.body | type) == "object" and (.body | has("current_user_can_bypass")) then .body.current_user_can_bypass else "<absent:\(.status)>" end),
   (if (.body | type) == "object" and (.body | has("bypass_actors")) then "present" else "absent" end)] | @tsv' |
  tee -a "$OUT/terminal.txt"
grep -l 'ghs_\|gho_\|ghp_\|github_pat_' "$OUT"/* && { say "A TOKEN IS IN THE FILES ABOVE: do not share them"; exit 1; }
say "no token in $OUT"
