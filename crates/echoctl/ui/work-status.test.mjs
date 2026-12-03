// What the Work tab's tree and board say of an item, and what its filters keep (app.js, the
// work-status block). Run by scripts/check-mod.sh (`node crates/echoctl/ui/work-status.test.mjs`):
// the block is taken from app.js as it ships, with `ymd` from the calendar's helpers.
import assert from 'node:assert/strict'
import { appSource } from './source.mjs'

process.env.TZ = 'America/Los_Angeles'
assert.equal(new Date(2026, 10, 6, 22, 56).getTimezoneOffset(), 480, 'America/Los_Angeles not in effect')

const src = appSource()
const start = src.indexOf('// ── work-status:')
const end = src.indexOf('// end of the work-status block', start)
assert.ok(start >= 0 && end > start, 'the work-status block not found in app.js')
const ymd = src.match(/^const ymd = .*$/m)
assert.ok(ymd, '`const ymd` not found in app.js')
const { workStatus, cardCategory, workOwners, workFilter, cardLate, cardWaits, relDay, dueFrom, looksDone, workToReview, proposalText, pluginHistory, samePair, sameWhy } =
  new Function(`${ymd[0]}\n${src.slice(start, end)}\nreturn { workStatus, cardCategory, workOwners, workFilter, cardLate, cardWaits, relDay, dueFrom, looksDone, workToReview, proposalText, pluginHistory, samePair, sameWhy }`)()

const tests = []
const test = (name, f) => tests.push([name, f])

test("a plugin's proposed task and change wait in To review, said as the plugin's", () => {
  const add = { mid: 'm1', op: 'create', plugin: 'tracker', plugin_name: 'Acme Tracker', key: 'P-7', set: { title: 'Send the quote', due: '2026-11-21', state: 'open' } }
  const close = { mid: 'm2', op: 'set', plugin: 'tracker', plugin_name: 'Acme Tracker', key: 'P-8', node: 'T004', title: 'Book the demo', set: { state: 'done' } }
  assert.deepEqual(workToReview({ nodes: {}, proposals: [add, close] }).map((r) => r.p.mid), ['m1', 'm2'], 'even with no work yet')
  assert.equal(proposalText(add), 'Acme Tracker suggests a task: Send the quote · due 2026-11-21')
  assert.equal(proposalText(close), 'Acme Tracker suggests for Book the demo: done')
  assert.equal(proposalText({ ...close, set: { due: null } }), 'Acme Tracker suggests for Book the demo: no due date')
})

test("a plugin's write in a task's history names the plugin, what it changed, what stayed the user's and why", () => {
  assert.equal(pluginHistory({ op: 'create', plugin_name: 'Acme Tracker', reason: 'next step' }), 'Acme Tracker created it — next step')
  assert.equal(pluginHistory({ op: 'set', plugin_name: 'Acme Tracker', set: { state: 'done', due: '2026-11-28' }, ignored: ['due'], reason: 'won' }), 'Acme Tracker: done · kept yours: due — won')
  assert.equal(pluginHistory({ op: 'set', plugin: 'tracker', set: { internal_owner: 'Dana Lee' }, ignored: ['internal_owner'] }), 'tracker: nothing changed · kept yours: owner')
})

test('two titles offered as the same work show what differs, the shared words cut short (#909)', () => {
  const show = (parts) => parts.map((x) => (x.diff ? `[${x.text}]` : x.text)).join(' ')
  const [a, b] = samePair("Update status, next steps and due date on the Acme 'T501 SOW 3 - AI Transformation Lead' pursuit engagement in the CRM", "Update status, next steps and due date on the Acme 'T501 SOW 2 - Senior Portfolio Manager' pursuit engagement in the CRM")
  assert.equal(show(a), "… on the Acme 'T501 SOW [3 - AI Transformation Lead'] pursuit engagement in …")
  assert.equal(show(b), "… on the Acme 'T501 SOW [2 - Senior Portfolio Manager'] pursuit engagement in …")
  assert.deepEqual(samePair('Send Acme the SSO checklist today', 'Send Acme the SSO checklist').map(show), ['Send Acme the SSO checklist [today]', 'Send Acme the SSO checklist'], 'a short shared start stays whole')
  assert.deepEqual(samePair('Book the demo', 'Call Acme back'), [[{ text: 'Book the demo', diff: false }], [{ text: 'Call Acme back', diff: false }]], 'nothing shared at either end: whole, unmarked')
  assert.equal(sameWhy({ quote: 'can you send it' }), '“can you send it”')
  assert.equal(sameWhy({ note: 'Same as T009 “Send the “final” deck”? Their titles share most words (Echo\'s check, no model).' }), "Their titles share most words (Echo's check, no model).", 'a quote mark in the title')
  assert.equal(sameWhy({ note: "Same as T001 “Send Acme the SSO checklist”? Their titles share most words (Echo's check, no model)." }), "Their titles share most words (Echo's check, no model).", 'no id from an older note')
})

