---
id: TC-030
title: "`echoctl browser open` shows a page from a folder given to Echo in the Browser panel: its scripts run, its styles resolve, a click recomputes its totals and a reload keeps them (localStorage); a web page opens and Back returns; a path outside the given folders, and an address on this computer, are refused"
priority: high
type: functional
requirements: [F-WS-12, F-WS-18]
module: window
run: agent
platform: macos
data: small
tags: [window, browser, native]
---

# TC-030: The Browser panel shows a local page with its scripts, and a web page

**Module:** Window | **Priority:** High | **Type:** Functional

## Preconditions
- `tests/fixtures/serve.sh up <dir> <port> --set small`; every CLI step after `. <dir>/env; D=<dir>; E=target/debug/echoctl`.
- **A second app instance** on the run's data (as recording/TC-040): BLOCKED, not failed, if `$D/app.out` says "already running".
- The pages: step 1 writes `$D/pages/plan.html` (a work plan: four items with Phase 1 / Phase 2 buttons, totals drawn by its script, the marking kept in `localStorage`) and `$D/pages/css/plan.css`, and gives `$D/pages` to a made-up plugin `acme-test` (`$ECHOCTL_CONFIG_DIR/plugins/grants/acme-test.json`, as Echo's folder picker leaves it).

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `mkdir -p $D/pages/css $ECHOCTL_CONFIG_DIR/plugins/grants`; write `plan.css` (`body{background:#f6f4ef}` `button.on{background:#2b6}`) and `plan.html`: `<title>Acme rollout plan</title>`, `<link rel="stylesheet" href="css/plan.css">`, `<h1>Acme rollout — work plan</h1>`, and a script that draws "Discovery workshops (12 d)", "Data pipeline (30 d)", "Pilot agent (24 d)", "Rollout to stores (40 d)", each with buttons "Phase 1" and "Phase 2", a total line "Phase 1: N d · Phase 2: M d", a click toggling the item's phase, kept in `localStorage['phase']`; `echo "{\"folders\":[\"$D/pages\"]}" > $ECHOCTL_CONFIG_DIR/plugins/grants/acme-test.json`; `nohup $E app run --background > $D/app.out 2>&1 &`; wait 4 s | The app runs |
| 2 | `$E browser open $D/pages/plan.html` | `{"url": "echo-file://<id>/plan.html"}`; the Echo window comes up with the right panel on "Browser", its address bar reading `plan.html`, the page on it (screenshot the window only: `screencapture -l <its window id>`; never the whole screen) |
| 3 | `$E browser snapshot` | The address and "Acme rollout plan", then `- heading "Acme rollout — work plan"`, the four items as text, each followed by `button "Phase 1" [eN]` and `button "Phase 2" [eN]`, and `- text "Phase 1: 0 d · Phase 2: 0 d"`: the script ran |
| 4 | `$E browser click e1` (Discovery's Phase 1); `$E browser snapshot \| tail -1` | `Phase 1: 12 d · Phase 2: 0 d` |
| 5 | `$E browser navigate reload`; `$E browser wait --text "Phase 1: 12" --ms 4000`; `$E browser screenshot --out $D/shot.png` | `{"found": true}`: the marking stayed. The PNG shows the page in its stylesheet's colours, Discovery's Phase 1 green |
| 6 | `$E browser open /etc/hosts` | Exit 1: `/etc/hosts isn't in a folder you gave Echo (a thread's folder, or a folder given to a plugin)`; the panel keeps the plan |
| 7 | `$E browser open https://example.com`; wait 3 s; `$E browser snapshot \| head -2`; `$E browser open $D/pages/plan.html`; `$E browser navigate back`; wait 2 s; `$E browser snapshot \| head -1` | `https://example.com/` and its title "Example Domain"; after Back the address is `https://example.com/` again |
| 8 | `$E browser open http://localhost:11434/`; `$E browser snapshot \| head -1` | Exit 1: `an address on this computer opens only when you type it into the Browser panel's address bar`; the panel keeps its page |

## Expected Final State
The plan is marked in the panel's own storage; nothing else changed in the data folder.

## Teardown
- `$E app quit`; `tests/fixtures/serve.sh down <dir>`

## Notes
- The view is a native web view over the panel, not part of the page: Playwright on the served window doesn't see it. The case reads it through Claude's tools' CLI twin and a screenshot of the window.
