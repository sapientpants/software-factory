# 21 - The factory's App

Recorded 2026-12-08. Resolves issue #271: the factory's App, created by hand in GitHub's settings and installed on this repository alone, before step 1 of 20.1 (SPEC GH-11b, BOOT-6). It is the counterpart of `17-scratch-app.md`, and GH-11a keeps the name of the App out of the spec, so this report is where its identifiers are read from.

Method: the operator created the App by hand in GitHub's settings on 2026-12-08, installed it, put its private key at `/etc/sf/app-key.pem` on the server, owned by the factory's user with mode 0600 (13.5, 16.4), and ran the script of section 3 there as that user. They brought back its output, which section 4 holds as printed. The script is handed over and recorded here, as the server's scripts are (D-59), not kept under `xtask/`.

The repository is public. The identifiers below are not secrets: an App's id and slug appear on every comment and check run it writes. The key is not in this repository, and its content appears nowhere in this report. A statement marked **(inference)** is a reading of a response, not something the response shows.

The script authenticates as the App, as was done for the scratch App: a JSON Web Token signed with the key file by `openssl`, valid for ten minutes. On top of the requests of `17-scratch-app.md` it does two things that the scratch App's read-back did not:

- **It lists the repositories the installation covers.** That needs an installation token, which `17-scratch-app.md` (section 4) did not create. The script creates one restricted to `metadata: read`, lists the repositories with it and revokes it. Those are the only writes it makes to GitHub.
- **It asks for the App by its slug without authenticating.** GitHub answers that request for an App that any account may install and not for one that only its owner's account may install. On 2026-12-08 an anonymous `GET /apps/sf-scratch-app` returned 404 and `GET /apps/github-actions` returned 200. That a 404 means "installable on this account only" is an **(inference)**. The settings page is the operator's to read.

It prints no value of the key, of the JSON Web Token or of a token, and keeps them in files of a directory that only the running user can read. It exits with 0 only where every line marked `ok` holds.

Before it was handed over it was tried in the development VM, against a stand-in for the API (`SF_GITHUB_API`) that checked the token's signature with the public key. The trial used an App that matches the table of 5.7 and one that holds `workflows: write`, can be installed by anyone and covers a second repository, and also an API that does not answer. Each `ok` and `differs` line came out as expected.

## 1. Answer

| The ticket asks | Answer |
|---|---|
| App id | 6124145 |
| Slug | `software-factory-sf-app` (the name is the same) |
| Installation id | 190641564, on the account `sapientpants` |
| Path of the key file | `/etc/sf/app-key.pem` on the server, owned by `sf:sf`, mode 0600, 1679 bytes |

## 2. The acceptance criteria of #271 against what GitHub returned

| Criterion | Observed |
|---|---|
| Owned by the operator's account | `GET /app`: `owner.login` is `sapientpants`. Created 2026-12-08T22:08:48Z |
| Installable on that account only | An anonymous `GET /apps/software-factory-sf-app` returned 404, as it did for the scratch App. That this means "installable on this account only" is an **(inference)**. The session did not read the settings page. The operator states that it shows "Only on this account" |
| No webhook | `GET /app`: `events` is empty. `GET /app/hook/config` returned 404, which is read as an inactive webhook, as in `17-scratch-app.md` **(inference)** |
| Exactly the permissions of the table of 5.7 | `GET /app`: `actions: read`, `checks: write`, `contents: write`, `issues: write`, `metadata: read`, `pull_requests: write`, `statuses: read`, and no other key. `GET /app/installations/190641564` returned the same seven. Neither holds `workflows` or `administration` (GH-11) |
| Installed on selected repositories, this repository alone | `GET /app`: `installations_count` is 1. `GET /app/installations`: one installation, 190641564, on `sapientpants`, `repository_selection: selected`, not suspended, created 2026-12-08T22:10:42Z. Under a token restricted to `metadata: read`, `GET /installation/repositories` listed `sapientpants/software-factory` alone (`total_count` 1), and the token was then revoked (204). `GET /repos/sapientpants/software-factory/installation` returned that installation, and `GET /repos/sapientpants/sf-scratch/installation` returned 404 |
| The key where 13.5 says, mode 0600, nowhere in this repository | `/etc/sf/app-key.pem`, `sf:sf`, mode 0600. `/etc/sf` is `root:root` 0755 and is in no git work tree. GitHub accepted a token whose issuer is 6124145 and whose signature this file made, so the file belongs to this App. No tracked file of this repository holds a key: on 2026-12-08 a `git grep` for a PEM private-key header found it only in the parser of `factory-github` and in tests that give that parser malformed keys. The operator states that no other copy of the key remains, on the Mac or in their home directory on the server |
| A script reads back both sets of permissions, recorded beside the scratch App's | Sections 3 and 4 |