test('a blocked task that also waits for someone is blocked in the tree and on the board (#125)', () => {
  const n = { kind: 'task', type: 'action', state: 'blocked', waiting_for: { who: 'Dana Lee', what: 'test accounts' } }
  assert.equal(cardCategory(n), 'blocked')
  assert.deepEqual(workStatus(n), ['blocked', 'blocked'])
  // Open or in progress and waiting: "waiting" in both.
  for (const state of ['open', 'in_progress']) {
    const m = { ...n, state }
    assert.equal(cardCategory(m), 'waiting')
    assert.deepEqual(workStatus(m), ['waiting', 'waiting'])
  }
})

test('a done card shows no waiting chip; an open one does (#124)', () => {
  const w = { who: 'Kim Park', what: 'a date' }
  assert.equal(cardWaits({ state: 'done', waiting_for: w }), false)
  assert.equal(cardWaits({ state: 'open', waiting_for: w }), true)
  assert.equal(cardWaits({ state: 'blocked', waiting_for: w }), true)
  assert.equal(cardWaits({ state: 'open' }), false)
})

test('late and today are judged by the local date, not the UTC one (#123)', () => {
  const evening = new Date(2026, 10, 6, 22, 56) // 06:56 UTC on the 7th
  assert.equal(cardLate({ due: '2026-11-06', state: 'open' }, evening), false)
  assert.equal(cardLate({ due: '2026-11-05', state: 'open' }, evening), true)
  assert.equal(cardLate({ due: '2026-11-05', state: 'done' }, evening), false)
  assert.equal(cardLate({ state: 'open' }, evening), false)
  assert.equal(cardLate({ due: '2026-11-05', due_guessed: true, state: 'open' }, evening), false, 'a guessed due is never late (#463)')
  assert.equal(relDay('2026-11-06', evening), 'today')
  assert.equal(relDay('2026-11-05', evening), 'yesterday')
  // A timestamp counts on its local day, not the UTC day its first 10 characters name.
  assert.equal(relDay('2026-11-07T06:30:00Z', evening), 'today', 'built a minute ago is today, not tomorrow')
  assert.equal(relDay(new Date(2026, 10, 6, 0, 30).toISOString(), evening), 'today')
})

const all = [
  { id: 'T001', kind: 'task', state: 'done', internal_owner: 'Me' },
  { id: 'T002', kind: 'task', state: 'open', internal_owner: 'Omar Haddad' },
  { id: 'T010', kind: 'task', state: 'open', internal_owner: 'Sam Rivera' },
  { id: 'T009', kind: 'task', state: 'done', internal_owner: 'Alex Chen' },
  { id: 'T011', kind: 'task', state: 'in_progress' },
  { id: 'Q001', kind: 'question', state: 'done' },
  { id: 'T005', kind: 'task', state: 'cancelled', internal_owner: 'Omar Haddad' },
]
const me = { name: 'Sam Rivera', names: ['Me', 'Sam Rivera'] }
const V = (o) => ({ kind: '', owner: '', open: true, ...o })
const ids = (f) => all.filter(f).map((n) => n.id)

