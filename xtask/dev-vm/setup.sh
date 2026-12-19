#!/bin/sh
# Gives the development VM what SPEC DEV-4 says it holds. The operator runs it
# on the Mac, again after the VM was created anew. A VM from an older
# `lima.yaml` is first deleted with `limactl delete --force sf-dev`, and
# `cargo xtask fetch` and `cargo xtask check` then create it anew:
#
#   xtask/dev-vm/setup.sh config
#   xtask/dev-vm/setup.sh key <the scratch App's key file on the Mac>
#   pbpaste | xtask/dev-vm/setup.sh token
#   xtask/dev-vm/setup.sh tools
#
# `tools` runs after `cargo xtask check`, whose `mise install` in the VM
# installed the toolchain and the check tools that it copies. `config` leaves
# a configuration that differs as it is: to replace an older one, the operator
# first removes it with `limactl shell sf-dev rm .config/sf/config.toml`.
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
# is the scratch App (docs/research/17-scratch-app.md). The toolchains
# directory and the tools directory are those that `tools` fills. The required
# check is the job `check` of the scratch repository's CI workflow (VAL-8), from
# GitHub Actions, whose check runs carry the App id 15368.
config() {
  cat <<'TOML'
schema_version = 1
data_dir = "/srv/sf/data"
tools_dir = "/srv/tools"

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

[ecosystem.rust]
toolchains_dir = "/srv/rustup/toolchains"

[prices."claude-opus-5-5"]
input = 4.00
output = 20.00
cache_read = 0.20
cache_write_5m = 5.00
cache_write_1h = 8.00

[prices."claude-sonnet-5-5"]
input = 2.00
output = 10.00
cache_read = 0.10
cache_write_5m = 2.50
cache_write_1h = 4.00

[[repository]]
name = "sapientpants/sf-scratch"
required_checks = [{ name = "check", app_id = 15368 }]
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
  tools)
    # The toolchain and the check tools that the scratch repository's files
    # name (WS-7, WS-7a), copied from what mise installed in the VM for the
    # factory repository into the directories of the configuration above. Root
    # owns them, so the VM's user can read them and replace nothing there.
    scratch=$(dirname "$0")/scratch
    channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$scratch/rust-toolchain.toml")
    test -n "$channel" || fail "$scratch/rust-toolchain.toml names no channel"
    # Each line `name = "version"` of the policy's table [tools].
    tools=$(awk '/^\[/ { in_tools = ($0 == "[tools]"); next }
      in_tools && /^[a-z][a-z0-9-]* = "[^"]*"$/ { gsub(/"/, "", $3); print $1 "@" $3 }' \
      "$scratch/.factory/policy.toml")
    # shellcheck disable=SC2016,SC2086 # the VM's shell expands it; one argument a tool
    guest '
      set -eu
      channel=$1
      shift
      toolchain=$channel-$(uname -m)-unknown-linux-gnu
      from=$HOME/.rustup/toolchains/$toolchain
      test -x "$from/bin/cargo" || { echo "$from holds no toolchain: run cargo xtask check first" >&2; exit 1; }
      sudo install -d -o root -g root -m 0755 /srv/rustup /srv/rustup/toolchains /srv/tools
      if test -d "/srv/rustup/toolchains/$toolchain"; then
        echo "/srv/rustup/toolchains/$toolchain is there already"
      else
        sudo cp -R "$from" "/srv/rustup/toolchains/.$toolchain"
        sudo chown -R root:root "/srv/rustup/toolchains/.$toolchain"
        sudo chmod -R go-w "/srv/rustup/toolchains/.$toolchain"
        sudo mv "/srv/rustup/toolchains/.$toolchain" "/srv/rustup/toolchains/$toolchain"
        echo "/srv/rustup/toolchains/$toolchain is written"
      fi
      for tool in "$@"; do
        name=${tool%@*}
        version=${tool#*@}
        to=/srv/tools/$name/$version
        if test -d "$to"; then
          echo "$to is there already"
          continue
        fi
        from=$HOME/.local/share/mise/installs/$name/$version
        test -d "$from" || { echo "$from is not there: mise installed no $name $version" >&2; exit 1; }
        sudo install -d -o root -g root -m 0755 "/srv/tools/$name" "/srv/tools/$name/.$version" "/srv/tools/$name/.$version/bin"
        # mise keeps some binaries one directory down, as cargo-deny in the
        # directory of its release archive.
        find "$from" -maxdepth 2 -type f -perm -u+x -exec sudo install -o root -g root -m 0755 {} "/srv/tools/$name/.$version/bin/" \;
        # WS-7a: a tool is present where its bin holds an executable file.
        test -n "$(ls "/srv/tools/$name/.$version/bin")" || {
          sudo rm -rf "/srv/tools/$name/.$version"
          echo "$from holds no executable file at its top or one directory down" >&2
          exit 1
        }
        sudo mv "/srv/tools/$name/.$version" "$to"
        echo "$to is written: $(ls "$to/bin" | tr "\n" " ")"
      done
    ' "$channel" $tools
    ;;
  *)
    fail "usage: setup.sh config | setup.sh key <file> | setup.sh token | setup.sh tools"
    ;;
esac
