//! The Browser panel: a live web view of its own over the window's right panel — web pages as the computer reaches
//! them, and local pages from the folders the user gave Echo (open threads' folders, folders given to plugins) through
//! `echo-file://<root>/<path>`, one origin per folder. It is not Echo's page: no `echo://`, no IPC, a website data
//! store of its own. The page places it (`browser_place`, the panel's rectangle) and hides it when anything covers it.

use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, PermissionResponse, Rect};

/// The Browser panel's website data (cookies, storage, sign-ins): one store per Echo config folder, so a test's Echo
/// never shares the user's.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn store_id(config: &Path) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, seed) in [0xcbf29ce484222325u64, 0x84222325cbf29ce4].into_iter().enumerate() {
        let mut h = seed;
        for b in config.to_string_lossy().as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        out[i * 8..i * 8 + 8].copy_from_slice(&h.to_le_bytes());
    }
    out
}

/// The scheme local pages are served under.
pub const SCHEME: &str = "echo-file";

/// The folders a local page may come from, canonical: the open threads' folders and the folders given to plugins.
pub fn roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    let threads = crate::projects::list().into_iter().filter(|p| !p.stage.closed()).flat_map(|p| p.sources.into_iter().filter(|s| s.kind == "folder").map(|s| PathBuf::from(s.id)));
    for d in threads.chain(crate::grants::all_folders()) {
        if let Ok(d) = dunce::canonicalize(&d) {
            if d.is_dir() && !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

/// A random word of this Echo's, made once (`<config dir>/browser-salt`): folder names in addresses can't be guessed
/// from a folder's path, so a web page can't name a local file to load it.
fn salt() -> String {
    let f = paths::config_dir().join("browser-salt");
    if let Ok(s) = std::fs::read_to_string(&f) {
        if s.trim().len() >= 16 {
            return s.trim().to_string();
        }
    }
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let s: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let _ = std::fs::create_dir_all(paths::config_dir());
    let _ = paths::write_atomic(&f, s.as_bytes());
    s
}

/// A folder's name in its pages' addresses: stable, its own origin, and not guessable from its path.
fn root_id(dir: &Path) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in salt().as_bytes().iter().chain(dir.to_string_lossy().as_bytes()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("f{:012x}", h & 0xffff_ffff_ffff)
}

/// Where a folder's pages start (WebView2 maps a custom scheme to `http://<scheme>.localhost`).
fn base(id: &str) -> String {
    if cfg!(windows) {
        format!("http://{SCHEME}.localhost/{id}/")
    } else {
        format!("{SCHEME}://{id}/")
    }
}

/// What `echoctl browser open` and the tools take: a web address as it is, a file or folder (its `index.html`) inside
/// a folder the user gave Echo as its `echo-file` address. Anything else is refused, saying why.
pub fn target(what: &str) -> anyhow::Result<String> {
    let what = what.trim();
    let lower = what.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if let Some(rest) = lower.strip_prefix(&format!("http://{SCHEME}.localhost/")) {
            return known(what, rest);
        }
        return Ok(what.to_string());
    }
    if let Some(rest) = lower.strip_prefix(&format!("{SCHEME}://")) {
        return known(what, rest);
    }
    anyhow::ensure!(!what.contains("://"), "{what}: the Browser panel opens web addresses (http, https) and files by their path in a folder you gave Echo");
    let path = match what.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(what),
    };
    let mut real = dunce::canonicalize(&path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    if real.is_dir() {
        real = real.join("index.html");
    }
    let roots = roots();
    let root = roots.iter().filter(|r| real.starts_with(r)).max_by_key(|r| r.as_os_str().len()).ok_or_else(|| {
        anyhow::anyhow!("{} isn't in a folder you gave Echo (a thread's folder, or a folder given to a plugin)", path.display())
    })?;
    let rel: Vec<String> = real.strip_prefix(root)?.components().map(|c| urlencode(&c.as_os_str().to_string_lossy())).collect();
    Ok(format!("{}{}", base(&root_id(root)), rel.join("/")))
}

/// A local page's own address (`rest`: after the scheme), kept when its folder is still one the user gave Echo.
fn known(url: &str, rest: &str) -> anyhow::Result<String> {
    let id = rest.split('/').next().unwrap_or("");
    anyhow::ensure!(roots().iter().any(|r| root_id(r) == id), "this page's folder isn't given to Echo any more");
    Ok(url.to_string())
}

/// An address on this computer itself (its own services: a model server, Echo's tools): the panel never goes there.
fn loopback(url: &str) -> bool {
    let Some(rest) = url.split_once("://").map(|(_, r)| r) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    let host = host.trim_end_matches('.');
    host == "localhost" || host.ends_with(".localhost") && !host.starts_with(&format!("{SCHEME}.")) || host.starts_with("127.") || host == "0.0.0.0" || host == "0"
        || host == "::1" || host == "::" || host.starts_with("::ffff:127.") || host.starts_with("::ffff:7f")
}

/// An address's scheme, host and port (`http://localhost:3000`), lowercased, as the view writes it: no user, no
/// default port.
fn origin(url: &str) -> String {
    let l = url.to_ascii_lowercase();
    let Some((scheme, rest)) = l.split_once("://") else { return l };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("");
    let host = match scheme {
        "http" => host.strip_suffix(":80").unwrap_or(host),
        "https" => host.strip_suffix(":443").unwrap_or(host),
        _ => host,
    };
    format!("{scheme}://{host}")
}

/// Whether the panel goes to `url` (lowercased): the web and local pages, never this computer itself — except the one
/// address on it the user typed into the address bar (`typed`: its origin), and that site's own pages.
fn may_go(url: &str, typed: Option<&str>) -> bool {
    let ours = ["https://", "http://", "about:", "blob:", "data:", &format!("{SCHEME}:")].iter().any(|s| url.starts_with(s));
    ours && (!loopback(url) || typed.is_some_and(|t| origin(url) == t))
}

/// The folder and the path inside it an `echo-file` request names.
fn request_place(req: &Request<Vec<u8>>) -> Option<(String, String)> {
    let path = urldecode(req.uri().path());
    if cfg!(windows) {
        let (id, rel) = path.trim_start_matches('/').split_once('/')?;
        Some((id.to_string(), rel.to_string()))
    } else {
        Some((req.uri().host()?.to_string(), path.trim_start_matches('/').to_string()))
    }
}

fn local_mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt" | "md" | "csv") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A local page's policy: its own folder, inline code, and styles, scripts, images and fonts from the web over https;
/// it sends nothing out — no fetch or socket beyond its folder, no form posted elsewhere — and never reaches plain http
/// (the computer's own services) nor Echo's page.
const LOCAL_CSP: &str = "default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob: https:; connect-src 'self'; form-action 'self'; frame-src 'self'";

/// Answer an `echo-file` request: a file inside its folder, nothing else.
pub fn respond(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let no = |code: u16, why: &str| Response::builder().status(code).header(CONTENT_TYPE, "text/plain; charset=utf-8").body(Cow::Owned(why.as_bytes().to_vec())).expect("a response");
    let Some((id, rel)) = request_place(req) else { return no(400, "no such page") };
    let Some(root) = roots().into_iter().find(|r| root_id(r) == id) else { return no(404, "this folder isn't given to Echo any more") };
    let rel = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { rel };
    // Asked by another page — a web page, another folder's — refused: a folder's files are its own pages' alone.
    let own = base(&id);
    let from_elsewhere = ["Origin", "Referer"].iter().filter_map(|h| req.headers().get(*h)?.to_str().ok()).any(|v| v != "null" && !v.starts_with(own.trim_end_matches('/')));
    if from_elsewhere {
        return no(403, "a page from elsewhere can't read this folder");
    }
    // Hidden files (`.git`, `.env`) are never served.
    if rel.split('/').any(|c| c.starts_with('.')) {
        return no(404, "not found");
    }
    let file = match crate::grants::inside(&root, &rel) {
        Ok(f) => f,
        Err(e) => return no(403, &format!("{e:#}")),
    };
    let bytes = match crate::grants::open_regular(&file).and_then(|mut f| {
        let mut b = vec![];
        std::io::Read::read_to_end(&mut f, &mut b)?;
        Ok(b)
    }) {
        Ok(b) => b,
        Err(_) => return no(404, "not found"),
    };
    Response::builder()
        .status(200)
        .header(CONTENT_TYPE, local_mime(&file))
        .header("Content-Security-Policy", LOCAL_CSP)
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(bytes))
        .expect("a response")
}

