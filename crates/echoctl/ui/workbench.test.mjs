// The window's workbench (app.js): the registry of activities, call tabs and calendar actions, and
// where panel views go (`Layout`). Run by scripts/check-mod.sh (`node crates/echoctl/ui/workbench.test.mjs`):
// the block is taken from app.js as it ships.
import assert from 'node:assert/strict'
import { appSource } from './source.mjs'

const src = appSource()
const start = src.indexOf('// ── workbench: what the window is made of')
const end = src.indexOf('// end of the workbench block', start)
assert.ok(start >= 0 && end > start, 'the workbench block not found in app.js')
const { ACTIVITIES, activityOf, callTabs, eventAction, meetingApp, Layout } = new Function(`${src.slice(start, end)}\nreturn { ACTIVITIES, activityOf, callTabs, eventAction, meetingApp, Layout }`)()

const tests = []
const test = (name, f) => tests.push([name, f])
const ids = (tabs) => tabs.map((t) => t[0])
const VIEWS = [{ id: 'claude', label: 'Claude', area: 'bottom' }, { id: 'tasks', label: 'Tasks', area: 'right' }]

test('Today comes first, then Calls (list beside the call) and Calendar (one column), Settings at the bottom', () => {
  assert.deepEqual(ACTIVITIES.map((a) => [a.id, a.layout, !!a.bottom]), [['today', 'single', false], ['calls', 'list-detail', false], ['calendar', 'single', false], ['projects', 'single', false], ['tasks', 'single', false], ['brain', 'single', false], ['settings', 'single', true]])
})

test('each of Echo\'s own views draws itself, but Calls: the list beside the call, drawn when no activity draws', () => {
  assert.deepEqual(ACTIVITIES.filter((a) => a.draw).map((a) => a.id), ['today', 'calendar', 'projects', 'tasks', 'brain', 'settings'])
})

test('a view is drawn in its activity\'s layout; one no activity has (a plugin just switched off) in Calls\', the list beside the call it draws (#731)', () => {
  assert.equal(activityOf('settings').layout, 'single')
  assert.equal(activityOf('calls').layout, 'list-detail')
  for (const gone of ['acme-page:main', undefined, '']) {
    assert.equal(activityOf(gone).id, 'calls', String(gone))
    assert.ok(!activityOf(gone).draw, 'drawn by drawCalls, which needs the list-detail layout')
  }
  ACTIVITIES.push({ id: 'acme-page:main', label: 'Acme page', layout: 'single', plugin: 'acme-page' })
  try { assert.equal(activityOf('acme-page:main').plugin, 'acme-page', 'while its plugin is on: its own') } finally { ACTIVITIES.pop() }
})

test('a call that records shows its Transcript first, with a dot; chat and screens only when there are any', () => {
  assert.deepEqual(ids(callTabs({ recording: true, chat: 0, frames: 0 })), ['transcript', 'minutes'])
  assert.equal(callTabs({ recording: true, chat: 0, frames: 0 })[0][3], true)
  assert.deepEqual(callTabs({ recording: false, chat: 3, frames: 2 }), [
    ['minutes', 'Minutes', ''], ['transcript', 'Transcript', ''],
    ['chat', 'Chat', 3], ['screens', 'Screens', 2],
  ])
})

test('no Actions tab: the minutes list the action items, What moved beside them the tasks', () => {
  assert.ok(!ids(callTabs({ recording: false, chat: 0, frames: 0 })).includes('actions'))
})

test('a calendar event offers what the card offered before', () => {
  const st = (o) => ({ past: false, live: false, recordable: true, ...o })
  assert.equal(eventAction({ recorded: { name: 'x' } }, st({ recordable: false, past: true })), 'open-notes')
  assert.equal(eventAction({ scheduled: true }, st()), 'scheduled')
  assert.equal(eventAction({ join_url: 'https://teams' }, st({ live: true })), 'join')
  assert.equal(eventAction({ join_url: 'https://teams' }, st()), 'record')
  assert.equal(eventAction({}, st({ live: true })), 'record')
  assert.equal(eventAction({}, st({ recordable: false })), null)
})

