// ── the Browser panel: a live web view of its own (`window/browser.rs`) over this panel's slot ───────────────────────
// The page only draws the address bar and keeps the view on the slot: placed where the slot is, hidden when the panel
// closes or anything (⌘K, a menu, a dialog) covers the slot.
const BR = { url: '', title: '', placed: '', busy: 0, busyTimer: null }
const BROWSER_ICON = ICON('<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.5 2.6 3.6 5.4 3.6 8.5s-1.1 5.9-3.6 8.5c-2.5-2.6-3.6-5.4-3.6-8.5s1.1-5.9 3.6-8.5z"/>')
function browserPanel() {
  const shown = BR.url.replace(/^echo-file:\/\/[^/]+\//, '').replace(/^http:\/\/echo-file\.localhost\/[^/]+\//, '')
  return `<div class="browser"><div class="browser-bar">
    <button class="btn ghost icon" data-browser="back" title="Back">‹</button>
    <button class="btn ghost icon" data-browser="forward" title="Forward">›</button>
    <button class="btn ghost icon" data-browser="reload" title="Reload">↻</button>
    <input class="browser-address" spellcheck="false" placeholder="Address or a file in a thread's folder" value="${esc(shown)}" title="${esc(BR.title || BR.url)}">
  </div>${BR.busy ? '<div class="browser-busy"><span class="grow">Claude is using the browser</span><button class="btn ghost" data-browser-stop>Stop</button></div>' : ''}<div class="browser-slot" id="browser-slot">${BR.url ? '' : '<p class="panel-empty">Nothing open. Type an address, or open a file from a thread.</p>'}</div></div>`
}
PANEL_VIEWS.push({ id: 'browser', label: 'Browser', icon: BROWSER_ICON, area: 'right', render: browserPanel })

/** Where the view goes now: the slot's rectangle, or '' when there is none to show it on or something covers it. */
function browserPlace() {
  const el = BR.url && document.getElementById('browser-slot')
  if (!el) return ''
  const r = el.getBoundingClientRect()
  if (r.width < 40 || r.height < 40) return ''
  const pts = [0.03, 0.5, 0.97].flatMap((fx) => [0.03, 0.25, 0.5, 0.75, 0.97].map((fy) => [fx, fy]))
  for (const [fx, fy] of pts) {
    const hit = document.elementFromPoint(r.left + r.width * fx, r.top + r.height * fy)
    if (hit !== el && !el.contains(hit)) return ''
  }
  return [r.left, r.top, r.width, r.height].map(Math.round).join(',')
}
function browserFollow() {
  const p = browserPlace()
  if (p === BR.placed) return
  BR.placed = p
  if (!p) return send({ cmd: 'browser_place' })
  const [x, y, w, h] = p.split(',').map(Number)
  send({ cmd: 'browser_place', x, y, w, h })
}
setInterval(browserFollow, 150)
window.addEventListener('resize', browserFollow)

document.addEventListener('click', (e) => {
  const b = e.target.closest && e.target.closest('[data-browser]')
  if (b) send({ cmd: 'browser_nav', how: b.dataset.browser })
  if (e.target.closest && e.target.closest('[data-browser-stop]')) { send({ cmd: 'browser_stop' }); browserIdle() }
})
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || !e.target.classList || !e.target.classList.contains('browser-address')) return
  const to = e.target.value.trim()
  // A dev server on this computer is plain http; anything else without a scheme, https.
  if (to) send({ cmd: 'browser_open', typed: true, to: /^[a-z][a-z0-9+.-]*:(?!\d)|^[/~]/i.test(to) ? to : /^(localhost|127(\.\d+){3}|0\.0\.0\.0|\[::1\])(:\d+)?([/?#]|$)/i.test(to) ? `http://${to}` : `https://${to}` })
})

/** Echo opened a page in the Browser panel: the panel shows. */
function browserShow(url) {
  BR.url = url
  Layout.show('browser', panelViews())
  layoutChanged()
}
/** The view reached an address or got a title. */
function browserSeen(v) {
  const before = BR.url + '\n' + BR.title
  if (v && typeof v.url === 'string') BR.url = v.url
  if (v && typeof v.title === 'string') BR.title = v.title
  const a = document.querySelector('.browser-address')
  if (before !== BR.url + '\n' + BR.title && a && document.activeElement !== a) render()
}
/** Claude's tools act on the view: the bar shows while they come, and a few seconds after the last. */
function browserBusy() {
  clearTimeout(BR.busyTimer)
  BR.busyTimer = setTimeout(browserIdle, 6000)
  if (!BR.busy) { BR.busy = 1; render() }
}
function browserIdle() {
  clearTimeout(BR.busyTimer)
  if (BR.busy) { BR.busy = 0; render() }
}
/** Pages the system opens in their own app (Teams, Outlook), not the Browser panel. */
const SYSTEM_HOSTS = /^https:\/\/([a-z0-9-]+\.)*(teams\.microsoft\.com|teams\.live\.com|outlook\.(office|office365|live)\.com)(\/|$)/i
/** A web link clicked in the minutes or Recall: an https page opens in the Browser panel; with ⌘ (Ctrl), a Teams or
 *  Outlook page, or anything else, in the system's browser or app. */
function openWeb(url, system) {
  const u = String(url || '')
  if (!system && /^https:\/\//i.test(u) && !SYSTEM_HOSTS.test(u)) return send({ cmd: 'browser_open', to: u })
  send({ cmd: 'open_url', url })
}
