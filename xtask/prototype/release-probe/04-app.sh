#!/usr/bin/env bash
# P-35, step 4: what the tag ruleset refuses the scratch App, which holds
# Contents: write and is on no bypass list, and what it takes from the operator.
# Run after 02-tag.sh v0.0.1, so that a tag `v*` exists to update and delete.
#
# Every tag here points at main or at its parent, which hold no workflow: a tag
# that got through would start no run, and no case sends a commit that adds a
# workflow, which GitHub refuses the App for itself (P-5). The App's control tags
# are named `probe-p35-app-*`, which neither workflow listens for.
#
# usage: 04-app.sh
set -u
. "$(dirname "$0")/lib.sh"
op_token
mint_token 04-00-token
now >"$OUT/04-start.txt"
fresh_clone
printf 'main=%s\nparent=%s\n' "$BASE" "$PARENT" | tee "$OUT/04-01-commits.txt"
call 04-02-v0.0.1-before op GET "repos/$R/git/ref/tags/v0.0.1"
V001=$(jq -r .object.sha <<<"$BODY")
call 04-03-rulesets op GET "repos/$R/rulesets?includes_parents=true"

# The App: a tag `v*`, created, updated and deleted, over REST and over git.
call 04-10-v9.0.0-before op GET "repos/$R/git/ref/tags/v9.0.0"
call 04-11-app-rest-create app POST "repos/$R/git/refs" "{\"ref\":\"refs/tags/v9.0.0\",\"sha\":\"$BASE\"}"
push 04-12-app-git-create app "$BASE:refs/tags/v9.0.1"
call 04-13-app-rest-update app PATCH "repos/$R/git/refs/tags/v0.0.1" "{\"sha\":\"$BASE\",\"force\":true}"
push 04-14-app-git-update app --force "$BASE:refs/tags/v0.0.1"
call 04-15-app-rest-delete app DELETE "repos/$R/git/refs/tags/v0.0.1"
push 04-16-app-git-delete app ":refs/tags/v0.0.1"

# The App: the same on a tag that the ruleset does not cover, to tell its
# refusals from any other.
call 04-20-app-rest-create-control app POST "repos/$R/git/refs" "{\"ref\":\"refs/tags/probe-p35-app-rest\",\"sha\":\"$BASE\"}"
push 04-21-app-git-create-control app "$BASE:refs/tags/probe-p35-app-git"
call 04-22-app-rest-update-control app PATCH "repos/$R/git/refs/tags/probe-p35-app-rest" "{\"sha\":\"$PARENT\",\"force\":true}"
push 04-23-app-git-update-control app --force "$PARENT:refs/tags/probe-p35-app-git"
call 04-24-app-rest-delete-control app DELETE "repos/$R/git/refs/tags/probe-p35-app-rest"
push 04-25-app-git-delete-control app ":refs/tags/probe-p35-app-git"

# What the App's cases left.
call 04-30-v0.0.1-after op GET "repos/$R/git/ref/tags/v0.0.1"
[ "$(jq -r .object.sha <<<"$BODY")" = "$V001" ] && echo "v0.0.1 unchanged at $V001" || echo "v0.0.1 CHANGED"
call 04-31-v9.0.0-after op GET "repos/$R/git/ref/tags/v9.0.0"
call 04-32-v9.0.1-after op GET "repos/$R/git/ref/tags/v9.0.1"
call 04-33-controls-after op GET "repos/$R/git/matching-refs/tags/probe-p35-app"

# The operator, through the bypass of the admin role: a tag `v*` created,
# updated and deleted over REST and over git. Main holds no workflow, so none of
# these starts a run.
call 04-40-op-rest-create op POST "repos/$R/git/refs" "{\"ref\":\"refs/tags/v9.1.0\",\"sha\":\"$BASE\"}"
call 04-41-op-rest-update op PATCH "repos/$R/git/refs/tags/v9.1.0" "{\"sha\":\"$PARENT\",\"force\":true}"
call 04-42-op-rest-delete op DELETE "repos/$R/git/refs/tags/v9.1.0"
push 04-43-op-git-create op "$BASE:refs/tags/v9.1.1"
push 04-44-op-git-update op --force "$PARENT:refs/tags/v9.1.1"
push 04-45-op-git-delete op ":refs/tags/v9.1.1"
call 04-46-op-tags-after op GET "repos/$R/git/matching-refs/tags/v9."

# The rule suites that the ruleset recorded for these pushes, where GitHub keeps them.
call 04-50-rule-suites op GET "repos/$R/rulesets/rule-suites?time_period=hour&per_page=100"
