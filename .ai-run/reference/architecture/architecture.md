# Architecture — reference

How Echo is built: where code lives, the mechanisms the rules rely on, their files and names. It changes with the code,
in the same PR. The rules are in `.ai-run/guides/architecture/architecture.md`.

**Stack**: Rust (+ vanilla JavaScript window UI, TypeScript status-line mod), tao + wry + tray-icon, clap, rquickjs.

## Where code goes

| Component | Place |
|---|---|
| App (watcher loop) | `watch.rs`, `app.rs` |
| Recording and capture | `recorder.rs`, `audio/`, `ax/`, `permissions/` |
| Transcription | `live.rs`, `transcribe.rs`, `nemo.rs`, `remote.rs` |
| CLI | `main.rs` (`Cmd` and its dispatch), `cli/<area>.rs` |
| Tray and window | `tray.rs`, `window/<area>.rs`, `terminal.rs`, `ui/` |
| AI jobs | `ai.rs`, `livenotes.rs`, `notes.rs`, `guard.rs`, `projectsync.rs` |
| Threads and ledger | `projects.rs`, `ledger.rs`, `people.rs`, `tasks.rs` |
| Recall (Intake and search) | `intake/` (feature `intake`; `brain` is its alias) |
| Echo plugins | `plugins.rs`, `jshost.rs`, `web/` (a page read as Markdown, the public-address check, the render gate proxy, the render child `web/render/`), `netif/` (this computer's own addresses), `claudejob.rs`, `share.rs` (feature `js`) |
| Claude Code plugin | `plugin/` |
| Backup and sync | `backup.rs` (what goes and where: `place`; sealing, git, the main computer: `runs_shared_jobs`, Echo's job `backup`), `backup/sync.rs` (a pass), `backup/restore.rs` (restore or join), `cli/backup.rs`; Settings → Backup & sync: `window/backup.rs`, `ui/app/36-backup.js`, `ui/css/36-backup.css` |
| Traces | `telemetry.rs`, `telemetry/receiver.rs`, `cli/traces.rs`; Settings → Activity: `window/activity.rs`, `ui/app/35-activity.js`, `ui/css/35-activity.css` |

## Feature gates

Optional dependencies sit behind `#[cfg(feature = …)]`, the module's `mod` line in `main.rs` included
(`crates/echoctl/Cargo.toml::features`):

| Feature | Brings in |
|---|---|
| `transcribe` | whisper-rs (whisper.cpp), ureq, libloading |
| `tray` | tray-icon, tao, wry, portable-pty |
| `intake` | rusqlite, zip, quick-xml, calamine, pdfium-render, regex |
| `js` | rquickjs |
| `vulkan` | `transcribe` + whisper.cpp on the GPU (Windows/Linux) |

Default features: `transcribe`, `tray`, `intake`, `js`.

## Per-OS files

- Each OS's implementation lives in `<area>/macos.rs` and `<area>/windows.rs`; `mod.rs` dispatches by `#[cfg]` with an
  `unsupported platform` arm (`permissions::report`).
- Capture, accessibility and permission code is in those files. Outside them a platform API is called only inside a
  `#[cfg(target_os = …)]` block, except in `app.rs`, `tray.rs`, `frames.rs`, `ai.rs` and `main.rs` (`app::FreeConsole`).

## One app per user

- The OS lock is `app.lock`, taken through `app::FileLock` (`app::try_lock`).
- `watch.json` is only a heartbeat for clients (`watch::running_watcher`).

## The Claude Code plugin's way in

The plugin calls the CLI through `${CLAUDE_PLUGIN_ROOT}/scripts/echoctl` (`plugin/scripts/echoctl::ECHOCTL_BIN`) and
reads the data folder's files.

## Size limits

- A source file: under 1,500 lines; Rust counted up to its `#[cfg(test)] mod tests` (tests last), the window's parts
  (`ui/app/*.js`, `ui/css/*.css`) whole. A function: under 150 lines.
- `scripts/size-check.sh` (run by `scripts/check-mod.sh`) checks files against `scripts/size-ceilings.txt`: a file over
  the limit today is listed there with its size; it may shrink, never grow, and its ceiling is lowered when it shrinks.
- Vendored and generated files are exempt.

## Areas and shared files

- An area's own files: `ui/app/NN-<area>.js`, `ui/css/NN-<area>.css`, `window/<area>.rs`, `cli/<area>.rs`.
- Shared files, changed only to register a new area: `window/mod.rs`, `cli/mod.rs`, `main.rs`, `00-core.js`,
  `90-render.js` (`build.rs::join_parts`).
- A move's checks: joined assets stay byte-identical; a CLI move keeps `echoctl help` identical.

## App requests (CLI → running app)

- The CLI writes a control file in `paths::state_dir()` that the watcher takes, as `watch::stop` writes `stop.request`.
- Every control file's name is in the stale-request cleanup list at the top of `watch::run_loop`.
- A per-call request from the CLI or the page is one named file, `notes-<call>.request`, taken in one handler
  (`notes::handle_requests`).

- The Browser panel's tools (`echoctl browser …`, the `echo_browser` MCP server) are one request each,
  `<data>/.echo/browser/<id>.request` (`{op, args}`), answered in `<id>.answer` (`{ok}` or `{error}`): a thread of
  the app (`window::browser::watch_requests`, every 80 ms) hands it to the tray loop (`UiEvent::Browser`), which runs it
  on the window's view; a request older than 30 s is dropped. Screenshots are PNG files beside them; Claude's calls are
  logged in `calls.jsonl` there; answers and screenshots no one took are removed after 5 minutes, the log kept to its
  last half of lines past 1 MB (`sweep_old`); the folder is never backed up (`backup`, this computer's). A request with `bg`
  (a run Echo started in the background) never brings the window up, opens only local pages and reads only while a
  local page shows. A screenshot answer is taken only as `shot-*.png` in that folder (`shot_file`). Evidence:
  `window::browser::ask`, `EchoWindow::browser_tool`

## The Browser panel

- A native child web view of the window (`wry::WebViewBuilder::build_as_child`), not part of the page: the page draws
  the panel's address bar and Claude's bar, and places the view on its slot (`browser_place`, the slot's rectangle),
  hiding it (`browser_place` without one) when the panel closes or anything covers the slot (`browserPlace`: points of
  the slot checked with `elementFromPoint` every 150 ms). Its page reports where it is (`browser_seen`) through the
  window's IPC closure; the page asks for it on load (`browser_sync`).
- Local pages: `echo-file://<folder id>/<path>` (Windows: `http://echo-file.localhost/<folder id>/<path>`), the folder
  id a hash of this Echo's random `<config dir>/browser-salt` and the folder's real path (not guessable), each folder an origin. Folders: the open threads' folder sources and every
  plugin's granted folders (`window::browser::roots`); a path is resolved with `grants::inside`; a hidden name
  (`.git`, `.env`) anywhere in it is not served; a request whose `Origin` or `Referer` is another page's (a web page,
  another folder) is refused (403). Served with `Content-Security-Policy: default-src 'self' 'unsafe-inline'
  'unsafe-eval' data: blob: https:; connect-src 'self'; form-action 'self'; frame-src 'self'` and `Cache-Control:
  no-store`. The view never navigates to this computer's own addresses (`localhost`, `127.*`, `::1`, `0.0.0.0`:
  `loopback`), except the one the user typed into the address bar (`browser_open` with `typed`) and that origin's
  own pages (`may_go`); the CLI and Claude's tools are refused one. macOS only for now: elsewhere `open` says the panel comes to Windows later.
- Website data: one persistent store per config folder (`window::browser::store_id`, macOS 14+). Downloads and popups
  of https pages go to the system browser; permissions are denied; `mailto:`, `tel:` and `msteams:` go to the system.
- Each tray tick a local page whose file, or a web file beside it (html, css, js, json, images, fonts; one level of
  folders, at most 400), changed loads
  again, its scroll kept through `sessionStorage` (`Browser::follow_files`).
- The tools run `window/browser_agent.js` in the page (refs `eN` held on `document` under `Symbol.for('echo.browser')`);
  an init script logs the console and errors for `console` and marks the user's own presses and keys
  (`isTrusted`), which pause Claude's actions for 8 s; Stop refuses them for 2 minutes.

## Events, background work, polling

- Clients learn what happened from `events.jsonl`, written by `watch::emit`, tailed and never replayed.
- Long or periodic work runs on its own thread started from a `start_scheduler` (`notes::start_scheduler`,
  `projectsync::start_scheduler`) and reports through a state file the window polls.
- Echo's own background jobs are listed in `jobs::JOBS`: Needs you now (`needs`), the thread sync (`thread_sync`), the
  threads' mail and chat fetch (`fetch`), minutes (`minutes`), meeting prep with meeting types and task modes (`prep`),
  Recall's indexing with its mail reader (`brain_reader`), backup and sync (`backup`, on once a repository is set; of computers sharing one, the thread sync, the fetch, Needs you now, prep, Intake's mail and channel reading and plugins' routines run only on the main computer: `backup::runs_shared_jobs`) and live notes (`live_notes`). Each has fields, a number
  (with its range and default), `night` (paused in `jobs::night_window`, 22:30–07:00; on by default for Needs you now,
  the thread sync and the fetch, off for prep and Recall) and `model` (haiku, sonnet or opus, which each profile maps;
  empty: the job's own default). A job reads its settings on every tick (`jobs::number`, `jobs::paused`;
  `jobs::model_for` for its model — never on a local profile that maps no model to that name — through
  `livenotes::job_model` for prep, Recall, meeting types and task modes, `needs::needs_model`,
  `livenotes::live_model_of`; minutes and the thread sync after the thread's own model) and a timed one (Needs
  you now, prep, Recall) says when it looks next (`jobs::after_pass`, `<config dir>/jobs-next.json`). A live notes
  session keeps the model it started with until the next call.
- A job's runs are kept as a routine's: `jobs::begin` … `Run::done` / `failed` on the job's thread, its model calls
  counted by `jobs::add_usage` (from `claude_session::complete_claude_with` and `livenotes::complete_local_body`), or
  `jobs::record` for a run elsewhere (the thread sync's passes, a failed sync, the fetch, a live notes session); a
  minutes run is `begin` at Claude Code's start … `Run::minutes`. A look that found nothing and called no model leaves
  no run (`Run::done_if_used`). One line a run, appended, in `<config dir>/jobs-runs/<job>.jsonl` (`started`, `ended`,
  `duration_ms`, `ok`, `summary` or `error`, `model`, `calls`, tokens, `cost_usd`), rewritten once its first run is
  older than 31 days or it grows long, keeping the last 31 days and at most 5000. A run's words are Echo's own and its
  counts: no call, thread or person named, no model text (plugins read them). `jobs::list` gives each job `to` (where it shows), `last`, `next_run` (a time) or
  `next` (in words, for a job that runs on events), `month` (`runs`, `failed`, `cost`, `daily` × 30) and today's
  counts, plus the night and `night_default`; `echoctl jobs runs <job>` its runs. `jobs::routines` /
  `jobs::routine_runs` give the same as routines, the one shape the Scheduler draws every routine from
  (`plugin-api.md` § Routines; `echoctl jobs routines`). The settings are
  `<config dir>/jobs.json`, changed only by `jobs::set` (`echoctl jobs set <job> key=value …`, `key=` its default;
  `night from=HH:MM to=HH:MM`) under `.jobs.lock`: all checked, then written at once, never inside a run Echo started.
  `echoctl jobs` lists them all.
- A plugin's own routines (`plugins::routines`, `plugin-api.md` § Routines) are kept beside Echo's jobs by their id
  `<plugin>.<routine>`: their settings (`on`, `every`, `night`, `model`) in `jobs.json` (`jobs::routine_fields`), their
  runs in `jobs-runs/<id>.jsonl` and each run's folder in `jobs-runs/<id>/<run>/` (the newest 20), its lock
  `jobs-runs/.<id>.lock`. `jobs::routines` lists them after Echo's jobs (`jobs::list` only Echo's); the app runs those
  due every 30 s (`plugins::routines::start_scheduler`, `jobs::routine_next`); `echoctl jobs run <id>` runs one now and
  `echoctl jobs outcome <id> [--run <run>]` gives its answer, changes and sends and log.
- Traces (`telemetry`, #859): a job's run is a span `job.<id>` (`jobs::begin` … `Run::done` / `failed`, discarded
  when it leaves no run; `jobs::record` adds to the job's open span of its thread, else keeps one after the fact); a
  thread's sync (`projectsync::run`, `run_scheduled`), a plugin's routine and a Yolo run or plugin's job
  (`claudejob::run_with`: `job.yolo`, `job.plugin_run`, when no span is open) open one too; Claude Code runs under them
  (`claude-code-runs.md` § Telemetry and traces). Records go on a bounded queue (20,000; full: dropped and counted,
  never waited for) that a thread appends to `<config dir>/telemetry/<YYYY-MM-DD>/<trace>.jsonl` under the day's
  `.lock`, a batch of up to 1,000 lines at once; past 512 MB in a day only spans and the index are written (events
  dropped and counted); a trace's root span ending is also a line of that day's `index.jsonl` (`telemetry::list`); day folders 7
  days old keep only their `index.jsonl` — a run's numbers — and go at 90 (`telemetry::KEEP_DAYS`, `NUMBERS_DAYS`; swept by the writer once a day); a listed run says whether its detail is kept (`detail`). A CLI command waits up to 500 ms for its
  records at its end (`telemetry::flush`). `echoctl traces [--job --kind --days --limit]` lists, `echoctl traces show
  <id>` gives one nested; each index line has a `kind` (`job`, `claude`, `request`, `model`, `transcription`,
  `command`, from its name).
- Echo's own steps are spans through `telemetry::traced(name, attrs, f)` (its answer as it was; `ok`, and `error` when
  it failed), a child of the thread's current span, else a trace: Microsoft 365 requests `http.request`
  (`graph::traced` over `curl`, `post`, `request`, `graph_raw`; `telemetry::outbound` — service, method, host, path,
  query, never a header), a model call without Claude Code `model.request` (`livenotes::model::complete_local_body`:
  its system, input, output, usage; its tokens counted in the trace by `telemetry::count_usage`), a call's
  `transcription` (`transcribe::transcribe`: model, language, segments, audio seconds), the threads' mail and chat
  fetch `job.fetch` (`projectsync::run_with`: a trace of its own, `telemetry::start_root`, kept when it brought
  something or failed), the calendar's sync `app.calendar_sync` and the Teams transcript scan `app.transcript_scan`.
  A Microsoft 365 answer carrying `error` marks its request's span failed (`graph::curl`; the caller gets the answer
  as before). A span's ended children wait on their thread until their trace's root ends (`HELD`): a discarded root
  drops them, a discarded step the ones under it. A CLI command that fails is a span `cli.<command>` with its command
  words (`command`, at most two, before any option) and `error`, never its arguments (`main`).
- Settings → Activity (`35-activity.js`, its no-DOM block tested by `activity.test.mjs`) reads `/api/activity?days=1|7|30|90` (every 30 s while open; past a week, every 5 min)
  (every index line of those days, `telemetry::list`) and `/api/activity/trace?id=` (`telemetry::show`) from
  `window::activity`; it sums by day, job and kind in the page, reads again every 30 s while open, and shows the chosen
  run or a timeline's step in the right panel (`PANEL_VIEWS` `activity`). A tool's row is named by what it ran from
  Echo's own stream events (`tool_use` by its id, Claude Code's `gen_ai.tool.call.id`). The index line also carries
  `cached` (cache-read tokens) and `requests` (its `http.request` spans).
