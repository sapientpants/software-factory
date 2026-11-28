#!/usr/bin/env bash
# P-35, step 3, with the operator's token: what the environment `release` does
# for refs that are no tag `v*`. The push of `probe/p-35` in step 1 started a run
# of the workflow `Other`; this script pushes the tag `p35-env`, which starts
# another, keeps both runs, and downloads the archive that the branch's run
# attested, for step 5.
#
# usage: 03-other.sh
set -u
. "$(dirname "$0")/lib.sh"
op_token
now >"$OUT/03-start.txt"
[ -d "$G/.git" ] || fresh_clone
git -C "$G" fetch -q "$URL" "refs/heads/$BRANCH"
SHA=$(git -C "$G" rev-parse FETCH_HEAD)

# A run that waits has had its job `environment` admitted by the environment,
# which is an answer too: it is kept, and the operator rejects the job.
admitted() {
  local s
  s=$(curl -sS "$API/repos/$R/actions/runs/$1" -H "Authorization: Bearer $OP_TOKEN" \
    -H "X-GitHub-Api-Version: $V" | jq -r .status)
  if [ "$s" = waiting ]; then
    echo "run $1 waits: the environment admitted its ref. Reject it at https://github.com/$R/actions/runs/$1" |
      tee -a "$OUT/03-admitted.txt"
  fi
}

# The run on the branch.
wait_run other.yml "$BRANCH" 03-00-no-branch-run
BRANCH_RUN=$RUN
wait_status "$BRANCH_RUN" completed waiting || exit 1
keep_run 03-10-branch "$BRANCH_RUN"
admitted "$BRANCH_RUN"
mkdir -p "$OUT/archives/other-branch"
gh run download "$BRANCH_RUN" --repo "$R" --name archive --dir "$OUT/archives/other-branch"
(cd "$OUT/archives/other-branch" && ls -l && shasum -a 256 -c ./*.sha256) | tee "$OUT/03-11-download.txt"

# A tag that is no `v*`: the ruleset does not cover it, and the environment must
# not admit it.
push 03-20-push-tag op "$SHA:refs/tags/p35-env"
wait_run other.yml p35-env 03-21-no-tag-run
TAG_RUN=$RUN
wait_status "$TAG_RUN" completed waiting || exit 1
keep_run 03-30-tag "$TAG_RUN"
admitted "$TAG_RUN"

call 03-40-deployments op GET "repos/$R/deployments?environment=$ENV_NAME&per_page=100"
