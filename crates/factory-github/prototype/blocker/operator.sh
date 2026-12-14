#!/bin/sh
# P-52 (#327), the operator's part, with the operator's own gh login. Throwaway code.
#
#   operator.sh setup   creates the public repository sapientpants/sf-scratch-public
#                       and the private sapientpants/sf-scratch-private, one issue in
#                       each, and adds the private one as a blocker of
#                       sapientpants/sf-scratch#154. No App is installed on either.
#   operator.sh read    adds the public one too where the scratch App could not, then
#                       reads the blockers of #154 as the operator, through REST and
#                       GraphQL. Reads and that one add only.
#
# It prints no token. Bring back everything it prints.
set -eu
O=sapientpants
B=154
body='A throwaway issue of probe P-52 (sapientpants/software-factory#327).'

id_of() { gh api "repos/$1/issues/$2" --jq .id; }

case ${1-} in
setup)
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  gh repo create "$O/sf-scratch-public" --public --description 'P-52 throwaway' --add-readme
  gh repo create "$O/sf-scratch-private" --private --description 'P-52 throwaway' --add-readme
  sleep 3
  pub=$(gh api -X POST "repos/$O/sf-scratch-public/issues" -f title='P-52: blocker in a public repository' -f body="$body" --jq .number)
  prv=$(gh api -X POST "repos/$O/sf-scratch-private/issues" -f title='P-52: blocker in a private repository' -f body="$body" --jq .number)
  echo "public issue: $O/sf-scratch-public#$pub id $(id_of "$O/sf-scratch-public" "$pub")"
  echo "private issue: $O/sf-scratch-private#$prv id $(id_of "$O/sf-scratch-private" "$prv")"
  echo "--- add the private one as a blocker of sf-scratch#$B"
  gh api -i -X POST "repos/$O/sf-scratch/issues/$B/dependencies/blocked_by" \
    -F issue_id="$(id_of "$O/sf-scratch-private" "$prv")" | head -c 600; echo
  ;;
read)
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  pubid=$(id_of "$O/sf-scratch-public" 1)
  if gh api "repos/$O/sf-scratch/issues/$B/dependencies/blocked_by?per_page=100" --jq '.[].id' | grep -qx "$pubid"; then
    echo "the public one is already a blocker"
  else
    echo "--- add the public one as a blocker of sf-scratch#$B"
    gh api -i -X POST "repos/$O/sf-scratch/issues/$B/dependencies/blocked_by" -F issue_id="$pubid" |
      head -c 600; echo
  fi
  echo "--- REST, as the operator"
  gh api "repos/$O/sf-scratch/issues/$B/dependencies/blocked_by?per_page=100" \
    --jq '.[] | [.number, .id, .state, .state_reason, .repository_url] | @tsv'
  gh api "repos/$O/sf-scratch/issues/$B" --jq '.issue_dependencies_summary'
  echo "--- GraphQL, as the operator"
  gh api graphql -F n=$B -f query='query($n:Int!){ repository(owner:"sapientpants",name:"sf-scratch"){ issue(number:$n){
    issueDependenciesSummary { blockedBy totalBlockedBy }
    blockedBy(first:100){ totalCount pageInfo { hasNextPage }
      nodes { number databaseId state stateReason repository { nameWithOwner isPrivate } } } } } }'
  ;;
*)
  echo "usage: $0 setup|read" >&2
  exit 2
  ;;
esac