- Sending traces elsewhere (`telemetry::export`): `<config dir>/telemetry-export.json` (0600: `on`, `kind` `langfuse` /
  `otlp`, `endpoint` — `https://<host>`, or `http://` to `127.0.0.1`, `localhost` or `[::1]` only, never a user or password in it (`export::address_ok`) —, `public_key`, `secret_key`, `headers`, `text`), changed by
  `export::set` (the page's `activity_export`; an empty secret or headers keep the kept ones) and shown by
  `export::status` (the secret as `secret_key_set`, headers by name). The app's exporter (`export::start`, from
  `app::run`) makes a pass every 30 s (after a failure, 5 min): each trace whose index line ended after
  `sent_until` (`telemetry/export-state.json`, tied to the settings' `since` — the moment sending was turned on, set by
  `set`: a state of another `since` restarts from it, so never what ran while it was off, and a run that ended in that
  very millisecond counts as before it; a pass stops without saving when `since` changes under it; `sent_at_end` the
  ids sent at that very end, so none ending in the same millisecond is skipped)
  and a minute ago or more, at most 50, oldest first by end then id, its records read from every day folder
  (`telemetry::records`: a run across midnight), the settings read again before each send (turned off: it stops), as
  `export::to_otlp` (Echo's and Claude Code's spans under `service.name` `echo` / `claude-code`, their events): identity
  — `user.*`, `organization.*`, `anthropic.*`, `cwd`, `terminal.type`, `host.name` — never; with `text` off only
  numbers, yes/no and the text of `export::plain_attr`'s names (what ran, on which model, how it went), a name the user
  chose as its kind (a plugin's routine `job.routine` / `routine`, an MCP tool `mcp`: `export::plain_name`), an error as
  "failed", none of Echo's own events; with it on everything else, identity taken out at any depth — inside JSON held
  as text too — and this computer's home folder written `~` in each of its forms (as it is, forward slashes,
  JSON-escaped, `/c/Users/…`; on Windows whatever its case: `export::scrub`); `langfuse.trace.name` on the root, `langfuse.observation.type`
  `generation`, `gen_ai.request.model` and `gen_ai.usage.*` on Claude Code runs and model calls, their input and output
  with `text`. Posted by `curl -q -K` (never the user's `~/.curlrc`; this computer never through a proxy) with the URL,
  headers and body in 0600 files removed after (one a crash left, ten minutes old, is removed by a later pass): Langfuse at `<host>/api/public/otel/v1/traces` with Basic
  `public:secret` and `x-langfuse-ingestion-version: 4`, OTLP at its URL (`/v1/traces` added). A failure is kept
  (`error`, `error_at`) and the trace tried again next pass. The page's "Send a test" (`activity_export_test`) sends the
  newest trace now (`export::send_newest`); `/api/activity/export` gives the status and that test's outcome.
  `echoctl traces export [--off]`.
- The page polls a call's revision, `/api/call/<name>/rev` (`window::call::call_rev`), and fetches the call only when it
  changed.

## CLI layout

A command is a variant of `Cmd` (`main::Cmd`) or of its area's sub-enum in `cli/<area>.rs`, with a doc comment; a dev
command is `#[command(hide = true)]`.

## Shared code between window and tray

A Settings flow is a tray `Action` run by name; IPC actions call the CLI's functions (`tray::page_action`).

## Plugin extension points

The window's registries and slots: `SLOTS`, `CALL_TABS`, `ACTIVITIES` (window script); the host's: `ctx` services. See
`.ai-run/guides/plugins/echo-plugins.md`.

## Locations and settings

- Locations: `paths::home`, `paths::state_dir`, `paths::calls_dir`, `paths::config_dir`.
- The config dir (per computer): AI profiles, sign-ins, models, window layout (`paths::models_dir`).
- The state dir (per data folder): `config.json`.

## Exemplars

| When you are | Exemplar |
|---|---|
| adding a CLI subcommand | `cli::plugin::PluginCmd` |
| adding an app request (CLI → running app) | `watch::stop` |
| adding a window action | `window::settings::handle` |
| adding a background job | `projectsync::start_scheduler` |
| adding a per-OS capability | `permissions::report` |
| reading or writing a setting | `config::Config` |
