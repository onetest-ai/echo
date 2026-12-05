// Settings → Backup & sync's last pass and computers in words (app.js, the backup-view block). Run by scripts/check-mod.sh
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
assert.deepEqual(BackupView.last(null, now), { ok: null, text: 'Not backed up yet.', left: '', held: '' })
assert.deepEqual(BackupView.last({}, now).ok, null)

// Done: when, how many files, what changed, what was left out by kind (none counted 0).
const done = BackupView.last({ at: at(5, 3, 0), ok: true, files: 1234, changed: 12, removed: 1, pulled: 0, left_out: { audio: 40, 'sign-in': 3, index: 0, trace: 1 } }, now)
assert.equal(done.ok, true)
assert.equal(done.text, 'today 03:00 · 1,234 files, 13 sent')
assert.equal(done.left, 'Left out: 40 audio, 3 sign-ins, 1 trace.')
assert.equal(BackupView.last({ at: at(4, 23, 5), ok: true, files: 1, changed: 0 }, now).text, 'yesterday 23:05 · 1 file, nothing changed')
assert.equal(BackupView.last({ at: at(1, 3, 0), ok: true, files: 2, changed: 2, pulled: 5, conflicts: 1 }, now).text, '1 Dec 03:00 · 2 files, 2 sent, 5 taken from your other computers, 1 changed on two computers, waiting for your choice')
assert.equal(BackupView.last({ at: at(1, 3, 0), ok: true, files: 2, merged: 2 }, now).text, '1 Dec 03:00 · 2 files, 2 files changed on two computers, kept from both')
// A change chosen since the pass no longer waits.
assert.equal(BackupView.last({ at: at(1, 3, 0), ok: true, files: 2, conflicts: 2 }, now, 1).text, '1 Dec 03:00 · 2 files, 1 changed on two computers, waiting for your choice')
assert.equal(BackupView.last({ at: at(1, 3, 0), ok: true, files: 2, conflicts: 1 }, now, 0).text, '1 Dec 03:00 · 2 files, nothing changed')

// Failed: when, and why in git's or Echo's words.
const failed = BackupView.last({ at: at(5, 3, 0), ok: false, error: 'git push failed: Permission denied' }, now)
assert.deepEqual(failed, { ok: false, text: 'Failed today 03:00: git push failed: Permission denied', left: '', held: '' })

// Files gone here waiting for the user's yes.
assert.equal(BackupView.last({ at: at(5, 3, 0), ok: true, files: 3, held_deletions: 40 }, now).held, '40 files gone from this computer wait for your yes before they go from your other computers too.')
assert.equal(done.held, '')

// The computers: the main one first; this one said so; never synced said so.
const list = BackupView.computers({ this: { id: 'b' }, main: 'a', computers: [{ id: 'b', name: 'Laptop', seen: at(5, 9, 0), echo: '0.10.13' }, { id: 'a', name: 'Studio', seen: at(4, 22, 0), echo: '0.10.13' }, { id: 'c', name: '' }] }, now)
assert.deepEqual(list.map((c) => [c.name, c.main, c.me]), [['Studio', true, false], ['Laptop', false, true], ['A computer', false, false]])
assert.equal(list[1].sub, 'This computer · last synced today 09:00 · Echo 0.10.13')
assert.equal(list[2].sub, 'never synced')
assert.deepEqual(BackupView.computers(null), [])

// A conflict's values in words, and which can be kept.
assert.equal(BackupView.value({ __missing: true }), '(none)')
assert.equal(BackupView.value({ too_large: true }), '(too large to show)')
assert.equal(BackupView.value('2026-12-12'), '2026-12-12')
assert.equal(BackupView.value('x'.repeat(300)).length, 200)
assert.equal(BackupView.value(['a', 'b']), '["a","b"]')
const cf = BackupView.conflicts([
  { id: 'a1', kind: 'work', title: 'Thread “Acme rollout” · “Send the SAML config”', field: 'due', values: [{ computer: 'b', name: 'Laptop', value: '2026-12-12', this: true }, { computer: 'a', name: 'Studio', value: '2026-12-10', shown: true }] },
  { id: 'a2', kind: 'field', title: 'Thread “Acme ops”', path: ['people', 'owner'], values: [{ computer: 'b', name: 'Laptop', value: 'Dana' }, { computer: 'a', name: 'Studio', value: { __missing: true } }] },
  { id: 'a3', kind: 'file', file: 'data/.echo/me.md', title: "Echo's me.md", values: [{ computer: 'b', name: 'Laptop', value: 'mine' }, { computer: 'a', name: 'Studio', value: 'theirs' }] },
  { id: 'a4', kind: 'file', file: 'data/projects/x/ledger/events.jsonl', title: 'Thread “X” · its work', values: [{ computer: 'b', name: 'Laptop', value: '{}' }, { computer: 'a', name: 'Studio', value: '{}' }] },
  { id: 'a5', kind: 'file', file: 'config/plugins/acme/main.js', title: 'acme main.js', values: [{ name: 'Laptop', value: 'a' }, { name: 'Studio', value: 'b' }] },
])
assert.deepEqual(cf.map((c) => [c.what, c.both]), [['due', false], ['people › owner', false], ['the whole file', true], ['the whole file', false], ['the whole file', false]], 'both: only a note')
assert.deepEqual(cf[0].values.map((v) => [v.index, v.name, v.text, v.shown, v.this]), [[0, 'Laptop', '2026-12-12', false, true], [1, 'Studio', '2026-12-10', true, false]])
assert.equal(cf[1].values[1].text, '(none)')
assert.deepEqual(BackupView.conflicts(null), [])

console.log('backup-view: ok')
