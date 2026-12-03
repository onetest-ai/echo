---
id: TC-251
title: A plugin that asked for thread_folders sees each open thread's folders on its threads, and its sheet says it reads them, read only, in one line
priority: high
type: functional
requirements: [F-PLUG-162]
module: plugins
run: agent
platform: any
data: standard
tags: [plugins, threads, folders, permissions]
---

# TC-251: A plugin sees its threads' folders, and the sheet says so

**Module:** Plugins | **Priority:** High | **Type:** Functional

## Preconditions
- Test data built by `tests/fixtures/make-data.sh` (`standard`: Acme rollout reads the folder `<dir>/shared/acme`, leaving out `Archive/` and `*draft*`); `. <dir>/env` sourced for every `echoctl` command; `D="$(dirname "$ECHOCTL_HOME")"`
- The test plugins' marketplace added: `echoctl plugin marketplace add "$PWD/tests/fixtures/plugins" --name test-plugins`

## Test Data

| Field | Value |
|-------|-------|
| Plugin | Folders demo (`folders-demo`): `uses.echo.read: ["threads", "thread_folders"]` |
| Thread | Acme rollout and its folder `shared/acme` |

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `echoctl plugin install folders-demo` (no `--yes`) | The sheet: "Runs its own code in Echo, with your rights" and "Reads your threads' names and stages in Echo. Reads the files in your threads' folders, read only — never what a thread leaves out"; nothing about picking folders; "run again with --yes to agree" |
| 2 | `echoctl plugin install folders-demo --yes`; `echoctl plugin call folders-demo folders '{"thread":"acme-rollout"}'` | `[{"exclude": ["Archive/", "*draft*"], "id": "<$D>/shared/acme", "name": "acme"}]` |
| 3 | `echoctl plugin call folders-demo folders '{"thread":"acme-renewal"}'` | `[]`: a thread with no folder |

## Expected Final State
Folders demo installed; Acme rollout keeps its folder source.

## Teardown
- `echoctl plugin remove folders-demo`

## Notes
- A plugin without `thread_folders` gets no `folders` on its threads: `jshost::tests::a_plugin_reads_its_threads_folders_only_as_asked_read_only_and_without_what_a_thread_leaves_out`.
