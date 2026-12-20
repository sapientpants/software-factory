# P-2, P-11 and P-12 (#355), the scratch App's side. Throwaway code.
#
# Run in the development VM as `python3 -I - <label> <command> [argument ...]`,
# with this file on standard input: probes.sh sends it there through
# `limactl shell`. The VM has no mount of the Mac (lima.yaml), so nothing else of
# this directory is in it.
#
# Each run mints one installation token of the scratch App from
# /etc/sf/app-key.pem (GH-11a, DEV-4), restricted to the scratch repository
# (GH-12), does one command and revokes the token. openssl alone reads the key.
# Prints one JSON line per request on standard output, with no token in any of
# them, then one line {"result": ...} that probes.sh reads; notes go to standard
# error.
#
# Commands:
#   read <n>                      the pull request, its reviews, its files and one
#                                 GraphQL read of its review decision
#   open-pr <tag>                 a branch probe/p355-<tag> at the head of the default
#                                 branch, one commit adding p2-11-12/<tag>.txt
#                                 through the contents API, and a pull request
#   approve <n>                   an approving review of pull request n
#   merge <n> <sha>               the synchronous merge (12.3, factory-enforced)
#   merge-async <n> <sha> <secs> <co-author id> <co-author login>
#                                 the call of step 3 of 12.3 for `enforced` mode,
#                                 then the request's status and the pull request
#                                 every 3 s until merged or failed, at most <secs>
#   update <n>                    an update commit of 12.4 pushed with `git push`:
#                                 parents (head, default-branch head), the tree of
#                                 `git merge-tree --write-tree`
import base64, json, os, re, shutil, subprocess, sys, tempfile, time, urllib.request, urllib.error

OWNER, REPO = "sapientpants", "sf-scratch"
R = f"{OWNER}/{REPO}"
API = "https://api.github.com"
APP_ID = 5926866
SLUG = "sf-scratch-app"
INSTALLATION_ID = 185898834
KEY = "/etc/sf/app-key.pem"
V = "2026-03-10"  # the version GH-17 pins
KEEP = ("date", "location", "x-github-api-version-selected", "x-github-request-id",
        "x-accepted-github-permissions", "x-github-media-type")
BOT = f"{SLUG}[bot]"

label = sys.argv[1]
cmd = sys.argv[2]
args = sys.argv[3:]
TOKEN = None
SEQ = [0]


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def app_jwt():
    now = int(time.time())
    h = b64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    p = b64url(json.dumps({"iat": now - 60, "exp": now + 300, "iss": str(APP_ID)}).encode())
    sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", KEY, "-binary"],
                         input=f"{h}.{p}".encode(), capture_output=True, check=True).stdout
    return f"{h}.{p}.{b64url(sig)}"


def raw(method, url, auth, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Authorization", auth)
    req.add_header("Accept", "application/vnd.github+json")
    req.add_header("X-GitHub-Api-Version", V)
    req.add_header("User-Agent", "sf-probe")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req) as r:
            return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def out(obj):
    line = json.dumps(obj)
    assert TOKEN is None or TOKEN not in line
    print(line, flush=True)


def emit(method, path, st, hd, body, sent=None):
    SEQ[0] += 1
    out({"who": "app", "label": label, "seq": SEQ[0],
         "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
         "method": method, "path": path, "sent": sent, "status": st,
         "headers": {k: hd[k] for k in KEEP if k in hd}, "body": body})


def call(method, path, body=None):
    st, hd, b = raw(method, f"{API}/{path}", f"token {TOKEN}", body)
    try:
        j = json.loads(b) if b else None
    except ValueError:
        j = b.decode(errors="replace")
    emit(method, path, st, hd, j, body)
    return st, j


def graphql(query, variables):
    return call("POST", "graphql", {"query": query, "variables": variables})


def note(s):
    print(f"[{label}] app: {s}", file=sys.stderr, flush=True)


def msg(j):
    return j.get("message") if isinstance(j, dict) else j


def default_head():
    _, repo = call("GET", f"repos/{R}")
    branch = repo["default_branch"]
    _, ref = call("GET", f"repos/{R}/git/ref/heads/{branch}")
    return branch, ref["object"]["sha"]


