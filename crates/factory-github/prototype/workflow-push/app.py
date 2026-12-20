# P-20 (#356), the scratch App's side. Throwaway code.
#
# Run in the development VM as `python3 -I - <label> <command> [argument ...]`,
# with this file on standard input: probe.sh sends it there through
# `limactl shell`. The VM has no mount of the Mac (lima.yaml), so nothing else of
# this directory is in it.
#
# Each run mints one installation token of the scratch App from
# /etc/sf/app-key.pem (GH-11a, DEV-4), restricted to the scratch repository
# (GH-12), does one command and revokes the token. openssl alone reads the key.
# Prints one JSON line per request and per git command on standard output, with
# no token in any of them, then one line {"result": ...} that probe.sh reads;
# notes go to standard error.
#
# Every branch is probe/p356-<tag>. Commands:
#   branches <base> <tag> ...   for each tag: the ref created at <base> with
#                               POST /git/refs (8.2), then one commit of the App,
#                               adding p356/<tag>.txt, pushed with `git push`
#   update <tag> <base>         the update commit of 12.4, pushed with `git push`:
#                               parents (head of the branch, <base>), the tree of
#                               `git merge-tree --write-tree`
#   lease <tag> <base>          the reset of 7.6 as a push: <base> pushed to the
#                               branch with --force-with-lease on its head
#   patch <tag> <base>          the reset of 7.6 through the REST API:
#                               PATCH /git/refs/heads/... with sha <base>, force
#   create <tag> <base>         a new ref at <base> with POST /git/refs (8.2)
#   merges <tag> <base>         POST /merges with head <base> into the branch, the
#                               way P-5 saw accepted, for comparison
# <base> is a commit of the default branch that probe.sh names; the App fetches
# the default branch and says whether its head is <base>.
import base64, json, os, shutil, subprocess, sys, tempfile, time, urllib.request, urllib.error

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
PREFIX = "probe/p356-"

label = sys.argv[1]
cmd = sys.argv[2]
args = sys.argv[3:]
TOKEN = None
AUTH = None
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


def scrub(s):
    if TOKEN:
        s = s.replace(TOKEN, "<token>")
    if AUTH:
        s = s.replace(AUTH, "<auth>")
    return s


def out(obj):
    line = json.dumps(obj)
    assert TOKEN is None or TOKEN not in line
    assert AUTH is None or AUTH not in line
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


def note(s):
    print(f"[{label}] app: {s}", file=sys.stderr, flush=True)


def msg(j):
    return j.get("message") if isinstance(j, dict) else j


def ref_head(branch):
    st, ref = call("GET", f"repos/{R}/git/ref/heads/{branch}")
    return ref["object"]["sha"] if st == 200 else None


def default_branch():
    _, repo = call("GET", f"repos/{R}")
    return repo["default_branch"]


class Git:
    """A bare repository in a temporary directory; git over HTTPS with the token."""

    def __init__(self, d, email):
        self.d = d
        self.env = dict(os.environ, GIT_TERMINAL_PROMPT="0", GIT_CONFIG_NOSYSTEM="1", HOME="/nonexistent",
                        GIT_CONFIG_COUNT="2",
                        GIT_CONFIG_KEY_0="http.https://github.com/.extraheader",
                        GIT_CONFIG_VALUE_0=f"AUTHORIZATION: basic {AUTH}",
                        GIT_CONFIG_KEY_1="credential.helper", GIT_CONFIG_VALUE_1="",
                        GIT_AUTHOR_NAME=BOT, GIT_AUTHOR_EMAIL=email,
                        GIT_COMMITTER_NAME=BOT, GIT_COMMITTER_EMAIL=email)
        self.url = f"https://github.com/{R}.git"
        self.last = None
        self("init", "--bare", "-q")

    def __call__(self, *a, env=None, input=None):
        p = subprocess.run(["git", "-C", self.d, *a], env=dict(self.env, **(env or {})),
                           capture_output=True, text=True, input=input)
        step = {"git": [scrub(x) for x in a], "exit": p.returncode,
                "stdout": scrub(p.stdout), "stderr": scrub(p.stderr)}
        out({"who": "app", "label": label, "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
             "git": step})
        self.last = step
        return p.returncode, p.stdout.strip()

    def fetch(self, *branches):
        return self("fetch", "-q", self.url, *[f"+refs/heads/{b}:refs/remotes/o/{b}" for b in branches])

    def push(self, *a):
        rc, _ = self("push", "--porcelain", *a)
        return {"exit": rc, "remote": remote_lines(self.last)}


