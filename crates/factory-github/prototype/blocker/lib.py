# Common parts of the probe of #327 (P-52): what GitHub returns of the issues
# that block an issue. Run in the development VM, with the scratch App's
# installation token (GH-11a, DEV-4). Throwaway code.
#
# The App's private key is read by openssl alone. The token lives in this
# process for the length of one script, restricted to the scratch repository
# (GH-12), and is revoked at its end; nothing writes it to a file.
import base64, json, os, subprocess, sys, time, urllib.request, urllib.error, atexit

OWNER = "sapientpants"
REPO = "sf-scratch"
R = f"{OWNER}/{REPO}"
API = "https://api.github.com"
APP_ID = 5926866
INSTALLATION_ID = 185898834
KEY = "/etc/sf/app-key.pem"
V = "2026-03-10"  # the version GH-17 pins
OUT = os.environ.get("P52_OUT", os.path.expanduser("~/probe-p52/responses"))
KEEP = ("status", "date", "x-github-api-version-selected", "x-github-request-id",
        "x-accepted-github-permissions", "link", "x-ratelimit-resource", "x-ratelimit-used")

TOKEN = None
SEQ = [0]
LOG = None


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
            return r.status, dict((k.lower(), v) for k, v in r.headers.items()), r.read()
    except urllib.error.HTTPError as e:
        return e.code, dict((k.lower(), v) for k, v in e.headers.items()), e.read()


def start(name):
    global TOKEN, LOG
    os.makedirs(OUT, exist_ok=True)
    LOG = open(os.path.join(OUT, f"{name}.jsonl"), "a")
    st, hd, b = raw("POST", f"{API}/app/installations/{INSTALLATION_ID}/access_tokens",
                    f"Bearer {app_jwt()}", {"repositories": [REPO]})
    j = json.loads(b)
    TOKEN = j.pop("token", None)
    if not TOKEN:
        sys.exit(f"no installation token: {st} {j}")
    j["repositories"] = [x["full_name"] for x in j.get("repositories", [])]
    record("POST", "app/installations/<id>/access_tokens", st, hd, j)
    atexit.register(revoke)


def revoke():
    st, _, _ = raw("DELETE", f"{API}/installation/token", f"Bearer {TOKEN}")
    print(f"token revoked: {st}")
    LOG.write(json.dumps({"revoked": st}) + "\n")
    LOG.close()


def record(method, path, st, hd, body, req=None):
    SEQ[0] += 1
    entry = {"seq": SEQ[0], "at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
             "method": method, "path": path, "request": req, "status": st,
             "headers": {k: hd[k] for k in KEEP if k in hd}, "body": body}
    s = json.dumps(entry)
    assert TOKEN not in s
    LOG.write(s + "\n")
    LOG.flush()
    return entry


def call(method, path, body=None, url=None):
    st, hd, b = raw(method, url or f"{API}/{path}", f"token {TOKEN}", body)
    try:
        j = json.loads(b) if b else None
    except ValueError:
        j = b.decode(errors="replace")
    record(method, url or path, st, hd, j, body)
    return st, hd, j


def gql(query, variables=None):
    body = {"query": query, "variables": variables or {}}
    return call("POST", "graphql", body)


def show(label, st, j, keys=None):
    if keys and isinstance(j, dict):
        j = {k: j.get(k) for k in keys}
    print(f"{label}: {st} {json.dumps(j)[:1500]}")
