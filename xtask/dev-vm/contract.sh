#!/bin/sh
# Starts `sf contract` (SPEC CLI-8) in the development VM, from a
# development build of the work tree's copy there (DEV-4, BOOT-2), with the
# model that the argument names. A session or the operator runs it on the
# Mac, in the work tree, after `cargo xtask check`, whose copy of the work
# tree in the VM is what it builds; it builds nothing where a file of the
# work tree is not in that copy as it stands. The second argument is the
# effort of the sessions, one that the agent CLI knows (AG-1). The command
# runs the cases of
# the contract test against the agent CLI and the subscription token of the
# operator configuration of the VM's user, each session inside the sandbox
# at the configured level; each session counts against the operator's plan.
# The lines of the streams go to the standard output, as `sf contract` writes
# them, and the report and what this script says to the standard error. It
# then says how many lines of the streams hold the value of the token, and
# prints no value. It exits with the status of `sf contract`: 0 only where
# every case passed.
# The places of the copy and of the build output are those of `Vm::task` in
# xtask/src/vm.rs, as in readback.sh.
# SF_DEV_VM names another Lima instance than `sf-dev`.
set -eu
case ${1-}/${2-} in
/* | -* | */ | */-*)
  echo "usage: $0 <model id> <effort>" >&2
  exit 2
  ;;
esac
vm=${SF_DEV_VM:-sf-dev}
root=$(git rev-parse --show-toplevel)
cd "$root"
manifest=$(git ls-files -z --cached --others --exclude-standard | xargs -0 shasum -a 256) || {
  echo "contract.sh: a file of the work tree cannot be read" >&2
  exit 1
}

echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)" >&2
echo "work tree: $(git rev-parse --short HEAD), $(git status --porcelain | wc -l | tr -d ' ') files changed" >&2
# shellcheck disable=SC2016 # the VM's shell expands it
printf '%s\n' "$manifest" | limactl shell --workdir=/ "$vm" -- sh -c '
  set -eu
  cd "$HOME/sf/tree/$1"
  sha256sum --check --quiet - || {
    echo "the copy in the VM is not this work tree: run cargo xtask check first" >&2
    exit 1
  }
  CARGO_TARGET_DIR="$HOME/sf/target/$1"
  export CARGO_TARGET_DIR
  "$HOME/.local/bin/mise" exec -- cargo build --quiet --locked -p factory-cli >&2
  streams=$(mktemp)
  code=0
  "$CARGO_TARGET_DIR/debug/sf" contract --model "$2" --effort "$3" > "$streams" || code=$?
  cat "$streams"
  token=$(sed -n "s/^subscription_token_file = \"\(.*\)\"$/\1/p" "$HOME/.config/sf/config.toml")
  if test -r "$token"; then
    echo "lines of the streams that hold the value of the token: $(grep -c -F -f "$token" "$streams" || true)" >&2
  else
    echo "the token file was not found in the operator configuration, so the streams were not searched for its value" >&2
    code=1
  fi
  rm -f "$streams"
  echo "sf contract exited with $code" >&2
  exit "$code"
' sh "${root#/}" "$1" "$2"
