#!/bin/sh
# Reads back what the development VM holds (SPEC DEV-4) and runs `sf doctor`
# there from a development build (CLI-1). The operator runs it on the Mac, in
# the work tree, after `cargo xtask check`, whose copy of the work tree in the
# VM is what it builds. It builds nothing where a file of the work tree is not
# in that copy as it stands. It prints no value of a token or of a key, and
# writes the build output and what `sf doctor` writes (16.4). It exits with 0
# only where `sf doctor` ran and passed. The lines above the report of
# `sf doctor` are to be read: they do not change the exit status.
# The places of the copy and of the build output are those of `Vm::task` in
# xtask/src/vm.rs.
# SF_DEV_VM names another Lima instance than `sf-dev`.
set -eu
vm=${SF_DEV_VM:-sf-dev}
root=$(git rev-parse --show-toplevel)
cd "$root"
manifest=$(git ls-files -z --cached --others --exclude-standard | xargs -0 shasum -a 256) || {
  echo "readback.sh: a file of the work tree cannot be read" >&2
  exit 1
}

echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "work tree: $(git rev-parse --short HEAD), $(git status --porcelain | wc -l | tr -d ' ') files changed"
# shellcheck disable=SC2016 # the VM's shell expands it
printf '%s\n' "$manifest" | limactl shell --workdir=/ "$vm" -- sh -c '
  set -eu
  echo "== the VM"
  uname -srm
  echo "== the agent CLI"
  stat -c "%n %U:%G %a %s bytes" /opt/claude-code /opt/claude-code/claude || true
  sha256sum /opt/claude-code/claude || true
  /opt/claude-code/claude --version < /dev/null || true
  echo "== the credential files"
  stat -c "%n %U:%G %a %s bytes" /etc/sf /etc/sf/subscription-token /etc/sf/app-key.pem || true
  echo "lines in the token file: $(wc -l < /etc/sf/subscription-token || true)"
  echo "== a login of the CLI itself"
  if test -e "$HOME/.claude/.credentials.json"; then echo "there is one"; else echo "none"; fi
  echo "== the toolchains and the check tools (WS-7, WS-7a)"
  stat -c "%n %U:%G %a" /srv/rustup/toolchains /srv/rustup/toolchains/* /srv/tools /srv/tools/*/* /srv/tools/*/*/bin/* || true
  echo "== the operator configuration"
  stat -c "%n %U:%G %a" "$HOME/.config/sf/config.toml" /srv/sf/data || true
  cat "$HOME/.config/sf/config.toml" || true
  echo "== sf doctor, from a development build"
  cd "$HOME/sf/tree/$1"
  sha256sum --check --quiet - || {
    echo "the copy in the VM is not this work tree: run cargo xtask check first" >&2
    exit 1
  }
  CARGO_TARGET_DIR="$HOME/sf/target/$1"
  export CARGO_TARGET_DIR
  "$HOME/.local/bin/mise" exec -- cargo build --quiet --locked -p factory-cli
  code=0
  "$CARGO_TARGET_DIR/debug/sf" doctor || code=$?
  echo "sf doctor exited with $code"
  exit "$code"
' sh "${root#/}"
