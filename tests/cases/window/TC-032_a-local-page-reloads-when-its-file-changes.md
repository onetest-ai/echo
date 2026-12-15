---
id: TC-032
title: A local page in the Browser panel loads again within 2 s when its file or its stylesheet changes on disk, where the user had scrolled
priority: high
type: functional
requirements: [F-WS-14]
module: window
run: agent
platform: macos
data: small
tags: [window, browser, native]
---

# TC-032: A local page reloads when its file changes

**Module:** Window | **Priority:** High | **Type:** Functional

## Preconditions
- As TC-030 step 1; `$E browser open $D/pages/plan.html` done.

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `sed -i '' 's/work plan<\/h1>/work plan v2<\/h1>/' $D/pages/plan.html`; at once `$E browser wait --text "work plan v2" --ms 3000` | `{"found": true}` within 2 s |
| 2 | `sed -i '' 's/body{/body{min-height:3000px;/' $D/pages/css/plan.css`; wait 2.5 s; screenshot the window | The page loaded again with the taller body (nothing else to see changes; the scroll check is step 3) |
| 3 | **Person:** scroll the page in the panel half-way down; `touch $D/pages/plan.html` | Within 2 s the page loads again and stays at the same place |

## Teardown
- `$E app quit`; `tests/fixtures/serve.sh down <dir>`