def remote_lines(step):
    """What git printed from the remote, and its porcelain lines."""
    lines = (step["stdout"] + step["stderr"]).splitlines()
    return [x for x in lines if x.startswith(("remote:", "!", " ", "=", "*", "+", "-", "To ", "error:", "Done", "fatal:"))]


def bot_email():
    st, bot = call("GET", f"users/{SLUG}%5Bbot%5D")
    return f"{bot['id']}+{BOT}@users.noreply.github.com" if st == 200 else f"{APP_ID}+{BOT}@users.noreply.github.com"


def check_base(g, branch, base):
    rc, head = g("rev-parse", f"refs/remotes/o/{branch}")
    if rc != 0 or head != base:
        note(f"the default branch is at {head}, not {base}")
    return head


def cmd_branches(base, *tags):
    main = default_branch()
    res = {}
    with tempfile.TemporaryDirectory() as d:
        g = Git(d, bot_email())
        g.fetch(main)
        check_base(g, main, base)
        for tag in tags:
            branch = PREFIX + tag
            st, ref = call("POST", f"repos/{R}/git/refs", {"ref": f"refs/heads/{branch}", "sha": base})
            if st != 201:
                res[tag] = {"error": f"create ref: {st} {msg(ref)}"}
                note(f"{branch}: create ref {st} {msg(ref)}")
                continue
            idx = os.path.join(d, f"index-{tag}")
            ienv = {"GIT_INDEX_FILE": idx}
            _, blob = g("hash-object", "-w", "--stdin",
                        input=f"P-20 (factory issue 356): {tag}, a commit of the scratch App\n")
            g("read-tree", base, env=ienv)
            g("update-index", "--add", "--cacheinfo", f"100644,{blob},p356/{tag}.txt", env=ienv)
            _, tree = g("write-tree", env=ienv)
            rc, commit = g("commit-tree", tree, "-p", base,
                           "-m", f"Probe P-20: a commit of the App on {branch}\n\nFactory-Issue: 356")
            p = g.push(g.url, f"{commit}:refs/heads/{branch}")
            res[tag] = {"branch": branch, "head": commit, "push": p}
            note(f"{branch}: created at {base[:12]}, pushed {commit[:12]}: exit {p['exit']}")
    return res


def cmd_update(tag, base):
    branch = PREFIX + tag
    main = default_branch()
    with tempfile.TemporaryDirectory() as d:
        g = Git(d, bot_email())
        g.fetch(branch, main)
        check_base(g, main, base)
        _, head = g("rev-parse", f"refs/remotes/o/{branch}")
        rc, tree = g("merge-tree", "--write-tree", head, base)
        if rc != 0:
            return {"error": "merge-tree", "step": g.last}
        rc, commit = g("commit-tree", tree.splitlines()[0], "-p", head, "-p", base,
                       "-m", f"Merge {main} into {branch}\n\nFactory-Issue: 356")
        _, diff = g("diff-tree", "-r", "--no-renames", "--name-status", head, commit)
        p = g.push(g.url, f"{commit}:refs/heads/{branch}")
    after = ref_head(branch)
    accepted = after == commit
    note(f"update {branch}: pushed {commit[:12]} (parents {head[:12]} {base[:12]}): exit {p['exit']}, "
         f"branch now {after and after[:12]}: {'ACCEPTED' if accepted else 'REFUSED'}")
    for x in p["remote"]:
        note(f"  {x}")
    return {"branch": branch, "commit": commit, "parents": [head, base], "diff_from_head": diff.splitlines(),
            "push": p, "head_after": after, "accepted": accepted}