REVIEW_QUERY = """query($o: String!, $r: String!, $n: Int!) {
  repository(owner: $o, name: $r) {
    pullRequest(number: $n) {
      number state merged headRefOid reviewDecision mergeStateStatus mergeable
      reviews(first: 50) { nodes { author { login __typename } state commit { oid } submittedAt } }
      latestOpinionatedReviews(first: 50) { nodes { author { login __typename } state commit { oid } } }
    }
  }
}"""


def files_of(n):
    st, f = call("GET", f"repos/{R}/pulls/{n}/files?per_page=100")
    if st != 200 or not isinstance(f, list):
        return None
    return sorted([x["filename"], x["status"], x.get("sha"), x.get("patch")] for x in f)


def cmd_read(n):
    _, pr = call("GET", f"repos/{R}/pulls/{n}")
    _, reviews = call("GET", f"repos/{R}/pulls/{n}/reviews?per_page=100")
    files = files_of(n)
    _, g = graphql(REVIEW_QUERY, {"o": OWNER, "r": REPO, "n": int(n)})
    p = ((g or {}).get("data") or {}).get("repository", {}) or {}
    p = p.get("pullRequest") or {}
    res = {"number": int(n), "state": pr.get("state"), "merged": pr.get("merged"),
           "head": (pr.get("head") or {}).get("sha"),
           "mergeable": pr.get("mergeable"), "mergeable_state": pr.get("mergeable_state"),
           "reviews": [[r["user"]["login"], r["user"]["type"], r["state"], r["commit_id"]]
                       for r in reviews] if isinstance(reviews, list) else reviews,
           "files": [x[0] for x in files] if files is not None else None,
           "reviewDecision": p.get("reviewDecision"), "mergeStateStatus": p.get("mergeStateStatus"),
           "graphql_errors": (g or {}).get("errors")}
    note(f"read #{n}: mergeable_state={res['mergeable_state']} reviewDecision={res['reviewDecision']} "
         f"mergeStateStatus={res['mergeStateStatus']} reviews={json.dumps(res['reviews'])}")
    return res


def cmd_open_pr(tag):
    branch, head = default_head()
    st, ref = call("POST", f"repos/{R}/git/refs", {"ref": f"refs/heads/probe/p355-{tag}", "sha": head})
    if st != 201:
        return {"error": f"create ref: {st} {msg(ref)}"}
    content = base64.b64encode(f"P-2, P-11, P-12 (factory issue 355): {tag}, by the scratch App\n".encode()).decode()
    st, c = call("PUT", f"repos/{R}/contents/p2-11-12/{tag}.txt",
                 {"message": f"Probe {tag}: a file of the App's pull request",
                  "content": content, "branch": f"probe/p355-{tag}"})
    if st not in (200, 201):
        return {"error": f"contents: {st} {msg(c)}"}
    st, pr = call("POST", f"repos/{R}/pulls",
                  {"title": f"Probe {tag} (factory issue 355)", "head": f"probe/p355-{tag}", "base": branch,
                   "body": "Opened by the scratch App for probes P-2, P-11 and P-12 of "
                           "issue 355 of the factory repository. Throwaway."})
    if st != 201:
        return {"error": f"pull request: {st} {msg(pr)}"}
    note(f"opened #{pr['number']} probe/p355-{tag} at {pr['head']['sha']}")
    return {"number": pr["number"], "head": pr["head"]["sha"], "branch": f"probe/p355-{tag}"}


def cmd_approve(n):
    st, rv = call("POST", f"repos/{R}/pulls/{n}/reviews",
                  {"event": "APPROVE", "body": "P-2 (factory issue 355): an approval by the scratch App."})
    note(f"approve #{n}: {st} {rv.get('state') if isinstance(rv, dict) else rv} {msg(rv) or ''}")
    return {"status": st, "state": rv.get("state") if isinstance(rv, dict) else None,
            "message": msg(rv)}


