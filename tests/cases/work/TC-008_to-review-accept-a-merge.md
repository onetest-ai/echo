---
id: TC-008
title: To review: a suggested merge shows both items and what differs, and Merge makes the duplicate disappear
priority: high
type: functional
requirements: [F-WORK-08]
module: work
run: agent
platform: any
tags: [work, review, suggestions]
auto: [tests/auto/specs/S-06.spec.mjs]
---

# TC-008: To review: a suggested merge shows both items and what differs, and Merge makes the duplicate disappear

**Module:** Work | **Priority:** High | **Type:** Functional

## Preconditions
- Test data built by `tests/fixtures/make-data.sh`; window served at `{{base_url}}` and `{{base_url}}/` loaded first (the cookie); `. <dir>/env` sourced for every `echoctl` command
- `echoctl project ledger acme-rollout sync` (in S-06 stage 15, work/TC-003, ran it: use the id it printed under `pending`, also `evidence` of Acme weekly sync in `manifest.json` → `calls`)
- Add a near-duplicate through the agent path: `echoctl project ledger acme-rollout apply --evidence <id from sync's pending list, 2026-MM-DD_HHMMSS> --proposals /dev/stdin` with the standard input `[{"op":"create","kind":"task","parent":"S001","type":"action","title":"Send Acme the SSO checklist today","internal_owner":"Sam Rivera","quote":"I'll send the SSO checklist this afternoon."}]` → `by_op` has `suggest_merge: 1`

## Test Data

| Field | Value |
|-------|-------|
| Duplicate | Send Acme the SSO checklist today |
| Original | T001 Send Acme the SSO checklist |

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Navigate to `{{base_url}}/#project/acme-rollout/work` | The sync line shows "1 to review"; under "To review" a row: "Same work?" and "Their titles share most words (Echo's check, no model)."; a line "New · from the call of <its day>" with "Send Acme the SSO checklist today", "today" highlighted; a line "Already open" with "Send Acme the SSO checklist"; no item id (T001, T003) anywhere in the row or its tooltip; buttons "Merge" and "Keep both"; the board has three cards (T001, T002 and the new one) |
| 2 | Click "Merge". Wait up to 3 s after an action for the window to redraw before reading. | The banner is gone; the sync line has no "to review"; the board shows two cards (T001, T002) and no "Send Acme the SSO checklist today" |
| 3 | Run `echoctl project ledger acme-rollout tree` | The new task's `state` is `merged` |

## Expected Final State
The duplicate is merged into T001; nothing is left to review.

## Teardown
- None possible: the merge is kept. In a scenario the data are fresh

## Changes
- Adds task T003 and merges it into T001.

## Notes
Applying twice does nothing (the proposal is already known): run the precondition once per data set.
