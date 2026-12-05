// ── Settings → Backup & sync: the data folder and settings, encrypted, in the user's git repository, shared by their
// computers (`backup.rs`): the repository, Sync now, the last pass, the computers and the main one, the recovery key. ──

// ── backup-view: the last backup in words. No DOM: `ui/backup-view.test.mjs`. ──────────────────────────────
const BackupView = (() => {
  const WHY = { audio: ['audio', 'audio'], 'speech model': ['speech model', 'speech models'], index: ['search index', 'search indexes'], 'sign-in': ['sign-in', 'sign-ins'], 'working file': ['working file', 'working files'], trash: ['in the trash', 'in the trash'], program: ['program', 'programs'], trace: ['trace', 'traces'], 'downloaded copy': ['downloaded copy', 'downloaded copies'], unreadable: ['unreadable file', 'unreadable files'], 'over 50 MB': ['file over 50 MB', 'files over 50 MB'], 'name not in Unicode': ['file with an odd name', 'files with odd names'] }
  const n = (x) => Number(x || 0).toLocaleString('en-US')
  /** When, said for a day: "today 03:00", "yesterday 03:00", "5 Dec 03:00". */
  function when(iso, now = new Date()) {
    const d = new Date(iso)
    if (isNaN(d)) return ''
    const hm = d.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })
    const day = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime()
    const days = Math.round((day(now) - day(d)) / 864e5)
    return days === 0 ? `today ${hm}` : days === 1 ? `yesterday ${hm}` : `${d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' })} ${hm}`
  }
  /** The last pass: {ok, text, left} — what it sent and took, or why it failed; what it left out, by kind. `waiting`: the
   * changes still waiting for a choice now (one chosen since the pass no longer counts). */
  function last(s, now = new Date(), waiting = null) {
    if (!s || !s.at) return { ok: null, text: 'Not backed up yet.', left: '', held: '' }
    if (!s.ok) return { ok: false, text: `Failed ${when(s.at, now)}: ${s.error || 'no reason given'}`, left: '', held: '' }
    const sent = Number(s.changed || 0) + Number(s.removed || 0), taken = Number(s.pulled || 0), clash = waiting == null ? Number(s.conflicts || 0) : Math.min(Number(s.conflicts || 0), waiting), both = Number(s.merged || 0)
    const did = [sent && `${n(sent)} sent`, taken && `${n(taken)} taken from your other computers`, both && `${n(both)} file${both === 1 ? '' : 's'} changed on two computers, kept from both`, clash && `${n(clash)} changed on two computers, waiting for your choice`].filter(Boolean)
    const text = `${when(s.at, now)} · ${n(s.files)} file${s.files === 1 ? '' : 's'}, ${did.length ? did.join(', ') : 'nothing changed'}`
    const left = Object.entries(s.left_out || {}).filter(([, c]) => c > 0).map(([k, c]) => `${n(c)} ${WHY[k] ? WHY[k][c === 1 ? 0 : 1] : k}`).join(', ')
    const held = Number(s.held_deletions || 0)
    return { ok: true, text, left: left ? `Left out: ${left}.` : '', held: held ? `${n(held)} file${held === 1 ? '' : 's'} gone from this computer wait for your yes before they go from your other computers too.` : '' }
  }
  /** The computers sharing the backup, the main one first, then by last sync: [{name, sub, main, me}]. */
  function computers(d, now = new Date()) {
    const me = d && d.this ? d.this.id : null
    return ((d && d.computers) || []).map((c) => ({ name: c.name || 'A computer', main: c.id === d.main, me: c.id === me, sub: `${c.id === me ? 'This computer · ' : ''}${c.seen ? `last synced ${when(c.seen, now)}` : 'never synced'}${c.echo ? ` · Echo ${c.echo}` : ''}` }))
      .sort((a, b) => (b.main - a.main))
  }
  /** A value of a conflict as the user reads it: text cut at 200 characters, "(none)" for a side that didn't have it. */
  function value(v) {
    if (v && typeof v === 'object' && v.__missing) return '(none)'
    if (v && typeof v === 'object' && v.too_large) return '(too large to show)'
    if (v == null || v === '') return '(empty)'
    const t = typeof v === 'string' ? v : JSON.stringify(v)
    return t.length > 200 ? `${t.slice(0, 199)}…` : t
  }
  /** The conflicts waiting: [{id, title, what, values: [{computer, name, text, shown, this}], both}] — what changed in
   *  words, each computer's value, whether both copies can be kept (a text file). */
  function conflicts(list) {
    return (list || []).map((c) => ({
      id: c.id,
      title: c.title || c.file || 'A file',
      what: c.kind === 'work' ? (c.field || '') : c.kind === 'field' ? (c.path || []).join(' › ') : 'the whole file',
      values: (c.values || []).map((x, i) => ({ index: i, name: x.name || 'A computer', text: value(x.value), shown: !!x.shown, this: !!x.this })),
      both: c.kind === 'file' && /^data\/.*\.(md|txt)$/.test(c.file || '') && (c.values || []).every((x) => typeof x.value === 'string'),
    }))
  }
  return { when, last, computers, value, conflicts }
})()
// end of the backup-view block