test('a Zoom meeting, or a Google Meet one off a Mac, offers no Record, Join or Teams transcript: recording isn\'t available for it yet (#228)', () => {
  const st = (o) => ({ past: false, live: false, recordable: true, ...o })
  const zoom = { app: 'zoom', join_url: 'https://zoom.us/j/81234567890' }
  assert.equal(eventAction(zoom, st()), 'other-app')
  assert.equal(eventAction(zoom, st({ live: true })), 'other-app')
  assert.equal(eventAction({ ...zoom, scheduled: true }, st()), 'other-app')
  assert.equal(eventAction({ app: 'meet', join_url: 'https://meet.google.com/abc-defg-hij' }, st({ past: true, recordable: false })), null, 'over: no Teams transcript to import')
  assert.equal(eventAction({ ...zoom, recorded: { name: 'x' } }, st()), 'open-notes')
  assert.equal(eventAction({ app: 'teams', join_url: 'https://teams' }, st({ past: true, recordable: false })), 'import')
  const mac = /Mac/.test(navigator.platform || navigator.userAgent)
  assert.deepEqual([meetingApp({ app: 'zoom' }), meetingApp({ app: 'meet' }), meetingApp({ app: 'teams' }), meetingApp({ app: null }), meetingApp({ app: 'toString' })],
    [{ name: 'Zoom', other: true }, { name: 'Google Meet', other: !mac }, { name: 'Teams', other: false }, null, null])
})

test('on a Mac a Google Meet meeting offers Record, and Join & record while it goes on (#230)', () => {
  if (!/Mac/.test(navigator.platform || navigator.userAgent)) return
  const st = (o) => ({ past: false, live: false, recordable: true, ...o })
  const meet = { app: 'meet', join_url: 'https://meet.google.com/abc-defg-hij' }
  assert.equal(eventAction(meet, st()), 'record')
  assert.equal(eventAction(meet, st({ live: true })), 'join')
  assert.equal(eventAction({ ...meet, scheduled: true }, st()), 'scheduled')
})

test('no layout saved: views in their own areas, both panels closed', () => {
  Layout.load(undefined)
  const e = Layout.effective(1180, 760, VIEWS)
  assert.deepEqual([e.right.views, e.bottom.views], [['tasks'], ['claude']])
  assert.equal(e.right.shown, false)
  assert.equal(e.bottom.shown, false)
})

test('the window opening closes the right panel, however it was saved; its size and view stay', () => {
  Layout.load({ right: { open: true, size: 400, active: 'tasks' } })
  assert.equal(Layout.effective(1180, 760, VIEWS).right.shown, true)
  Layout.started()
  assert.equal(Layout.effective(1180, 760, VIEWS).right.shown, false)
  assert.deepEqual(Layout.toJSON().right, { open: false, size: 400, active: 'tasks' })
  Layout.show('tasks', VIEWS)
  assert.equal(Layout.effective(1180, 760, VIEWS).right.shown, true)
})

test('the right panel closed over a narrow page stays closed when the window is widened (#278)', () => {
  Layout.load({ right: { open: false, size: 320, active: 'tasks' } })
  Layout.show('tasks', VIEWS) // asked for in a narrow window: over the page
  assert.equal(Layout.effective(800, 700, VIEWS, true).right.overlay, true)
  Layout.close('right') // its Close (or Escape)
  assert.equal(Layout.effective(800, 700, VIEWS, false).right.shown, false)
  assert.equal(Layout.effective(1201, 868, VIEWS).right.shown, false)
  assert.equal(Layout.toJSON().right.open, false)
})

test('the activity bar starts folded, opens and is remembered; narrow, it opens only over the page', () => {
  Layout.load(undefined)
  assert.deepEqual(Layout.effective(1180, 760, VIEWS).bar, { open: false, over: false })
  Layout.toggleBar()
  assert.deepEqual(Layout.effective(1180, 760, VIEWS).bar, { open: true, over: false })
  Layout.load(Layout.toJSON())
  assert.equal(Layout.effective(1180, 760, VIEWS).bar.open, true)
  assert.deepEqual(Layout.effective(800, 760, VIEWS).bar, { open: false, over: false })
  assert.deepEqual(Layout.effective(800, 760, VIEWS, false, true).bar, { open: true, over: true })
  Layout.load({ bar: { open: 'yes' } })
  assert.equal(Layout.effective(1180, 760, VIEWS).bar.open, false)
})

test('an area with no views is never drawn, even when saved open', () => {
  Layout.load({ right: { open: true }, bottom: { open: true } })
  const e = Layout.effective(1180, 760, [])
  assert.equal(e.right.shown, false)
  assert.equal(e.bottom.shown, false)
})