def cmd_lease(tag, base):
    branch = PREFIX + tag
    main = default_branch()
    with tempfile.TemporaryDirectory() as d:
        g = Git(d, bot_email())
        g.fetch(branch, main)
        check_base(g, main, base)
        _, head = g("rev-parse", f"refs/remotes/o/{branch}")
        p = g.push(f"--force-with-lease=refs/heads/{branch}:{head}", g.url, f"{base}:refs/heads/{branch}")
    after = ref_head(branch)
    accepted = after == base
    note(f"lease {branch}: {head[:12]} -> {base[:12]}: exit {p['exit']}, branch now {after and after[:12]}: "
         f"{'ACCEPTED' if accepted else 'REFUSED'}")
    for x in p["remote"]:
        note(f"  {x}")
    return {"branch": branch, "from": head, "to": base, "push": p, "head_after": after, "accepted": accepted}


def cmd_patch(tag, base):
    branch = PREFIX + tag
    head = ref_head(branch)
    st, r = call("PATCH", f"repos/{R}/git/refs/heads/{branch}", {"sha": base, "force": True})
    after = ref_head(branch)
    accepted = after == base
    note(f"patch {branch}: {head and head[:12]} -> {base[:12]}: {st} {msg(r) if st != 200 else ''}, "
         f"branch now {after and after[:12]}: {'ACCEPTED' if accepted else 'REFUSED'}")
    return {"branch": branch, "from": head, "to": base, "status": st,
            "message": msg(r) if st != 200 else None, "body": r if st != 200 else None,
            "head_after": after, "accepted": accepted}


def cmd_create(tag, base):
    branch = PREFIX + tag
    st, r = call("POST", f"repos/{R}/git/refs", {"ref": f"refs/heads/{branch}", "sha": base})
    after = ref_head(branch)
    accepted = after == base
    note(f"create {branch} at {base[:12]}: {st} {msg(r) if st != 201 else ''}, "
         f"ref now {after and after[:12]}: {'ACCEPTED' if accepted else 'REFUSED'}")
    return {"branch": branch, "to": base, "status": st, "message": msg(r) if st != 201 else None,
            "body": r if st != 201 else None, "head_after": after, "accepted": accepted}


def cmd_merges(tag, base):
    branch = PREFIX + tag
    head = ref_head(branch)
    st, r = call("POST", f"repos/{R}/merges",
                 {"base": branch, "head": base, "commit_message": f"Merge {base[:12]} into {branch}\n\nFactory-Issue: 356"})
    after = ref_head(branch)
    accepted = st == 201 and after == (r or {}).get("sha")
    parents = [p["sha"] for p in r.get("parents", [])] if isinstance(r, dict) else None
    note(f"merges {branch}: {st} {msg(r) if st != 201 else ''}, branch now {after and after[:12]}: "
         f"{'ACCEPTED' if accepted else 'REFUSED'}")
    return {"branch": branch, "from": head, "status": st, "message": msg(r) if st != 201 else None,
            "commit": r.get("sha") if isinstance(r, dict) else None, "parents": parents,
            "head_after": after, "accepted": accepted}


if not shutil.which("git"):
    sys.exit("git is not in the VM")
st, hd, b = raw("POST", f"{API}/app/installations/{INSTALLATION_ID}/access_tokens",
                f"Bearer {app_jwt()}", {"repositories": [REPO]})
j = json.loads(b)
TOKEN = j.pop("token", None)
if not TOKEN:
    sys.exit(f"no installation token: {st} {j}")
AUTH = base64.b64encode(f"x-access-token:{TOKEN}".encode()).decode()
j["repositories"] = [x["full_name"] for x in j.get("repositories", [])]
emit("POST", f"app/installations/{INSTALLATION_ID}/access_tokens", st, hd, j)
result = {"error": f"unknown command {cmd}"}
try:
    fn = {"branches": cmd_branches, "update": cmd_update, "lease": cmd_lease, "patch": cmd_patch,
          "create": cmd_create, "merges": cmd_merges}.get(cmd)
    if fn:
        result = fn(*args)
except Exception as e:  # a probe records what failed and goes on
    result = {"error": scrub(f"{type(e).__name__}: {e}")}
    note(f"{cmd} failed: {result['error']}")
finally:
    st, _, _ = raw("DELETE", f"{API}/installation/token", f"token {TOKEN}")
    out({"who": "app", "label": label, "cmd": cmd, "args": args, "revoked": st, "result": result})
