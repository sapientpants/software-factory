#!/usr/bin/env bash
# P-35, step 6, with the operator's token: leave the scratch repository without
# the environment, the ruleset, the tags and the releases of the probe, and
# without the branch `probe/p-35`. Safe to run again. The tags go before the
# ruleset, so their deletion passes the ruleset by the operator's bypass.
#
# What stays: the workflow runs and their artifacts, which expire, and the
# attestations, which are in the public transparency log of Sigstore.
#
# usage: 06-cleanup.sh
set -u
. "$(dirname "$0")/lib.sh"
op_token
now >"$OUT/06-start.txt"

# A run still waiting for the environment is cancelled first.
for run in $(gh api "repos/$R/actions/runs?status=waiting&per_page=100" --jq '.workflow_runs[].id'); do
  call "06-00-cancel-$run" op POST "repos/$R/actions/runs/$run/cancel"
done

# The probe's own names alone: v0.0.1 to v0.0.3 of step 2, v9.* of step 4, p35-env
# of step 3, and the App's control tags.
OURS='^(v0\.0\.[1-3]|v9\.[0-9.]+|p35-env|probe-p35-app-.*)$'
for tag in $(gh api --paginate "repos/$R/releases?per_page=100" --jq '.[].tag_name' | grep -E "$OURS"); do
  gh release delete "$tag" --repo "$R" --yes && echo "release $tag deleted" | tee -a "$OUT/06-01-releases.txt"
done

for ref in $(gh api --paginate "repos/$R/git/matching-refs/tags" --jq '.[].ref | ltrimstr("refs/tags/")' | grep -E "$OURS" | sed 's|^|refs/tags/|'); do
  call "06-10-delete-${ref#refs/tags/}" op DELETE "repos/$R/git/$ref"
done

for id in $(gh api "repos/$R/rulesets" --jq ".[] | select(.name == \"$RULESET_NAME\") | .id"); do
  call "06-20-delete-ruleset-$id" op DELETE "repos/$R/rulesets/$id"
done
call 06-21-delete-environment op DELETE "repos/$R/environments/$ENV_NAME"
call 06-22-delete-branch op DELETE "repos/$R/git/refs/heads/$BRANCH"

# What the repository holds afterwards.
call 06-30-rulesets-after op GET "repos/$R/rulesets"
call 06-31-environments-after op GET "repos/$R/environments"
call 06-32-tags-after op GET "repos/$R/tags?per_page=100"
call 06-33-releases-after op GET "repos/$R/releases"
call 06-34-branch-after op GET "repos/$R/git/ref/heads/$BRANCH"