def cmd_merge(n, sha):
    st, m = call("PUT", f"repos/{R}/pulls/{n}/merge",
                 {"sha": sha, "merge_method": "squash",
                  "commit_title": f"Probe merge of #{n} by the scratch App (#{n})",
                  "commit_message": "Factory-Issue: 355"})
    note(f"merge #{n}: {st} {json.dumps(m)[:300]}")
    return {"status": st, "body": m}


def commit_of(sha):
    _, c = call("GET", f"repos/{R}/commits/{sha}")
    if not isinstance(c, dict) or "commit" not in c:
        return None
    m = c["commit"]["message"]
    return {"sha": sha, "title": m.split("\n", 1)[0], "message": m,
            "parents": [p["sha"] for p in c.get("parents", [])],
            "author": c["commit"]["author"], "committer": c["commit"]["committer"],
            "verified": (c["commit"].get("verification") or {}).get("verified")}


UUID = re.compile(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")


def find_uuid(x):
    """The first string of the answer, at any depth, that has the form of a UUID."""
    if isinstance(x, str):
        return x if UUID.match(x) else None
    for v in (x.values() if isinstance(x, dict) else x if isinstance(x, list) else []):
        u = find_uuid(v)
        if u:
            return u
    return None


def cmd_merge_async(n, sha, secs, co_id, co_login):
    title = f"Probe P-11: merge-async by the scratch App (#{n})"
    message = ("Factory-Issue: 355\nFactory-Run: p11-probe\nFactory-Agent: probe/0 none\n"
               f"Co-authored-by: {co_login} <{co_id}+{co_login}@users.noreply.github.com>")
    body = {"sha": sha, "merge_method": "squash", "merge_action": "direct_merge",
            "commit_title": title, "commit_message": message}
    st, a = call("PUT", f"repos/{R}/pulls/{n}/merge-async", body)
    note(f"merge-async #{n}: {st} {json.dumps(a)[:400]}")
    res = {"status": st, "answer": a, "sent_title": title, "sent_message": message, "polls": []}
    rid = None
    if isinstance(a, dict):
        for k in ("id", "uuid", "request_id", "merge_request_id"):
            if isinstance(a.get(k), str):
                rid = a[k]
                break
    if rid is None:
        rid = find_uuid(a)
    res["request_id"] = rid
    end = time.time() + int(secs)
    last = None
    while st == 202 and time.time() < end:
        s = None
        if rid:
            sst, sb = call("GET", f"repos/{R}/pulls/{n}/merge-async/{rid}")
            s = [sst, sb.get("status") if isinstance(sb, dict) else sb]
        _, pr = call("GET", f"repos/{R}/pulls/{n}")
        row = [s, pr.get("merged"), pr.get("state"), pr.get("mergeable_state")]
        if row != last:
            note(f"  t+{int(time.time() - end + int(secs))}s request {s} merged={row[1]} "
                 f"state={row[2]} mergeable_state={row[3]}")
            res["polls"].append({"at": time.strftime("%H:%M:%SZ", time.gmtime()), "request": s,
                                 "merged": row[1], "state": row[2], "mergeable_state": row[3]})
            last = row
        if pr.get("merged") or (s and s[1] == "failed"):
            break
        time.sleep(3)
    if rid:
        sst, sb = call("GET", f"repos/{R}/pulls/{n}/merge-async/{rid}")
        res["final_request"] = [sst, sb]
        note(f"  request at the end: {sst} {json.dumps(sb)[:300]}")
    _, pr = call("GET", f"repos/{R}/pulls/{n}")
    res["merged"] = pr.get("merged")
    res["merge_commit_sha"] = pr.get("merge_commit_sha")
    res["merged_head"] = (pr.get("head") or {}).get("sha")
    if pr.get("merged"):
        branch, head = default_head()
        res["default_head"] = head
        res["commit"] = commit_of(pr["merge_commit_sha"])
        c = res["commit"] or {}
        note(f"merged: commit {pr['merge_commit_sha']} (default-branch head {head}); "
             f"title {json.dumps(c.get('title'))}; message as sent: {c.get('message') == title + chr(10) + chr(10) + message}")
    return res


def cmd_update(n):
    if not shutil.which("git"):
        return {"error": "git is not in the VM"}
    st, bot = call("GET", f"users/{SLUG}%5Bbot%5D")
    email = f"{bot['id']}+{BOT}@users.noreply.github.com" if st == 200 else f"{APP_ID}+{BOT}@users.noreply.github.com"
    _, pr = call("GET", f"repos/{R}/pulls/{n}")
    head, ref = pr["head"]["sha"], pr["head"]["ref"]
    branch, base = default_head()
    before = files_of(n)
    auth = base64.b64encode(f"x-access-token:{TOKEN}".encode()).decode()
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", GIT_CONFIG_NOSYSTEM="1", HOME="/nonexistent",
               GIT_CONFIG_COUNT="2",
               GIT_CONFIG_KEY_0="http.https://github.com/.extraheader",
               GIT_CONFIG_VALUE_0=f"AUTHORIZATION: basic {auth}",
               GIT_CONFIG_KEY_1="credential.helper", GIT_CONFIG_VALUE_1="",
               GIT_AUTHOR_NAME=BOT, GIT_AUTHOR_EMAIL=email,
               GIT_COMMITTER_NAME=BOT, GIT_COMMITTER_EMAIL=email)
    url = f"https://github.com/{R}.git"
    steps = []

    def git(*a, d):
        p = subprocess.run(["git", "-C", d, *a], env=env, capture_output=True, text=True)
        o = (p.stdout + p.stderr).replace(TOKEN, "<token>").replace(auth, "<auth>")
        steps.append({"git": list(a), "exit": p.returncode, "output": o})
        return p.returncode, p.stdout.strip()

    with tempfile.TemporaryDirectory() as d:
        git("init", "--bare", "-q", d=d)
        rc, _ = git("fetch", "-q", url, f"+refs/heads/{ref}:refs/remotes/o/head",
                    f"+refs/heads/{branch}:refs/remotes/o/base", d=d)
        if rc == 0:
            rc, tree = git("merge-tree", "--write-tree", head, base, d=d)
        if rc == 0:
            rc, commit = git("commit-tree", tree.splitlines()[0], "-p", head, "-p", base,
                             "-m", f"Merge {branch} into {ref}\n\nFactory-Issue: 355", d=d)
        if rc == 0:
            rc, _ = git("push", "--porcelain", url, f"{commit}:refs/heads/{ref}", d=d)
    for s in steps:
        out({"who": "app", "label": label, "git": s})
    if rc != 0:
        note(f"update #{n}: git failed: {steps[-1]}")
        return {"error": "git", "steps": steps}
    time.sleep(5)
    after = files_of(n)
    note(f"update #{n}: pushed {commit} (parents {head[:12]} {base[:12]}); "
         f"files of the pull request unchanged: {before == after}")
    return {"pushed": commit, "parents": [head, base], "files_unchanged": before == after,
            "files_before": [x[0] for x in before or []], "files_after": [x[0] for x in after or []]}


st, hd, b = raw("POST", f"{API}/app/installations/{INSTALLATION_ID}/access_tokens",
                f"Bearer {app_jwt()}", {"repositories": [REPO]})
j = json.loads(b)
TOKEN = j.pop("token", None)
if not TOKEN:
    sys.exit(f"no installation token: {st} {j}")
j["repositories"] = [x["full_name"] for x in j.get("repositories", [])]
emit("POST", f"app/installations/{INSTALLATION_ID}/access_tokens", st, hd, j)
result = {"error": f"unknown command {cmd}"}
try:
    fn = {"read": cmd_read, "open-pr": cmd_open_pr, "approve": cmd_approve, "merge": cmd_merge,
          "merge-async": cmd_merge_async, "update": cmd_update}.get(cmd)
    if fn:
        result = fn(*args)
except Exception as e:  # a probe records what failed and goes on
    result = {"error": f"{type(e).__name__}: {e}"}
    note(f"{cmd} failed: {result['error']}")
finally:
    st, _, _ = raw("DELETE", f"{API}/installation/token", f"token {TOKEN}")
    out({"who": "app", "label": label, "cmd": cmd, "args": args, "revoked": st, "result": result})