/// Set in every page before its own scripts: what the page logs and its errors, for `browser_console`; when the user
/// last pressed or typed in it (`isTrusted`: Claude's own events aren't), which pauses Claude's actions.
const INIT_JS: &str = r#"(()=>{const K=Symbol.for('echo.console');if(window[K])return;const log=window[K]=[];let n=0;
const push=(level,args)=>{log.push({n:++n,level,text:args.map(x=>{try{return typeof x==='string'?x:JSON.stringify(x)}catch(e){return String(x)}}).join(' ').slice(0,2000)});if(log.length>500)log.shift()};
for(const l of ['log','info','warn','error','debug']){const o=console[l];console[l]=function(...a){push(l,a);return o.apply(this,a)}}
addEventListener('error',e=>push('pageerror',[e.message+(e.filename?' at '+e.filename+':'+e.lineno:'')]));
addEventListener('unhandledrejection',e=>push('pageerror',['unhandled rejection: '+String(e.reason)]));
addEventListener('load',()=>{try{const s=sessionStorage.getItem('echo.scroll');if(s){sessionStorage.removeItem('echo.scroll');const [x,y]=JSON.parse(s);scrollTo(x,y)}}catch(e){}});
const U=Symbol.for('echo.user');for(const t of ['pointerdown','keydown','wheel'])addEventListener(t,e=>{if(e.isTrusted)window[U]=Date.now()},true)})()"#;

