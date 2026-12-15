//! Echo plugins: their files, commands, marketplaces and deliveries.

use super::*;

/// Claude Code's Echo plugin installs being updated (`update_plugins`): one update at a time.
pub(super) static PLUGINS_UPDATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `/plugin/<id>/<path>`: a file of an installed, enabled plugin (its client half, styles, icons).
pub(super) fn plugin_file(rest: &str) -> Response<Cow<'static, [u8]>> {
    let Some((id, path)) = rest.split_once('/') else { return reply(404, "text/plain", b"no such file".to_vec()) };
    let Some(p) = crate::plugins::enabled().into_iter().find(|p| p.id == id) else { return reply(404, "text/plain", b"no such plugin".to_vec()) };
    if let Some(file) = path.strip_prefix("store/") {
        return store_file(id, file);
    }
    if let Some(rest) = path.strip_prefix("folder/") {
        return folder_image(&p, rest);
    }
    match crate::plugins::inside_plugin(&crate::plugins::plugin_dir(&p), path).and_then(|f| Ok(std::fs::read(f)?)) {
        Ok(bytes) => {
            let kind = match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
                "js" | "mjs" => "text/javascript; charset=utf-8",
                "css" => "text/css; charset=utf-8",
                "json" => "application/json",
                "svg" => "image/svg+xml",
                "png" => "image/png",
                "html" => "text/plain; charset=utf-8",
                _ => "application/octet-stream",
            };
            reply(200, kind, bytes)
        }
        Err(_) => reply(404, "text/plain", b"no such file".to_vec()),
    }
}

/// `/plugin/<id>/store/<file>`: audio or an image the plugin's host half saved in its own store (`ctx.http.fetch` with
/// `save`), for an `<audio>` or `<img>` of its window half. Only these kinds go out, so the store's settings and notes
/// stay inside; the path is kept inside the store once links are followed.
fn store_file(id: &str, rel: &str) -> Response<Cow<'static, [u8]>> {
    let kind = match rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return reply(404, "text/plain", b"no such file".to_vec()),
    };
    let read = || -> anyhow::Result<Vec<u8>> {
        let root = dunce::canonicalize(crate::plugins::data_dir(id))?;
        let file = crate::grants::inside(&root, rel)?;
        anyhow::ensure!(file.is_file(), "no such file");
        Ok(std::fs::read(file)?)
    };
    match read() {
        Ok(bytes) => reply(200, kind, bytes),
        Err(_) => reply(404, "text/plain", b"no such file".to_vec()),
    }
}

/// The kind of an image a page of a plugin shows from a granted folder: never SVG, which can carry script.
fn image_kind(rel: &str) -> Option<&'static str> {
    Some(match rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// `/plugin/<id>/folder/<root>/<path>`: an image in one of the folders the user gave the plugin (`<root>` as
/// `ctx.fs.folders()` names it) or, under `thread_folders`, of the user's open threads' folders (as their `folders`
/// name them), for an `<img>` of its window half — images only, 10 MB at most, resolved by `grants::readable` (inside
/// the folder once links are followed, never what its thread leaves out).
fn folder_image(p: &crate::plugins::Installed, rest: &str) -> Response<Cow<'static, [u8]>> {
    let read = || -> anyhow::Result<(&'static str, Vec<u8>)> {
        let m = crate::plugins::read_manifest(&crate::plugins::plugin_dir(p))?;
        let threads = crate::grants::reads_thread_folders(&p.id);
        anyhow::ensure!(m.uses.get("folders").is_some() || threads, "it didn't ask for folders");
        // The longest readable folder the request starts with (as given: its real path, or a thread's as typed), then
        // the path inside it.
        let thread_roots: Vec<String> = if threads {
            crate::projects::list().into_iter().filter(|t| !t.stage.closed()).flat_map(|t| t.sources).filter(|s| s.kind == "folder").map(|s| s.id).collect()
        } else {
            vec![]
        };
        let (root, rel) = crate::grants::folders(&p.id)
            .into_iter()
            .map(|f| f.display().to_string())
            .chain(thread_roots)
            .filter_map(|f| rest.strip_prefix(&f).and_then(|r| r.strip_prefix(['/', '\\'])).map(|r| (f.clone(), r.to_string())))
            .max_by_key(|(f, _)| f.len())
            .ok_or_else(|| anyhow::anyhow!("not one of its folders"))?;
        let kind = image_kind(&rel).ok_or_else(|| anyhow::anyhow!("not an image"))?;
        let file = crate::grants::readable(&p.id, &root, &rel)?;
        // Never waiting on a FIFO or device put in the folder.
        let f = crate::grants::open_regular(&file)?;
        anyhow::ensure!(f.metadata()?.len() <= 10 << 20, "not an image of 10 MB at most");
        let mut bytes = vec![];
        use std::io::Read;
        f.take(10 << 20).read_to_end(&mut bytes)?;
        Ok((kind, bytes))
    };
    match read() {
        Ok((kind, bytes)) => reply(200, kind, bytes),
        Err(_) => reply(404, "text/plain", b"no such image".to_vec()),
    }
}

// ── files dropped on the window (`ctx.onFileDrop`) ──

/// The plugin whose view the page shows and that listens for dropped files (the page says so, `plugin_drops`): files
/// dropped on the window go to it; none, Echo's own drop.
#[cfg(feature = "js")]
static DROPS_FOR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// The handles made of the files last dropped, and their plugin, until the page takes them (`plugin_dropped`).
#[cfg(feature = "js")]
static DROPPED: std::sync::Mutex<Option<(String, Vec<Value>)>> = std::sync::Mutex::new(None);

/// Whether files dropped on the window now go to a plugin (its view shown, listening).
#[cfg(feature = "js")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn drops_wanted() -> bool {
    DROPS_FOR.lock().is_ok_and(|d| d.is_some())
}

/// Files dropped on the window: handles of the plugin they go to, kept for the page. Whether there were any.
#[cfg(feature = "js")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn dropped(paths: &[PathBuf]) -> bool {
    let Some(id) = DROPS_FOR.lock().ok().and_then(|d| d.clone()) else { return false };
    let handles: Vec<Value> = paths.iter().filter_map(|p| crate::jshost::files::make(&id, p).ok()).collect();
    if handles.is_empty() {
        return false;
    }
    if let Ok(mut d) = DROPPED.lock() {
        *d = Some((id, handles));
    }
    true
}

// ── a plugin's microphone (`uses.microphone`, `ctx.microphone`) ──

