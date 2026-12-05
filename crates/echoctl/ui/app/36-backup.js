// ── Settings → Backup: the encrypted backup of the data folder and settings to the user's git repository
// (`backup.rs`): the repository, Back up now, the last backup, the recovery key. ────────────────────────────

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
  /** The last backup: {ok, text, left} — what it did, or why it failed; what it left out, by kind. */
  function last(s, now = new Date()) {
    if (!s || !s.at) return { ok: null, text: 'Not backed up yet.', left: '' }
    if (!s.ok) return { ok: false, text: `Failed ${when(s.at, now)}: ${s.error || 'no reason given'}`, left: '' }
    const changed = Number(s.changed || 0)
    const text = `${when(s.at, now)} · ${n(s.files)} file${s.files === 1 ? '' : 's'}, ${changed ? `${n(changed)} changed` : 'nothing changed'}`
    const left = Object.entries(s.left_out || {}).filter(([, c]) => c > 0).map(([k, c]) => `${n(c)} ${WHY[k] ? WHY[k][c === 1 ? 0 : 1] : k}`).join(', ')
    return { ok: true, text, left: left ? `Left out: ${left}.` : '' }
  }
  return { when, last }
})()
// end of the backup-view block

const BK = { data: null, at: 0, key: null, typed: null, asked: false }
async function loadBackup() {
  BK.at = Date.now()
  try { BK.data = await get('api/backup') } catch { /* app restarting */ }
  if (BK.data && !BK.data.running) BK.asked = false
  if (S.view === 'settings' && S.setSection === 'backup') render()
}
function backupSettings() {
  const d = BK.data
  // Settings draws again every few seconds: read again then, often while a backup runs.
  if (Date.now() - BK.at > (d && (d.running || BK.asked) ? 1500 : 5000)) loadBackup()
  if (!d) return `<div class="skeleton" style="padding:20px">${'<i></i>'.repeat(4)}</div>`
  const busy = d.running || BK.asked
  const typed = BK.typed != null ? BK.typed : d.remote || ''
  const repo = `<input class="set-in bk-remote" data-bk-remote value="${esc(typed)}" placeholder="https://github.com/you/echo-backup.git" aria-label="Backup repository">`
    + `<button class="btn" data-bk-save${typed.trim() && typed.trim() !== (d.remote || '') ? '' : ' disabled'}>Save</button>`
    + (d.remote ? `<button class="btn" data-bk-off>Stop</button>` : '')
  const l = BackupView.last(d.last)
  const lastSub = `${l.ok === false ? `<span class="warn">${esc(l.text)}</span>` : esc(l.text)}${l.left ? `<br>${esc(l.left)}` : ''}`
  const now = d.remote ? `<button class="btn primary" data-bk-now${busy ? ' disabled' : ''}>${busy ? 'Backing up…' : 'Back up now'}</button>` : ''
  const key = BK.key ? `<code class="bk-key">${esc(BK.key)}</code>` : ''
  const keyCtl = d.key_made || d.remote ? `<button class="btn" data-bk-key>${BK.key ? 'Hide' : 'Show'}</button><button class="btn" data-bk-copy>Copy</button>` : ''
  return setCard('Backup', [
    setRow('Repository', 'An empty, private git repository made for this backup: GitHub, GitLab, or a folder on another disk. Git on this computer pushes to it with your own sign-in.', repo),
    setRow('Last backup', `${lastSub}${d.remote ? `<br>Echo backs up every ${esc(String(d.every_hours || 24))} hours while it runs.` : ''}`, now),
    setRow('Recovery key', `Restoring needs it: the backup is encrypted on this computer, and without the key nobody can read it — Echo included. Keep it in your password manager.${key ? `<br>${key}` : ''}`, keyCtl),
  ]) + setCard('What it holds', [
    setRow('Backed up', "Calls' transcripts, minutes and notes, threads and their work, people, Intake's facts, templates, dashboards, plugins and their data, and Echo's settings.", ''),
    setRow('Left out', "Audio, speech models, search indexes (rebuilt), sign-ins and tokens, and folders your threads read from outside the data folder.", ''),
    setRow('On a new computer', 'Install Echo and git, then before starting Echo run <code>echoctl backup restore &lt;repository&gt;</code> with your recovery key. Sign in again after.', ''),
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
  const t = e.isTrusted && e.target.closest && e.target.closest('[data-bk-save],[data-bk-off],[data-bk-now],[data-bk-key],[data-bk-copy]')
  if (!t || t.disabled) return
  const d = t.dataset
  if (d.bkSave !== undefined) { send({ cmd: 'backup_set', remote: String(BK.typed || '').trim() }); BK.typed = null; return setTimeout(loadBackup, 300) }
  if (d.bkOff !== undefined) { send({ cmd: 'backup_set', remote: null }); BK.typed = null; return setTimeout(loadBackup, 300) }
  if (d.bkNow !== undefined) { send({ cmd: 'backup_now' }); BK.asked = true; render(); return setTimeout(loadBackup, 800) }
  if (d.bkCopy !== undefined) { send({ cmd: 'backup_copy_key' }); t.textContent = 'Copied'; return }
  if (d.bkKey !== undefined) {
    if (BK.key) { BK.key = null; return render() }
    return send({ cmd: 'backup_show_key' })
  }
})
SETTINGS_BODY.backup = () => backupSettings()