/// The tools' code in the page (`browser_agent.js`).
const AGENT_JS: &str = include_str!("browser_agent.js");

/// How long after the user's own press or key Claude's actions wait for them.
const USER_PAUSE_MS: u64 = 8000;
/// How long Stop keeps Claude out of the browser.
const STOP_SECS: u64 = 120;

/// The panel's view, made on the first page it opens.
#[derive(Default)]
pub struct Browser {
    view: RefCell<Option<WebView>>,
    /// Where the page last placed it, and whether it shows.
    place: Cell<Option<(f64, f64, f64, f64)>>,
    /// The user pressed Stop: Claude's tools are refused until then.
    stopped: Cell<Option<std::time::Instant>>,
    /// A local page shown: its address and the newest change among its folder's files when it was last looked at.
    seen: RefCell<Option<(String, std::time::SystemTime)>>,
    /// The address on this computer the user typed (a dev server): its origin, until anything else opens.
    typed: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

/// A local page's file, from its address (None for a web page, or one whose folder isn't given any more).
fn local_file(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix(&format!("{SCHEME}://")).or_else(|| url.strip_prefix(&format!("http://{SCHEME}.localhost/")))?;
    let rest = rest.split(['?', '#']).next()?;
    let (id, rel) = rest.split_once('/').unwrap_or((rest, ""));
    let root = roots().into_iter().find(|r| root_id(r) == id)?;
    let rel = urldecode(rel);
    let rel = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { rel };
    crate::grants::inside(&root, &rel).ok()
}

/// The newest change to a page's file and what sits beside it (its styles, scripts, images: one level of folders).
fn newest(file: &Path) -> Option<std::time::SystemTime> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut t = mtime(file)?;
    let dir = file.parent()?;
    let mut n = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let inner: Vec<PathBuf> = if p.is_dir() { std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).collect() } else { vec![p] };
        for q in inner {
            n += 1;
            if n > 400 {
                return Some(t);
            }
            let web = q.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).is_some_and(|x| matches!(x.as_str(), "html" | "htm" | "css" | "js" | "mjs" | "json" | "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "woff" | "woff2"));
            if let Some(m) = mtime(&q).filter(|_| web) {
                t = t.max(m);
            }
        }
    }
    Some(t)
}

