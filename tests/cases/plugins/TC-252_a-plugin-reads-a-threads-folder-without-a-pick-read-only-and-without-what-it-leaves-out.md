---
id: TC-252
title: A plugin with thread_folders reads, walks, searches and shows images of a thread's folder without picking it — read only, never what the thread leaves out or anything hidden, nor a folder no open thread has
priority: high
type: functional
requirements: [F-PLUG-163]
module: plugins
run: agent
platform: any
data: standard
tags: [plugins, threads, folders, permissions, security]
---

# TC-252: A plugin reads a thread's folder without a pick, read only

**Module:** Plugins | **Priority:** High | **Type:** Functional

## Preconditions
- plugins/TC-251's preconditions and its step 2 (Folders demo installed; Acme rollout reads `$D/shared/acme`, which holds `plan.md` and `Archive/`)
- More in that folder: `R="$D/shared/acme"`; `mkdir -p "$R/notes" "$R/.private" "$D/other"`; `echo "hello Acme" > "$R/intro.md"`; `echo "hello old" > "$R/Archive/old.md"`; `echo "hello draft" > "$R/notes/draft-1.md"`; `echo "hello key" > "$R/.private/key.md"`; `cp tests/fixtures/web-site/img/waves.png "$R/logo.png"`; the same picture as `"$R/Archive/a.png"` and `"$D/other/a.png"`; `echo "hello other" > "$D/other/x.md"`
- Window served at `{{base_url}}` and `{{base_url}}/` loaded first (the cookie)

## Test Data

| Field | Value |
|-------|-------|
| Root | `R` above: the `id` TC-251 step 2 printed |

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `echoctl plugin call folders-demo read "{\"root\":\"$R\",\"path\":\"intro.md\"}"` | `"hello Acme\n"`: read with no folder picked |
| 2 | The same for `Archive/old.md`, `notes/draft-1.md` and `.private/key.md` | `{"error": "“<path>” is left out of that thread's folder"}` each |
| 3 | `echoctl plugin call folders-demo walk "{\"root\":\"$R\"}"`; `echoctl plugin call folders-demo search "{\"root\":\"$R\",\"text\":\"hello\"}"`; `echoctl plugin call folders-demo stat "{\"root\":\"$R\",\"path\":\"Archive/old.md\"}"` | `["intro.md", "logo.png", "plan.md"]`; `["intro.md"]`; `null` |
| 4 | `echoctl plugin call folders-demo write "{\"root\":\"$R\"}"`; `ls "$R"` | An `{"error": …}` (it may not write: "didn't ask for “folders”"); no `new.md` |
| 5 | `echoctl plugin call folders-demo read "{\"root\":\"$D/other\",\"path\":\"x.md\"}"` | `{"error": "<$D>/other isn't one of the folders you gave this plugin nor one of your open threads' folders"}` |
| 6 | In the page, with `V = encodeURIComponent(R)`: the `status` of `fetch` for `plugin/folders-demo/folder/${V}/logo.png`, `plugin/folders-demo/folder/${V}/Archive/a.png` and `plugin/folders-demo/folder/${encodeURIComponent("<$D>/other")}/a.png` | `200` (an image of the thread's folder), `404` (one it leaves out), `404` (a folder no thread has) |
| 7 | `echoctl project set acme-rollout --stage lost`; step 1 again | An `{"error": …}`: a closed thread's folder is read no more |

## Expected Final State
Nothing in `$D/shared/acme` changed by the plugin.

## Teardown
- Acme rollout back to its stage (`echoctl project set acme-rollout --stage <its stage before step 7>`); TC-251's teardown

## Notes
- Written from the request (S006, #914), not from the code. Its first user: a decks panel listing the open thread's decks from its folders.
