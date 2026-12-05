---
id: TC-026
title: Two computers sharing a backup take each other's changes, keep their own settings, settle a file changed on both by the main computer's copy, keep both computers' work in a thread, and pass the main role on
priority: high
type: functional
requirements: [F-SET-28, F-SET-29, F-SET-26, F-SET-30]
module: cli
run: agent
platform: any
data: standard
tags: [cli, backup, sync]
---

# TC-026: Two computers sharing a backup stay the same

**Module:** CLI | **Priority:** High | **Type:** Functional

## Preconditions
- Standard data set built right before the run: `tests/fixtures/serve.sh up <dir> <port> --set standard` (`data: standard`; the window isn't used). Every `echoctl` command runs as `target/debug/echoctl …` (`$E`), and the run is aborted when `$ECHOCTL_HOME` isn't inside `<dir>`
- **Computer A** is the served data: `A() { (. <dir>/env && "$@"); }`
- **Computer B** is new folders: `B() { (. <dir>/env && export ECHOCTL_HOME=<dir>/b-home ECHOCTL_CONFIG_DIR=<dir>/b-config && "$@"); }`
- A backs up: `git init --quiet --bare <dir>/backup.git`; `A $E backup set <dir>/backup.git`; `A $E backup now`; `A $E backup key > <dir>/key.txt`

**Changes:** `<dir>/b-home`, `<dir>/b-config`, the acme-rollout thread's stage, `.echo/me.md` on both

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `B $E backup restore <dir>/backup.git --new < <dir>/key.txt`; then `B $E backup status` | The restore: `this` a new id with this computer's name, `settings_from` A's name, `main` A's id. Status: `computers` has two entries, `main` is A's id and not `this.id` |
| 2 | `B $E project show acme-rollout`; `A $E project show acme-rollout` | The same thread, with the same stage, on both |
| 3 | `C=$(ls -d <dir>/b-home/calls/*/ | head -1)`; `echo "from B" > "$C/my-notes.md"`; `B $E backup now` | `changed` 1 or more; `ok` true |
| 4 | `A $E backup now`; `cat <dir>/home/calls/$(basename "$C")/my-notes.md` | `pulled` 1 or more; the file reads "from B" |
| 5 | `A $E project set acme-rollout --stage wrap_up`; `A $E backup now`; `B $E backup now`; `B $E project show acme-rollout` | B's thread is at stage wrap_up |
| 6 | `echo "A's me" > <dir>/home/.echo/me.md`; `echo "B's me" > <dir>/b-home/.echo/me.md`; `A $E backup now`; `B $E backup now` | B's `conflicts` 1; `<dir>/b-home/.echo/me.md` reads "A's me" (the main computer's copy); `grep -rl "B's me" <dir>/b-config/backup/conflicts` names it |
| 7 | `ls <dir>/b-config/ai.json <dir>/config/ai.json 2>&1`; `B $E ai status` | B has its own `ai.json` (from A's, with no token in it); a change to it stays on B (it is B's own) |
| 8 | `B $E backup main`; `A $E backup now`; `A $E backup status` | B's answer `ok` true; A's status has `main` B's id |
| 9 | Both change the acme-rollout thread's work before either syncs: `L="$E project ledger acme-rollout"`; `T=$(A $L tree | python3 -c "import json,sys;print(next(k for k,n in json.load(sys.stdin)['nodes'].items() if n['kind']=='task' and n['state']!='done'))")`; `A $L edit '{"op":"create","kind":"task","title":"Studio task","parent":"<a story of the thread>","internal_owner":"Me"}'`; `B $L edit '{"op":"create","kind":"task","title":"Laptop task","parent":"<the same story>","internal_owner":"Me"}'`; `B $L set $T --state done`; then `A $E backup now`; `B $E backup now`; `A $E backup now` (write `$L` as a function in zsh: `L() { $E project ledger acme-rollout "$@"; }`) | B's pass says `merged` 1 and `conflicts` 0; on both, `$L tree` has "Studio task" and "Laptop task" with two different ids, and `$T` done |
| 10 | `B $E backup conflicts`; then `B $E backup resolve <its id> --keep both`; `B $E backup now`; `A $E backup now`; `cat <dir>/home/.echo/me.md`; `A $E backup conflicts` | Step 6's conflict: `kind` "file", `title` "Echo's me.md", two `values` ("A's me" showing, "B's me" this computer's); resolve answers `[]`; A's me.md holds both texts, each under a "— from <name> —" line; A's list is empty |

## Expected Final State
Both computers hold the same calls and threads; each has its own settings; B is the main computer.

## Teardown
- `tests/fixtures/serve.sh down <dir>`; remove `<dir>`.

## Notes
- Shared jobs pausing off the main computer, a call from elsewhere getting no automatic minutes, a renamed call leaving no folder behind, this computer's own settings in `config.json` kept, many files gone at once waiting for `--allow-deletions`, a repository changed or rolled back without the key refused, and a reinstalled computer taking its own place back (`--as`) are Rust tests: `backup::tests`.
