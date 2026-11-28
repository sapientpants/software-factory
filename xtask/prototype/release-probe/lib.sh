# Common parts of the scripts of probe P-35 (#139). Sourced, not run. Throwaway code.
# shellcheck disable=SC2034,SC2016 # the variables are the scripts'; the helper's $PW is git's
#
# Runs against the scratch repository only. The operator's token is the one `gh`
# holds; the App's installation token is minted as in the probes of #82
# (`prototype/app-token-probes`), lives in a shell variable for the length of one
# script and is revoked at its end. Nothing here writes a token to a file.

OWNER=sapientpants
REPO=sf-scratch
R=$OWNER/$REPO
API=https://api.github.com
URL=https://github.com/$R.git
APP_ID=5926866
INSTALLATION_ID=185898834
KEY=${SF_SCRATCH_APP_KEY:-$HOME/Projects/sf-scratch-app/sf-scratch-app.2026-11-25.private-key.pem}
V=2026-03-10 # the version GH-17 pins

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
OUT=$HERE/results
WORK=${SF_P35_WORK:-$HOME/.cache/sf-p35}
G=$WORK/repo
BRANCH=probe/p-35
ENV_NAME=release
RULESET_NAME=p35-tags
mkdir -p "$OUT" "$WORK"

# git reads no configuration but the work repository's own: no credential helper
# of the Mac and no identity of the operator. A push names its token itself.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
export GIT_AUTHOR_NAME="sf probe" GIT_AUTHOR_EMAIL="probe@sf-scratch.invalid"
export GIT_COMMITTER_NAME="sf probe" GIT_COMMITTER_EMAIL="probe@sf-scratch.invalid"

now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# The operator's token, as gh holds it.
op_token() {
  OP_TOKEN=$(gh auth token)
  export OP_TOKEN
}

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

# app_jwt: a JSON Web Token for the App, valid for five minutes.
app_jwt() {
  local t header payload sig
  t=$(date +%s)
  header=$(printf '{"alg":"RS256","typ":"JWT"}' | b64url)
  payload=$(printf '{"iat":%d,"exp":%d,"iss":"%s"}' $((t - 60)) $((t + 300)) "$APP_ID" | b64url)
  sig=$(printf '%s.%s' "$header" "$payload" | openssl dgst -sha256 -sign "$KEY" -binary | b64url)
  printf '%s.%s.%s' "$header" "$payload" "$sig"
}

# mint_token <name>: sets TOKEN to a new installation token, restricted to the
# scratch repository as GH-12 has it. The response is kept without the token.
mint_token() {
  local resp
  resp=$(curl -sS -X POST "$API/app/installations/$INSTALLATION_ID/access_tokens" \
    -H "Authorization: Bearer $(app_jwt)" -H "Accept: application/vnd.github+json" \
    -H "X-GitHub-Api-Version: $V" -d "{\"repositories\":[\"$REPO\"]}")
  TOKEN=$(jq -r '.token // empty' <<<"$resp")
  if [ -z "$TOKEN" ]; then
    echo "no installation token: $(jq -c 'del(.token)' <<<"$resp")" >&2
    exit 1
  fi
  jq '.token = "<removed>" | .repositories |= map({id, full_name, private})' <<<"$resp" >"$OUT/$1.json"
  export TOKEN
  trap revoke_token EXIT
}

revoke_token() {
  local code
  code=$(curl -sS -o /dev/null -w '%{http_code}' -X DELETE "$API/installation/token" \
    -H "Authorization: Bearer $TOKEN" -H "Accept: application/vnd.github+json" -H "X-GitHub-Api-Version: $V")
  echo "token revoked: $code" | tee -a "$OUT/token-revocations.txt"
}