/// Where a tool's answer goes: `<id>.answer` next to its request (written whole, so the asker never reads half).
pub fn answer(id: &str, v: Result<Value, String>) {
    let v = match v {
        Ok(v) => json!({"ok": v}),
        Err(e) => json!({"error": e}),
    };
    let _ = paths::write_atomic(&requests_dir().join(format!("{id}.answer")), v.to_string().as_bytes());
}

/// The tools' requests and answers: `<data>/.echo/browser/`.
pub fn requests_dir() -> PathBuf {
    paths::home().join(".echo").join("browser")
}

/// The app's side: a thread that hands each new request in `requests_dir` to `give` (its id, the request), oldest
/// first; one older than half a minute is dropped, its asker long gone.
pub fn watch_requests(give: impl Fn(String, Value) + Send + 'static) {
    std::thread::spawn(move || loop {
        let mut reqs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(requests_dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "request"))
            .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        reqs.sort();
        sweep_old();
        for (at, p) in reqs {
            let body = std::fs::read(&p).ok();
            let _ = std::fs::remove_file(&p);
            let fresh = at.elapsed().is_ok_and(|d| d.as_secs() < 30);
            let (Some(id), Some(req)) = (p.file_stem().map(|s| s.to_string_lossy().into_owned()), body.and_then(|b| serde_json::from_slice::<Value>(&b).ok())) else { continue };
            if fresh {
                give(id, req);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    });
}

/// Answers and screenshots no asker took (it gave up), older than 5 minutes, removed; Claude's call log kept to its
/// last half once it passes 1 MB.
fn sweep_old() {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| t.elapsed().as_secs() < 60) {
        return;
    }
    *last = Some(std::time::Instant::now());
    for e in std::fs::read_dir(requests_dir()).into_iter().flatten().flatten() {
        let p = e.path();
        let stale = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 300);
        if stale && p.extension().is_some_and(|x| x == "answer" || x == "png") {
            let _ = std::fs::remove_file(&p);
        }
    }
    let log = requests_dir().join("calls.jsonl");
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1_000_000) {
        if let Ok(t) = std::fs::read_to_string(&log) {
            let lines: Vec<&str> = t.lines().collect();
            let keep = lines[lines.len() / 2..].join("\n") + "\n";
            let _ = paths::write_atomic(&log, keep.as_bytes());
        }
    }
}

/// A screenshot the app answered with: only one of its own, beside the requests.
pub fn shot_file(v: &Value) -> anyhow::Result<PathBuf> {
    let p = PathBuf::from(v["png"].as_str().unwrap_or_default());
    let ok = p.parent() == Some(requests_dir().as_path()) && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("shot-") && n.ends_with(".png"));
    anyhow::ensure!(ok, "Echo's answer named no screenshot of its own");
    Ok(p)
}

/// The asker's side (`echoctl browser`, the `echo_browser` server): send `op` with its `args` to the running app and
/// wait up to `wait` for its answer.
pub fn ask(op: &str, args: Value, wait: std::time::Duration) -> anyhow::Result<Value> {
    ask_as(op, args, wait, false)
}