test('the user is one Owner option, "Me (Sam Rivera)", first among the names (#114)', () => {
  assert.deepEqual(workOwners(all, V(), me).map(([v, l]) => [v, l]), [['@me', 'Me (Sam Rivera)'], ['Alex Chen', 'Alex Chen'], ['Omar Haddad', 'Omar Haddad']])
  assert.deepEqual(workOwners(all, V({ owner: '@me' }), me).filter(([, , on]) => on).map(([v]) => v), ['@me'])
  // A view saved before, on either of the user's names, is on the user's option.
  assert.deepEqual(workOwners(all, V({ owner: 'Me' }), me).filter(([, , on]) => on).map(([v]) => v), ['@me'])
  // No name in About me: "Me"; nobody here is the user: no option for them.
  assert.deepEqual(workOwners(all, V(), { names: ['Me'] })[0].slice(0, 2), ['@me', 'Me'])
  assert.deepEqual(workOwners(all, V(), {}).map(([v]) => v), ['Alex Chen', 'Me', 'Omar Haddad', 'Sam Rivera'])
})

test('the user\'s option keeps every item they own, whichever name (#114)', () => {
  for (const owner of ['@me', 'Me', 'Sam Rivera']) {
    const f = workFilter(V({ owner, open: false }), me)
    assert.deepEqual(ids(f.pass), ['T001', 'T010'], owner)
  }
  assert.deepEqual(ids(workFilter(V({ owner: 'Omar Haddad', open: false }), me).pass), ['T002', 'T005'])
  assert.deepEqual(ids(workFilter(V({ owner: '-', open: false }), me).pass), ['T011'])
})

test('a view saved on "@me" keeps its option when nothing here is the user\'s any more', () => {
  const opts = workOwners([{ id: 'T002', kind: 'task', state: 'open', internal_owner: 'Omar Haddad' }], { owner: '@me' }, { name: 'Sam Rivera', names: [] })
  assert.deepEqual(opts[0], ['@me', 'Me (Sam Rivera)', true])
})

test('Done on the board follows the Owner and Kind filters; only Open only leaves it alone (#113)', () => {
  assert.deepEqual(ids(workFilter(V({ owner: 'Omar Haddad' }), me).board), ['T002'])
  assert.deepEqual(ids(workFilter(V({ kind: 'task' }), me).board), ['T001', 'T002', 'T010', 'T009', 'T011'])
  assert.deepEqual(ids(workFilter(V({ owner: '@me' }), me).board), ['T001', 'T010'])
  // Open only: the tree drops done items, the board keeps them in Done; cancelled ones are dropped by both.
  assert.deepEqual(ids(workFilter(V(), me).pass), ['T002', 'T010', 'T011'])
  assert.deepEqual(ids(workFilter(V(), me).board), ['T001', 'T002', 'T010', 'T009', 'T011', 'Q001'])
})

test('a guessed due says where it came from; a task a later item only mentioned says it looks done (#463)', () => {
  const day = (d) => new Date(d + 'T12:00').toLocaleDateString([], { day: 'numeric', month: 'short' })
  assert.equal(dueFrom({ kind: 'mail', date: '2026-11-10' }), `from the mail of ${day('2026-11-10')}`)
  assert.equal(dueFrom({ kind: 'meeting', date: '2026-11-05T10:00:00+01:00' }), `from the call of ${day('2026-11-05')}`, 'a meeting is a call')
  assert.equal(dueFrom({ kind: 'chat', date: '2026-11-09' }), `from the chat of ${day('2026-11-09')}`)
  assert.equal(dueFrom(null), '')
  const l = { mid: 'm1', kind: 'meeting', title: 'Acme security review', date: '2026-11-11', quote: 'Please send the summary' }
  assert.equal(looksDone(l), `Looks done — the call Acme security review, ${day('2026-11-11')}: “Please send the summary”`)
  assert.equal(looksDone({ ...l, kind: 'mail', title: 'Re: demo' }), `Looks done — the mail Re: demo, ${day('2026-11-11')}: “Please send the summary”`)
  assert.equal(looksDone(null), '')
})

let failed = 0
for (const [name, f] of tests) {
  try { f(); console.log(`ok - ${name}`) } catch (e) { failed++; console.log(`not ok - ${name}\n  ${e.message}`) }
}
if (failed) { console.log(`${failed} failed`); process.exit(1) }
console.log(`work-status: ${tests.length} passed`)