# call <name> <app|op> <method> <path> [body]
# One REST request. Kept in $OUT/<name>.txt: the time, the request, the status
# line, four headers, a blank line and the body. BODY holds the body afterwards
# and STATUS the status code.
call() {
  local name=$1 who=$2 method=$3 path=$4 tok tmp
  local data=()
  tmp=$(mktemp -d)
  case $who in
    app) tok=$TOKEN ;;
    op) tok=$OP_TOKEN ;;
    *) echo "call: who is app or op" >&2; exit 2 ;;
  esac
  if [ $# -ge 5 ]; then data=(--data-binary "$5"); fi
  curl -sS -D "$tmp/h" -o "$tmp/b" -X "$method" "$API/$path" -H "Authorization: Bearer $tok" \
    -H "Accept: application/vnd.github+json" -H "X-GitHub-Api-Version: $V" ${data[@]+"${data[@]}"}
  {
    echo "$(now) $who $method /$path"
    if [ $# -ge 5 ]; then echo "body: $5"; fi
    grep -iE '^(HTTP/|date:|x-github-api-version-selected:|x-github-request-id:|x-accepted-github-permissions:)' "$tmp/h" | tr -d '\r'
    echo
    cat "$tmp/b"
    echo
  } >"$OUT/$name.txt"
  BODY=$(cat "$tmp/b")
  STATUS=$(head -1 "$tmp/h" | tr -d '\r' | awk '{print $2}')
  printf '%-44s %-3s %-6s %-3s %s\n' "$name" "$who" "$method" "$STATUS" \
    "$(jq -r 'if type == "object" then (.message // "") else "" end' "$tmp/b" 2>/dev/null | head -1 | cut -c1-110)"
  rm -rf "$tmp"
  case $method in GET) ;; *) sleep 1 ;; esac
}

# expect <code...>: stops the script unless the last call's STATUS is one of them.
expect() {
  local c
  for c in "$@"; do [ "$STATUS" = "$c" ] && return 0; done
  echo "stopped: got $STATUS, expected $*" >&2
  exit 1
}

# fresh_clone: an empty repository at $G that holds main of the scratch
# repository, fetched without a token. Sets BASE to main's head and PARENT to
# its first parent.
fresh_clone() {
  rm -rf "$G"
  git init -q "$G"
  git -C "$G" fetch -q --depth=2 "$URL" refs/heads/main
  BASE=$(git -C "$G" rev-parse FETCH_HEAD)
  PARENT=$(git -C "$G" rev-parse "$BASE^")
}

# push <name> <app|op> <git push arguments...>: one git push over HTTPS. Kept in
# $OUT/<name>.txt with git's output and its exit code. CODE holds the exit code.
push() {
  local name=$1 who=$2
  shift 2
  {
    echo "$(now) $who git push --porcelain $URL $*"
  } >"$OUT/$name.txt"
  PW=$([ "$who" = app ] && echo "$TOKEN" || echo "$OP_TOKEN") \
    git -C "$G" -c credential.helper='!f() { echo username=x-access-token; echo "password=$PW"; }; f' \
    push --porcelain "$URL" "$@" >>"$OUT/$name.txt" 2>&1
  CODE=$?
  echo "exit=$CODE" >>"$OUT/$name.txt"
  printf '%-44s %-3s %-6s exit=%s %s\n' "$name" "$who" push "$CODE" \
    "$(grep -E '^(remote: error|remote: - |!|\*|=| )' "$OUT/$name.txt" | grep -v '^ *$' | tail -1 | cut -c1-150)"
  sleep 1
}

# wait_run <workflow file> <ref name> <name>: waits for the run of a workflow
# on a push of that ref, and sets RUN to its id.
wait_run() {
  local wf=$1 ref=$2 name=$3
  RUN=
  for _ in $(seq 1 40); do
    RUN=$(curl -sS "$API/repos/$R/actions/workflows/$wf/runs?event=push&branch=$ref&per_page=1" \
      -H "Authorization: Bearer $OP_TOKEN" -H "X-GitHub-Api-Version: $V" | jq -r '.workflow_runs[0].id // empty')
    [ -n "$RUN" ] && break
    sleep 3
  done
  if [ -z "$RUN" ]; then echo "no run of $wf for $ref after two minutes" | tee "$OUT/$name.txt"; exit 1; fi
  echo "$wf on $ref: run $RUN, https://github.com/$R/actions/runs/$RUN"
}

# wait_status <run> <status...>: waits until the run has one of the statuses.
wait_status() {
  local run=$1 s want
  shift
  for _ in $(seq 1 120); do
    s=$(curl -sS "$API/repos/$R/actions/runs/$run" -H "Authorization: Bearer $OP_TOKEN" \
      -H "X-GitHub-Api-Version: $V" | jq -r .status)
    for want in "$@"; do [ "$s" = "$want" ] && return 0; done
    sleep 5
  done
  echo "run $run still $s after ten minutes" >&2
  return 1
}

# The reads that each script keeps of a run: the run, its jobs, and the
# annotations of each job.
keep_run() {
  local prefix=$1 run=$2 job
  call "$prefix-run" op GET "repos/$R/actions/runs/$run"
  call "$prefix-jobs" op GET "repos/$R/actions/runs/$run/jobs"
  for job in $(jq -r '.jobs[].id' <<<"$BODY"); do
    call "$prefix-annotations-$job" op GET "repos/$R/check-runs/$job/annotations"
  done
}