/// `ask` for a run Echo started in the background (`background`): the app lets it open and read local pages only.
pub fn ask_as(op: &str, args: Value, wait: std::time::Duration, background: bool) -> anyhow::Result<Value> {
    anyhow::ensure!(crate::watch::running_watcher().is_some(), "Echo isn't running: start it (echoctl app start)");
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!("{}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis());
    let dir = requests_dir();
    std::fs::create_dir_all(&dir)?;
    paths::write_atomic(&dir.join(format!("{id}.request")), json!({"op": op, "args": args, "bg": background}).to_string().as_bytes())?;
    let end = std::time::Instant::now() + wait;
    let file = dir.join(format!("{id}.answer"));
    loop {
        if let Ok(b) = std::fs::read(&file) {
            let _ = std::fs::remove_file(&file);
            let v: Value = serde_json::from_slice(&b)?;
            if let Some(e) = v["error"].as_str() {
                anyhow::bail!("{e}");
            }
            return Ok(v["ok"].clone());
        }
        if std::time::Instant::now() > end {
            let _ = std::fs::remove_file(dir.join(format!("{id}.request")));
            anyhow::bail!("Echo didn't answer in {} s", wait.as_secs());
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

/// `browser_wait`: until `text` shows on the page (or its ref is there), at most `ms` (≤ 10 s).
pub fn wait_for(text: Option<&str>, reference: Option<&str>, ms: u64, background: bool) -> anyhow::Result<Value> {
    let ask = |op: &str, args: Value, wait: std::time::Duration| ask_as(op, args, wait, background);
    let ms = ms.min(10_000);
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    if text.is_none() && reference.is_none() {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        return Ok(json!({"done": true}));
    }
    loop {
        let found = match (text, reference) {
            (Some(t), _) => ask("find", json!({"text": t}), std::time::Duration::from_secs(5)).is_ok_and(|v| v["found"] == true),
            (None, Some(r)) => ask("snapshot", json!({}), std::time::Duration::from_secs(5)).is_ok_and(|v| v["page"].as_str().is_some_and(|p| p.contains(&format!("[{r}]")))),
            _ => false,
        };
        if found {
            return Ok(json!({"found": true}));
        }
        if std::time::Instant::now() > end {
            anyhow::bail!("not there after {ms} ms");
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// What a run Echo started in the background may ask: open a local page, and read or look at one.
pub fn background_may(op: &str) -> bool {
    matches!(op, "open" | "snapshot" | "screenshot" | "console" | "find" | "where")
}

/// The tools that act on the page (the user's own use pauses them).
fn acts(op: &str) -> bool {
    matches!(op, "click" | "type" | "select" | "key")
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w.max(1.0), h.max(1.0)).into() }
}

impl Browser {
    /// Open `url` (a `target`), making the view if there is none yet; `typed`: the user typed it into the address bar,
    /// the only way to an address on this computer itself.
    pub fn open(&self, window: &Window, tell: &Rc<dyn Fn(String)>, url: &str, typed: bool) -> anyhow::Result<()> {
        // Windows: one origin for every folder and WebView2's shared profile — not yet.
        anyhow::ensure!(cfg!(target_os = "macos"), "the Browser panel comes to Windows later");
        anyhow::ensure!(typed || !loopback(&url.to_ascii_lowercase()), "an address on this computer opens only when you type it into the Browser panel's address bar");
        *self.typed.lock().unwrap_or_else(|e| e.into_inner()) = (typed && loopback(&url.to_ascii_lowercase())).then(|| origin(url));
        if let Some(v) = self.view.borrow().as_ref() {
            v.load_url(url)?;
            return Ok(());
        }
        let (seen, titled, typed, left) = (tell.clone(), tell.clone(), self.typed.clone(), self.typed.clone());
        // Hidden until the page places it, at a desktop's size so its page lays out (and Claude's tools read it) meanwhile.
        let (x, y, w, h) = self.place.get().unwrap_or((0.0, 0.0, 1280.0, 800.0));
        let builder = WebViewBuilder::new()
            .with_asynchronous_custom_protocol(SCHEME.into(), |_id, req, responder| {
                std::thread::spawn(move || responder.respond(respond(&req)));
            })
            // The web and local pages; anything else (mailto:, another app's scheme) goes to the system.
            .with_navigation_handler(move |url| {
                let l = url.to_ascii_lowercase();
                let ours = may_go(&l, typed.lock().unwrap_or_else(|e| e.into_inner()).as_deref());
                if !ours && ["mailto:", "tel:", "msteams:"].iter().any(|s| l.starts_with(s)) {
                    open_external(&url);
                }
                ours
            })
            // Popups and downloads go to the system browser.
            .with_new_window_req_handler(|url, _| {
                if url.to_ascii_lowercase().starts_with("https://") {
                    open_external(&url);
                }
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|url, _| {
                if url.to_ascii_lowercase().starts_with("https://") {
                    open_external(&url);
                }
                false
            })
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_on_page_load_handler(move |e, url| {
                // The user left the address they typed: the way back to this computer closes, before the next page runs.
                if matches!(e, PageLoadEvent::Started) {
                    let mut t = left.lock().unwrap_or_else(|e| e.into_inner());
                    if t.as_deref().is_some_and(|o| o != origin(&url)) {
                        *t = None;
                    }
                }
                if matches!(e, PageLoadEvent::Finished) {
                    seen(json!({"cmd": "browser_seen", "url": url}).to_string());
                }
            })
            .with_document_title_changed_handler(move |t| titled(json!({"cmd": "browser_seen", "title": t}).to_string()))
            .with_initialization_script(INIT_JS)
            .with_bounds(rect(x, y, w, h))
            .with_visible(self.place.get().is_some())
            .with_devtools(true)
            .with_url(url);
        #[cfg(target_os = "macos")]
        let builder = {
            use wry::WebViewBuilderExtDarwin;
            builder.with_data_store_identifier(store_id(&paths::config_dir()))
        };
        *self.view.borrow_mut() = Some(builder.build_as_child(window)?);
        Ok(())
    }

    /// The page placed the panel (`None`: hidden — the panel closed, or something covers it).
    pub fn place(&self, at: Option<(f64, f64, f64, f64)>) {
        self.place.set(at);
        if let Some(v) = self.view.borrow().as_ref() {
            if let Some((x, y, w, h)) = at {
                let _ = v.set_bounds(rect(x, y, w, h));
            }
            let _ = v.set_visible(at.is_some());
        }
    }

    /// The address the view shows, if it shows one.
    pub fn url(&self) -> Option<String> {
        let view = self.view.borrow();
        let v = view.as_ref()?;
        // wry unwraps the view's address, which WebKit leaves empty while no page has loaded (the first one failed or
        // was refused): read it here instead.
        #[cfg(target_os = "macos")]
        {
            use wry::WebViewExtMacOS;
            // SAFETY: on the main thread, the view alive for the call.
            unsafe { v.webview().URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string())
        }
        #[cfg(not(target_os = "macos"))]
        v.url().ok()
    }

    /// Each tick: a local page whose files changed on disk (Claude rebuilt it) loads again, where the user was.
    pub fn follow_files(&self) {
        let Some(url) = self.url() else { return };
        let Some(now) = local_file(&url).and_then(|f| newest(&f)) else {
            *self.seen.borrow_mut() = None;
            return;
        };
        let changed = matches!(&*self.seen.borrow(), Some((u, t)) if *u == url && *t != now);
        *self.seen.borrow_mut() = Some((url, now));
        if changed {
            self.eval("(()=>{try{sessionStorage.setItem('echo.scroll',JSON.stringify([scrollX,scrollY]))}catch(e){};location.reload()})()");
        }
    }

    /// The user pressed Stop on the "Claude is using the browser" bar.
    pub fn stop(&self) {
        self.stopped.set(Some(std::time::Instant::now() + std::time::Duration::from_secs(STOP_SECS)));
    }

    /// Whether the view shows a local page now (a background run reads nothing else).
    pub fn shows_local(&self) -> bool {
        self.url().is_some_and(|u| local_file(&u).is_some())
    }

    /// Run one of Claude's tools (`op`, its `args`) on the view; `done` gets its answer — now, or from the page.
    pub fn tool(&self, op: &str, args: &Value, done: impl FnOnce(Result<Value, String>) + Send + 'static) {
        if self.stopped.get().is_some_and(|t| std::time::Instant::now() < t) {
            return done(Err("the user pressed Stop in the Browser panel: leave the browser to them, and ask before using it again".into()));
        }
        let view = self.view.borrow();
        let Some(v) = view.as_ref() else {
            return done(Err("nothing is open in the Browser panel: open a page first (browser_open)".into()));
        };
        if self.url().is_none() {
            return done(Err("the page in the Browser panel didn't load (no such address, no network, a certificate the computer doesn't trust, or a sign-in it asks for): open another".into()));
        }
        match op {
            "back" | "forward" | "reload" => {
                let js = match op { "back" => "history.back()", "forward" => "history.forward()", _ => "location.reload()" };
                let _ = v.evaluate_script(js);
                return done(Ok(json!({"done": true})));
            }
            "screenshot" => return screenshot(v, done),
            _ => {}
        }
        let pause = if acts(op) { USER_PAUSE_MS } else { 0 };
        let js = format!(
            "(()=>{{try{{const u=window[Symbol.for('echo.user')]||0;if({pause}&&Date.now()-u<{pause})throw new Error('the user is using the browser right now: wait for them, or ask');return {{ok:({AGENT_JS})({op},{args})}}}}catch(e){{return {{error:String(e&&e.message||e)}}}}}})()",
            op = json!(op),
            args = args,
        );
        let done = std::sync::Mutex::new(Some(done));
        let r = v.evaluate_script_with_callback(&js, move |out| {
            let Some(done) = done.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
            let v: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
            done(match (&v["ok"], v["error"].as_str()) {
                (_, Some(e)) => Err(e.to_string()),
                (Value::Null, None) => Err("the page didn't answer (it may be loading): try again".into()),
                (ok, None) => Ok(ok.clone()),
            })
        });
        if let Err(e) = r {
            eprintln!("browser: {e}");
        }
    }

    pub fn back(&self) {
        self.eval("history.back()");
    }
    pub fn forward(&self) {
        self.eval("history.forward()");
    }
    pub fn reload(&self) {
        self.eval("location.reload()");
    }

    fn eval(&self, js: &str) {
        if let Some(v) = self.view.borrow().as_ref() {
            let _ = v.evaluate_script(js);
        }
    }
}

/// A picture of what the view shows now, as a PNG file next to the requests.
#[cfg(target_os = "macos")]
fn screenshot(v: &WebView, done: impl FnOnce(Result<Value, String>) + Send + 'static) {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError};
    use wry::WebViewExtMacOS;
    let done = std::sync::Mutex::new(Some(done));
    let block = block2::RcBlock::new(move |img: *mut NSImage, err: *mut NSError| {
        let Some(done) = done.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        // SAFETY: WebKit hands either an image or an error, alive for the call.
        let png = unsafe { img.as_ref() }.and_then(|i| i.TIFFRepresentation()).and_then(|t| NSBitmapImageRep::imageRepWithData(&t)).and_then(|rep| unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        });
        let Some(png) = png else {
            let why = unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "no picture".into());
            return done(Err(format!("the screenshot couldn't be taken: {why}")));
        };
        let file = requests_dir().join(format!("shot-{}.png", std::process::id() as u128 * 1_000_000 + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() % 1_000_000)));
        done(paths::write_atomic(&file, &png.to_vec()).map(|_| json!({"png": file})).map_err(|e| e.to_string()))
    });
    // SAFETY: on the main thread, the view alive for the call; the block keeps what it needs.
    unsafe { v.webview().takeSnapshotWithConfiguration_completionHandler(None, &block) };
}

#[cfg(not(target_os = "macos"))]
fn screenshot(_v: &WebView, done: impl FnOnce(Result<Value, String>) + Send + 'static) {
    done(Err("screenshots of the Browser panel come on Windows later".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_call_log_is_trimmed_on_whole_lines_whatever_their_letters() {
        let (_env, _root) = crate::paths::testenv::folders("browser-trim");
        std::fs::create_dir_all(requests_dir()).unwrap();
        let line = "{\"outcome\":\"сторінка не відповіла — ✓\"}\n";
        std::fs::write(requests_dir().join("calls.jsonl"), line.repeat(1_000_000 / line.len() + 10)).unwrap();
        sweep_old();
        let t = std::fs::read_to_string(requests_dir().join("calls.jsonl")).unwrap();
        assert!(t.len() < 1_000_000 && t.lines().all(|l| l == line.trim_end()));
    }

    #[test]
    fn a_folder_is_named_the_same_each_time_and_two_folders_differently() {
        let (_env, _root) = crate::paths::testenv::folders("browser-ids");
        assert_eq!(root_id(Path::new("/a/b")), root_id(Path::new("/a/b")));
        assert_ne!(root_id(Path::new("/a/b")), root_id(Path::new("/a/c")));
    }

    #[test]
    fn each_config_folder_has_a_browser_store_of_its_own() {
        assert_eq!(store_id(Path::new("/a/config")), store_id(Path::new("/a/config")));
        assert_ne!(store_id(Path::new("/a/config")), store_id(Path::new("/tmp/test/config")));
    }

    #[test]
    fn the_panel_goes_to_this_computer_only_at_the_address_the_user_typed_and_its_own_pages() {
        assert!(!may_go("http://localhost:3000/", None));
        let typed = origin("http://LocalHost:3000/app?x=1");
        assert_eq!(typed, "http://localhost:3000");
        assert!(may_go("http://localhost:3000/other#a", Some(&typed)));
        assert!(!may_go("http://localhost:11434/api/tags", Some(&typed)));
        assert!(!may_go("http://127.0.0.1:3000/", Some(&typed)));
        assert!(may_go("https://acme.example/", Some(&typed)));
        assert_eq!(origin("http://u@localhost:80/x"), "http://localhost");
        assert!(!may_go("file:///etc/hosts", Some(&typed)));
    }

    #[test]
    fn the_computers_own_addresses_are_loopback_and_the_web_and_local_pages_are_not() {
        for u in ["http://localhost:11434/api", "http://127.0.0.1:8080", "https://[::1]:3000/", "http://0.0.0.0/", "http://x@127.0.0.1/", "http://a.localhost/", "http://localhost.:11434/", "http://[::ffff:7f00:1]/", "http://[::]:8000/"] {
            assert!(loopback(u), "{u}");
        }
        for u in ["https://acme.example/", "http://intranet.acme.example/", "echo-file://f1/plan.html", "http://echo-file.localhost/f1/a.html"] {
            assert!(!loopback(u), "{u}");
        }
    }

    #[test]
    fn a_screenshot_is_taken_only_from_echos_own_folder() {
        let (_env, _root) = crate::paths::testenv::folders("browser-shot");
        let own = requests_dir().join("shot-1.png");
        assert_eq!(shot_file(&json!({"png": own})).unwrap(), own);
        assert!(shot_file(&json!({"png": "/etc/hosts"})).is_err());
        assert!(shot_file(&json!({"png": requests_dir().join("calls.jsonl")})).is_err());
    }

    #[test]
    fn a_folder_serves_its_own_pages_files_but_no_hidden_file_and_nothing_to_another_page() {
        let (_env, root) = crate::paths::testenv::folders("browser-serve");
        let pages = root.join("Acme pages");
        std::fs::create_dir_all(pages.join(".git")).unwrap();
        std::fs::write(pages.join("plan.html"), "<h1>Plan</h1>").unwrap();
        std::fs::write(pages.join(".env"), "KEY=x").unwrap();
        std::fs::write(pages.join(".git/config"), "x").unwrap();
        crate::grants::grant("acme-test", &pages).unwrap();
        let url = target(&pages.join("plan.html").to_string_lossy()).unwrap();
        let get = |u: &str, from: Option<&str>| {
            let mut b = Request::builder().uri(u);
            if let Some(f) = from {
                b = b.header("Origin", f);
            }
            respond(&b.body(vec![]).unwrap()).status().as_u16()
        };
        let own = url.trim_end_matches("plan.html");
        assert_eq!(get(&url, None), 200, "opened by the user or Echo");
        assert_eq!(get(&url, Some(own.trim_end_matches('/'))), 200, "its own pages");
        assert_eq!(get(&url, Some("https://acme.example")), 403, "a web page");
        assert_eq!(get(&url, Some(&format!("{SCHEME}://f000000000000"))), 403, "another folder");
        assert_eq!(get(&format!("{own}.env"), None), 404);
        assert_eq!(get(&format!("{own}.git/config"), None), 404);
    }

    #[test]
    fn a_web_address_is_opened_as_it_is() {
        assert_eq!(target("https://acme.example/plan").unwrap(), "https://acme.example/plan");
    }

    #[test]
    fn an_address_of_another_kind_is_refused_as_such_not_as_a_missing_file() {
        for u in ["ftp://ftp.acme.example/", "file:///etc/hosts"] {
            assert!(format!("{}", target(u).unwrap_err()).contains("web addresses (http, https)"), "{u}");
        }
    }
}