## 3. The script

Run on the server, from wherever the file was copied to:

```sh
sudo -u sf sh -s -- <app id> < app-readback.sh
```

```sh
#!/bin/sh
# Reads back the factory's App from GitHub (SPEC 5.7, GH-11, GH-11b, #271),
# as the scratch App's was read back when it was created
# (docs/research/17-scratch-app.md). It is handed over and kept in
# docs/research/21-factory-app.md, as the server's scripts are (D-59). The
# operator runs it on the server as the factory's user, who alone reads the
# key file (13.5):
#
#   sudo -u sf sh -s -- <app id> < app-readback.sh
#
# A second argument names another key file than /etc/sf/app-key.pem.
#
# It authenticates as the App with a JSON Web Token that `openssl` signs
# with the key file, valid for ten minutes, and reads `GET /app`, the hook
# configuration and each installation. For each installation it creates a
# token restricted to `metadata: read`, lists the repositories the
# installation covers and revokes the token, the only writes it makes. It
# also asks GitHub for the App by its slug without authenticating, which is
# answered for an App that any account may install and not for one that its
# owner's account alone may install. It prints no value of the key, of the
# JSON Web Token or of a token, and keeps them in files of a directory that
# only the running user reads and that it removes on exit. It exits with 0
# only where every line it marks `ok` holds; a line marked `differs` says
# what it saw instead.
set -eu
umask 077

# SF_GITHUB_API names another API root, for a trial against a stand-in.
api=${SF_GITHUB_API:-https://api.github.com}
repository=sapientpants/software-factory
owner=${repository%%/*}
# The table of 5.7, sorted by key.
table='actions=read checks=write contents=write issues=write metadata=read pull_requests=write statuses=read'

app_id=${1:?usage: app-readback.sh <app id> [key file]}
key=${2:-/etc/sf/app-key.pem}
case $app_id in
  *[!0-9]* | '') echo "app-readback.sh: the App id is a number, not $app_id" >&2; exit 2 ;;
esac
for tool in openssl curl python3; do
  command -v "$tool" > /dev/null || { echo "app-readback.sh: $tool is not on the PATH" >&2; exit 2; }
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM
failed=0
ok() { echo "ok: $*"; }
differs() { echo "differs: $*"; failed=1; }
# expect <seen> <wanted> <line if equal> <line if not>
expect() { if test "$1" = "$2"; then ok "$3"; else differs "$4"; fi; }

# Reads a field of a JSON file, with a Python expression over `d`, and
# prints `unreadable` where the file holds no such field.
field() {
  python3 -c 'import json, sys
try:
    d = json.load(open(sys.argv[1]))
    v = eval(sys.argv[2])
except Exception:
    v = "unreadable"
print(v if isinstance(v, str) else json.dumps(v, sort_keys=True))' "$1" "$2"
}
# The permissions of a JSON file as `key=level` pairs sorted by key.
permissions() {
  python3 -c 'import json, sys
try:
    p = json.load(open(sys.argv[1]))["permissions"]
    print(" ".join(f"{k}={p[k]}" for k in sorted(p)))
except Exception:
    print("unreadable")' "$1"
}

# A request: method, path, the file of headers to send, the body to send or
# empty. Prints the status, 000 where no response came, and leaves the
# response in $work/body.
request() {
  method=$1 path=$2 headers=${3:-/dev/null} data=$4
  if test -n "$data"; then
    set -- --data-binary "$data"
  else
    set --
  fi
  status=$(curl -sS -X "$method" -o "$work/body" -w '%{http_code}' \
    -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' \
    -H 'User-Agent: sf-app-readback' \
    -H "@$headers" "$@" "$api$path") || status=000
  echo "$method $path: $status"
}

echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "user: $(id -un)"
echo "tools: $(openssl version), $(curl --version | head -n 1 | cut -d ' ' -f 1-2), $(python3 --version)"

echo "== the key file"
if test -f "$key"; then
  stat -c '%n %U:%G %a %s bytes' "$key"
  expect "$(stat -c %a "$key")" 600 "mode 0600" "mode $(stat -c %a "$key"), not 0600"
  expect "$(stat -c %U "$key")" "$(id -un)" "owned by $(id -un)" "owned by $(stat -c %U "$key"), not $(id -un)"
  stat -c '%n %U:%G %a' "$(dirname "$key")"
  if command -v git > /dev/null && git -C "$(dirname "$key")" rev-parse --show-toplevel > /dev/null 2>&1; then
    differs "$(dirname "$key") is inside a git work tree"
  else
    ok "$(dirname "$key") is inside no git work tree"
  fi
else
  differs "$key is not a file"
  exit 1
fi

echo "== a JSON Web Token as App $app_id"
b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
now=$(date +%s)
header=$(printf '{"alg":"RS256","typ":"JWT"}' | b64url)
claims=$(printf '{"iat":%d,"exp":%d,"iss":"%s"}' $((now - 60)) $((now + 540)) "$app_id" | b64url)
signature=$(printf '%s.%s' "$header" "$claims" | openssl dgst -sha256 -sign "$key" -binary | b64url)
printf 'Authorization: Bearer %s.%s.%s\n' "$header" "$claims" "$signature" > "$work/app"
echo "signed; not printed"

echo "== the App"
request GET /app "$work/app" ''
test "$status" = 200 || { differs "GitHub did not accept the token of App $app_id"; exit 1; }
cp "$work/body" "$work/app.json"
seen_id=$(field "$work/app.json" 'd["id"]')
seen_owner=$(field "$work/app.json" 'd["owner"]["login"]')
seen_events=$(field "$work/app.json" 'd["events"]')
echo "id: $seen_id"
slug=$(field "$work/app.json" 'd["slug"]')
echo "slug: $slug"
echo "name: $(field "$work/app.json" 'd["name"]')"
echo "owner: $seen_owner"
echo "created: $(field "$work/app.json" 'd["created_at"]')"
echo "events: $seen_events"
echo "installations_count: $(field "$work/app.json" 'd.get("installations_count")')"
app_permissions=$(permissions "$work/app.json")
echo "permissions: $app_permissions"
expect "$seen_id" "$app_id" "the key is App $app_id's" "the key is another App's"
expect "$seen_owner" "$owner" "owned by $owner" "not owned by $owner"
expect "$seen_events" '[]' "subscribed to no event" "subscribed to events"
expect "$app_permissions" "$table" "the App's permissions are the table of 5.7" "the App's permissions are not the table of 5.7, which is: $table"

request GET /app/hook/config "$work/app" ''
case $status in
  404) ok "no webhook configuration" ;;
  200) echo "hook: $(field "$work/body" '{k: d.get(k) for k in ("url", "content_type", "insecure_ssl")}')"
       expect "$(field "$work/body" 'd.get("url") or ""')" '' "no webhook URL" "a webhook URL is set" ;;
  *) differs "unexpected status for the hook configuration" ;;
esac

echo "== installable by whom (unauthenticated)"
request GET "/apps/$slug" '' ''
case $status in
  404) ok "GitHub does not show the App to an anonymous request: installable on $owner only (inference)" ;;
  200) differs "GitHub shows the App to an anonymous request: any account may install it" ;;
  *) differs "unexpected status for the App by its slug" ;;
esac

echo "== the installations"
request GET /app/installations "$work/app" ''
test "$status" = 200 || { differs "the installations could not be read"; exit 1; }
cp "$work/body" "$work/installations.json"
ids=$(field "$work/installations.json" '" ".join(str(i["id"]) for i in d)')
count=$(field "$work/installations.json" 'len(d)')
expect "$count" 1 "one installation" "$count installations"
for id in $ids; do
  request GET "/app/installations/$id" "$work/app" ''
  test "$status" = 200 || { differs "installation $id could not be read"; continue; }
  cp "$work/body" "$work/installation.json"
  echo "installation: $id"
  account=$(field "$work/installation.json" 'd["account"]["login"]')
  selection=$(field "$work/installation.json" 'd["repository_selection"]')
  suspended=$(field "$work/installation.json" 'd.get("suspended_at")')
  echo "account: $account"
  echo "repository_selection: $selection"
  echo "created: $(field "$work/installation.json" 'd["created_at"]')"
  echo "suspended: $suspended"
  echo "events: $(field "$work/installation.json" 'd["events"]')"
  installation_permissions=$(permissions "$work/installation.json")
  echo "permissions: $installation_permissions"
  expect "$account" "$owner" "on $owner" "not on $owner"
  expect "$selection" selected "on selected repositories" "not on selected repositories"
  expect "$suspended" null "not suspended" "suspended"
  expect "$installation_permissions" "$table" "the installation grants the table of 5.7" "the installation does not grant the table of 5.7, which is: $table"

  request POST "/app/installations/$id/access_tokens" "$work/app" '{"permissions":{"metadata":"read"}}'
  test "$status" = 201 || { differs "no token for installation $id"; continue; }
  python3 -c 'import json, sys
print("Authorization: Bearer " + json.load(open(sys.argv[1]))["token"])' "$work/body" > "$work/installation"
  echo "token permissions: $(permissions "$work/body"); token not printed"
  request GET '/installation/repositories?per_page=100' "$work/installation" ''
  if test "$status" = 200; then
    repositories=$(field "$work/body" '" ".join(sorted(r["full_name"] for r in d["repositories"]))')
    echo "total_count: $(field "$work/body" 'd["total_count"]')"
    echo "repositories: $repositories"
    expect "$repositories" "$repository" "the selection is $repository alone" "the selection is not $repository alone"
  else
    differs "the repositories of installation $id could not be listed"
  fi
  request DELETE /installation/token "$work/installation" ''
  expect "$status" 204 "the token is revoked" "the token was not revoked; it expires within the hour"
done

request GET "/repos/$repository/installation" "$work/app" ''
expect "$status" 200 "$repository has an installation of the App: $(field "$work/body" 'd.get("id")')" "$repository has no installation of the App"
# GH-11a allows the App on the scratch repository as well, but #271 asks for
# this repository alone, and one installation would cover both.
request GET "/repos/$owner/sf-scratch/installation" "$work/app" ''
expect "$status" 404 "$owner/sf-scratch has no installation of the App" "$owner/sf-scratch has an installation of the App"


if test "$failed" = 0; then echo "every line marked ok holds"; else echo "a line differs"; fi
exit "$failed"
```

