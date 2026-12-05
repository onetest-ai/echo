---
id: TC-043
title: Settings → Backup takes a repository, backs up at once with Back up now, says how the last backup went and what it left out, and shows and copies the recovery key; the repository holds no name or text
priority: high
type: functional
requirements: [F-SET-25, F-SET-27]
module: settings
run: agent
platform: any
data: small
tags: [settings, backup, security, privacy]
---

# TC-043: Settings → Backup backs up, encrypted, to a repository

**Module:** Settings | **Priority:** High | **Type:** Functional

## Preconditions
- Small data set built right before the run: `tests/fixtures/serve.sh up <dir> <port> --set small` (`data: small`); every `echoctl` command runs as `target/debug/echoctl …` after `. <dir>/env`, and the run is aborted when `$ECHOCTL_HOME` isn't inside `<dir>`
- A repository for the backup: `git init --quiet --bare <dir>/backup.git`
- A made-up token and audio: `echoctl ai add-local acme-gw --model qwen --token sk-acme-made-up`; `C=$(ls -d "$ECHOCTL_HOME"/calls/*/ | head -1)`; `echo RIFF > "$C/mic.wav"`
- Window served at `{{base_url}}`, and a minute passed since (the app's first start writes its plugins' files: step 5 counts only what changes after)

**Changes:** `<config dir>/backup/` (settings, key, status, the clone), `<dir>/backup.git`

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Navigate to `{{base_url}}/#settings/backup` | The nav has "Backup" between "Plugins" and "Activity"; the card "Backup" has the rows "Repository" (an empty field, Save disabled), "Last backup" ("Not backed up yet.", no Back up now) and "Recovery key"; the card "What it holds" says what is "Backed up", what is "Left out" and "On a new computer" |
| 2 | Type `<dir>/backup.git` in the Repository field and press Save | Save turns disabled with the address kept in the field; a "Stop" button shows; "Back up now" shows under Last backup with "Echo backs up every 24 hours while it runs." |
| 3 | Press "Back up now" | It turns "Backing up…" (disabled); within 30 s Last backup says "today HH:MM · N files, N changed" and "Left out: …" naming "1 audio" (and never the backup's own files) |
| 4 | `git clone --quiet <dir>/backup.git <dir>/check && ls <dir>/check && grep -rl -e acme -e Acme -e sk-acme -e transcript -e RIFF <dir>/check --exclude-dir=.git` | `README.md`, `files`, `manifest`; grep finds nothing (exit 1): no file name and no text of the data shows |
| 5 | Press "Back up now" again and wait for it to end | Last backup's files changed are only the few the running app rewrote meanwhile (under 5, never all of them again); `git -C <dir>/backup.git rev-list --count HEAD` is 1 or 2 |
| 6 | Press "Show" in Recovery key | The key shows, starting `echo-backup-1-`, the same as `echoctl backup key` prints; the button reads "Hide" |
| 7 | Press "Copy" | It reads "Copied"; the open log (`<dir>/open.log`) has `copied: echo-backup-1-…` with that key |
| 8 | `echoctl jobs` and `echoctl jobs routines` | `backup` listed after `brain_reader`, its field `every` (hours, 1–168, default 24); as a routine `enabled` true, `schedule` {"text": "Every day", "kind": "timer"}, `last` the run of step 3 (`state` "done") |
| 9 | Press "Stop" | The field empties, Back up now is gone; `echoctl backup status` has `remote` null and `key_made` true |

## Expected Final State
The data folder and settings are in the repository, sealed; the window says how the last backup went.

## Teardown
- `tests/fixtures/serve.sh down <dir>`; remove `<dir>`.

## Notes
- What is left out, the sealing, a changed file refused and the job's timing are Rust tests: `backup::tests`. The last-backup line is `ui/backup-view.test.mjs`.
