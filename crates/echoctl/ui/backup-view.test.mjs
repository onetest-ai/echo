// Settings → Backup's last backup in words (app.js, the backup-view block). Run by scripts/check-mod.sh
// (`node crates/echoctl/ui/backup-view.test.mjs`): the block is taken from app.js as it ships.
import assert from 'node:assert/strict'
import { appSource } from './source.mjs'

const src = appSource()
const start = src.indexOf('// ── backup-view:')
const end = src.indexOf('// end of the backup-view block', start)
assert.ok(start >= 0 && end > start, 'the backup-view block not found in app.js')
const { BackupView } = new Function(`${src.slice(start, end)}\nreturn { BackupView }`)()

const now = new Date(2026, 11, 5, 9, 30)
const at = (d, h, m) => new Date(2026, 11, d, h, m).toISOString()

// Never backed up.
assert.deepEqual(BackupView.last(null, now), { ok: null, text: 'Not backed up yet.', left: '' })
assert.deepEqual(BackupView.last({}, now).ok, null)

// Done: when, how many files, what changed, what was left out by kind (none counted 0).
const done = BackupView.last({ at: at(5, 3, 0), ok: true, files: 1234, changed: 12, left_out: { audio: 40, 'sign-in': 3, index: 0, trace: 1 } }, now)
assert.equal(done.ok, true)
assert.equal(done.text, 'today 03:00 · 1,234 files, 12 changed')
assert.equal(done.left, 'Left out: 40 audio, 3 sign-ins, 1 trace.')
assert.equal(BackupView.last({ at: at(4, 23, 5), ok: true, files: 1, changed: 0 }, now).text, 'yesterday 23:05 · 1 file, nothing changed')
assert.equal(BackupView.last({ at: at(1, 3, 0), ok: true, files: 2, changed: 2 }, now).text, '1 Dec 03:00 · 2 files, 2 changed')

// Failed: when, and why in git's or Echo's words.
const failed = BackupView.last({ at: at(5, 3, 0), ok: false, error: 'git push failed: Permission denied' }, now)
assert.deepEqual(failed, { ok: false, text: 'Failed today 03:00: git push failed: Permission denied', left: '' })

console.log('backup-view: ok')
