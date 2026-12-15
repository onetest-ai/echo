---
id: TC-034
title: The user keeps the Browser panel — a bar says Claude is using it, Stop keeps Claude out, the user's own press pauses Claude, ⌘K and menus show over it; links in the minutes and Recall open in it, ⌘-click and Teams or Outlook addresses in the system
priority: high
type: functional
requirements: [F-WS-16, F-WS-17, F-WS-18]
module: window
run: person
platform: macos
data: small
tags: [window, browser, native]
---

# TC-034: The user keeps the Browser panel

**Module:** Window | **Priority:** High | **Type:** Functional

## Preconditions
- As TC-030 step 1, the plan open in the panel. A person at the computer: the steps press and scroll in the native view.

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `$E browser click e1` | Over the page, under the address bar: "Claude is using the browser" with Stop; it goes about 6 s after the last call |
| 2 | Run step 1 again and press Stop; then `$E browser snapshot` | The bar goes; the snapshot fails: "the user pressed Stop in the Browser panel: leave the browser to them, and ask before using it again" (for 2 minutes) |
| 3 | After 2 minutes: press a button in the page yourself, and within 8 s `$E browser click e2` | "the user is using the browser right now: wait for them, or ask"; `$E browser snapshot` still works |
| 4 | Press ⌘K; open a select's menu that reaches over the panel | Each shows whole over the panel: the page's view hides while it covers it and comes back when it closes |
| 5 | In a call's Minutes, click an https link (the small set's minutes link to `https://example.com`, else add one by editing the minutes) | It opens in the Browser panel. ⌘-click the same link: it goes to the system (`$D/open.log` gets it) |
| 6 | In Recall, click a source's web link; then a `https://teams.microsoft.com/…` link anywhere in Echo | The first in the panel; the Teams link in the system (`open.log`) |
| 7 | `python3 -m http.server 48090 --bind 127.0.0.1 --directory $D/pages &`; type `localhost:48090/plan.html` into the panel's address bar and press Enter; click a link in it to another page of that folder; then `$E browser open http://localhost:48090/plan.html` | The plan opens at `http://localhost:48090/plan.html` and the link follows; the CLI is refused: "an address on this computer opens only when you type it into the Browser panel's address bar". Stop the server |

## Teardown
- `$E app quit`; `tests/fixtures/serve.sh down <dir>`
