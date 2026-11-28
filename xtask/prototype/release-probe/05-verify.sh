#!/usr/bin/env bash
# P-35, step 5, with the operator's `gh` login: `gh attestation verify` as DEV-13
# has the operator run it, on the archives that steps 2 and 3 downloaded. Each
# case is one run, kept with its exit code and its output.
#
# usage: 05-verify.sh
set -u
. "$(dirname "$0")/lib.sh"
now >"$OUT/05-start.txt"
gh --version | head -1 | tee "$OUT/05-00-gh-version.txt"

# archive <directory>: the one archive that a step downloaded there, or a stop.
archive() {
  local a
  a=$(ls "$OUT/archives/$1"/*.tar.gz 2>/dev/null)
  if [ -z "$a" ] || [ "$(wc -l <<<"$a")" -ne 1 ]; then echo "stopped: no single archive in archives/$1" >&2; exit 1; fi
  echo "$a"
}
A1=$(archive v0.0.1) || exit 1
A2=$(archive v0.0.2) || exit 1
AO=$(archive other-branch) || exit 1
RELEASE=$R/.github/workflows/release.yml
OTHER=$R/.github/workflows/other.yml

# verify <name> <archive> <gh attestation verify options...>
verify() {
  local name=$1 archive=$2 code
  shift 2
  {
    echo "$(now) gh attestation verify $(basename "$archive") --repo $R $*"
    echo "sha256: $(shasum -a 256 "$archive" | cut -d' ' -f1)"
    echo
  } >"$OUT/$name.txt"
  gh attestation verify "$archive" --repo "$R" "$@" >>"$OUT/$name.txt" 2>&1
  code=$?
  echo "exit=$code" >>"$OUT/$name.txt"
  printf '%-44s exit=%s %s\n' "$name" "$code" "$(grep -v '^ *$' "$OUT/$name.txt" | grep -v '^exit=' | tail -1 | cut -c1-120)"
}

# DEV-13 as written: each archive with its own tag.
verify 05-01-v0.0.1-as-dev-13 "$A1" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.1 --deny-self-hosted-runners
verify 05-02-v0.0.2-as-dev-13 "$A2" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.2 --deny-self-hosted-runners

# The release workflow, built from another tag than the one asked for.
verify 05-10-v0.0.1-asked-v0.0.2 "$A1" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.2 --deny-self-hosted-runners
verify 05-11-v0.0.2-asked-v0.0.1 "$A2" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.1 --deny-self-hosted-runners

# Another workflow, built from a branch.
verify 05-20-other-as-dev-13 "$AO" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.1 --deny-self-hosted-runners
verify 05-21-other-asked-its-ref "$AO" --signer-workflow "$RELEASE" --source-ref "refs/heads/$BRANCH" --deny-self-hosted-runners
verify 05-22-other-asked-its-workflow "$AO" --signer-workflow "$OTHER" --source-ref refs/tags/v0.0.1 --deny-self-hosted-runners
# The control: the other archive with its own workflow and ref, so that a refusal
# above is the options' and not a missing attestation.
verify 05-23-other-control "$AO" --signer-workflow "$OTHER" --source-ref "refs/heads/$BRANCH" --deny-self-hosted-runners

# How each option reads its value.
verify 05-30-v0.0.1-signer-with-host "$A1" --signer-workflow "github.com/$RELEASE" --source-ref refs/tags/v0.0.1 --deny-self-hosted-runners
verify 05-31-v0.0.1-source-ref-short "$A1" --signer-workflow "$RELEASE" --source-ref v0.0.1 --deny-self-hosted-runners
verify 05-32-v0.0.1-without-the-options "$A1"

# The certificate of the accepted case, for the record.
gh attestation verify "$A1" --repo "$R" --signer-workflow "$RELEASE" --source-ref refs/tags/v0.0.1 \
  --deny-self-hosted-runners --format json 2>"$OUT/05-40-v0.0.1-certificate.err" |
  jq '[.[] | {certificate: .verificationResult.signature.certificate, statement_subject: .verificationResult.statement.subject}]' \
    >"$OUT/05-40-v0.0.1-certificate.json"
echo "kept 05-40-v0.0.1-certificate.json"
