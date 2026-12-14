# Probe P-52 (#327): what GitHub returns of a blocker

Throwaway code; the record is `docs/research/probes.md`, "P-52". Run on
2026-12-14 against `sapientpants/sf-scratch`, issue 154 and its blockers 155
to 166.

- `lib.py`, `00-schema.py`, `01-app.py`, `02-read.py`, `03-app-cross.py` ran
  in the development VM `sf-dev` with `python3 -I`, as the scratch App: an
  installation token of App 5926866, restricted to the scratch repository and
  revoked at the end of each script (the last line of each `.jsonl`). The key
  was read by `openssl` alone, from `/etc/sf/app-key.pem`.
- `operator.sh` ran on the operator's Mac with the operator's `gh` login:
  `setup` created `sapientpants/sf-scratch-public` and
  `sapientpants/sf-scratch-private`, an issue in each, and added the private
  one as a blocker of #154; `read` read the list as the operator. Its output
  is in the record and not here. Its first `setup` printed no answer of the
  add, since the Mac's `sed` refused the expression that cut it; the script
  here is the one after the fix.
- `responses/` holds one JSON line per request: the request, the status, the
  headers kept by `lib.py` and the body. No token is in them; `lib.py`
  asserts it of every line. `02-read.jsonl` ran after `01-app.py`,
  `02b-read-after-setup.jsonl` after the operator's `setup`, and
  `04-read-final.jsonl` after `03-app-cross.py` and the operator's `read`.
