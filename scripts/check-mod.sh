#!/usr/bin/env bash
# Validate, test and type-check the Echo mod (plugin/hooks) the way the engine reads it, and test
# the window's notes saving and calendar dates.
# Type-checks against the engine's own declarations: the copy it lays beside a hot-reloaded mod
# (plugin/.claude-plugin/types) if present, else the one the plugin-authoring skill wrote.
set -euo pipefail
cd "$(dirname "$0")/.."
# Source files under 1,500 lines, today's large ones at their ceilings (architecture.md, Structure and boundaries R9).
scripts/size-check.sh
claude plugin validate plugin
claude plugin test plugin
# The Echo window's notes saving (NotesSync, crates/echoctl/ui/app/02-notes-sync.js), as it ships.
node crates/echoctl/ui/app-parses.test.mjs
node crates/echoctl/ui/notes-sync.test.mjs
# The calendar's days and hours across the days the clocks change.
node crates/echoctl/ui/calendar-dates.test.mjs
# The calendar card's mark right after Record: scheduled, with its language.
node crates/echoctl/ui/schedule-mark.test.mjs
# The window's workbench: activities, call tabs, calendar actions, and where panel views go.
node crates/echoctl/ui/workbench.test.mjs
node crates/echoctl/ui/backup-view.test.mjs
# Which handler a click runs: the nearest element a handler matches, then the first handler that holds (clickFor).
node crates/echoctl/ui/clicks.test.mjs
# A plugin's ctx.ui.copy: only with the user's activation, fails closed (copyAllowed).
node crates/echoctl/ui/copy-guard.test.mjs
# A plugin's microphone: only on the user's click in its own view, never while Echo records (micRefusal).
node crates/echoctl/ui/plugin-mic.test.mjs
# A plugin's ctx.claude.session: only on the user's click, in a folder it was given, read or edit (pluginSessionAsk).
node crates/echoctl/ui/plugin-session.test.mjs
# A Claude panel's ended session: New conversation beside Resume, not on an error or a sign-in (termBody).
node crates/echoctl/ui/ended-card.test.mjs
# A plugin's routines on its install / update sheet and on its offer (ctx.echo.routines.offer): off unless the user switches.
node crates/echoctl/ui/plugin-routines.test.mjs
# Echo's menu for the page's selects: rows, arrows, type-ahead, where it opens (select menu block).
node crates/echoctl/ui/select-menu.test.mjs
# Echo's suggestions for a text box: the rows for what is typed (suggest block).
node crates/echoctl/ui/suggest.test.mjs
# Echo's calendar for a date box: a month from Monday, the quick days (date picker block).
node crates/echoctl/ui/date-picker.test.mjs
# An opened field editor takes the focus with its text selected (editor focus block).
node crates/echoctl/ui/editor-focus.test.mjs
# My notes as moments: note lines of my-notes.md read and written (NoteDoc).
node crates/echoctl/ui/my-notes.test.mjs
# Whether a note keeps its call time, after the app confirmed the call records (recordsCall, noteTime).
node crates/echoctl/ui/note-time.test.mjs
# Where My notes' list is after a redraw: kept, or following its end (notesScroll).
node crates/echoctl/ui/notes-scroll.test.mjs
# The ⌘K palette's ranking (Palette).
node crates/echoctl/ui/palette.test.mjs
# The search over what was said: the request, the chips, the date read from the words, the marked words (search block).
node crates/echoctl/ui/search.test.mjs
# How a project is drawn (identicons) and its stages (ProjectArt).
node crates/echoctl/ui/projects.test.mjs
# A thread's and a client's dashboards: which a thread shows, the plugins' presets in the "+", a preset's line.
node crates/echoctl/ui/board-presets.test.mjs
# AI & minutes' wrapper profiles: plugins' offers, an update from a profile's plugin, the form's steps.
node crates/echoctl/ui/wrapper-profiles.test.mjs
# The org chart's layout: governance band, workstream columns, their leads (OrgLayout).
node crates/echoctl/ui/org-chart.test.mjs
# How Send to Claude ranks the skills for a task (rankSkills).
node crates/echoctl/ui/skill-fit.test.mjs
# Send to Claude's Escape: the skill list folds, then the dialog closes (ScKeys).
node crates/echoctl/ui/send-claude.test.mjs
# A template's save: Keep every section is sent until the file has it, never with other edits (TplSave).
node crates/echoctl/ui/templates-save.test.mjs
# A client page's tabs: a count only when there is something to count (clientTabs).
node crates/echoctl/ui/client-tabs.test.mjs
# Where a Work board column's menu goes, over the board (colMenuSpot).
node crates/echoctl/ui/column-menu.test.mjs
# Opening a thread loads its work tree on every tab (loadProject).
node crates/echoctl/ui/thread-load.test.mjs
node crates/echoctl/ui/hash-changed.test.mjs
# Recall with no Knowledge tab goes to Calls only after a plugin update's grace (leaveRecallLater).
node crates/echoctl/ui/recall-leave.test.mjs
# Whether the open call may write its own address, or a click is on its way (callUrl).
node crates/echoctl/ui/call-url.test.mjs
# History's words for the user's own ledger edits (humanHistory).
node crates/echoctl/ui/human-history.test.mjs
# When the window loads again for its policy: the plugins' listed addresses changed, nobody typing (netReload).
node crates/echoctl/ui/net-reload.test.mjs
node crates/echoctl/ui/replies.test.mjs
# My notes' timeline with live notes among the user's own (LiveTimeline).
node crates/echoctl/ui/live-timeline.test.mjs
# Which transcript turn a moment (a minutes chip, a note's time) opens on (jumpTurn).
node crates/echoctl/ui/transcript-jump.test.mjs
# The Minutes tab without Claude Code or Echo's plugin: what to do, in the window (minutesNeeds).
node crates/echoctl/ui/minutes-needs.test.mjs
# What the poll redraws for: the Inbox's list too (fingerprint, #115, #121).
node crates/echoctl/ui/fingerprint.test.mjs
# A plugin's work row on My work and in a thread's Work tab (every layout): its icon as an image, text escaped, https
# only and asked first, its task.actions on its own row (#85).
node crates/echoctl/ui/plugin-work-rows.test.mjs
# The plugins' rows of a thread's Profile: each drawn on its own, one that throws or repeats left out, after once per box drawn afresh, gone with its plugin (threadSlotRows, threadSlotAfter, #464).
node crates/echoctl/ui/thread-slot.test.mjs
# The same for a client's Profile (client.profile): its rows for {id, name}, after per box and client, gone with its plugin.
node crates/echoctl/ui/client-slot.test.mjs
# The plugins' chips on a call's row in the calls list (callRowChips).
node crates/echoctl/ui/call-row-slot.test.mjs
node crates/echoctl/ui/go-replace.test.mjs
# Plugins on a call's page: header boxes, the ⋯ menu's labels and groups, minutes lines while coming, the one sheet;
# a plugin activity's badge and its box kept while the user edits in it.
node crates/echoctl/ui/call-slots.test.mjs
# A plugin's window half: the stylesheets it may load, and what unloading it takes out.
node crates/echoctl/ui/plugin-client-ctx.test.mjs
# Which plugin files dropped on the window go to: the one whose view is shown and listens, else Echo's own (dropTarget).
node crates/echoctl/ui/plugin-file-drop.test.mjs
# The Work tab's statuses, late dates, waiting chips and filters (the work-status block).
node crates/echoctl/ui/work-status.test.mjs
# Settings search: sections by their names and their settings' own labels (SettingsSearch).
node crates/echoctl/ui/settings-search.test.mjs
# Settings → Layout's "Echo's own title bar": a Windows-only row, absent (and unsearchable) elsewhere (#76).
node crates/echoctl/ui/own-title-bar.test.mjs
# `window --selftest`'s terminal check: no POSIX arithmetic on Windows, the output line as proof (selftestTerm, #419).
node crates/echoctl/ui/selftest-terminal.test.mjs
# Where the octopus lives, in the platform's words: the menu bar on macOS, the notification area on Windows (trayWords, #420).
node crates/echoctl/ui/tray-words.test.mjs
# What's new after an update: its heading, where Show me goes, once per version (WhatsNew).
node crates/echoctl/ui/whats-new.test.mjs
# A mail sent from an item: its row says when, to whom, and whether it was answered (sentMailLine, #92).
node crates/echoctl/ui/sent-mail.test.mjs
# Where mail drafts go: the setting's line and a run's draft as its outcome says it (draftsNow, draftLine, #135).
node crates/echoctl/ui/drafts.test.mjs
# Yolo runs: which runs the filters let through, their choices, and the list's words (the yolo runs block).
node crates/echoctl/ui/yolo-runs.test.mjs
node crates/echoctl/ui/activity.test.mjs
node crates/echoctl/ui/layout-save.test.mjs
# Today's widgets in rows, in its layout's order (todayRows, #323).
node crates/echoctl/ui/today-rows.test.mjs
# Today's columns from its width and its rows as lines (todayCols / todayLines, #328).
node crates/echoctl/ui/today-layout.test.mjs
# Your day as where you'll be: overlaps folded, your work in gaps, no reply / maybe (agendaRows).
node crates/echoctl/ui/today-agenda.test.mjs
# Your day as a calendar and a strip: meetings side by side in lanes, the hours shown (dayLanes, dayWindow).
node crates/echoctl/ui/today-calendar.test.mjs
# Today's edit mode: where a dragged widget goes over another (dropSide).
node crates/echoctl/ui/today-edit.test.mjs
# The day's choices: overlaps you accepted, what Echo suggests, invites to answer (dayChoices).
node crates/echoctl/ui/today-choices.test.mjs
# Your day's scroll: the user's or Today's own placing it (tdScrollIsUser).
node crates/echoctl/ui/today-scroll.test.mjs
# A meeting of Your day opened as Calendar's popover: which one, beside which of its forms (tdFormOf, tdPick).
node crates/echoctl/ui/today-popover.test.mjs
# A plugin's widget drawn by its kind: shapes, escaping, echo:// links only (pluginWidgetHtml).
node crates/echoctl/ui/today-plugin-widgets.test.mjs
# A dashboard exported as HTML: the file and its data tables (the export file block).
node crates/echoctl/ui/export.test.mjs
# The virtual model for the functional cases (#275): scripts, answers, streaming, log.
python3 tests/fixtures/model_server_test.py
# make_data.py builds with the debug binary cargo makes on this OS (echoctl.exe on Windows, #418), and as of any --now (#550).
python3 tests/fixtures/make_data_test.py
types="plugin/.claude-plugin/types/claude-code/index.d.ts"
if [[ ! -f "$types" ]]; then
  types=$(ls -t /private/tmp/claude-*/bundled-skills/*/*/plugin-authoring/types/claude-code.d.ts 2>/dev/null | head -1 || true)
fi
if [[ -z "${types:-}" ]]; then
  echo "skip tsc: no engine type declarations found (load the plugin-authoring skill once)"; exit 0
fi
tmp=$(mktemp -d)
cat > "$tmp/tsconfig.json" <<JSON
{ "compilerOptions": { "target": "es2023", "lib": ["es2023"], "types": [], "module": "esnext",
  "moduleResolution": "bundler", "strict": true, "noUncheckedIndexedAccess": true, "noEmit": true,
  "skipLibCheck": true, "jsx": "react", "jsxFactory": "h", "jsxFragmentFactory": "Fragment" },
  "files": ["$types"], "include": ["$PWD/plugin/hooks", "$PWD/plugin/types"] }
JSON
npx -y -p typescript@5.6.3 tsc -p "$tmp/tsconfig.json"
echo "tsc: clean"