## 4. The output

As the operator brought it back from the server, from the run of 2026-12-08 at 22:16:45Z.

```text
marc@media:~$ sudo -u sf sh -s -- 6124145 < ~/app-readback.sh
date: 2026-12-08T22:16:45Z
user: sf
tools: OpenSSL 3.5.10 1 Dec 2026 (Library: OpenSSL 3.5.10 1 Dec 2026), curl 8.14.1, Python 3.13.5
== the key file
/etc/sf/app-key.pem sf:sf 600 1679 bytes
ok: mode 0600
ok: owned by sf
/etc/sf root:root 755
ok: /etc/sf is inside no git work tree
== a JSON Web Token as App 6124145
signed; not printed
== the App
GET /app: 200
id: 6124145
slug: software-factory-sf-app
name: software-factory-sf-app
owner: sapientpants
created: 2026-12-08T22:08:48Z
events: []
installations_count: 1
permissions: actions=read checks=write contents=write issues=write metadata=read pull_requests=write statuses=read
ok: the key is App 6124145's
ok: owned by sapientpants
ok: subscribed to no event
ok: the App's permissions are the table of 5.7
GET /app/hook/config: 404
ok: no webhook configuration
== installable by whom (unauthenticated)
GET /apps/software-factory-sf-app: 404
ok: GitHub does not show the App to an anonymous request: installable on sapientpants only (inference)
== the installations
GET /app/installations: 200
ok: one installation
GET /app/installations/190641564: 200
installation: 190641564
account: sapientpants
repository_selection: selected
created: 2026-12-08T22:10:42.000Z
suspended: null
events: []
permissions: actions=read checks=write contents=write issues=write metadata=read pull_requests=write statuses=read
ok: on sapientpants
ok: on selected repositories
ok: not suspended
ok: the installation grants the table of 5.7
POST /app/installations/190641564/access_tokens: 201
token permissions: metadata=read; token not printed
GET /installation/repositories?per_page=100: 200
total_count: 1
repositories: sapientpants/software-factory
ok: the selection is sapientpants/software-factory alone
DELETE /installation/token: 204
ok: the token is revoked
GET /repos/sapientpants/software-factory/installation: 200
ok: sapientpants/software-factory has an installation of the App: 190641564
GET /repos/sapientpants/sf-scratch/installation: 404
ok: sapientpants/sf-scratch has no installation of the App
every line marked ok holds
```

## 5. What was not observed

- **That the App is installable on the operator's account only.** The anonymous 404 is the only evidence the session saw. That the settings page says so is the operator's statement of 2026-12-08 (section 2).
- **That no other copy of the key remains**, either on the operator's Mac, where the browser downloaded it, or in the operator's home directory on the server, where it was copied before it was installed. The script read the server's key file alone. That no copy remains is the operator's statement of 2026-12-08.
- **A ruleset bypass list** (GH-11). The App has been put on no list. The ruleset of 20.3 is created later in M1b (BOOT-6), and whether the App is on its list is read then.
- **Anything the App can do.** The only token was restricted to `metadata: read`, so nothing here says what the seven permissions allow or refuse.
