#!/bin/sh
# Prepares the scratch repository for the runs of M1a and M1b (SPEC BOOT-6),
# and reads back what it holds. The operator runs it on the Mac, in the work
# tree, with their own `gh` login:
#
#   xtask/dev-vm/scratch.sh push     # the files of xtask/dev-vm/scratch/ onto the default branch
#   xtask/dev-vm/scratch.sh labels   # the labels of 5.2, then `check`
#   xtask/dev-vm/scratch.sh check    # reads back; changes nothing
#   xtask/dev-vm/scratch.sh verify   # the verify commands on the default branch, in the VM
#
# `push` commits the tracked files of xtask/dev-vm/scratch/ onto the default
# branch of the scratch repository, which has no ruleset, as the operator, and
# leaves every other file of that branch as it is. The crate's code under
# src/ is the runs' to change: `push` writes a file there only where the
# branch lacks it, and `check` reports one that differs and fails on none
# (#268). Its files include the CI
# workflow, so the operator's `gh` login needs the scope `workflow`. `labels`
# creates each label of xtask/dev-vm/labels.tsv, or sets the colour and the
# description of one that is there. The labels are the operator's inputs to the factory, so the
# operator runs it on their own instruction (D-21, GH-3a). `check` exits with
# 0 only where every line it prints says `ok`. `verify` clones the default
# branch in the development VM, without a credential, and runs the verify
# commands of xtask/dev-vm/scratch/.factory/policy.toml there as one command
# line with `sf sandbox exec` (CLI-6), with each check tool of that policy, from
# the build of `sf` that xtask/dev-vm/readback.sh made: run that first. It
# exits with the status of `sf sandbox exec`.
# SF_SCRATCH names another repository than `sapientpants/sf-scratch`.
set -eu
repo=${SF_SCRATCH:-sapientpants/sf-scratch}
root=$(git rev-parse --show-toplevel)
cd "$root"
tree=xtask/dev-vm/scratch
rows=xtask/dev-vm/labels.tsv

fail() {
  echo "scratch.sh: $*" >&2
  exit 1
}