const BK = { data: null, at: 0, key: null, typed: null, asked: 0, timer: null }
/** "Changed on two computers": each conflict, both values side by side, Keep <computer> / Keep both. Settings → Backup &
 *  sync and Today's Needs you now draw it alike. */
function syncConflictsHtml(list, cls = '') {
  const rows = BackupView.conflicts(list)
  if (!rows.length) return ''
  const one = (c) => `<div class="bk-cf" role="listitem" aria-label="${esc(c.title)}"><div class="bk-cf-h"><b>${esc(c.title)}</b>${c.what ? ` <span class="set-sub">— ${esc(c.what)}</span>` : ''}</div>
    <div class="bk-cf-vals">${c.values.map((v) => `<div class="bk-cf-v${v.shown ? ' shown' : ''}"><div class="set-sub">${esc(v.name)}${v.this ? ' (this computer)' : ''}${v.shown ? ' · showing now' : ''}</div><div class="bk-cf-t">${esc(v.text)}</div><button class="btn" data-bk-resolve="${esc(c.id)}" data-keep="${v.index}">${v.this ? "Keep this computer's" : `Keep ${esc(v.name)}'s`}</button></div>`).join('')}</div>
    <div class="bk-cf-a">${c.both ? `<button class="btn" data-bk-resolve="${esc(c.id)}" data-keep="both">Keep both</button>` : ''}<button class="btn" data-bk-resolve="${esc(c.id)}" data-keep="dismiss" title="Leave it as it is now">Dismiss</button></div></div>`
  return `<section class="td-card bk-cfs ${cls}" aria-labelledby="bk-cf-h"><div class="td-card-h"><b id="bk-cf-h">Changed on two computers</b><span class="set-sub">your choice goes to every computer · the main computer's value shows meanwhile</span></div><div role="list">${rows.map(one).join('')}</div></section>`
}
async function loadBackup() {
  BK.at = Date.now()
  try { BK.data = await get('api/backup') } catch { /* app restarting */ }
  const shown = S.view === 'settings' && S.setSection === 'backup'
  // Asked for a pass: read again shortly, on our own (a pass with nothing to do moves nothing else that would draw the
  // page again), until its result is newer than the ask — or a while passed (one refused before it starts writes none).
  const last = BK.data && BK.data.last && Date.parse(BK.data.last.at)
  if (BK.asked && BK.data && !BK.data.running && (last >= BK.asked - 1000 || Date.now() - BK.asked > 15000)) BK.asked = 0
  if (shown && (BK.asked || (BK.data && BK.data.running)) && !BK.timer) BK.timer = setTimeout(() => { BK.timer = null; loadBackup() }, 1000)
  if (shown) render()
}
function backupSettings() {
  const d = BK.data
  // Settings draws again every few seconds: read again then, often while a backup runs.
  if (Date.now() - BK.at > (d && (d.running || BK.asked) ? 1500 : 5000)) loadBackup()
  const head = '<h2>Backup &amp; sync</h2><p class="set-lead">An encrypted copy of Echo in a git repository of yours, shared by your computers so Echo is the same on each.</p>'
  if (!d) return `${head}<div class="skeleton" style="padding:20px">${'<i></i>'.repeat(4)}</div>`
  const busy = d.running || BK.asked
  const typed = BK.typed != null ? BK.typed : d.remote || ''
  const repo = `<input class="set-in bk-remote" data-bk-remote value="${esc(typed)}" placeholder="https://github.com/you/echo-backup.git" aria-label="Backup repository">`
    + `<button class="btn" data-bk-save${typed.trim() && typed.trim() !== (d.remote || '') ? '' : ' disabled'}>Save</button>`
    + (d.remote ? `<button class="btn" data-bk-off>Stop</button>` : '')
  const l = BackupView.last(d.last, new Date(), (d.conflicts || []).length)
  const lastSub = `${l.ok === false ? `<span class="warn">${esc(l.text)}</span>` : esc(l.text)}${l.left ? `<br>${esc(l.left)}` : ''}`
  const now = d.remote ? `<button class="btn primary" data-bk-now${busy ? ' disabled' : ''}>${busy ? 'Syncing…' : 'Sync now'}</button>` : ''
  const key = BK.key ? `<code class="bk-key">${esc(BK.key)}</code>` : ''
  const keyCtl = d.key_made || d.remote ? `<button class="btn" data-bk-key>${BK.key ? 'Hide' : 'Show'}</button><button class="btn" data-bk-copy>Copy</button>` : ''
  const list = BackupView.computers(d)
  const iAmMain = list.some((c) => c.me && c.main)
  const rows = list.map((c) => setRow(`${esc(c.name)}${c.main ? ' <span class="tag">Main</span>' : ''}`, esc(c.sub), c.me && !c.main ? `<button class="btn" data-bk-main${busy ? ' disabled' : ''}>Make this the main computer</button>` : ''))
  return head + setCard('', [
    setRow('Repository', 'An empty, private git repository made for this: GitHub, GitLab, or a folder on another disk. Git on this computer pushes to it with your own sign-in. Your other computers join it with the same recovery key.', repo),
    setRow('Last sync', `${lastSub}${d.remote ? `<br>Echo syncs every ${esc(String(d.every_minutes || 10))} minutes while it runs.` : ''}`, now),
    ...(l.held ? [setRow('<span class="warn">⚠</span> Files gone here', `${esc(l.held)} Put them back if that wasn't you; they're kept in the backup until you say so.`, `<button class="btn" data-bk-allow${busy ? ' disabled' : ''}>Remove them everywhere</button>`)] : []),
    setRow('Recovery key', `Restoring and joining need it: everything is encrypted on this computer, and without the key nobody can read it — Echo included. Keep it in your password manager.${key ? `<br>${key}` : ''}`, keyCtl),
  ]) + syncConflictsHtml(d.conflicts, 'bk-in-settings') + (rows.length ? setCard('Computers', [
    ...rows,
    setRow('The main computer', `${iAmMain ? 'This computer' : 'The main computer'} reads mail, chats and calendars for every computer: the thread sync, Needs you now, prep, Intake's reading and plugins' routines run there only. A call's minutes are written on the computer that recorded it.`, ''),
  ]) : '') + setCard('What it holds', [
    setRow('Backed up and shared', "Calls' transcripts, minutes and notes, threads and their work, people, Intake's facts, templates, plugins and their data, dashboards, the Today layout and the jobs' settings.", ''),
    setRow("Each computer's own", "AI profiles (without tokens), the window's layout and what a running Echo keeps for itself — backed up, never shared.", ''),
    setRow('Left out', "Audio, speech models, search indexes (rebuilt), sign-ins and tokens, and folders your threads read from outside the data folder.", ''),
    setRow('Another computer', 'Install Echo and git, then before starting Echo run <code>echoctl backup restore &lt;repository&gt; --new</code> with your recovery key (<code>--as &lt;name&gt;</code> instead for a reinstalled computer). Sign in again after.', ''),
  ])
}
document.addEventListener('input', (e) => {
  if (e.target && e.target.dataset && e.target.dataset.bkRemote !== undefined) { BK.typed = e.target.value; render() }
})
/** The key Echo answered Show with (`window.echo.backupKey`). */
function backupKeyShown(k) { BK.key = typeof k === 'string' && k ? k : null; render() }
// Only the user's own click acts (`isTrusted`): a plugin's markup or script runs in this page, and an event it raises
// changes nothing and reveals nothing, as for plugins' settings.
document.addEventListener('click', (e) => {
  const t = e.isTrusted && e.target.closest && e.target.closest('[data-bk-save],[data-bk-off],[data-bk-now],[data-bk-main],[data-bk-allow],[data-bk-resolve],[data-bk-key],[data-bk-copy]')
  if (!t || t.disabled) return
  const d = t.dataset
  if (d.bkSave !== undefined) { send({ cmd: 'backup_set', remote: String(BK.typed || '').trim() }); BK.typed = null; return setTimeout(loadBackup, 300) }
  if (d.bkOff !== undefined) { send({ cmd: 'backup_set', remote: null }); BK.typed = null; return setTimeout(loadBackup, 300) }
  if (d.bkNow !== undefined) { send({ cmd: 'backup_now' }); BK.asked = Date.now(); render(); return setTimeout(loadBackup, 500) }
  if (d.bkResolve !== undefined) { send({ cmd: 'backup_resolve', id: d.bkResolve, keep: d.keep }); t.disabled = true; return setTimeout(() => { loadBackup(); if (typeof loadToday === 'function') loadToday() }, 400) }
  if (d.bkAllow !== undefined) { send({ cmd: 'backup_allow_deletions' }); BK.asked = Date.now(); render(); return setTimeout(loadBackup, 500) }
  if (d.bkMain !== undefined) { send({ cmd: 'backup_main' }); BK.asked = Date.now(); render(); return setTimeout(loadBackup, 500) }
  if (d.bkCopy !== undefined) { send({ cmd: 'backup_copy_key' }); t.textContent = 'Copied'; return }
  if (d.bkKey !== undefined) {
    if (BK.key) { BK.key = null; return render() }
    return send({ cmd: 'backup_show_key' })
  }
})
SETTINGS_BODY.backup = () => backupSettings()