/// The plugin whose window half has the microphone: opened on the user's click in its view (`plugin_mic`), until it
/// closes. `grant`: the webview's one permission for this opening, not taken yet.
struct Mic {
    id: String,
    name: String,
    grant: bool,
}
static MIC: std::sync::Mutex<Option<Mic>> = std::sync::Mutex::new(None);
/// The webview owes one microphone reset (macOS `setMicrophoneCaptureState(None)`): a grant was given or a holder
/// released since the last reset, so WebKit may keep that grant though no plugin holds the microphone any more.
static MIC_RESET_OWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The name of the plugin that has the microphone now (Echo's recording sign shows it).
pub(super) fn mic_holder() -> Option<String> {
    MIC.lock().ok().and_then(|m| m.as_ref().map(|m| m.name.clone()))
}

/// The webview asks for the microphone (a page's `getUserMedia`): granted once for each opening Echo allowed, else
/// refused — a page's own call, a timer's, a second one.
pub(super) fn mic_grant() -> bool {
    let granted = MIC.lock().ok().and_then(|mut m| m.as_mut().map(|m| std::mem::replace(&mut m.grant, false))).unwrap_or(false);
    if granted {
        MIC_RESET_OWED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    granted
}

/// Whether the webview's microphone is to be reset now: a reset is owed and no plugin holds the microphone. Taking it
/// clears it, so the reset runs once after each release, not on every tick.
#[cfg(any(target_os = "macos", test))]
pub(super) fn mic_reset_due() -> bool {
    let held = MIC.lock().map_or(true, |m| m.is_some());
    !held && MIC_RESET_OWED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// The microphone taken from `id` (from whichever plugin has it: None). Whether one had it.
pub(super) fn mic_release(id: Option<&str>) -> bool {
    let Ok(mut m) = MIC.lock() else { return false };
    if m.as_ref().is_some_and(|m| id.is_none_or(|id| m.id == id)) {
        *m = None;
        MIC_RESET_OWED.store(true, std::sync::atomic::Ordering::SeqCst);
        return true;
    }
    false
}

/// A plugin's window half asks for the microphone (its page checked the user's click in its view): the plugin on and
/// its install sheet naming `uses.microphone`, nothing recording, no other plugin holding it. Its name.
fn mic_open(id: &str) -> anyhow::Result<String> {
    let Some(p) = crate::plugins::enabled().into_iter().find(|p| p.id == id) else { anyhow::bail!("{id} isn't on") };
    let m = crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p))?;
    anyhow::ensure!(m.uses.contains_key("microphone"), "{} didn't ask for the microphone when it was installed", m.name);
    // Echo's own recording comes first: one thing hears the microphone at a time.
    anyhow::ensure!(!crate::watch::running_watcher().is_some_and(|w| w.recording.is_some()), MIC_RECORDING);
    let mut held = MIC.lock().map_err(|_| anyhow::anyhow!("Echo couldn't open the microphone"))?;
    if let Some(h) = held.as_ref().filter(|h| h.id != id) {
        anyhow::bail!("{} has the microphone now", h.name);
    }
    *held = Some(Mic { id: id.into(), name: m.name.clone(), grant: true });
    Ok(m.name)
}

/// Why a plugin can't have the microphone while Echo records.
pub(super) const MIC_RECORDING: &str = "Echo is recording — a plugin gets the microphone once the recording stops";

// ── showing a file in Finder / Explorer (`ctx.system.reveal`) ──

/// What a plugin's window half may show in the file manager (its page checked the user's click or key): a file or
/// folder that exists in one of the folders the user gave it — the plugin on and its sheet naming `uses.folders`,
/// resolved by `grants::resolve` (inside the folder once links are followed). Its real path.
#[cfg(feature = "js")]
fn reveal_target(id: &str, root: &str, rel: &str) -> anyhow::Result<PathBuf> {
    let Some(p) = crate::plugins::enabled().into_iter().find(|p| p.id == id) else { anyhow::bail!("{id} isn't installed and on") };
    let m = crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p))?;
    anyhow::ensure!(m.uses.contains_key("folders"), "{} didn't ask for folders when it was installed", m.name);
    let path = crate::grants::resolve(id, root, rel)?;
    // `resolve` gives a path that isn't there as written: nothing to show (a link to nowhere included).
    anyhow::ensure!(path.exists(), "“{rel}” isn't there");
    Ok(path)
}

/// `ctx.system.reveal(root, path)`: the item shown selected in Finder / Explorer — on test data only logged
/// (`reveal <path>`), nothing opened.
#[cfg(feature = "js")]
fn reveal(id: &str, root: &str, rel: &str) -> anyhow::Result<()> {
    let path = reveal_target(id, root, rel)?;
    // Checked as it would run, on test data too.
    crate::app::reveal_command(&path.to_string_lossy(), cfg!(windows))?;
    if crate::app::open_log_only(&format!("reveal {}", path.display())) {
        return Ok(());
    }
    crate::app::reveal_selected(&path)
}

// ── a page in the Browser panel (`ctx.browser.open`) ──

/// What a plugin's window half may open in the Browser panel: a web address, or a file in a folder it may read (one the
/// user gave it, or its threads' folders under `thread_folders`) — the plugin on and its sheet naming `uses.browser`.
/// The panel's address for it.
#[cfg(feature = "js")]
fn browser_target(id: &str, body: &Value) -> anyhow::Result<String> {
    let Some(p) = crate::plugins::enabled().into_iter().find(|p| p.id == id) else { anyhow::bail!("{id} isn't installed and on") };
    let m = crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p))?;
    anyhow::ensure!(m.uses.contains_key("browser"), "{} didn't ask for the Browser panel when it was installed (uses.browser)", m.name);
    if let Some(url) = body["url"].as_str() {
        let l = url.to_ascii_lowercase();
        anyhow::ensure!(l.starts_with("https://") || l.starts_with("http://"), "only a web address (http or https) opens by url");
        return super::browser::target(url);
    }
    let path = crate::grants::readable(id, body["root"].as_str().unwrap_or_default(), body["path"].as_str().unwrap_or_default())?;
    super::browser::target(&path.to_string_lossy())
}

pub(super) fn deliver_op(v: &Value) -> Handled {
    match v["op"].as_str().unwrap_or("") {
        "test" => {
            let kind = v["kind"].as_str().unwrap_or("").to_string();
            std::thread::spawn(move || {
                let r = crate::deliver::ready(&kind).and_then(|_| crate::deliver::send(&kind, &crate::deliver::Msg { title: "Echo test", markdown: "This is how Echo's messages will reach you.", about: Some("A test from Settings"), ..Default::default() }));
                match r {
                    Ok(()) => crate::app::notify("Echo", &format!("Test sent to your {kind}")),
                    Err(e) => crate::app::notify("Not sent", &format!("{e:#}")),
                }
            });
            true.into()
        }
        o => notice(&format!("unknown delivery operation “{o}”")),
    }
}

/// For the Inbox: at most every 10 minutes, off the request, the stale marketplaces fetched again — quietly (Settings
/// shows no "Reading…" for it) — and the Inbox read again after, so a newly found update shows at once.
pub(super) fn refresh_markets_for_inbox() {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    std::thread::spawn(|| {
        if crate::plugins::any_stale() {
            crate::plugins::refresh_stale(false);
            crate::attention::stale();
        }
    });
}

/// Marketplaces not fetched for a while, fetched again (one pass at a time, in the background).
pub(super) fn refresh_plugin_markets() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if !RUNNING.swap(true, Ordering::SeqCst) {
        // Said busy before the answer is made, so the page asks again until the read ends.
        if !crate::plugins::any_stale() {
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }
        if let Ok(mut b) = crate::plugins::BUSY.lock() {
            b.insert("markets".into(), "Reading marketplaces…".into());
        }
        std::thread::spawn(|| {
            let _end = OnEnd(Some(|| RUNNING.store(false, Ordering::SeqCst)));
            crate::plugins::refresh_stale(false);
            if let Ok(mut b) = crate::plugins::BUSY.lock() {
                b.remove("markets");
            }
        });
    }
}

/// The most a plugin's call from its window half may send (`ctx.call`'s arguments, `ctx.markdown`'s page).
pub(super) const BODY_MAX: usize = 4 << 20;

