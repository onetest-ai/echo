---
id: TC-040
title: A second call showing in Teams while a call records, with the mic held throughout, keeps the recording going until the user says otherwise (a switch back isn't asked again); Record the new call splits only the recording it asked about, and a real hang-up and rejoin still splits on its own
priority: critical
type: functional
requirements: [F-REC-25, F-REC-08]
module: recording
run: agent
platform: macos
data: small
tags: [recording, watcher, next-call, ask]
---

# TC-040: A second call during a recorded call never ends the recording without the user

**Module:** Recording | **Priority:** Critical | **Type:** Functional

## Preconditions
- **Test data:** `tests/fixtures/serve.sh up <dir> <port> --set small --ai fake`. Calls are fed from files (app_profile.md → "Recording with file-fed calls"). No speech model is needed.
- **The prelude:** every Bash call starts with `. <dir>/env; D="$(dirname "$ECHOCTL_HOME")"; C=tests/fixtures/call.py; W=tests/fixtures/wait.py; export D; export ECHOCTL_TEST_CALL_WINDOW="$D/window.json"`.
- **The call window:** a development build reads it from `$D/window.json` (`{"began_s_ago": …, "title": …}`). Step 1 starts a loop that rewrites that file every second from `$D/win.src` (`{"began": <epoch s>, "title": …}`), so the call's timer reads steadily, as Teams' does. Each call's start is written once (`$D/acme.began`, `$D/globex.began`) and reused, as Teams shows the same start for a call it returns to.
- **Needs a second app instance** (as recording/TC-002). The case is BLOCKED, not failed, if `$D/app.out` says "already running".
- **The dialog (ask mode) is checked by a person:** see Notes. Here the app runs in manual mode, which keeps the recording without asking.

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Prelude; the call began half an hour ago, its start kept for the steps: `echo $(( $(date +%s) - 1800 )) > "$D/acme.began"`; `echo "{\"began\": $(cat "$D/acme.began"), \"title\": \"Acme sync \| Microsoft Teams\"}" > "$D/win.src"`; `(while :; do python3 -c "import json,time,os; D=os.environ['D']; s=json.load(open(D+'/win.src')); json.dump({'began_s_ago': int(time.time()-s['began']), 'title': s['title']}, open(D+'/window.tmp','w')); os.replace(D+'/window.tmp', D+'/window.json')"; sleep 1; done) > /dev/null 2>&1 & echo $! > "$D/win.pid"`; `target/debug/echoctl config --languages en --unscheduled manual --scheduled manual --auto-minutes false`; `target/debug/echoctl ai live off`; `nohup target/debug/echoctl app run --no-tray --background > "$D/app.out" 2>&1 & echo $! > "$D/app.pid"`; `$W 30 app` | The app runs; the window loop runs |
| 2 | Prelude; `cat "$ECHOCTL_HOME/.echo/events.jsonl" 2>/dev/null \| wc -l > "$D/ev.start"`; `target/debug/echoctl arm --title "REC-040 overlap"`; `$W 10 armed`; `$C start acme-sync --hold`; `$W 20 recording rec-040-overlap`; `target/debug/echoctl status \| python3 -c 'import json,sys;print(json.load(sys.stdin)["watcher"]["recording"])' > "$D/rec.call"`; `cat "$D/rec.call"` | The recording's folder, ending `-rec-040-overlap` |
| 3 | Prelude; `sleep 8` (the recording's call is read first); a second call, begun 10 minutes ago, shows in Teams while the mic stays held (no hang-up): `echo $(( $(date +%s) - 600 )) > "$D/globex.began"`; `echo "{\"began\": $(cat "$D/globex.began"), \"title\": \"Globex call \| Microsoft Teams\"}" > "$D/win.src"`; `$W 40 event other_call_kept`; wait 20 s; `target/debug/echoctl status`; `tail -n +$(( $(cat "$D/ev.start") + 1 )) "$ECHOCTL_HOME/.echo/events.jsonl" \| grep -e other_call_kept -e next_call -e recording_stopped` | `watcher.recording` is still the folder in `$D/rec.call`. One `other_call_kept` event, with `"was": "Acme sync"`, `"now": "Globex call"` and `"ask": false` (manual mode: a notification, "Teams shows another call", no dialog). No `next_call` and no `recording_stopped`, even 20 s on: the window keeps naming Globex call and it isn't asked about again |
| 4 | Prelude; the user switches back to the first call: `echo "{\"began\": $(cat "$D/acme.began"), \"title\": \"Acme sync \| Microsoft Teams\"}" > "$D/win.src"`; wait 25 s; `target/debug/echoctl status`; `grep -c other_call_kept "$ECHOCTL_HOME/.echo/events.jsonl"`; `grep -c '"event":"next_call"' "$ECHOCTL_HOME/.echo/events.jsonl"` | Still the folder in `$D/rec.call`; still one `other_call_kept` and no `next_call`: a call the recording already went on through isn't asked about again. Then set the window back to Globex call (step 3's window command) and wait 25 s: still one `other_call_kept` |
| 5 | Prelude; back to the first call with the mic dropping for a moment (the second call ends, Teams returns to the first): `$C end`; `sleep 3`; `echo "{\"began\": $(cat "$D/acme.began"), \"title\": \"Acme sync \| Microsoft Teams\"}" > "$D/win.src"`; `$C start acme-sync --hold`; wait 25 s; `target/debug/echoctl status`; `grep -c '"event":"next_call"' "$ECHOCTL_HOME/.echo/events.jsonl"`; then the second call again: `echo "{\"began\": $(cat "$D/globex.began"), \"title\": \"Globex call \| Microsoft Teams\"}" > "$D/win.src"`; wait 20 s | Still the folder in `$D/rec.call` and no `next_call`: a call the recording already went on through is its own, even right after the mic came back |
| 6 | Prelude; an answer for another recording is dropped: `printf '%s' "$ECHOCTL_HOME/calls/2026-01-01_090000-elsewhere" > "$ECHOCTL_HOME/.echo/split.request"`; wait 3 s; `target/debug/echoctl status`; `ls "$ECHOCTL_HOME/.echo/split.request" 2>&1` | Still the folder in `$D/rec.call`, no `next_call`; `split.request` is gone |
| 7 | Prelude; the user's answer "Record the new call" for this recording, as the dialog leaves it: `printf '%s' "$(cat "$D/rec.call")" > "$ECHOCTL_HOME/.echo/split.request"`; `$W 20 event next_call`; `$W 20 sh 'target/debug/echoctl status \| python3 -c "import json,sys,os; r=json.load(sys.stdin)[\"watcher\"][\"recording\"]; sys.exit(0 if r and r != open(os.environ[\"D\"]+\"/rec.call\").read().strip() else 1)"'`; `target/debug/echoctl status`; `grep '"event":"next_call"' "$ECHOCTL_HOME/.echo/events.jsonl" \| tail -1`; `ls "$ECHOCTL_HOME/.echo/split.request" 2>&1` | The `next_call` event says `"by_user": true`. The step-2 recording stopped with reason `next_call`, and a new recording runs in another folder (the call going on). `split.request` is gone |
| 8 | Prelude; a real hang-up and rejoin of a third call: `$C end`; `sleep 3`; `echo "{\"began\": $(date +%s), \"title\": \"Initech call \| Microsoft Teams\"}" > "$D/win.src"`; `$C start two-remotes --hold`; `$W 40 event next_call 2`; `$W 20 not-recording`; `grep '"event":"next_call"' "$ECHOCTL_HOME/.echo/events.jsonl" \| tail -1`; `grep -c other_call_kept "$ECHOCTL_HOME/.echo/events.jsonl"` | The second `next_call` event says `"by_user": false`: Echo split on its own, because the mic dropped and came back first. Nothing records afterwards (manual mode, nothing armed). Still only one `other_call_kept` |

## Expected Final State
Two recordings: step 2's, which went on through the second call until the user's answer, and step 7's, which ended when the user hung up and joined the third call.

## Teardown
- Prelude; `$C end`; `kill $(cat "$D/win.pid") $(cat "$D/app.pid")`; `tests/fixtures/serve.sh down <dir>`

## Notes
- Found by a user in ask mode: a second call started during a recorded call, and Echo ended the recording before asking "A Teams call started — Record?". Their "Not now" couldn't bring it back.
- **Ask mode, by a person** (a real dialog). Run steps 1–3 with `--unscheduled ask`. At step 3 a dialog shows: "Teams shows “Globex call” now. End the recording of “REC-040 overlap” and record the new call? Otherwise Echo keeps recording “REC-040 overlap”.", with **Keep recording** (the default) and **Record the new call**. On Windows it is a Yes/No popup, where Yes records the new call and No (focused) keeps recording.
  - **Keep recording**, or closing it: the recording goes on and the dialog doesn't come back.
  - **Record the new call** (run the steps again): the same as step 7.
  - No answer for 120 s: the dialog gives up, and the recording goes on.
