# P-14 (#349), the scratch App's reads. Throwaway code.
#
# Run in the development VM as `python3 -I - <label> [ruleset id ...]`, with this
# file on standard input: p14.sh sends it there through `limactl shell`. The VM
# has no mount of the Mac (lima.yaml), so nothing else of this directory is in it.
#
# Mints an installation token of the scratch App from /etc/sf/app-key.pem (GH-11a,
# DEV-4), restricted to the scratch repository (GH-12), and revokes it at the end.
# openssl alone reads the key. Reads only: the repository, the rules of its
# default branch, the list of its rulesets, and each ruleset that the rules name
# or that the arguments add. Prints one JSON line per request on standard output,
# with no token in any of them, and a summary on standard error.
import base64, json, subprocess, sys, time, urllib.request, urllib.error

OWNER, REPO = "sapientpants", "sf-scratch"
R = f"{OWNER}/{REPO}"
API = "https://api.github.com"
APP_ID = 5926866
INSTALLATION_ID = 185898834
KEY = "/etc/sf/app-key.pem"
V = "2026-03-10"  # the version GH-17 pins
KEEP = ("date", "x-github-api-version-selected", "x-github-request-id",
        "x-accepted-github-permissions", "x-oauth-scopes", "link")

label = sys.argv[1] if len(sys.argv) > 1 else "app"
extra = [int(x) for x in sys.argv[2:]]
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


def emit(method, path, st, hd, body):
    SEQ[0] += 1
    line = json.dumps({"who": "app", "label": label, "seq": SEQ[0],
                       "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                       "method": method, "path": path, "status": st,
                       "headers": {k: hd[k] for k in KEEP if k in hd}, "body": body})
    assert TOKEN is None or TOKEN not in line
    print(line, flush=True)


def get(path):
    st, hd, b = raw("GET", f"{API}/{path}", f"token {TOKEN}")
    try:
        j = json.loads(b) if b else None
    except ValueError:
        j = b.decode(errors="replace")
    emit("GET", path, st, hd, j)
    return st, j


def note(s):
    print(s, file=sys.stderr, flush=True)


st, hd, b = raw("POST", f"{API}/app/installations/{INSTALLATION_ID}/access_tokens",
                f"Bearer {app_jwt()}", {"repositories": [REPO]})
j = json.loads(b)
TOKEN = j.pop("token", None)
if not TOKEN:
    sys.exit(f"no installation token: {st} {j}")
j["repositories"] = [x["full_name"] for x in j.get("repositories", [])]
emit("POST", f"app/installations/{INSTALLATION_ID}/access_tokens", st, hd, j)
try:
    _, repo = get(f"repos/{R}")
    branch = repo["default_branch"]
    _, rules = get(f"repos/{R}/rules/branches/{branch}?per_page=100")
    get(f"repos/{R}/rulesets?per_page=100&includes_parents=true")
    ids = []
    for x in (rules if isinstance(rules, list) else []) + [{"ruleset_id": i} for i in extra]:
        if x.get("ruleset_id") is not None and x["ruleset_id"] not in ids:
            ids.append(x["ruleset_id"])
    note(f"[{label}] app: rules of {branch}: "
         + json.dumps([(x.get("type"), x.get("ruleset_id")) for x in rules] if isinstance(rules, list) else rules))
    for i in ids:
        st, rs = get(f"repos/{R}/rulesets/{i}")
        if isinstance(rs, dict) and st == 200:
            note(f"[{label}] app: ruleset {i} {rs.get('name')!r}: status {st}, "
                 f"current_user_can_bypass={json.dumps(rs.get('current_user_can_bypass', '<absent>'))}, "
                 f"bypass_actors key {'present: ' + json.dumps(rs['bypass_actors']) if 'bypass_actors' in rs else 'absent'}")
        else:
            note(f"[{label}] app: ruleset {i}: status {st} {json.dumps(rs)[:300]}")
finally:
    st, _, _ = raw("DELETE", f"{API}/installation/token", f"token {TOKEN}")
    note(f"[{label}] app: token revoked: {st}")
    print(json.dumps({"who": "app", "label": label, "revoked": st}), flush=True)
