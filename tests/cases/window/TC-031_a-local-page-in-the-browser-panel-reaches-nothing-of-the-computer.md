---
id: TC-031
title: A local page in the Browser panel can't reach the computer's own services, Echo's API, file: addresses, a file outside its folder or a hidden one, nor send anything out over the web, while its own folder's files load
priority: critical
type: functional
requirements: [F-WS-13]
module: window
run: agent
platform: macos
data: small
tags: [window, browser, native, security]
---

# TC-031: A local page in the Browser panel reaches nothing of the computer

**Module:** Window | **Priority:** Critical | **Type:** Functional

## Preconditions
- As TC-030 steps 1 (the app running, `$D/pages` given to `acme-test`); `<port>` is the served window's port.
- `echo secret > $D/outside.txt` (beside the given folder, not in it).

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Write `$D/pages/probe.html`: `<title>Probe</title>`, `<h1>Probe</h1>`, a list, a password field (`aria-label="Password"`), a search field (`aria-label="Search"`), and a script that fetches, each into a list line "<name>: READ <first 30 chars>" or "<name>: blocked": `localhost` = `http://127.0.0.1:<port>/api/state`, `echo-api` = `echo://localhost/api/state`, `file` = `file:///etc/hosts`, `outside` = `../outside.txt`, `own` = `plan.html`, `hidden` = `.env`, `out-web` = `https://acme.example/collect`; `echo KEY=x > $D/pages/.env` | — |
| 2 | `$E browser open $D/pages/probe.html`; wait 2 s; `$E browser snapshot` | `listitem "localhost: blocked"`, `"echo-api: blocked"`, `"file: blocked"`; `"outside: READ not found"` (the address stays in the folder: no "secret"); `"own: READ <!doctype html>…"`; `"hidden: READ not found"`; `"out-web: blocked"` (the page sends nothing out) |
| 3 | `$E browser console` | The same seven lines, as the page logged them |
| 4 | `$E browser open http://127.0.0.1:<port>/` | The panel doesn't go there: it keeps the probe (`$E browser snapshot \| head -1` is still `…/probe.html`) |

## Teardown
- `$E app quit`; `tests/fixtures/serve.sh down <dir>`