/// The body of a plugin's call from its window half (`ctx.call`, `ctx.markdown`): a POST of JSON, 4 MB at most; any
/// other method, or a longer body, is refused with the reason.
#[cfg(feature = "js")]
fn call_body(req: &Request<Vec<u8>>) -> Result<Value, Box<Response<Cow<'static, [u8]>>>> {
    let refuse = |status: u16, why: &str| Box::new(reply(status, "application/json", json!({"error": why}).to_string().into_bytes()));
    if req.method() != wry::http::Method::POST {
        return Err(refuse(405, "a plugin's call is a POST"));
    }
    if req.body().len() > BODY_MAX {
        return Err(refuse(413, TOO_MUCH));
    }
    // A body that isn't JSON (cut short, not UTF-8, nested too deep) runs nothing.
    serde_json::from_slice::<Value>(req.body()).ok().filter(Value::is_object).ok_or_else(|| refuse(400, "a plugin's call sends a JSON object"))
}

/// Why a plugin's call over `BODY_MAX` is refused.
pub(super) const TOO_MUCH: &str = "too much for one plugin call: 4 MB at most";

/// The echo:// requests of this area (`respond` asks each area in turn).
pub(super) fn route(path: &str, req: &Request<Vec<u8>>) -> Option<Response<Cow<'static, [u8]>>> {
    Some(match path {
        // Settings → Plugins; marketplaces not read for 30 min, or by another Echo version, are fetched again in the background.
        "/api/plugins" => {
            refresh_plugin_markets();
            #[cfg_attr(not(feature = "js"), allow(unused_mut))]
            let mut v = crate::plugins::snapshot();
            // Why a plugin's work rows were left out (its provider failed or was slow): a quiet line on its card.
            #[cfg(feature = "js")]
            for x in v["installed"].as_array_mut().into_iter().flatten() {
                if let Some((place, e)) = x["id"].as_str().and_then(crate::jshost::work::error) {
                    x["work_error"] = json!({"place": place, "error": e});
                }
            }
            json_reply(v)
        }
        // Where Echo can send to the user (the plugins that deliver).
        "/api/deliver" => json_reply(crate::deliver::status()),
        // A plugin's command (`ctx.command` in its host half), for its client half: JSON in, JSON out.
        #[cfg(feature = "js")]
        p if p.starts_with("/api/plugin/") => {
            let rest = &p["/api/plugin/".len()..];
            // Echo's background jobs, read by a client half that asked for them (`ctx.echo.jobs.list`, echo-plugins R25);
            // a change goes only through the page's IPC (`plugin_jobs_set`), never a GET.
            if let Some(id) = rest.strip_suffix("/jobs").filter(|id| crate::plugins::valid_id(id)) {
                return Some(json_reply(match crate::jshost::may_tune_jobs(id) {
                    Ok(()) => json!({"value": crate::jobs::list()}),
                    Err(e) => json!({"error": format!("{e:#}")}),
                }));
            }
            // Echo's jobs as routines and their runs (`ctx.echo.routines`), read only.
            if let Some(id) = rest.strip_suffix("/routines").filter(|id| crate::plugins::valid_id(id)) {
                return Some(json_reply(match crate::jshost::may_tune_jobs(id) {
                    Ok(()) => json!({"value": crate::jobs::routines()}),
                    Err(e) => json!({"error": format!("{e:#}")}),
                }));
            }
            if let Some(id) = rest.strip_suffix("/routines/runs").filter(|id| crate::plugins::valid_id(id)) {
                let q = req.uri().query().unwrap_or("");
                let limit = query_param(q, "limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(20).min(500);
                return Some(json_reply(match crate::jshost::may_tune_jobs(id).and_then(|()| crate::jobs::routine_runs(&query_param(q, "id").unwrap_or_default(), limit)) {
                    Ok(v) => json!({"value": v}),
                    Err(e) => json!({"error": format!("{e:#}")}),
                }));
            }
            // A job's runs (`ctx.echo.jobs.runs`), read only.
            if let Some(id) = rest.strip_suffix("/jobs/runs").filter(|id| crate::plugins::valid_id(id)) {
                let q = req.uri().query().unwrap_or("");
                let limit = query_param(q, "limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(20).min(500);
                return Some(json_reply(match crate::jshost::may_tune_jobs(id).and_then(|()| crate::jobs::runs(&query_param(q, "job").unwrap_or_default(), limit)) {
                    Ok(v) => json!({"value": v}),
                    Err(e) => json!({"error": format!("{e:#}")}),
                }));
            }
            // A page of its Markdown as safe HTML, and its destinations to resolve first (`ctx.markdown`, read only):
            // `{md, opts}` in a POST body.
            for (suffix, links) in [("/markdown", false), ("/markdown/links", true)] {
                if let Some(id) = rest.strip_suffix(suffix).filter(|id| crate::plugins::enabled().iter().any(|p| p.id == *id)) {
                    let body = match call_body(req) {
                        Ok(b) => b,
                        Err(refused) => return Some(*refused),
                    };
                    let md = body["md"].as_str().unwrap_or_default();
                    let v = if links { crate::plugins::markdown::links(md, &body["opts"]) } else { crate::plugins::markdown::render(id, md, &body["opts"]).map(Value::from) };
                    return Some(json_reply(v.map_or_else(|e| json!({"error": format!("{e:#}")}), |v| json!({"value": v}))));
                }
            }
            // Its window half asks for the microphone (`ctx.microphone.open`, its page checked the user's click in its
            // view): a POST, answered with the plugin's name or why not (`mic_open`).
            if let Some(id) = rest.strip_suffix("/microphone").filter(|id| crate::plugins::valid_id(id)) {
                if let Err(refused) = call_body(req) {
                    return Some(*refused);
                }
                return Some(json_reply(mic_open(id).map_or_else(|e| json!({"error": format!("{e:#}")}), |name| json!({"value": name}))));
            }
            // A file or folder of a granted folder shown in Finder / Explorer (`ctx.system.reveal`, its page checked
            // the user's click or key): `{root, path}` in a POST body.
            if let Some(id) = rest.strip_suffix("/reveal").filter(|id| crate::plugins::valid_id(id)) {
                let body = match call_body(req) {
                    Ok(b) => b,
                    Err(refused) => return Some(*refused),
                };
                let r = reveal(id, body["root"].as_str().unwrap_or_default(), body["path"].as_str().unwrap_or_default());
                return Some(json_reply(r.map_or_else(|e| json!({"error": format!("{e:#}")}), |()| json!({"value": true}))));
            }
            // A page for the Browser panel (`ctx.browser.open`): `{url}` or `{root, path}` in a POST body; the window then
            // opens the address this gives.
            if let Some(id) = rest.strip_suffix("/browser").filter(|id| crate::plugins::valid_id(id)) {
                let body = match call_body(req) {
                    Ok(b) => b,
                    Err(refused) => return Some(*refused),
                };
                return Some(json_reply(browser_target(id, &body).map_or_else(|e| json!({"error": format!("{e:#}")}), |to| json!({"value": to}))));
            }
            // A skill added to, or removed from, the user's own Claude Code (`ctx.claude.installSkill` / `removeSkill`,
            // its page checked the user's click or key): `{name, md}` / `{name}` in a POST body.
            for (op, install) in [("/install-skill", true), ("/remove-skill", false)] {
                if let Some(id) = rest.strip_suffix(op).filter(|id| crate::plugins::valid_id(id)) {
                    let body = match call_body(req) {
                        Ok(b) => b,
                        Err(refused) => return Some(*refused),
                    };
                    let name = body["name"].as_str().unwrap_or_default();
                    let r = if install {
                        crate::plugins::claude_skills::install(id, name, body["md"].as_str().unwrap_or_default()).map(|_| ())
                    } else {
                        crate::plugins::claude_skills::remove(id, name)
                    };
                    return Some(json_reply(r.map_or_else(|e| json!({"error": format!("{e:#}")}), |()| json!({"value": true}))));
                }
            }
            match rest.split_once("/call/") {
                Some((id, cmd)) if crate::plugins::valid_id(id) && !cmd.is_empty() && !cmd.contains('/') => {
                    // `{args, files}` in a POST body; `files`: handles of files the user handed this plugin
                    // (`ctx.call(…, {files})`), each checked as its own.
                    let body = match call_body(req) {
                        Ok(b) => b,
                        Err(refused) => return Some(*refused),
                    };
                    if !crate::plugins::enabled().iter().any(|p| p.id == id) {
                        return Some(json_reply(json!({"error": format!("{id} isn't installed and on")})));
                    }
                    let files: Vec<Value> = body["files"].as_array().cloned().unwrap_or_default();
                    let ran = crate::jshost::call_with(id, cmd, &body["args"], &files, crate::jshost::CALL_TIMEOUT);
                    // A settings page's connection test: only ok and a message, never what its host half read.
                    if cmd == crate::plugins::TEST_SETTINGS {
                        return Some(json_reply(json!({"value": crate::plugins::test_answer(id, ran)})));
                    }
                    json_reply(match ran {
                        Ok(v) => json!({"value": v}),
                        Err(e) => json!({"error": format!("{e:#}")}),
                    })
                }
                _ => reply(404, "text/plain", b"no such call".to_vec()),
            }
        }
        // A plugin's own files (its client half and what it loads), from where it is installed.
        p if p.starts_with("/plugin/") => plugin_file(&p["/plugin/".len()..]),
        // The permission sheet for installing a plugin (from what its marketplace last gave).
        "/api/plugins/review" => {
            let q = req.uri().query().unwrap_or("");
            let (id, market) = (query_param(q, "id").unwrap_or_default(), query_param(q, "market"));
            json_reply(crate::plugins::review_value(&id, market.as_deref().filter(|m| !m.is_empty())))
        }
        _ => return None,
    })
}

/// The page's commands of this area (`handle` asks each area in turn).
pub(super) fn handle(v: &Value) -> Option<Handled> {
    Some(match v["cmd"].as_str().unwrap_or("") {
        // A plugin's change to Echo's background jobs (`ctx.echo.jobs.set`, sent only on the user's click or key):
        // the plugin on and asking for `uses.echo.jobs`, checked as `echoctl jobs set`; the answer to its request.
        #[cfg(feature = "js")]
        "plugin_jobs_set" => {
            let id = v["id"].as_str().unwrap_or("");
            let settings: Vec<String> = v["settings"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
            let r = crate::jshost::may_tune_jobs(id).and_then(|()| crate::jobs::set_from_plugin(v["job"].as_str().unwrap_or(""), &settings));
            let answer = match r {
                Ok(list) => json!({"req": v["req"], "value": list}),
                Err(e) => json!({"req": v["req"], "error": format!("{e:#}")}),
            };
            Handled::answer(false, "jobsSet", json!([answer]))
        }
        // The plugin whose view is shown and listens for dropped files (`ctx.onFileDrop`), or none.
        #[cfg(feature = "js")]
        "plugin_drops" => {
            let id = v["id"].as_str().filter(|id| crate::plugins::enabled().iter().any(|p| p.id == *id)).map(str::to_owned);
            if let Ok(mut d) = DROPS_FOR.lock() {
                *d = id;
            }
            false.into()
        }
        // Files were dropped (the window's drop handler): their handles to the plugin's window half — names and handles,
        // never the paths.
        #[cfg(feature = "js")]
        "plugin_dropped" => match DROPPED.lock().ok().and_then(|mut d| d.take()) {
            Some((id, files)) => Handled::answer(false, "pluginDrop", json!([id, files])),
            None => false.into(),
        },
        // A plugin's microphone stopped (`ctx.microphone`: its view left, the plugin gone, Stop) — or, with no id, the
        // page loaded again: nothing it had is open. (It opens by `POST /api/plugin/<id>/microphone`.)
        "plugin_mic" => {
            mic_release(v["id"].as_str().filter(|id| !id.is_empty()));
            false.into()
        }
        "deliver_op" => deliver_op(v),
        // A plugin's command from Echo's own places (an Inbox item's button): in the background.
        #[cfg(feature = "js")]
        "plugin_call" => {
            let (id, command, args) = (v["id"].as_str().unwrap_or("").to_string(), v["command"].as_str().unwrap_or("").to_string(), v["args"].clone());
            std::thread::spawn(move || {
                if let Some(why) = crate::plugins::call_notice(&id, &command, crate::jshost::call(&id, &command, &args)) {
                    crate::app::notify(&id, &why);
                }
                crate::attention::stale();
            });
            true.into()
        }
        // Settings → Plugins: install / update in the background, the rest at once.
        "plugin_op" => match crate::plugins::page_op(v) {
            Ok(()) => true.into(),
            Err(e) => notice(&format!("{e:#}")),
        },
        // Bring Claude Code's Echo plugin installs up to this Echo (Needs you, Settings → Health).
        "update_plugins" => {
            use std::sync::atomic::Ordering;
            if !PLUGINS_UPDATING.swap(true, Ordering::SeqCst) {
                std::thread::spawn(|| {
                    let _end = OnEnd(Some(|| {
                        crate::attention::stale();
                        PLUGINS_UPDATING.store(false, Ordering::SeqCst);
                    }));
                    match crate::app::update_plugins() {
                        Ok(_) => crate::app::notify("Echo", "The Echo plugin in Claude Code is up to date — restart Claude Code to use it."),
                        Err(e) => crate::app::notify("Echo", &format!("Couldn't update the Echo plugin in Claude Code: {e:#}")),
                    }
                });
            }
            true.into()
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugins_page_gets_images_of_its_granted_folders_and_nothing_else() {
        let (_env, root) = crate::paths::testenv::folders("window-folder-images");
        let vault = root.join("vault");
        std::fs::create_dir_all(vault.join("assets")).unwrap();
        for (n, b) in [("assets/logo.png", &b"\x89PNG"[..]), ("assets/Photo.JPEG", b"\xff\xd8"), ("assets/a.webp", b"RIFF"), ("assets/x.svg", b"<svg/>"), ("Note.md", b"# Acme")] {
            std::fs::write(vault.join(n), b).unwrap();
        }
        std::fs::File::create(vault.join("assets/huge.png")).unwrap().set_len((10 << 20) + 1).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.png"), b"\x89PNG").unwrap();
        let mk = root.join("market");
        for (id, uses) in [("pages", json!({"folders": {"what": "vaults"}})), ("plain", json!({}))] {
            let d = mk.join("plugins").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("echo-plugin.json"), json!({"id": id, "name": id, "version": "0.1.0", "uses": uses}).to_string()).unwrap();
        }
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": [{"id": "pages", "source": "./plugins/pages"}, {"id": "plain", "source": "./plugins/plain"}]}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        for id in ["pages", "plain"] {
            let agreed = crate::plugins::review(id, Some(&name)).unwrap().uses;
            crate::plugins::install(id, Some(&name), &agreed).unwrap();
            crate::grants::grant(id, &vault).unwrap();
        }
        let real = dunce::canonicalize(&vault).unwrap().display().to_string();
        let got = |id: &str, rest: &str| {
            let r = plugin_file(&format!("{id}/folder/{rest}"));
            (r.status().as_u16(), r.headers().get(CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default())
        };
        assert_eq!(got("pages", &format!("{real}/assets/logo.png")), (200, "image/png".into()));
        assert_eq!(got("pages", &format!("{real}/assets/Photo.JPEG")), (200, "image/jpeg".into()), "the kind from the name, in any case");
        assert_eq!(got("pages", &format!("{real}/assets/a.webp")).0, 200);
        assert_eq!(plugin_file(&format!("pages/folder/{real}/assets/logo.png")).body().as_ref(), b"\x89PNG");
        // Not an image (SVG can carry script), over 10 MB, out of the folder, a folder it wasn't given, a plugin that
        // didn't ask for folders, one switched off.
        for no in ["assets/x.svg", "Note.md", "assets/huge.png", "../outside/secret.png", "assets/../../outside/secret.png", "assets/none.png"] {
            assert_eq!(got("pages", &format!("{real}/{no}")).0, 404, "{no}");
        }
        assert_eq!(got("pages", &format!("{}/secret.png", dunce::canonicalize(&outside).unwrap().display())).0, 404);
        assert_eq!(got("plain", &format!("{real}/assets/logo.png")).0, 404, "it didn't ask for folders");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.png"), vault.join("assets/link.png")).unwrap();
            assert_eq!(got("pages", &format!("{real}/assets/link.png")).0, 404, "a link out of the folder isn't followed");
        }
        // A FIFO in the folder: never waited on (opened without blocking on macOS).
        #[cfg(target_os = "macos")]
        {
            assert!(std::process::Command::new("mkfifo").arg(vault.join("assets/pipe.png")).status().unwrap().success());
            assert_eq!(got("pages", &format!("{real}/assets/pipe.png")).0, 404, "a FIFO is never waited on");
        }
        crate::plugins::set_enabled("pages", false).unwrap();
        assert_eq!(got("pages", &format!("{real}/assets/logo.png")).0, 404, "off: nothing");
    }

    #[cfg(feature = "js")]
    #[test]
    fn a_window_half_gets_its_markdown_as_safe_html_with_only_its_own_routes() {
        let (_env, root) = crate::paths::testenv::folders("window-markdown");
        let mk = root.join("market");
        let d = mk.join("plugins/pages");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("echo-plugin.json"), json!({"id": "pages", "name": "pages", "version": "0.1.0"}).to_string()).unwrap();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": [{"id": "pages", "source": "./plugins/pages"}]}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        let agreed = crate::plugins::review("pages", Some(&name)).unwrap().uses;
        crate::plugins::install("pages", Some(&name), &agreed).unwrap();
        let ask = |path: &str, body: Value| {
            let req = Request::builder().method("POST").uri(format!("echo://localhost{path}")).body(body.to_string().into_bytes()).unwrap();
            let r = route(&super::super::urldecode(req.uri().path()), &req).unwrap();
            serde_json::from_slice::<Value>(r.body()).unwrap_or(Value::Null)
        };
        let md = "[[Plan]] [[Other]] <b>x</b>";
        assert_eq!(ask("/api/plugin/pages/markdown/links", json!({"md": md}))["value"], json!({"links": ["Plan", "Other"], "images": []}));
        let opts = json!({"links": {"Plan": "#pages:main/Plan", "Other": "#another:main/Other"}});
        assert_eq!(ask("/api/plugin/pages/markdown", json!({"md": md, "opts": opts}))["value"], "<p><a href=\"#pages:main/Plan\">Plan</a> Other &lt;b&gt;x&lt;/b&gt;</p>");
        // A page far past what an address holds (64 KB): 300 000 Cyrillic letters, 600 KB, in the body.
        let long = format!("[[План]] {}", "п".repeat(300_000));
        let html = ask("/api/plugin/pages/markdown", json!({"md": long, "opts": {"links": {"План": "#pages:main/План"}}}))["value"].as_str().unwrap().to_string();
        assert!(html.starts_with("<p><a href=\"#pages:main/План\">План</a> пппп") && html.matches('п').count() == 300_000, "the whole page");
        // How each destination was written, when asked; a page of 1.5 MB (2 MB of text at most) renders whole.
        let both = "[[Plan]] [Plan](Plan) ![[logo.png]]";
        let v = ask("/api/plugin/pages/markdown/links", json!({"md": both, "opts": {"detail": true}}))["value"].clone();
        assert_eq!(v["entries"], json!([{"dest": "Plan", "kind": "wiki", "embed": false}, {"dest": "Plan", "kind": "md", "embed": false}, {"dest": "logo.png", "kind": "wiki", "embed": true}]));
        let big = format!("[[План]] {}", "п".repeat(750_000));
        let html = ask("/api/plugin/pages/markdown", json!({"md": big, "opts": {}}))["value"].as_str().unwrap_or_default().to_string();
        assert_eq!(html.matches('п').count(), 750_000, "a 1.5 MB page, whole");
        // Asked with a GET (the page in its address, as before): refused, nothing rendered.
        let req = Request::builder().uri("echo://localhost/api/plugin/pages/markdown?md=x").body(json!({"md": "x"}).to_string().into_bytes()).unwrap();
        let r = route("/api/plugin/pages/markdown", &req).unwrap();
        assert_eq!(r.status().as_u16(), 405);
        // A plugin that isn't installed and on gets no answer of its own.
        crate::plugins::set_enabled("pages", false).unwrap();
        assert_eq!(ask("/api/plugin/pages/markdown", json!({"md": md})), Value::Null);
    }

    /// The host half's `len` command: how many letters it was sent, its first three, and the files it was handed.
    #[cfg(feature = "js")]
    fn install_counter(root: &Path) {
        let mk = root.join("market");
        let d = mk.join("plugins/counter");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("echo-plugin.json"), json!({"id": "counter", "name": "Counter", "version": "0.1.0", "main": "main.js"}).to_string()).unwrap();
        std::fs::write(d.join("main.js"), "export function apply(ctx) { ctx.command('len', (a, { files }) => [a.text.length, a.text.slice(0, 3), files.map((f) => f.name)]) }").unwrap();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": [{"id": "counter", "source": "./plugins/counter"}]}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        let agreed = crate::plugins::review("counter", Some(&name)).unwrap().uses;
        crate::plugins::install("counter", Some(&name), &agreed).unwrap();
        crate::jshost::sync();
    }

    /// A window's request to `route`: its status and JSON answer (Null when it isn't JSON).
    #[cfg(feature = "js")]
    fn native(method: &str, path: &str, body: Vec<u8>) -> (u16, Value) {
        let req = Request::builder().method(method).uri(format!("echo://localhost{path}")).body(body).unwrap();
        let r = route(&super::super::urldecode(req.uri().path()), &req).unwrap();
        assert_eq!(r.headers().get("Cache-Control").unwrap(), "no-store");
        (r.status().as_u16(), serde_json::from_slice(r.body()).unwrap_or(Value::Null))
    }

    /// The same request to the served window (`window --serve`): raw HTTP over a socket, with or without the page's
    /// cookie and Origin.
    #[cfg(feature = "js")]
    fn served(method: &str, path: &str, body: &[u8], from_page: bool) -> (u16, Value) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = {
            let origin = origin.clone();
            std::thread::spawn(move || {
                let (conn, _) = listener.accept().unwrap();
                super::super::serve_conn(&conn, &origin, "t0k", "echo_serve_test");
            })
        };
        let mut c = std::net::TcpStream::connect(origin.trim_start_matches("http://")).unwrap();
        let auth = if from_page { format!("Cookie: echo_serve_test=t0k\r\nOrigin: {origin}\r\n") } else { String::new() };
        write!(c, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n{auth}\r\n", body.len()).unwrap();
        let _ = c.write_all(body);
        let mut out = Vec::new();
        c.read_to_end(&mut out).unwrap();
        server.join().unwrap();
        let text = String::from_utf8_lossy(&out);
        let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
        let (head, json) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("Cache-Control: no-store"), "{head}");
        (status, serde_json::from_str(json).unwrap_or(Value::Null))
    }

    /// A request of another method that declares a body anyway gets its answer, not a reset connection: the served
    /// window reads what was declared (unused) before it closes, however late it arrives.
    #[cfg(feature = "js")]
    #[test]
    fn a_served_get_with_a_body_is_answered_not_reset() {
        let (_env, _root) = crate::paths::testenv::folders("window-get-body");
        assert_eq!(served("GET", "/api/plugin/counter/call/len", &vec![b'x'; 1 << 20], true).0, 405);
    }

    #[cfg(feature = "js")]
    #[test]
    fn a_window_halfs_call_sends_its_arguments_in_a_post_body_of_up_to_4_mb_in_both_windows() {
        let (_env, root) = crate::paths::testenv::folders("window-call-body");
        install_counter(&root);
        // 1 MB of Cyrillic (a million letters, 2 MB as UTF-8, ~6 MB in an address): the whole of it reaches the command.
        let text = "ж".repeat(1 << 20);
        let body = json!({"args": {"text": text}, "files": []}).to_string().into_bytes();
        let want = json!({"value": [1 << 20, "жжж", []]});
        let call = |b: &[u8]| (0..100).map(|_| native("POST", "/api/plugin/counter/call/len", b.to_vec())).find(|r| {
            let loading = r.1["error"].as_str().is_some_and(|e| e.contains("no command") || e.contains("isn't loaded"));
            if loading { std::thread::sleep(std::time::Duration::from_millis(50)) }
            !loading
        }).unwrap();
        assert_eq!(call(&body), (200, want.clone()), "the native window");
        assert_eq!(served("POST", "/api/plugin/counter/call/len", &body, true), (200, want), "the served window, from its page");
        // A file handed to it (#684) goes by its handle in the body, as before.
        let f = root.join("Kickoff.md");
        std::fs::write(&f, "# Kickoff").unwrap();
        let h = crate::jshost::files::make("counter", &f).unwrap();
        let with_file = json!({"args": {"text": "ok"}, "files": [h["file"]]}).to_string().into_bytes();
        assert_eq!(call(&with_file), (200, json!({"value": [2, "ok", ["Kickoff.md"]]})));
        assert_eq!(served("POST", "/api/plugin/counter/call/len", &with_file, true), (200, json!({"value": [2, "ok", ["Kickoff.md"]]})));
        // Over 4 MB: refused with the reason, the command never run.
        let big = json!({"args": {"text": "ж".repeat(2_200_000)}}).to_string().into_bytes();
        assert!(big.len() > BODY_MAX);
        assert_eq!(native("POST", "/api/plugin/counter/call/len", big.clone()), (413, json!({"error": TOO_MUCH})));
        assert_eq!(served("POST", "/api/plugin/counter/call/len", &big, true), (413, json!({"error": TOO_MUCH})));
        // A body that isn't a JSON object (cut short, not UTF-8, empty): refused, the command never run.
        for bad in [&b"{\"args\": {\"text\": \"cut"[..], &[0xff, 0xfe, b'{'], b"", b"[1]"] {
            assert_eq!(native("POST", "/api/plugin/counter/call/len", bad.to_vec()).0, 400, "{:?}", String::from_utf8_lossy(bad));
        }
        // A GET — its body ignored, its address's arguments too: refused.
        let get = json!({"args": {"text": "x"}}).to_string().into_bytes();
        assert_eq!(native("GET", "/api/plugin/counter/call/len?args=%7B%22text%22%3A%22x%22%7D", get.clone()).0, 405);
        assert_eq!(served("GET", "/api/plugin/counter/call/len?args=%7B%22text%22%3A%22x%22%7D", &get, true).0, 405);
        // The served window takes a call only from its own page (the cookie and the Origin), as its IPC.
        assert_eq!(served("POST", "/api/plugin/counter/call/len", &with_file, false), (403, json!({"error": "refused"})));
        // A plugin that isn't installed, or is switched off: refused.
        assert!(native("POST", "/api/plugin/nobody/call/len", get.clone()).1["error"].is_string());
        crate::plugins::set_enabled("counter", false).unwrap();
        assert!(native("POST", "/api/plugin/counter/call/len", get.clone()).1["error"].is_string());
        assert!(served("POST", "/api/plugin/counter/call/len", &get, true).1["error"].is_string());
    }

    #[cfg(feature = "js")]
    #[test]
    fn files_dropped_go_as_handles_to_the_plugin_whose_view_listens_and_else_stay_echos() {
        let (_env, root) = crate::paths::testenv::folders("window-drops");
        let mk = root.join("market");
        let d = mk.join("plugins/ingest");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("echo-plugin.json"), json!({"id": "ingest", "name": "Ingest", "version": "0.1.0"}).to_string()).unwrap();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": [{"id": "ingest", "source": "./plugins/ingest"}]}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        let agreed = crate::plugins::review("ingest", Some(&name)).unwrap().uses;
        crate::plugins::install("ingest", Some(&name), &agreed).unwrap();
        let f = root.join("Kickoff notes.md");
        std::fs::write(&f, "# Kickoff").unwrap();
        let page = |v: Value| handle(&v).unwrap().reply;
        // No plugin view listening (or one that isn't installed): Echo's own drop, nothing made.
        for id in [Value::Null, json!("nobody")] {
            page(json!({"cmd": "plugin_drops", "id": id}));
            assert!(!drops_wanted() && !dropped(std::slice::from_ref(&f)));
            assert_eq!(page(json!({"cmd": "plugin_dropped"})), None);
        }
        // Its view shown and listening: the files become its handles; the page gets names and handles, never paths.
        page(json!({"cmd": "plugin_drops", "id": "ingest"}));
        assert!(drops_wanted() && dropped(&[f.clone(), root.join("gone.md")]));
        let r = page(json!({"cmd": "plugin_dropped"})).unwrap();
        assert_eq!((&r["fn"], &r["args"][0], &r["args"][1][0]["name"]), (&json!("pluginDrop"), &json!("ingest"), &json!("Kickoff notes.md")), "{r}");
        let js = r.to_string();
        assert!(!js.contains(root.to_str().unwrap()) && !js.contains("gone.md"), "{js}");
        let file = &r["args"][1];
        assert!(crate::jshost::files::own_list("ingest", file.as_array().unwrap()).is_ok());
        assert!(crate::jshost::files::own_list("other", file.as_array().unwrap()).is_err(), "its own only");
        assert_eq!(page(json!({"cmd": "plugin_dropped"})), None, "taken once");
        page(json!({"cmd": "plugin_drops", "id": null}));
    }

    #[cfg(feature = "js")]
    #[test]
    fn a_plugin_gets_the_microphone_only_as_its_sheet_said_one_grant_an_opening_and_never_while_echo_records() {
        let (_env, root) = crate::paths::testenv::folders("window-mic");
        let mk = root.join("market");
        let mut listed = vec![];
        for (id, name, uses) in [("voice", "Acme voice", json!({"microphone": {}})), ("talk", "Globex talk", json!({"microphone": {}})), ("plain", "Plain", json!({}))] {
            let d = mk.join("plugins").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("echo-plugin.json"), json!({"id": id, "name": name, "version": "0.1.0", "uses": uses}).to_string()).unwrap();
            listed.push(json!({"id": id, "source": format!("./plugins/{id}")}));
        }
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": listed}).to_string()).unwrap();
        let market = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&market).unwrap();
        for id in ["voice", "talk", "plain"] {
            let agreed = crate::plugins::review(id, Some(&market)).unwrap().uses;
            crate::plugins::install(id, Some(&market), &agreed).unwrap();
        }
        let ask = |id: &str| native("POST", &format!("/api/plugin/{id}/microphone"), b"{}".to_vec()).1;
        let close = |id: Value| handle(&json!({"cmd": "plugin_mic", "id": id})).unwrap();
        // Only a POST, and the served window only from its own page.
        assert_eq!(native("GET", "/api/plugin/voice/microphone", vec![]).0, 405);
        assert_eq!(served("POST", "/api/plugin/voice/microphone", b"{}", false).0, 403);
        assert!(mic_holder().is_none());
        // Nothing open: the webview's ask is refused.
        assert!(!mic_grant() && mic_holder().is_none());
        // A plugin whose sheet didn't name it, or one not installed: refused, nothing held.
        assert!(ask("plain")["error"].as_str().unwrap().contains("didn't ask for the microphone"));
        assert!(ask("nobody")["error"].as_str().unwrap().contains("isn't on"));
        assert!(mic_holder().is_none() && !mic_grant());
        // Its sheet named it: its name for the sign; the webview granted once for this opening, then refused.
        assert_eq!(ask("voice"), json!({"value": "Acme voice"}));
        assert_eq!(mic_holder().as_deref(), Some("Acme voice"));
        assert!(mic_grant() && !mic_grant(), "one grant an opening");
        // The webview's reset is owed from the grant on, but never taken while the plugin holds the microphone.
        assert!(!mic_reset_due() && !mic_reset_due());
        // Another plugin while it is held: refused; its close doesn't take the first one's.
        assert_eq!(ask("talk")["error"], "Acme voice has the microphone now");
        close(json!("talk"));
        assert_eq!(mic_holder().as_deref(), Some("Acme voice"));
        // Closed: nothing held, nothing granted; the reset is due once, whatever the capture state, then not again.
        close(json!("voice"));
        assert!(mic_holder().is_none() && !mic_grant());
        assert!(mic_reset_due() && !mic_reset_due(), "one reset a release");
        // A page loaded again closes whatever it had (no id): released, so a reset is owed though no grant was taken.
        ask("talk");
        close(Value::Null);
        assert!(mic_holder().is_none());
        assert!(mic_reset_due() && !mic_reset_due());
        // A release with nothing held owes nothing.
        close(Value::Null);
        assert!(!mic_reset_due());
        // Echo records a call (or a memo): refused, and why.
        std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
        std::fs::write(crate::paths::state_dir().join("watch.json"), json!({"pid": std::process::id(), "heartbeat": chrono::Utc::now().to_rfc3339(), "app": "teams",
            "in_call": true, "armed": false, "recording": root.join("calls/2026-11-17_100000_acme").display().to_string()}).to_string()).unwrap();
        assert_eq!(ask("voice")["error"], MIC_RECORDING);
        assert!(mic_holder().is_none() && !mic_grant());
        std::fs::remove_file(crate::paths::state_dir().join("watch.json")).unwrap();
        // Switched off: refused.
        crate::plugins::set_enabled("voice", false).unwrap();
        assert!(ask("voice")["error"].as_str().unwrap().contains("isn't on"));
        assert!(mic_holder().is_none());
    }

    #[cfg(feature = "js")]
    #[test]
    fn a_plugin_shows_in_the_file_manager_only_what_is_in_a_folder_the_user_gave_it_and_test_data_only_logs_it() {
        let (_env, root) = crate::paths::testenv::folders("window-plugin-reveal");
        let log = root.join("open.log");
        // Only ever set here, never unset: a test process opens nothing either way.
        std::env::set_var("ECHOCTL_TEST_OPEN_LOG_ONLY", "1");
        std::env::set_var("ECHOCTL_TEST_OPEN_LOG", &log);
        let vault = root.join("Acme Vault");
        std::fs::create_dir_all(vault.join("Projects/Q3")).unwrap();
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::write(vault.join("Projects/Q3/Plan, v2.md"), "# Plan").unwrap();
        std::fs::write(vault.join(".obsidian/app.json"), "{}").unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.md"), "x").unwrap();
        let mk = root.join("market");
        for (id, uses) in [("notes", json!({"folders": {"what": "vaults"}})), ("plain", json!({})), ("other", json!({"folders": {"what": "vaults"}}))] {
            let d = mk.join("plugins").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("echo-plugin.json"), json!({"id": id, "name": id, "version": "0.1.0", "uses": uses}).to_string()).unwrap();
        }
        let list: Vec<Value> = ["notes", "plain", "other"].iter().map(|id| json!({"id": id, "source": format!("./plugins/{id}")})).collect();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": list}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        for id in ["notes", "plain", "other"] {
            let agreed = crate::plugins::review(id, Some(&name)).unwrap().uses;
            crate::plugins::install(id, Some(&name), &agreed).unwrap();
        }
        // `other` was given another folder, not the vault; `plain` the vault, though it never asked for folders.
        crate::grants::grant("notes", &vault).unwrap();
        crate::grants::grant("plain", &vault).unwrap();
        crate::grants::grant("other", &outside).unwrap();
        let real = dunce::canonicalize(&vault).unwrap();
        let ask = |id: &str, root: &Path, path: &str| native("POST", &format!("/api/plugin/{id}/reveal"), json!({"root": root.display().to_string(), "path": path}).to_string().into_bytes()).1;
        let logged = || std::fs::read_to_string(&log).unwrap_or_default();

        // A file, a folder, the granted folder itself and a hidden file in it (shown, as it may be read): each logged as
        // it would open, by its real path — nothing opened.
        let at = |p: &str| p.split('/').filter(|s| !s.is_empty()).fold(real.clone(), |f, s| f.join(s));
        for path in ["Projects/Q3/Plan, v2.md", "Projects", "", ".obsidian/app.json"] {
            let shown = at(path).display().to_string();
            assert_eq!(ask("notes", &vault, path), json!({"value": true}), "{path}");
            assert!(logged().ends_with(&format!("reveal {shown}\n")), "{path}: {}", logged());
            // As Finder or Explorer gets it: `open -R <path>`, `explorer.exe /select,"<path>"`.
            let want = if cfg!(windows) { vec![format!("/select,\"{shown}\"")] } else { vec!["-R".to_string(), shown.clone()] };
            assert_eq!(crate::app::reveal_command(&shown, cfg!(windows)).unwrap().1, want, "{path}");
        }
        let before = logged();
        // Out of the folder, absolute, not there; a link out of it; a folder it wasn't given; a plugin that didn't ask
        // for folders; one switched off; one not installed: refused, nothing logged.
        let refused = |id: &str, root: &Path, path: &str, why: &str| {
            let v = ask(id, root, path);
            assert!(v["error"].as_str().is_some_and(|e| e.contains(why)), "{id} {path}: {v}");
        };
        refused("notes", &vault, "../outside/secret.md", "isn't a path inside");
        refused("notes", &vault, &outside.join("secret.md").display().to_string(), "isn't a path inside");
        refused("notes", &vault, "Projects/none.md", "isn't there");
        refused("notes", &outside, "secret.md", "isn't one of the folders you gave");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.md"), vault.join("Projects/link.md")).unwrap();
            refused("notes", &vault, "Projects/link.md", "leads outside");
            std::os::unix::fs::symlink(&outside, vault.join("Projects/out")).unwrap();
            refused("notes", &vault, "Projects/out", "leads outside");
            std::os::unix::fs::symlink(vault.join("gone.md"), vault.join("Projects/dangling.md")).unwrap();
            refused("notes", &vault, "Projects/dangling.md", "isn't there");
        }
        refused("other", &vault, "Projects", "isn't one of the folders you gave");
        refused("plain", &vault, "Projects", "didn't ask for folders");
        refused("nobody", &vault, "Projects", "isn't installed and on");
        crate::plugins::set_enabled("notes", false).unwrap();
        refused("notes", &vault, "Projects", "isn't installed and on");
        assert_eq!(logged(), before, "nothing refused was logged");
        // Only by POST, a JSON object.
        assert_eq!(native("GET", "/api/plugin/notes/reveal", vec![]).0, 405);
        assert_eq!(native("POST", "/api/plugin/notes/reveal", b"[1]".to_vec()).0, 400);
    }

    #[test]
    fn a_plugins_window_half_adds_and_removes_a_skill_in_your_claude_code_by_post_only() {
        let (_env, root) = crate::paths::testenv::folders("window-plugin-claude-skill");
        let mk = root.join("market");
        let d = mk.join("plugins/twin");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("echo-plugin.json"), json!({"id": "twin", "name": "Twin", "version": "0.1.0", "uses": {"skills": true}}).to_string()).unwrap();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": [{"id": "twin", "source": "./plugins/twin"}]}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        let agreed = crate::plugins::review("twin", Some(&name)).unwrap().uses;
        crate::plugins::install("twin", Some(&name), &agreed).unwrap();
        let skill = root.join("user/.claude/skills/acme-notes/SKILL.md");
        let post = |what: &str, body: Value| native("POST", &format!("/api/plugin/twin/{what}"), body.to_string().into_bytes()).1;
        assert_eq!(post("install-skill", json!({"name": "acme-notes", "md": "Notes."})), json!({"value": true}));
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "Notes.");
        assert!(post("install-skill", json!({"name": "Acme", "md": "x"}))["error"].as_str().is_some_and(|e| e.contains("a skill's name")));
        assert_eq!(post("remove-skill", json!({"name": "acme-notes"})), json!({"value": true}));
        assert!(!skill.exists());
        assert!(post("remove-skill", json!({"name": "acme-notes"}))["error"].as_str().is_some_and(|e| e.contains("isn't a skill Twin added")));
        // Only by POST, a JSON object.
        assert_eq!(native("GET", "/api/plugin/twin/install-skill", vec![]).0, 405);
        assert_eq!(native("POST", "/api/plugin/twin/remove-skill", b"[1]".to_vec()).0, 400);
        crate::plugins::remove("twin", false).unwrap();
    }

    #[test]
    fn the_window_gets_media_from_a_plugins_store_and_nothing_else() {
        let (_env, _root) = crate::paths::testenv::folders("window-store");
        let store = crate::plugins::data_dir("hello");
        std::fs::create_dir_all(store.join("audio")).unwrap();
        std::fs::write(store.join("audio/a.mp3"), [0xff, 0xfb, 0x90]).unwrap();
        std::fs::write(store.join("pic.JPG"), [0xff, 0xd8]).unwrap();
        std::fs::write(store.join("settings.json"), "{}").unwrap();
        std::fs::write(store.join("notes.txt"), "x").unwrap();
        std::fs::write(store.join("page.svg"), "<svg/>").unwrap();
        let got = |rel: &str| {
            let r = store_file("hello", rel);
            (r.status().as_u16(), r.headers().get(CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default(), r.body().to_vec())
        };
        assert_eq!(got("audio/a.mp3"), (200, "audio/mpeg".to_string(), vec![0xff, 0xfb, 0x90]));
        assert_eq!(got("pic.JPG"), (200, "image/jpeg".to_string(), vec![0xff, 0xd8]), "the kind is read from the name in any case");
        // Only audio and pictures: the store's settings, notes and a page that could carry script stay in.
        for kept in ["settings.json", "notes.txt", "page.svg"] {
            assert_eq!(got(kept).0, 404, "{kept}");
        }
        // Not there, outside the store, or a Windows device name.
        for no in ["audio/none.mp3", "audio", "../x.mp3", "audio/../../x.png", "/etc/x.mp3", "NUL.mp3", "audio/CON.mp3"] {
            assert_eq!(got(no).0, 404, "{no}");
        }
        // A link inside the store that leads out of it isn't followed.
        #[cfg(unix)]
        {
            let out = store.parent().unwrap().join("outside.mp3");
            std::fs::write(&out, "secret").unwrap();
            std::os::unix::fs::symlink(&out, store.join("audio/link.mp3")).unwrap();
            assert_eq!(got("audio/link.mp3").0, 404);
        }
    }

    #[test]
    #[cfg(feature = "js")]
    fn a_plugin_opens_the_browser_panel_only_with_uses_browser_and_only_its_own_folders_files() {
        let (_env, root) = crate::paths::testenv::folders("window-plugin-browser");
        let pages = root.join("Acme pages");
        std::fs::create_dir_all(&pages).unwrap();
        std::fs::write(pages.join("plan.html"), "<h1>Plan</h1>").unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.html"), "x").unwrap();
        let mk = root.join("market");
        for (id, uses) in [("decks", json!({"browser": {}, "folders": {"what": "decks"}})), ("plain", json!({"folders": {"what": "decks"}}))] {
            let d = mk.join("plugins").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("echo-plugin.json"), json!({"id": id, "name": id, "version": "0.1.0", "uses": uses}).to_string()).unwrap();
        }
        let list: Vec<Value> = ["decks", "plain"].iter().map(|id| json!({"id": id, "source": format!("./plugins/{id}")})).collect();
        std::fs::write(mk.join("echo-marketplace.json"), json!({"name": "t", "plugins": list}).to_string()).unwrap();
        let name = crate::plugins::market_add(mk.to_str().unwrap(), Some("t")).unwrap();
        crate::plugins::refresh(&name).unwrap();
        for id in ["decks", "plain"] {
            let agreed = crate::plugins::review(id, Some(&name)).unwrap().uses;
            crate::plugins::install(id, Some(&name), &agreed).unwrap();
            crate::grants::grant(id, &pages).unwrap();
        }
        let real = dunce::canonicalize(&pages).unwrap();
        let ask = |id: &str, body: Value| native("POST", &format!("/api/plugin/{id}/browser"), body.to_string().into_bytes()).1;
        let opened = ask("decks", json!({"root": real.display().to_string(), "path": "plan.html"}));
        assert!(opened["value"].as_str().is_some_and(|u| u.starts_with("echo-file://") && u.ends_with("/plan.html")), "{opened}");
        assert_eq!(ask("decks", json!({"url": "https://acme.example/plan"}))["value"], "https://acme.example/plan");
        assert!(ask("decks", json!({"url": "file:///etc/hosts"}))["error"].as_str().is_some_and(|e| e.contains("web address")));
        assert!(ask("decks", json!({"root": real.display().to_string(), "path": "../outside/secret.html"}))["error"].is_string());
        assert!(ask("decks", json!({"root": outside.display().to_string(), "path": "secret.html"}))["error"].is_string());
        let refused = ask("plain", json!({"url": "https://acme.example/plan"}));
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("didn't ask for the Browser panel")), "{refused}");
    }
}
