#!/usr/bin/env bash
# P-35, step 2, with the operator's token: push a tag `v*` at the head of
# `probe/p-35`, keep what the run looks like while its job `publish` waits for
# the environment, let the operator approve or reject it in the browser, and keep
# the run, the review and the release afterwards.
#
# usage: 02-tag.sh <tag>      e.g. 02-tag.sh v0.0.1
set -u
. "$(dirname "$0")/lib.sh"
TAG=${1:?usage: 02-tag.sh <tag>}
P=02-$TAG
op_token
[ -d "$G/.git" ] || fresh_clone
git -C "$G" fetch -q "$URL" "refs/heads/$BRANCH"
SHA=$(git -C "$G" rev-parse FETCH_HEAD)
echo "$(now) $TAG at $SHA" | tee "$OUT/$P-00-start.txt"

# The operator's push, past the ruleset by the bypass of the admin role.
push "$P-01-push" op "$SHA:refs/tags/$TAG"
[ "$CODE" = 0 ] || exit 1

wait_run release.yml "$TAG" "$P-02-no-run"
wait_status "$RUN" waiting completed || exit 1
keep_run "$P-10-held" "$RUN"
call "$P-11-pending-deployments" op GET "repos/$R/actions/runs/$RUN/pending_deployments"
call "$P-12-deployments" op GET "repos/$R/deployments?environment=$ENV_NAME&ref=$TAG"
DEPLOYMENT=$(jq -r '.[0].id // empty' <<<"$BODY")
if [ -n "$DEPLOYMENT" ]; then
  call "$P-13-deployment-statuses-held" op GET "repos/$R/deployments/$DEPLOYMENT/statuses"
fi

echo
echo "The run: https://github.com/$R/actions/runs/$RUN"
echo "Approve or reject the job 'publish' there, as the run of this tag asks (see README.md)."
read -r -p "Press Enter once it is done. " _
echo "$(now) the operator pressed Enter" >>"$OUT/$P-00-start.txt"

wait_status "$RUN" completed || exit 1
keep_run "$P-20-done" "$RUN"
call "$P-21-approvals" op GET "repos/$R/actions/runs/$RUN/approvals"
if [ -n "$DEPLOYMENT" ]; then
  call "$P-22-deployment-statuses-done" op GET "repos/$R/deployments/$DEPLOYMENT/statuses"
fi
call "$P-23-release" op GET "repos/$R/releases/tags/$TAG"
if [ "$STATUS" = 200 ]; then
  mkdir -p "$OUT/archives/$TAG"
  gh release download "$TAG" --repo "$R" --dir "$OUT/archives/$TAG" --clobber
  (cd "$OUT/archives/$TAG" && ls -l && shasum -a 256 -c ./*.sha256) | tee "$OUT/$P-24-download.txt"
fi
