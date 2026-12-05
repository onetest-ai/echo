---
id: TC-044
title: A text both computers changed waits as "Changed on two computers" in Settings → Backup & sync and Today's Needs you now, each value side by side; Keep the laptop's writes it and reaches the other computer
priority: high
type: functional
requirements: [F-SET-30, F-SET-28]
module: settings
run: agent
platform: any
data: small
tags: [settings, backup, sync, today]
---

# TC-044: Changed on two computers, in the window

**Module:** Settings | **Priority:** High | **Type:** Functional

## Preconditions
- Small data set built right before the run: `tests/fixtures/serve.sh up <dir> <port> --set small` (`data: small`); every `echoctl` command runs as `target/debug/echoctl …` (`$E`), and the run is aborted when `$ECHOCTL_HOME` isn't inside `<dir>`
- **Computer A** is the served data (its window at `{{base_url}}`): `A() { (. <dir>/env && "$@"); }`. **Computer B** is new folders: `B() { (. <dir>/env && export ECHOCTL_HOME=<dir>/b-home ECHOCTL_CONFIG_DIR=<dir>/b-config && "$@"); }`
- Shared: `git init --quiet --bare <dir>/backup.git`; `echo "Studio's notes" > <dir>/home/.echo/me.md`; `A $E backup set <dir>/backup.git`; `A $E backup now`; `A $E backup key > <dir>/key.txt`; `B $E backup restore <dir>/backup.git --new < <dir>/key.txt`
- Both change About me before either syncs: `echo "Laptop's notes" > <dir>/b-home/.echo/me.md`; `B $E backup now`; `echo "Studio's new notes" > <dir>/home/.echo/me.md`; then `A $E backup now` (A, the main computer, takes the clash)

**Changes:** `.echo/me.md` on both, `.echo/sync-conflicts/`

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Navigate to `{{base_url}}/#today` | At the top of Needs you now, a card "Changed on two computers" with "Echo's me.md — the whole file": two boxes, this computer's "Studio's new notes" marked "showing now" and B's "Laptop's notes", each with its button — "Keep this computer's" on A's, "Keep <B's name>'s" on B's — Keep both (a note's text) and Dismiss |
| 2 | Navigate to `{{base_url}}/#settings/backup` | The same card, between Backup & sync and Computers; Last sync names "1 changed on two computers" |
| 3 | Press "Keep <B's name>'s" there | The card is gone; `cat <dir>/home/.echo/me.md` reads "Laptop's notes"; `A $E backup conflicts` is `[]` |
| 4 | `A $E backup now`; `B $E backup now`; `B $E backup conflicts`; `cat <dir>/b-home/.echo/me.md` | `[]` on B; B's me.md reads "Laptop's notes" |
| 5 | Navigate to `{{base_url}}/#today` | No "Changed on two computers" card |

## Expected Final State
Both computers hold the laptop's About me; no conflict waits.

## Teardown
- `tests/fixtures/serve.sh down <dir>`; remove `<dir>`.

## Notes
- Field-by-field merges, a task's field set on both and resolved as the user's own edit, and Keep both are Rust tests (`backup::tests`), and the CLI in cli/TC-026.
