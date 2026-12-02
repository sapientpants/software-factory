#!/bin/sh
# Gives the development VM what SPEC DEV-4 says it holds. The operator runs it
# on the Mac, again after the VM was created anew. A VM from an older
# `lima.yaml` is first deleted with `limactl delete --force sf-dev`, and
# `cargo xtask fetch` and `cargo xtask check` then create it anew:
#
#   xtask/dev-vm/setup.sh config
#   xtask/dev-vm/setup.sh key <the scratch App's key file on the Mac>
#   pbpaste | xtask/dev-vm/setup.sh token
#
# `token` reads what `claude setup-token` gave. A value goes to the VM over
# standard input, so no command line holds one, and none is printed.
# SF_DEV_VM names another Lima instance than `sf-dev`.
set -eu
umask 077
vm=${SF_DEV_VM:-sf-dev}

fail() {
  echo "setup.sh: $*" >&2
  exit 1
}

# Runs the script $1 with `sh` in the VM, with the other arguments as $1 and on.
guest() {
  script=$1
  shift
  limactl shell --workdir=/ "$vm" -- sh -c "$script" sh "$@"
}

# Writes standard input to /etc/sf/$1 in the VM, with mode 0600 from the start
# and owned by the VM's user. The file there is replaced only by a whole one:
# $2 is the number of bytes it must have.
give() {
  # shellcheck disable=SC2016 # the VM's shell expands it
  guest '
    set -eu
    umask 077
    test -d /etc/sf || sudo install -d -o "$(id -un)" -g "$(id -gn)" -m 0700 /etc/sf
    new=$(mktemp "/etc/sf/.$1.XXXXXX")
    trap "rm -f -- \"$new\"" EXIT
    cat > "$new"
    test "$(wc -c < "$new")" -eq "$2" || { echo "the copy of $1 is not whole" >&2; exit 1; }
    chmod 0600 "$new"
    mv -- "$new" "/etc/sf/$1"
    echo "/etc/sf/$1 is written"
  ' "$1" "$2"
}

# The operator configuration of the VM, from the example of SPEC 16.4. The App
# is the scratch App (docs/research/17-scratch-app.md). It names no toolchains
# directory and no tools directory: the VM has neither yet.
config() {
  cat <<'TOML'
schema_version = 1
data_dir = "/srv/sf/data"

[credentials]
mode = "subscription"
subscription_token_file = "/etc/sf/subscription-token"

[github]
app_id = 5926866
private_key_file = "/etc/sf/app-key.pem"

[sandbox]
level = "process"

[agent]
cli = "/opt/claude-code/claude"

[prices."claude-opus-5-5"]
input = 4.00
output = 20.00
cache_read = 0.20
cache_write_5m = 5.00
cache_write_1h = 8.00

[[repository]]
name = "sapientpants/sf-scratch"
TOML
}

case "${1:-}" in
  config)
    # A configuration that differs is the operator's own, and stays.
    # shellcheck disable=SC2016 # the VM's shell expands it
    config | guest '
      set -eu
      umask 077
      test -d /srv/sf/data || sudo install -d -o "$(id -un)" -g "$(id -gn)" -m 0700 /srv/sf/data
      file=$HOME/.config/sf/config.toml
      mkdir -p "$HOME/.config/sf"
      new=$(mktemp "$file.XXXXXX")
      trap "rm -f -- \"$new\"" EXIT
      cat > "$new"
      if test -e "$file"; then
        cmp -s "$new" "$file" || { echo "$file differs, and is left as it is" >&2; exit 1; }
        echo "$file holds this already"
      else
        mv -- "$new" "$file"
        echo "$file is written"
      fi
    '
    ;;
  key)
    key=${2:-}
    test -f "$key" || fail "usage: setup.sh key <file>"
    test "$(/usr/bin/stat -f %Lp "$key")" = 600 || fail "$key has not mode 0600 (SPEC 13.5)"
    grep -q '^-----BEGIN .*PRIVATE KEY-----' "$key" || fail "$key holds no private key"
    give app-key.pem "$(($(wc -c < "$key")))" < "$key"
    ;;
  token)
    test ! -t 0 || fail "usage: pbpaste | setup.sh token"
    # `setup-token` breaks a long line, so the white space goes. printf is a
    # builtin of sh, so the value is on no command line.
    token=$(tr -d '[:space:]')
    case "$token" in
      *sk-ant-oat*sk-ant-oat*) fail "standard input holds more than one token" ;;
      *[!A-Za-z0-9_-]*) fail "standard input holds no token: a character is none of one" ;;
      sk-ant-oat*) ;;
      *) fail "standard input holds no token of \`claude setup-token\`" ;;
    esac
    # SEC-13 asks 32 bytes; the two tokens of probe P-42 had 108.
    test "${#token}" -ge 32 || fail "the token is shorter than 32 bytes (SPEC SEC-13)"
    printf %s "$token" | give subscription-token "${#token}"
    # Two tokens are no rule of what every token holds (P-42), so no failure.
    test "${#token}" -eq 108 ||
      echo "setup.sh: warning: the token has ${#token} bytes and those of P-42 had 108:" \
        "was it copied whole, and nothing else with it?" >&2
    ;;
  *)
    fail "usage: setup.sh config | setup.sh key <file> | setup.sh token"
    ;;
esac
