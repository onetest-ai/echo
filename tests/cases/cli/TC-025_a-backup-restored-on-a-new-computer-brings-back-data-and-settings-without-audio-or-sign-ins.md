---
id: TC-025
title: echoctl backup restore puts a backup back on a new computer — every call, thread and setting, no audio and no sign-in — only with the right key, never over a data folder with calls, never while Echo runs
priority: high
type: functional
requirements: [F-SET-26]
module: cli
run: agent
platform: any
data: standard
tags: [cli, backup, restore, security]
---

# TC-025: A backup restored on a new computer

**Module:** CLI | **Priority:** High | **Type:** Functional

## Preconditions
- Standard data set built right before the run: `tests/fixtures/serve.sh up <dir> <port> --set standard` (`data: standard`; the window isn't used); every `echoctl` command runs as `target/debug/echoctl …` after `. <dir>/env`, and the run is aborted when `$ECHOCTL_HOME` isn't inside `<dir>`
- Backed up: `git init --quiet --bare <dir>/backup.git`; `echoctl backup set <dir>/backup.git`; `echoctl backup now`; `echoctl backup key > <dir>/key.txt`
- What there was: `(cd "$ECHOCTL_HOME" && find . -type f ! -name '*.wav' ! -name '*.lock' | sort) > <dir>/before.txt`

**Changes:** a new data folder `<dir>/new-home` and config dir `<dir>/new-config`

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | The new computer: `export ECHOCTL_HOME=<dir>/new-home ECHOCTL_CONFIG_DIR=<dir>/new-config`; `echoctl backup restore <dir>/backup.git < <dir>/key.txt` with the key's last character changed (`sed 's/.$/A/'`, or `B` if it ended in `A`) | Fails: "that recovery key is mistyped" or "this recovery key doesn't open that backup"; `<dir>/new-home` has no `calls` |
| 2 | `echoctl backup restore <dir>/backup.git < <dir>/key.txt`; then the same with `--as "<the name it gives>"` | First: refused, asking "is this computer one of the backup's, reinstalled — `--as <name>` (<name>, the main one) — or another one joining — `--new`?", nothing written. Then JSON with `restored` (a count), `files`, `data_folder` `<dir>/new-home`, `set_aside` null, `this` (the first computer's id and name: it takes its place), `settings_from` that name, `main` that id, `computers` (one) and `next` (start Echo; sign in again; speech models download again; folders outside the data folder; the main computer) |
| 3 | `(cd <dir>/new-home && find . -type f | sort)` against `<dir>/before.txt` | Every file of before.txt is there but what a running Echo keeps for itself (`.echo/trash/`, `.echo/agenda.json`, `.echo/attention.json`, `.echo/scheduled.json`, a call's `notes-run.json` and `.transcribing`), with the same contents: `diff -r` on `calls/` and `projects/` against the old data folder shows nothing but files the served app wrote after the backup (a call's `my-notes.md`) |
| 4 | `cat <dir>/new-config/ai.json`; `ls <dir>/new-config` | The profiles, with no `token`; no `graph.json`, no `claude/`, no `signin/` |
| 5 | `echoctl backup status` | `remote` `<dir>/backup.git`, `key_made` true: the backup goes on to the same repository |
| 6 | Step 2's second command again | Fails: "… already has calls or threads: restore into a new folder (--to <folder>), or set them aside (--replace)" |
| 7 | `echo x >> <dir>/new-home/calls/*/transcript.md` (the first call); `echoctl backup now`; `git -C <dir>/backup.git rev-list --count HEAD` | `changed` 1 or more (the transcript, and this computer's own files on its first pass); `git -C <dir>/backup.git rev-list --count HEAD` grew |

## Expected Final State
The new folders hold the backed-up data and settings; nothing was written with a wrong key or over existing calls.

## Teardown
- Remove `<dir>`.

## Notes
- Refused while Echo runs ("quit Echo first"), a sealed file swapped in the repository, a repository with a link in it, `--as` (a reinstalled computer) and `--replace` are Rust tests: `backup::tests`.
