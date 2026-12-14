# Reads only: who the token is, and what the schema offers for issue
# dependencies. Throwaway code.
from lib import *

start("00-schema")
st, hd, j = call("GET", "installation/repositories")
print("repositories:", st, [r["full_name"] for r in j["repositories"]])
st, hd, j = gql('query { issue: __type(name: "Issue") { fields { name args { name } type { name kind ofType { name } } } } }')
st, hd, j2 = gql('query { summary: __type(name: "IssueDependenciesSummary") { fields { name } } }')
st, hd, j3 = gql('query { mut: __schema { mutationType { fields { name } } } }')
j["data"].update(j2["data"]); j["data"].update(j3["data"])
fields = j["data"]["issue"]["fields"]
for f in fields:
    if any(w in f["name"].lower() for w in ("block", "depend")):
        print("Issue." + f["name"], [a["name"] for a in f["args"]], f["type"])
print("summary:", j["data"]["summary"])
print("mutations:", [m["name"] for m in j["data"]["mut"]["mutationType"]["fields"]
                     if any(w in m["name"].lower() for w in ("block", "depend"))])
