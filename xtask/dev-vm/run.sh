#!/bin/sh
# Starts `sf run` (SPEC CLI-3) in the development VM on one issue of the
# scratch repository, from a development build of the work tree's copy there
# (DEV-4, BOOT-2), and stops it, for M1a's exit check (22). The operator runs
# it on the Mac, in the work tree, after `cargo xtask check`, whose copy of
# the work tree in the VM is what it builds; it builds nothing where a file
# of the work tree is not in that copy as it stands.
#
#   xtask/dev-vm/run.sh <n>          # sf run sapientpants/sf-scratch#<n>
#   xtask/dev-vm/run.sh interrupt    # SIGINT to the sf run of the VM
#   xtask/dev-vm/run.sh kill         # SIGKILL to the sf run of the VM
#
# `<n>` runs the command with the operator configuration of the VM's user,
# then writes what `sf run` wrote, its report and any refusal, to the
# standard output, says how many lines of it hold the value of the
# subscription token, and prints no value. It exits with the status of
# `sf run`. Run again on the same issue it resumes the run from the journal
# (ORCH-8). The repository is the scratch repository and no other: a
# development build runs against no other (BOOT-2).
#
# `interrupt` and `kill` are run from a second terminal while `<n>` runs in
# the first. Ctrl-C in the first ends the shell on the Mac and not `sf run`
# in the VM, which then still holds the store lock: stop it with one of the
# two. Each finds the one `sf run` of the VM's user, refuses where there is
# none or more than one, lists the processes of that user, sends the signal
# and waits up to 120 s for `sf run` to end, then lists the processes again.
# The first list shows whether a stage was running: a stage that started no
# activity yet is dropped as a kill drops it, so where it shows no `bwrap`,
# send the signal again on a run that is started again. `interrupt` is the
# shutdown of ORCH-8, which records the activity as ended, and fails where it
# took longer than the 30 s of 19.3; `kill` records nothing, and leaves the
# row that the next start reaps (ORCH-8). The lists hold every process of
# the user but those of this script's own session.
# The places of the copy and of the build output are those of `Vm::task` in
# xtask/src/vm.rs, as in readback.sh.
# SF_DEV_VM names another Lima instance than `sf-dev`.
set -eu
vm=${SF_DEV_VM:-sf-dev}
repo=sapientpants/sf-scratch

usage() {
  echo "usage: $0 <number of an issue of $repo> | $0 interrupt | $0 kill" >&2
  exit 2
}

# Sends the signal of the argument to the one `sf run` of the VM's user and
# waits for it to end.
signal_sf_run() {
  # shellcheck disable=SC2016 # the VM's shell expands it
  limactl shell --workdir=/ "$vm" -- sh -c '
    set -eu
    session=$(ps -o sid= -p $$ | tr -d " ")
    processes() {
      ps -u "$(id -u)" -o sid=,pid=,etime=,args= | awk -v own="$session" "\$1 != own"
    }
    # By the name of the process, so that no shell whose script names
    # `sf run` matches.
    pids=$(ps -u "$(id -u)" -o pid=,comm=,args= |
      grep -E "^ *[0-9]+ sf .*/debug/sf run " | awk "{ print \$1 }" || true)
    case $pids in
    "") echo "no sf run is running in the VM" >&2; exit 1 ;;
    *[!0-9]*) echo "more than one sf run is running in the VM:" $pids >&2; exit 1 ;;
    esac
    echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "== the processes of $(id -un): session, pid, elapsed time, command"
    processes
    kill -s "$1" "$pids"
    echo "sent SIG$1 to $pids"
    waited=0
    while kill -0 "$pids" 2> /dev/null; do
      test "$waited" -lt 120 || { echo "$pids is still running after 120 s" >&2; exit 1; }
      sleep 1
      waited=$((waited + 1))
    done
    echo "$pids has ended after $waited s"
    echo "== the processes of $(id -un) left"
    processes
    if test "$1" = INT && test "$waited" -gt 30; then
      echo "the shutdown took longer than the 30 s of 19.3" >&2
      exit 1
    fi
  ' sh "$1"
}

test $# -eq 1 || usage
case $1 in
interrupt)
  signal_sf_run INT
  exit
  ;;
kill)
  signal_sf_run KILL
  exit
  ;;
'' | *[!0-9]*) usage ;;
esac

root=$(git rev-parse --show-toplevel)
cd "$root"
manifest=$(git ls-files -z --cached --others --exclude-standard | xargs -0 shasum -a 256) || {
  echo "run.sh: a file of the work tree cannot be read" >&2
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
  cd /
  report=$(mktemp)
  trap "rm -f -- \"$report\"" EXIT
  code=0
  echo "sf run $2, $("$CARGO_TARGET_DIR/debug/sf" --version)" >&2
  "$CARGO_TARGET_DIR/debug/sf" run "$2" > "$report" 2>&1 || code=$?
  cat "$report"
  token=$(sed -n "s/^subscription_token_file = \"\(.*\)\"$/\1/p" "$HOME/.config/sf/config.toml")
  if test -r "$token"; then
    # The value without the white space at its end, as SEC-13 reads it.
    value=$(sed "s/[[:space:]]*\$//" "$token")
    lines=0
    if test -n "$value"; then lines=$(grep -c -F -e "$value" "$report" || true); fi
    echo "lines of the report that hold the value of the token: $lines" >&2
  else
    echo "the token file was not found in the operator configuration, so the report was not searched for its value" >&2
    code=1
  fi
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)" >&2
  echo "sf run exited with $code" >&2
  exit "$code"
' sh "${root#/}" "$repo#$1"
