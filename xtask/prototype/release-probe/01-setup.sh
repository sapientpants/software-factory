#!/usr/bin/env bash
# P-35, step 1, with the operator's token: the environment `release`, the tag
# ruleset, and the branch `probe/p-35` with the two stand-in workflows.
#
# The environment comes before the branch: a job that names an environment that
# does not exist creates it, unprotected, and the push of the branch starts the
# workflow `Other`, whose job `environment` names it.
#
# usage: 01-setup.sh
set -u
. "$(dirname "$0")/lib.sh"
op_token
now >"$OUT/01-start.txt"

call 01-00-user op GET user
OP_ID=$(jq -r .id <<<"$BODY")
OP_LOGIN=$(jq -r .login <<<"$BODY")
echo "operator: $OP_LOGIN ($OP_ID)"

# What the repository holds before.
call 01-01-repo op GET "repos/$R"
call 01-02-rulesets-before op GET "repos/$R/rulesets"
call 01-03-environments-before op GET "repos/$R/environments"
call 01-04-tags-before op GET "repos/$R/tags?per_page=100"
call 01-05-releases-before op GET "repos/$R/releases"

# DEV-12, the environment: tags `v*` alone, and the operator as its required
# reviewer. Self-review is not prevented, so that the operator, who pushes the
# tag, may approve.
call 01-10-environment op PUT "repos/$R/environments/$ENV_NAME" "$(jq -nc --argjson id "$OP_ID" '{
  wait_timer: 0,
  prevent_self_review: false,
  reviewers: [{type: "User", id: $id}],
  deployment_branch_policy: {protected_branches: false, custom_branch_policies: true}
}')"
expect 200
call 01-11-environment-policy op POST "repos/$R/environments/$ENV_NAME/deployment-branch-policies" \
  '{"name":"v*","type":"tag"}'
expect 200 201
call 01-12-environment-read op GET "repos/$R/environments/$ENV_NAME"
call 01-13-environment-policies-read op GET "repos/$R/environments/$ENV_NAME/deployment-branch-policies"

# DEV-12, the tags: creation, update and deletion of `v*` restricted, with the
# repository-admin role (id 5) as the only bypass actor.
call 01-20-ruleset op POST "repos/$R/rulesets" "$(jq -nc --arg n "$RULESET_NAME" '{
  name: $n,
  target: "tag",
  enforcement: "active",
  conditions: {ref_name: {include: ["refs/tags/v*"], exclude: []}},
  bypass_actors: [{actor_id: 5, actor_type: "RepositoryRole", bypass_mode: "always"}],
  rules: [{type: "creation"}, {type: "update"}, {type: "deletion"}]
}')"
expect 201
RULESET_ID=$(jq -r .id <<<"$BODY")
call 01-21-ruleset-read op GET "repos/$R/rulesets/$RULESET_ID"

# The branch: one commit on main that adds the two workflows. The operator's
# token holds the scope `workflow`.
fresh_clone
git -C "$G" checkout -q -b "$BRANCH" "$BASE"
mkdir -p "$G/.github/workflows"
cp "$HERE/stand-in/release.yml" "$HERE/stand-in/other.yml" "$G/.github/workflows/"
git -C "$G" add .github/workflows
git -C "$G" commit -q -m "P-35: the stand-in release workflow and the other workflow"
HEAD_SHA=$(git -C "$G" rev-parse HEAD)
printf 'main=%s\nparent=%s\nprobe/p-35=%s\n' "$BASE" "$PARENT" "$HEAD_SHA" | tee "$OUT/01-30-commits.txt"
push 01-31-push-branch op "$HEAD_SHA:refs/heads/$BRANCH"
[ "$CODE" = 0 ] || exit 1

echo
echo "Next: 02-tag.sh v0.0.1 (approve), 02-tag.sh v0.0.2 (approve), 02-tag.sh v0.0.3 (reject)."
