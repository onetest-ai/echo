---
id: TC-250
title: A plugin knows the app it runs in, Echo and its version, in its host half and its window half, and can't change it
priority: low
type: functional
requirements: [F-PLUG-161]
module: plugins
run: agent
platform: any
data: standard
tags: [plugins, client-half, host-half, api]
---

# TC-250: A plugin knows the app it runs in, in both halves

**Module:** Plugins | **Priority:** Low | **Type:** Functional

## Preconditions
- Test data built by `tests/fixtures/make-data.sh` (`standard`); window served at `{{base_url}}` and `{{base_url}}/` loaded first (the cookie); `. <dir>/env` sourced for every `echoctl` command
- The test plugins' marketplace added and Client demo installed (as plugins/TC-160 step 1): `echoctl plugin marketplace add "$PWD/tests/fixtures/plugins" --name test-plugins`; `echoctl plugin install client-demo --yes`

## Test Data

| Field | Value |
|-------|-------|
| Plugin | Client demo (`client-demo`): its host half's command `host` answers `ctx.host`; its window half writes `in <name> <version>` at the end of its "Vault" row |

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `echoctl --version`; `echoctl plugin call client-demo host` | `{"name": "Echo", "version": "<the version echoctl printed>"}` |
| 2 | Reload `{{base_url}}/`, navigate to `{{base_url}}/#client/acme/profile` | The "Vault" row ends with "in Echo <the same version>" |

## Expected Final State
Client demo stays installed.

## Teardown
- `echoctl plugin remove client-demo`

## Notes
- That `ctx.host` can't be changed by the plugin is `jshost::tests::a_host_half_gets_echos_services_and_answers_commands`.
