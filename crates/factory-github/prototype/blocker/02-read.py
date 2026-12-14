# P-52: the reads of the blockers of the blocked issue, as the scratch App.
# Reads only. Run after 01-app.py, and again after the operator's part.
# Throwaway code.
from lib import *

tag = os.environ.get("P52_TAG", "02-read")
start(tag)
state = json.load(open(os.path.expanduser("~/probe-p52/state.json")))
B = state["B"]["number"]


def brief(x):
    return {k: x.get(k) for k in ("number", "id", "state", "state_reason", "repository_url", "html_url")}


# REST, the whole list in one page.
st, hd, j = call("GET", f"repos/{R}/issues/{B}/dependencies/blocked_by?per_page=100")
print("REST per_page=100:", st, hd.get("x-accepted-github-permissions"), hd.get("link"))
for x in j if isinstance(j, list) else [j]:
    print("  ", json.dumps(brief(x)))
if isinstance(j, list) and j:
    print("  keys of an entry:", sorted(j[0].keys()))

# REST, five to a page, followed by its Link header to the end.
url = f"{API}/repos/{R}/issues/{B}/dependencies/blocked_by?per_page=5"
page = 0
while url:
    page += 1
    st, hd, j = call("GET", None, url=url)
    print(f"REST page {page}:", st, [x["number"] for x in j], "link:", hd.get("link"))
    nxt = None
    for part in (hd.get("link") or "").split(","):
        if 'rel="next"' in part:
            nxt = part[part.index("<") + 1:part.index(">")]
    url = nxt

# REST, the issue itself.
st, hd, j = call("GET", f"repos/{R}/issues/{B}")
print("REST issue:", st, json.dumps(j.get("issue_dependencies_summary")))

# GraphQL, five to a page.
Q = """query($o:String!,$r:String!,$n:Int!,$after:String){ repository(owner:$o,name:$r){ issue(number:$n){
  issueDependenciesSummary { blockedBy totalBlockedBy blocking totalBlocking }
  blockedBy(first:5, after:$after){ totalCount pageInfo{ hasNextPage endCursor hasPreviousPage startCursor }
    nodes { number databaseId state stateReason closed closedAt repository { nameWithOwner isPrivate } } } } } }"""
after = None
page = 0
while True:
    page += 1
    st, hd, j = gql(Q, {"o": OWNER, "r": REPO, "n": B, "after": after})
    if "errors" in j:
        print("GraphQL errors:", json.dumps(j["errors"]))
    iss = (j.get("data") or {}).get("repository", {}).get("issue")
    if not iss:
        print("GraphQL page", page, json.dumps(j)[:800])
        break
    c = iss["blockedBy"]
    print(f"GraphQL page {page}:", "summary", json.dumps(iss["issueDependenciesSummary"]),
          "totalCount", c["totalCount"], json.dumps(c["pageInfo"]))
    for x in c["nodes"]:
        print("  ", json.dumps(x))
    if not c["pageInfo"]["hasNextPage"]:
        break
    after = c["pageInfo"]["endCursor"]

# The other side: what O blocks.
st, hd, j = call("GET", f"repos/{R}/issues/{state['O']['number']}/dependencies/blocking?per_page=100")
print("REST blocking of O:", st, [brief(x) for x in j] if isinstance(j, list) else j)

# The timeline of the blocked issue.
st, hd, j = call("GET", f"repos/{R}/issues/{B}/timeline?per_page=100")
print("timeline:", st, [(x.get("event"), (x.get("actor") or {}).get("login"), x.get("created_at")) for x in j])
if isinstance(j, list):
    for x in j:
        if x.get("event") not in ("labeled", "renamed"):
            print("  ", json.dumps({k: v for k, v in x.items() if k not in ("actor", "performed_via_github_app")})[:600])
            break
