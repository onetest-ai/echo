---
id: TC-253
title: A plugin whose sheet names uses.browser opens a page of a folder it was given, or a web address, in the Browser panel (ctx.browser.open answers the panel's address); outside its folder, a file address, or a plugin without uses.browser, it is refused saying why
priority: medium
type: functional
requirements: [F-PLUG-164]
module: plugins
run: agent
platform: macos
data: standard
tags: [plugins, client-half, browser]
---

# TC-253: A plugin opens a page of its folder in the Browser panel only with uses.browser

**Module:** Plugins | **Priority:** Medium | **Type:** Functional

## Preconditions
- Standard data set built right before the run: `tests/fixtures/serve.sh up <dir> <port> --set standard`; the window served at `{{base_url}}`, `{{base_url}}/` loaded first (its cookie)
- Every Bash call starts with the prelude: `. <dir>/env; D="$(dirname "$ECHOCTL_HOME")"; export D`; `echoctl` is `target/debug/echoctl` (a debug build: `ECHOCTL_PICK_FOLDER` answers the picker)
- Two made-up plugins in a local marketplace `acme-local`: **Acme decks** (`uses.browser`, `uses.folders`) and **Acme plain** (`uses.folders` only). Each window half, as it loads, asks `ctx.browser.open` for four targets and writes each answer (`ok <address>` or `refused: <why>`) in `document.body.dataset`: `own` = `{root, path: 'plan.html'}`, `web` = `'https://acme.example/plan'`, `out` = `{root, path: '../outside/secret.html'}`, `file` = `'file:///etc/hosts'`

```bash
mkdir -p "$D/decks" "$D/outside"; printf '<h1>Plan</h1>\n' > "$D/decks/plan.html"; printf 'x\n' > "$D/outside/secret.html"
M="$D/market-browser"
for p in acme-decks acme-plain; do mkdir -p "$M/plugins/$p"; done
echo '{"name":"acme-local","plugins":[{"id":"acme-decks","source":"./plugins/acme-decks"},{"id":"acme-plain","source":"./plugins/acme-plain"}]}' > "$M/echo-marketplace.json"
echo '{"id":"acme-decks","name":"Acme decks","version":"0.1.0","summary":"A made-up plugin for tests","main":"main.js","client":"client.js","uses":{"folders":{"what":"decks"},"browser":{}}}' > "$M/plugins/acme-decks/echo-plugin.json"
echo '{"id":"acme-plain","name":"Acme plain","version":"0.1.0","summary":"A made-up plugin for tests","main":"main.js","client":"client.js","uses":{"folders":{"what":"decks"}}}' > "$M/plugins/acme-plain/echo-plugin.json"
for p in acme-decks acme-plain; do
cat > "$M/plugins/$p/main.js" <<'JS'
export function apply(ctx) {
  ctx.command('add', async () => await ctx.system.pickFolder('decks'))
  ctx.command('root', () => ctx.fs.folders()[0] || '')
}
JS
cat > "$M/plugins/$p/client.js" <<'JS'
export function apply(ctx) {
  const key = (k) => `${ctx.id.replace('acme-', '')}${k}`
  const ask = (k, t) => ctx.browser.open(t).then((v) => { document.body.dataset[key(k)] = 'ok ' + v }, (e) => { document.body.dataset[key(k)] = 'refused: ' + e.message })
  ctx.call('root').then((root) => { ask('Own', { root, path: 'plan.html' }); ask('Web', 'https://acme.example/plan'); ask('Out', { root, path: '../outside/secret.html' }); ask('File', 'file:///etc/hosts') })
}
JS
done
echoctl plugin marketplace add "$M" --name acme-local
```

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | `echoctl plugin install acme-decks --yes`; `echoctl plugin install acme-plain --yes`; `ECHOCTL_PICK_FOLDER="$D/decks" echoctl plugin call acme-decks add`; `ECHOCTL_PICK_FOLDER="$D/decks" echoctl plugin call acme-plain add` | Both installed; Acme decks' install lists "Opens web pages, and pages in the folders you gave it, in Echo's Browser panel" among what it uses; each call prints the folder's real path |
| 2 | Reload `{{base_url}}/`; wait 3 s; read `document.body.dataset` | `decksOwn`: `ok echo-file://<id>/plan.html`; `decksWeb`: `ok https://acme.example/plan`; `decksOut`: `refused:` (not a path inside the folder); `decksFile`: `refused: only a web address (http or https) opens by url` |
| 3 | Same dataset | Every `plain…` key is `refused: Acme plain didn't ask for the Browser panel when it was installed (uses.browser)` |

## Teardown
- `echoctl plugin remove acme-decks --delete-data`; `echoctl plugin remove acme-plain --delete-data`; `echoctl plugin marketplace remove acme-local`

## Notes
- In the native window the panel then shows the page (TC-030 checks the panel itself); the served window has no panel, so this checks Echo's answer.
