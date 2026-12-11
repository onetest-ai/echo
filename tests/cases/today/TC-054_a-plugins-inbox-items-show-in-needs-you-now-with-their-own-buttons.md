---
id: TC-054
title: A plugin's Inbox items show in Needs you now with the plugin's name, why and its own buttons — urgent ones with the burning; a button runs its command and the item leaves the list
priority: high
type: functional
requirements: [F-TODAY-34]
module: today
run: agent
platform: macos
data: standard
tags: [today, needs-you-now, plugins, inbox]
---

# TC-054: A plugin's Inbox items show in Needs you now with their own buttons

**Module:** Today | **Priority:** High | **Type:** Functional

## Preconditions
- The standard data set is built right before the run with `tests/fixtures/serve.sh up <dir> <port> --set standard`.
- The window is served at `{{base_url}}`, and `{{base_url}}/` was loaded first, for the cookie.
- CLI steps run after `. <dir>/env`.

## Test Data

| Plugin | Item | Why | Urgent | Buttons |
|---|---|---|---|---|
| Standup Notes (standup-notes, on) | Review today's standup list (the set's own) | 3 items are new since yesterday | no | none |
| Standup Notes | Place 5 h of work from ~/Development/scratch/app (written in step 1) | maybe Acme rollout or Globex pilot | yes | Put in Acme rollout (primary), Not work |
| Crm Sync (crm-sync, off) | Pursuit past its due date (written in step 1) | — | no | Open |

## Steps

| # | Action | Expected Result |
|---|---|---|
| 1 | Run `python3 -c "import json,os,datetime as d; s=os.environ['ECHOCTL_HOME']+'/.echo/plugins/'; f=s+'standup-notes/inbox.json'; v=json.load(open(f)); v['place']={'title':'Place 5 h of work from ~/Development/scratch/app','why':'maybe Acme rollout or Globex pilot','urgent':True,'at':(d.datetime.now(d.timezone.utc)-d.timedelta(hours=2)).isoformat(),'actions':[{'label':'Put in Acme rollout','command':'place','args':{'thread':'acme-rollout'},'primary':True},{'label':'Not work','command':'place','args':{'thread':None}}]}; json.dump(v,open(f,'w')); os.makedirs(s+'crm-sync',exist_ok=True); json.dump({'late':{'title':'Pursuit past its due date','actions':[{'label':'Open','command':'open'}]}},open(s+'crm-sync/inbox.json','w'))"` | Nothing printed |
| 2 | Run `target/debug/echoctl widget show core:needs.now` | Among the items, the first plugin item is `plugin:standup-notes:place`, with `"source": "plugin"`, `"kind": "hot"`, `"where": "Standup Notes"`, `"line": "Place 5 h of work from ~/Development/scratch/app"`, `"from": "maybe Acme rollout or Globex pilot"` and two actions whose `ipc` is `{"cmd": "plugin_call", "id": "standup-notes", "command": "place", …}`. `plugin:standup-notes:standup-review` is there with `"kind": "plugin"` and `"actions": []`. Nothing from crm-sync appears, because that plugin is off |
| 3 | Navigate to `{{base_url}}/#today`, wait for "Needs you now" | "Standup Notes — Place 5 h of work from ~/Development/scratch/app" shows first in the list, with a burning dot (the set has no other burning item). Under it: "maybe Acme rollout or Globex pilot · 2 h ago". On a line under that are its buttons, "Put in Acme rollout" (primary) and "Not work". It has no Reply, ✦ or Ignore |
| 4 | Read "Standup Notes — Review today's standup list" | It is last in the list, under it "3 items are new since yesterday". It has no time, because the set wrote it with none. It has no buttons at all |
| 5 | Press ⌘K, type "Put in Acme" | One entry under Needs you now: "Put in Acme rollout: Standup Notes — Place 5 h of work from ~/Development/scratch/app". No "Claude:", "I'll do it:", "Ignore:" or "Won't do:" entry names this item. Press Escape |
| 6 | Click "Put in Acme rollout" | The item leaves the list at once and stays out while its command runs. About 15 s later it is back with its buttons, because the plugin didn't clear it (the set's standup-notes has no host half, so its command doesn't run) |
| 7 | While the item is out (within 10 s of step 6), press ⌘K and type "Put in Acme" | No entry for the item: ⌘K doesn't offer a button whose command is still running. Press Escape |
| 8 | Run `python3 -c "import json,os; f=os.environ['ECHOCTL_HOME']+'/.echo/plugins/standup-notes/inbox.json'; v=json.load(open(f)); v.pop('place'); json.dump(v,open(f,'w'))"`, then reload `{{base_url}}/#today` | "Place 5 h of work…" is gone from Needs you now. "Review today's standup list" is still there |

| 9 | Run `python3 -c "import json,os; f=os.environ['ECHOCTL_HOME']+'/.echo/plugins/standup-notes/inbox.json'; v=json.load(open(f)); v['link']={'title':'Read the standup digest','go':'settings/plugins/standup-notes'}; json.dump(v,open(f,'w'))"`, reload `{{base_url}}/#today`, click "Open →" on "Standup Notes — Read the standup digest" | The item has one button, "Open →". The click opens Settings → Plugins (the item's own `go`, as Needs you opens it) |

## Expected Final State
Needs you now holds the set's own items and "Review today's standup list". The standup-notes item "place" is gone.

## Teardown
- `tests/fixtures/serve.sh down <dir>`

## Notes
- Echo stamps an item's `at` when `ctx.inbox.set` first raises its key, and keeps it when the plugin sets the key again. The unit test `an_inbox_item_keeps_when_it_was_first_raised_while_its_plugin_sets_it_again` checks that; here step 1 writes the file as that would leave it.
- A real plugin's button runs its command, and the plugin clears the item with `ctx.inbox.clear`. Step 7 stands in for that.
