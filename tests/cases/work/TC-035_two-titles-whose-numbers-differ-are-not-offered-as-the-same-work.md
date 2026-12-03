---
id: TC-035
title: Two new tasks whose titles share most words but differ in a number (SOW 2, SOW 3) are not offered as the same work
priority: high
type: functional
requirements: [F-WORK-08]
module: work
run: agent
platform: any
tags: [work, review, suggestions, cli]
---

# TC-035: Two titles whose numbers differ are not offered as the same work

**Module:** Work | **Priority:** High | **Type:** Functional

## Preconditions
- Test data built by `tests/fixtures/make-data.sh`; window served at `{{base_url}}` and `{{base_url}}/` loaded first (the cookie); `. <dir>/env` sourced for every `echoctl` command
- `echoctl project ledger acme-rollout sync` run (in S-06 stage 15, work/TC-003, it ran; the evidence id is the one it printed under `pending`, also `evidence` of Acme weekly sync in `manifest.json` → `calls`)

## Test Data

| Field | Value |
|-------|-------|
| First | Update status and next steps on the Acme 'R501 SOW 2 - Senior Portfolio Manager' pursuit in the CRM |
| Second | Update status and next steps on the Acme 'R501 SOW 3 - AI Transformation Lead' pursuit in the CRM |

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `echoctl project ledger acme-rollout apply --evidence <the call's evidence id> --proposals /dev/stdin` with the standard input `[{"op":"create","kind":"task","parent":"S001","type":"action","title":"Update status and next steps on the Acme 'R501 SOW 2 - Senior Portfolio Manager' pursuit in the CRM","internal_owner":"Omar Haddad","quote":"Omar will answer the security questionnaire by Friday."}]` | `by_op` has `create_task: 1` and no `suggest_merge` |
| 2 | The same with the second title (`SOW 3 - AI Transformation Lead`) | `by_op` has `create_task: 1` and no `suggest_merge` |
| 3 | Navigate to `{{base_url}}/#project/acme-rollout/work` | Both tasks are cards on the board; "To review" has no "Same work?" row naming either of them |

## Expected Final State
Two tasks of one pursuit, each its own, nothing offered to merge between them.

## Teardown
- None possible: the tasks are kept. In a scenario the data are fresh

## Changes
- Adds two tasks to Acme rollout.

## Notes
- Found by the user (#909): two SOWs of one pursuit were offered as the same work because Echo's word check skipped the one-character numbers.