test('moving a view opens it in the other panel and remembers it', () => {
  Layout.load({})
  assert.ok(Layout.move('claude', 'right', VIEWS))
  const e = Layout.effective(1180, 760, VIEWS)
  assert.deepEqual(e.right.views, ['claude', 'tasks'])
  assert.equal(e.right.active, 'claude')
  assert.equal(e.right.shown, true)
  assert.deepEqual(e.bottom.views, [])
  const saved = Layout.toJSON()
  Layout.load(saved)
  assert.equal(Layout.area('claude', VIEWS), 'right')
})

test('a move to an unknown area or of an unknown view changes nothing', () => {
  Layout.load({})
  assert.equal(Layout.move('claude', 'left', VIEWS), false)
  assert.equal(Layout.move('nope', 'right', VIEWS), false)
  assert.deepEqual(Layout.toJSON().views, {})
})

test('a panel dragged to a size keeps it (within bounds), and a reset gives the default back', () => {
  Layout.load({})
  Layout.resize('right', 512)
  assert.equal(Layout.effective(1180, 760, VIEWS).right.size, 512)
  // As wide as dragged on a wide screen; drawn in a smaller window, it leaves the page 360 px.
  Layout.resize('right', 1600)
  assert.equal(Layout.toJSON().right.size, 1600)
  assert.equal(Layout.effective(2560, 1400, VIEWS).right.size, 1600)
  assert.equal(Layout.effective(1180, 760, VIEWS).right.size, 820)
  Layout.resize('bottom', 900)
  assert.equal(Layout.effective(1180, 760, VIEWS).bottom.size, 560)
  Layout.resize('right', 99999)
  assert.equal(Layout.toJSON().right.size, 8000)
  Layout.resize('bottom', 10)
  assert.equal(Layout.toJSON().bottom.size, 160)
  Layout.resize('right', null)
  assert.equal(Layout.toJSON().right.size, 320)
})

test('toggle opens and closes a panel', () => {
  Layout.load({ right: { open: false } })
  assert.equal(Layout.effective(1180, 760, VIEWS).right.shown, false)
  Layout.toggle('bottom')
  assert.equal(Layout.effective(1180, 760, VIEWS).bottom.shown, true)
  Layout.toggle('bottom')
  assert.equal(Layout.effective(1180, 760, VIEWS).bottom.shown, false)
})

test('views of a removed plugin are forgotten', () => {
  Layout.load({ views: { gone: { area: 'right' }, claude: { area: 'right' } } })
  Layout.prune(VIEWS)
  assert.deepEqual(Object.keys(Layout.toJSON().views), ['claude'])
})

test('a layout saved showing a view that is gone (Today\'s Meeting, now a popover) loads: the area shows its first view', () => {
  Layout.load({ right: { open: true, active: 'meeting' }, bottom: { open: true, active: 'meeting' }, views: { meeting: { area: 'bottom' } } })
  Layout.prune(VIEWS)
  assert.deepEqual(Layout.toJSON().views, {})
  const e = Layout.effective(1180, 760, VIEWS)
  assert.equal(e.right.active, 'tasks')
  assert.equal(e.bottom.active, 'claude')
})

test('malformed saved values fall back to the defaults', () => {
  Layout.load({ right: { open: 'yes', size: 99999, active: 4 }, bottom: { size: 'big' }, views: { claude: { area: 'left' } } })
  const j = Layout.toJSON()
  assert.deepEqual(j.right, { open: false, size: 8000, active: null }) // 'yes' isn't a choice: the default
  assert.equal(j.bottom.size, 220)
  assert.deepEqual(j.views, {})
})

test('narrow: the right panel opens over the page; short: the bottom one folds', () => {
  Layout.load({ right: { open: true }, bottom: { open: true } })
  const wide = Layout.effective(1180, 760, VIEWS)
  assert.equal(wide.right.overlay, false)
  assert.equal(wide.bottom.folded, false)
  // Narrow: not drawn until asked for in this session, then over the page.
  assert.equal(Layout.effective(800, 760, VIEWS).right.shown, false)
  assert.equal(Layout.effective(800, 760, VIEWS, true).right.overlay, true)
  assert.equal(Layout.effective(1180, 560, VIEWS).bottom.folded, true)
})

let failed = 0
for (const [name, f] of tests) {
  try { f(); console.log(`ok - ${name}`) } catch (e) { failed++; console.log(`not ok - ${name}\n  ${e.message}`) }
}
if (failed) { console.log(`${failed} failed`); process.exit(1) }
console.log(`workbench: ${tests.length} passed`)
