# P-52, the scratch App's part: blockers in the scratch repository. Writes
# issues and dependencies on sapientpants/sf-scratch, and nothing elsewhere.
# Throwaway code.
from lib import *
import email.utils, urllib.parse

start("01-app")
state = {}


def issue(n):
    st, hd, j = call("GET", f"repos/{R}/issues/{n}")
    return j, hd


def github_now():
    _, hd, _ = call("GET", f"repos/{R}")
    d = email.utils.parsedate_to_datetime(hd["date"])
    return d.strftime("%Y-%m-%dT%H:%M:%SZ")


def poll_check(label, blocker, change):
    """What a change of a blocker does to the blocked issue, as GH-18's poll sees it."""
    b0, _ = issue(state["B"]["number"])
    k0, _ = issue(blocker)
    time.sleep(2)
    since = github_now()
    time.sleep(1)
    st, j = change()
    time.sleep(3)
    b1, _ = issue(state["B"]["number"])
    k1, _ = issue(blocker)
    q = urllib.parse.urlencode({"state": "all", "sort": "updated", "direction": "desc",
                                "since": since, "per_page": 100})
    _, _, lst = call("GET", f"repos/{R}/issues?{q}")
    listed = [x["number"] for x in lst]
    row = {"change": label, "status": st, "since": since,
           "blocked_updated_at": [b0["updated_at"], b1["updated_at"]],
           "blocker_updated_at": [k0["updated_at"], k1["updated_at"]],
           "blocked_summary": [b0.get("issue_dependencies_summary"), b1.get("issue_dependencies_summary")],
           "poll_lists": listed}
    print(json.dumps(row))
    state.setdefault("poll", []).append(row)


def create(title):
    st, _, j = call("POST", f"repos/{R}/issues", {"title": title,
                    "body": "A throwaway issue of probe P-52 (sapientpants/software-factory#327)."})
    assert st == 201, (st, j)
    time.sleep(1.5)
    return {"number": j["number"], "id": j["id"], "node_id": j["node_id"]}


def add_rest(n_blocked, blocker_id):
    st, _, j = call("POST", f"repos/{R}/issues/{n_blocked}/dependencies/blocked_by", {"issue_id": blocker_id})
    return st, j


state["B"] = create("P-52: the blocked issue")
names = ["O", "C", "N"] + [f"X{i}" for i in range(1, 10)]
for k in names:
    state[k] = create(f"P-52: blocker {k}")
print("issues:", {k: v["number"] for k, v in state.items()})
B = state["B"]["number"]

# Added through REST, one by one; the first with the poll around it.
poll_check("add O through REST", state["O"]["number"], lambda: add_rest(B, state["O"]["id"]))
for k in names[1:-1]:
    st, j = add_rest(B, state[k]["id"])
    print("add", k, st)
    time.sleep(1)

# The last through GraphQL.
def add_gql():
    st, _, j = gql("mutation($a:ID!,$b:ID!){ addBlockedBy(input:{issueId:$a, blockingIssueId:$b}) "
                   "{ issue { number } blockingIssue { number } } }",
                   {"a": state["B"]["node_id"], "b": state["X9"]["node_id"]})
    return st, j
poll_check("add X9 through GraphQL", state["X9"]["number"], add_gql)

# Closing a blocker, as completed and as not planned.
poll_check("close C as completed", state["C"]["number"],
           lambda: call("PATCH", f"repos/{R}/issues/{state['C']['number']}",
                        {"state": "closed", "state_reason": "completed"})[::2])
poll_check("close N as not planned", state["N"]["number"],
           lambda: call("PATCH", f"repos/{R}/issues/{state['N']['number']}",
                        {"state": "closed", "state_reason": "not_planned"})[::2])

# Removing one, through REST.
poll_check("remove X8 through REST", state["X8"]["number"],
           lambda: call("DELETE", f"repos/{R}/issues/{B}/dependencies/blocked_by/{state['X8']['id']}")[::2])

# Errors.
for label, fn in [
    ("add O again", lambda: add_rest(B, state["O"]["id"])),
    ("add the blocked issue to itself", lambda: add_rest(B, state["B"]["id"])),
    ("add an issue id that does not exist", lambda: add_rest(B, 1)),
    ("remove X8 again", lambda: call("DELETE", f"repos/{R}/issues/{B}/dependencies/blocked_by/{state['X8']['id']}")[::2]),
]:
    st, j = fn()
    print(label, st, json.dumps(j)[:400])
    time.sleep(1)

json.dump(state, open(os.path.expanduser("~/probe-p52/state.json"), "w"), indent=1)
print("state written")
