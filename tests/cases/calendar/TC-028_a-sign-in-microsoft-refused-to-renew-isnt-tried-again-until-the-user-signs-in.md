---
id: TC-028
title: A Microsoft 365 sign-in that Microsoft refused to renew (an access policy, an expired grant) fails at once with what to do, and Echo doesn't ask Microsoft again until the user signs in
priority: high
type: functional
requirements: [F-M365-10]
module: calendar
run: agent
platform: macos
data: none
tags: [m365, sign-in, calendar]
---

# TC-028: A refused sign-in isn't tried again until the user signs in

**Module:** Calendar | **Priority:** High | **Type:** Functional

## Preconditions
- An empty test folder: `D=$(mktemp -d)`; every Bash call starts with `export ECHOCTL_HOME=$D/home ECHOCTL_CONFIG_DIR=$D/config; unset ECHOCTL_TEST_GRAPH`, after `mkdir -p $D/home $D/config`.
- Step 1's `client_id` is Echo's default app registration, which this empty config uses (a sign-in for another registration isn't read).
- The sign-in is written as Echo leaves it after Microsoft refused to renew it. The refusal itself comes from Microsoft and is checked by the unit test `a_sign_in_microsoft_refuses_to_renew_is_not_asked_about_again_until_the_user_signs_in`.

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `python3 -c "import json,os; json.dump({'access_token':'old','refresh_token':'r','expires_at':0,'username':'me@acme.example','client_id':'3d7688c6-f449-4d04-8b0d-57d94818e922','refused':'your organisation\'s access policy blocks this Microsoft 365 sign-in (AADSTS53003) — sign in again; if it\'s blocked there too, ask IT to allow the app or set your own app registration'}, open(os.environ['ECHOCTL_CONFIG_DIR']+'/graph.json','w'))"`; `time target/debug/echoctl calendar events` | Fails within a second (no request to Microsoft) with "your organisation's access policy blocks this Microsoft 365 sign-in (AADSTS53003) — sign in again; …". No Trace ID or Correlation ID. These exact words show no request was made: Microsoft would answer the made-up refresh token with another error |
| 2 | Run `target/debug/echoctl calendar events` five more times | The same message each time, each within a second |
| 3 | `target/debug/echoctl calendar logout`; `target/debug/echoctl calendar events` | "not signed in to Microsoft 365 — `echoctl calendar login`": signing out forgets the refusal with the tokens |

## Teardown
- `rm -rf $D`

## Notes
- Found in real use: a tenant's Conditional Access policy began refusing the token, and Echo asked Microsoft every 30 s for days (calendar sync and the call chat), each time saying the sign-in had expired.
- A new sign-in (Settings → Microsoft 365 → Sign in…) writes new tokens without the refusal; that needs a real account (F-M365-01, by a person).
