# P-52: the scratch App tries to add the blockers in the two other
# repositories, which the operator made, and reads them. The ids come from
# the operator's `setup`: P52_PUBLIC_ID and P52_PRIVATE_ID. Throwaway code.
from lib import *

start("03-app-cross")
state = json.load(open(os.path.expanduser("~/probe-p52/state.json")))
B = state["B"]["number"]
pub, prv = int(os.environ["P52_PUBLIC_ID"]), int(os.environ["P52_PRIVATE_ID"])

for label, path in [("read the public issue", f"repos/{OWNER}/sf-scratch-public/issues/1"),
                    ("read the private issue", f"repos/{OWNER}/sf-scratch-private/issues/1")]:
    st, hd, j = call("GET", path)
    print(label, st, hd.get("x-accepted-github-permissions"), (j or {}).get("message") if isinstance(j, dict) else j)

for label, iid in [("add the public one", pub), ("add the private one", prv)]:
    st, hd, j = call("POST", f"repos/{R}/issues/{B}/dependencies/blocked_by", {"issue_id": iid})
    print(label, st, hd.get("x-accepted-github-permissions"), json.dumps(j)[:400])
    time.sleep(1)
