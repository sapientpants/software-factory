# Probe P-14 (#349): `current_user_can_bypass` for the App as a bypass actor

Throwaway code, on a branch that is never merged. The record will be
`docs/research/probes.md`, "P-14", written from what the operator brings back.

- `p14.sh` is the operator's: it runs on the Mac with their own `gh` login,
  `bash p14.sh`, against `sapientpants/sf-scratch` alone (BOOT-2). Putting an App
  on a bypass list takes Administration, which the App does not hold (GH-11).
- For each bypass mode, `always`, `pull_request` and `exempt`, one after the
  other, it creates a ruleset `p14-bypass-<mode>` for `~DEFAULT_BRANCH` with the
  one rule `non_fast_forward` and the scratch App (`Integration`, App id 5926866)
  as its only bypass actor. A mode that GitHub refuses is printed with its answer
  and skipped. The ruleset is deleted before the next mode is created, and on exit
  if the script stops between the two.
- `app-read.py` makes the App's reads. `p14.sh` sends it on standard input to
  `python3 -I -` in the development VM `sf-dev` through `limactl shell`, since the
  VM mounts nothing of the Mac. There it mints an installation token of the
  scratch App from `/etc/sf/app-key.pem`, restricted to the scratch repository,
  and revokes it at its end (GH-11a, DEV-4). The operator's token never enters the
  VM.
- Each side reads the repository, the rules of the default branch, the list of
  rulesets, and each ruleset that the rules name or that was just created, before
  the first mode, under each mode and after the last. The summary at the end
  gives, for each read of a ruleset, `current_user_can_bypass` and whether a
  `bypass_actors` key is present.
- The before and after reads of the operator are compared on the rules of the
  default branch and the list of rulesets; the script prints whether they match.
- Every response is kept under `~/probe-p14/<time>/`: `app.jsonl` and `op.jsonl`,
  one JSON line per request, the bodies of the creates, and `terminal.txt`. The
  script checks that no token is in them.
- The operator ran `p14.sh` once, on 2026-12-18 from 16:05:58 UTC. `responses/`
  is its output directory as it left it, without the files that it left empty
  (the error output of each create and delete, and `created`, empty since every
  ruleset was deleted). The record is `docs/research/probes.md`, "P-14".
