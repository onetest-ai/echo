---
id: TC-019
title: The right panel widens as far as the page leaves it on a wide window, and fits a smaller window
priority: medium
type: functional
requirements: [F-WS-04]
module: shell
run: agent
platform: any
tags: [shell, panels]
---

# TC-019: The right panel widens as far as the page leaves it on a wide window, and fits a smaller window

**Module:** Window shell | **Priority:** Medium | **Type:** Functional

## Preconditions
- Test data built by `tests/fixtures/make-data.sh`, window served at `{{base_url}}` (`tests/fixtures/serve.sh up`)
- `{{base_url}}/` was loaded just before the first window step (its cookie lets clicks reach the app; a second Echo server on 127.0.0.1 replaces the cookie, so load `{{base_url}}/` again if a click has no effect)
- The browser window (viewport) is 2400 × 1200
- CLI steps run in Bash after `. <dir>/env` (`<dir>` is the run's data folder)

**Changes:** `<config dir>/window-layout.json`

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Navigate to `{{base_url}}/#today` and click the top bar's button "Inbox" | The right panel is open on "Inbox", 320 px wide |
| 2 | Drag the panel's left edge (tooltip "Drag to resize · double-click: default size") from its place to x = 600 | The panel follows the pointer: about 1800 px wide, the page to its left still drawn |
| 3 | Drag the edge on to x = 100 | The panel stops where the page keeps 360 px: 2040 px wide |
| 4 | Wait 1 s; run `. <dir>/env && cat "$ECHOCTL_CONFIG_DIR/window-layout.json"` | `"right"` has `"size": 2040` |
| 5 | Resize the viewport to 1280 × 800 | The panel is 920 px wide (the page keeps 360 px), not wider than the window |
| 6 | Resize the viewport back to 2400 × 1200 | The panel is 2040 px wide again (the size dragged is kept) |
| 7 | Double-click the panel's left edge | The panel is 320 px wide |

## Expected Final State
The panel widened past 900 px on the wide window, never took the page's last 360 px, fit the smaller window and kept its dragged size.

## Teardown
- Click "Close the panel"; Navigate to `{{base_url}}/#settings/layout` and click "Reset" in the card "Reset the layout".