# Whether the factory's runs on the repository change the path $1, of the
# tree: the crate's code, which merged runs leave as they changed it.
runs_change() {
  case "$1" in
    src/*) return 0 ;;
    *) return 1 ;;
  esac
}

# The rows of labels.tsv, without its comments and blank lines.
label_rows() {
  grep -v -e '^#' -e '^$' "$rows"
}

push() {
  test -z "$(git status --porcelain -- "$tree")" ||
    fail "$tree has changes that are not committed: commit them first"
  work=$(mktemp -d)
  trap 'rm -rf -- "$work"' EXIT
  gh repo clone "$repo" "$work/clone" -- --quiet
  # The files of the tree have plain names, with no white space.
  for file in $(git ls-files -- "$tree"); do
    to=$work/clone/${file#"$tree"/}
    if runs_change "${file#"$tree"/}" && test -e "$to"; then
      continue
    fi
    mkdir -p "$(dirname "$to")"
    cp -- "$file" "$to"
  done
  cd "$work/clone"
  git add --all
  if git diff --cached --quiet; then
    echo "the default branch of $repo holds these files already"
    return
  fi
  git diff --cached --stat
  git commit --quiet -m "The policy, AGENTS.md, the CI workflow and the crate of the scratch repository" \
    -m "From $tree of sapientpants/software-factory at $(git -C "$root" rev-parse --short HEAD) (SPEC BOOT-6)."
  git push --quiet origin HEAD
  echo "pushed $(git rev-parse --short HEAD) to the default branch of $repo"
}

labels() {
  label_rows | while IFS="$(printf '\t')" read -r name colour description; do
    gh label create "$name" --repo "$repo" --color "$colour" --description "$description" --force
  done
}

check() {
  failed=0
  ok() { echo "ok: $*"; }
  bad() {
    echo "FAILED: $*"
    failed=1
  }
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse --short HEAD), whose files of $tree are compared"

  echo "== the labels of 5.2 (GH-3a)"
  there=$(gh api --paginate "repos/$repo/labels?per_page=100" --jq '.[].name')
  for name in $(label_rows | cut -f 1); do
    if printf '%s\n' "$there" | grep -Fxq -- "$name"; then
      ok "$name"
    elif other=$(printf '%s\n' "$there" | grep -Fxi -- "$name"); then
      bad "$name is there only as $other"
    else
      bad "$name is missing"
    fi
  done

  echo "== the rules for the name of a work branch (GH-22)"
  rules=$(gh api --paginate "repos/$repo/rules/branches/factory/issue-1?per_page=100" \
    --jq '.[] | "\(.type) of ruleset \(.ruleset_id) (\(.ruleset_source_type) \(.ruleset_source))"')
  if test -z "$rules"; then ok "GitHub lists no rule for factory/issue-1"; else
    printf '%s\n' "$rules" | while IFS= read -r rule; do echo "FAILED: $rule"; done
    failed=1
  fi

  echo "== the branches named factory (8.2)"
  if gh api "repos/$repo/git/ref/heads/factory" > /dev/null 2>&1; then
    bad "the branch factory exists"
  else
    ok "no branch factory"
  fi
  others=$(gh api --paginate "repos/$repo/git/matching-refs/heads/factory/?per_page=100" --jq '.[].ref')
  if test -z "$others"; then ok "no branch below factory/"; else
    echo "branches below factory/, which a run leaves (5.6):"
    printf '%s\n' "$others"
  fi

  echo "== the default branch"
  branch=$(gh api "repos/$repo" --jq .default_branch)
  head=$(gh api "repos/$repo/commits/$branch" --jq .sha)
  echo "$branch at $head"
  for file in $(git ls-files -- "$tree"); do
    path=${file#"$tree"/}
    theirs=$(gh api "repos/$repo/contents/$path?ref=$head" --jq .sha 2> /dev/null) || theirs=
    if test "$theirs" = "$(git rev-parse "HEAD:$file")"; then
      ok "$path is that of $tree"
    elif runs_change "$path" && test -n "$theirs"; then
      echo "changed by runs: $path differs from that of $tree"
    else
      bad "$path is not that of $tree: run \`scratch.sh push\`"
    fi
  done
  gh api "repos/$repo/git/trees/$head?recursive=1" --jq '.tree[] | "\(.mode) \(.path)"'

  exit "$failed"
}

verify() {
  policy=$tree/.factory/policy.toml
  # The quoted lines of the table [verify], joined by ` && `.
  commands=$(awk '/^\[/ { in_verify = ($0 == "[verify]"); next }
    in_verify && /^  "/ { sub(/^  "/, ""); sub(/",?$/, ""); joined = joined (joined == "" ? "" : " && ") $0 }
    END { print joined }' "$policy")
  test -n "$commands" || fail "$policy holds no verify command"
  tools=$(awk '/^\[/ { in_tools = ($0 == "[tools]"); next }
    in_tools && /^[a-z][a-z0-9-]* = "[^"]*"$/ { gsub(/"/, "", $3); print "--tool=" $1 "=" $3 }' "$policy")
  echo "verify: $commands"
  # shellcheck disable=SC2016,SC2086 # the VM's shell expands it; one argument a tool
  limactl shell --workdir=/ "${SF_DEV_VM:-sf-dev}" -- sh -c '
    set -eu
    sf=$HOME/sf/target/$1/debug/sf
    repo=$2
    commands=$3
    shift 3
    test -x "$sf" || { echo "$sf is not there: run xtask/dev-vm/readback.sh first" >&2; exit 1; }
    work=$(mktemp -d)
    trap "rm -rf -- \"$work\"" EXIT
    git clone --quiet --depth=1 "https://github.com/$repo" "$work/clone"
    echo "head: $(git -C "$work/clone" rev-parse HEAD)"
    "$sf" sandbox exec --dir "$work/clone" "$@" -- sh -c "$commands"
  ' sh "${root#/}" "$repo" "$commands" $tools
}

case "${1:-}" in
  push) push ;;
  verify) verify ;;
  labels)
    labels
    check
    ;;
  check) check ;;
  *) fail "usage: scratch.sh push | scratch.sh labels | scratch.sh check | scratch.sh verify" ;;
esac
