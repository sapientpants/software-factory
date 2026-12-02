#!/bin/sh
# Starts the test of the encoder against GitHub (SPEC 19.4) in the
# development VM, from a development build of the work tree's copy there
# (DEV-4, BOOT-2). A session or the operator runs it on the Mac, in the work
# tree, after `cargo xtask check`, whose copy of the work tree in the VM is
# what it builds; it builds nothing where a file of the work tree is not in
# that copy as it stands. The test writes two comments, a control and the
# encoder's, on the issue that the argument names, of the scratch repository, as the scratch App whose id and
# key the operator configuration of the VM's user names (DEV-4), and reads
# it back. It prints the comment's HTML and no value of a key. It exits with
# 0 only where the one test ran and passed. It uses `cargo test`, which
# runs the test whose name it is given, and not nextest, since this is no
# step of the set of DEV-2.
# The places of the copy and of the build output are those of `Vm::task` in
# xtask/src/vm.rs, as in readback.sh.
# SF_DEV_VM names another Lima instance than `sf-dev`.
set -eu
case ${1-} in
'' | *[!0-9]*)
  echo "usage: $0 <number of an issue of sapientpants/sf-scratch>" >&2
  exit 2
  ;;
esac
vm=${SF_DEV_VM:-sf-dev}
root=$(git rev-parse --show-toplevel)
cd "$root"
manifest=$(git ls-files -z --cached --others --exclude-standard | xargs -0 shasum -a 256) || {
  echo "encoder-github.sh: a file of the work tree cannot be read" >&2
  exit 1
}

echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "work tree: $(git rev-parse --short HEAD), $(git status --porcelain | wc -l | tr -d ' ') files changed"
# shellcheck disable=SC2016 # the VM's shell expands it
printf '%s\n' "$manifest" | limactl shell --workdir=/ "$vm" -- sh -c '
  set -eu
  cd "$HOME/sf/tree/$1"
  sha256sum --check --quiet - || {
    echo "the copy in the VM is not this work tree: run cargo xtask check first" >&2
    exit 1
  }
  CARGO_TARGET_DIR="$HOME/sf/target/$1"
  SF_ENCODER_ISSUE=$2
  export CARGO_TARGET_DIR SF_ENCODER_ISSUE
  output=$(mktemp)
  code=0
  "$HOME/.local/bin/mise" exec -- cargo test --locked -p factory-github --test encoder_github \
    -- --ignored --nocapture > "$output" 2>&1 || code=$?
  cat "$output"
  # A filter that matched no test would pass as well.
  if test "$code" -eq 0 && ! grep -q "^test result: ok\. 1 passed" "$output"; then
    echo "the test of the encoder against GitHub did not run" >&2
    code=1
  fi
  rm -f "$output"
  echo "the test of the encoder against GitHub exited with $code"
  exit "$code"
' sh "${root#/}" "$1"
