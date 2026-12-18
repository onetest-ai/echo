---
id: TC-035
title: "A first page that can't load (no such host) leaves Echo running: the tool answers, the panel stays, and the next page opens"
priority: high
type: functional
requirements: [F-WS-12]
module: window
run: agent
platform: macos
data: small
tags: [window, browser, native]
---

# TC-035: A first page that can't load leaves Echo running

**Module:** Window | **Priority:** High | **Type:** Functional

## Preconditions
- `tests/fixtures/serve.sh up <dir> <port> --set small`; every CLI step after `. <dir>/env; D=<dir>; E=target/debug/echoctl`.
- **A second app instance** on the run's data (as recording/TC-040): BLOCKED, not failed, if `$D/app.out` says "already running".
- The Browser panel has opened nothing since the app started: the failing page is its first.

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `nohup $E app run --background > $D/app.out 2>&1 &`; wait 4 s | The app runs |
| 2 | `$E browser open https://no-such-host.invalid/`; wait 4 s | `{"url": "https://no-such-host.invalid/"}`; the Echo window comes up with the right panel on "Browser" |
| 3 | `pgrep -f "echoctl app run"`; `grep -c panicked $D/app.out` | The app is still running; `0` |
| 4 | `$E browser snapshot` | Exit 1 at once: `the page in the Browser panel didn't load (no such address, no network, a certificate the computer doesn't trust, or a sign-in it asks for): open another`; not a 10 s time-out |
| 4a | `$E app quit`; repeat steps 1–4 with `https://httpbin.org/basic-auth/acme/secret` (a sign-in the panel can't answer) | The same: Echo keeps running, the same answer at once |
| 4b | `$E browser open ftp://ftp.acme.example/` | Exit 1: `ftp://ftp.acme.example/: the Browser panel opens web addresses (http, https) and files by their path in a folder you gave Echo` |
| 5 | `$E browser open https://example.com`; wait 4 s; `$E browser snapshot \| head -2` | `https://example.com/` and "Example Domain": the panel opens the next page |

## Expected Final State
Echo kept running throughout; nothing changed in the data folder.

## Teardown
- `$E app quit`; `tests/fixtures/serve.sh down <dir>`

## Notes
- Before the fix the app quit about a second after step 2 (a panic reading the view's address), taking the Claude session in its panel with it: Claude saw `echo_browser` end with "Connection closed".
