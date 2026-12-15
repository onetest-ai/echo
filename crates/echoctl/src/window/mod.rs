//! The Echo window: calls (notes, transcript, chat, frames, actions), today's meetings and
//! settings, in the system webview (WKWebView on macOS, WebView2 on Windows) on the tray's own
//! tao event loop.
//!
//! Everything the page shows comes through the `echo://` custom protocol — no web server, no open
//! port: `/` and `/assets/*` are compiled in, `/api/*` is JSON built from the call files,
//! `/file/<call>/frames/<image>` serves frame images after a path check (a call folder under the
//! data folder, `frames/` inside it, no `..`), and `/minutes/<call>` the call's minutes page,
//! rendered fresh (the Minutes tab shows it in a sandboxed frame, under the page's own CSP).
//! Actions (mark done, delete, record, …) come back as IPC messages — only from the window's own
//! page, never from a frame inside it — and run through the same functions the CLI and the tray use.

#[cfg(windows)]
use crate::app::NoWindow;
use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event_loop::EventLoopWindowTarget;
use tao::window::{Window, WindowBuilder};
use wry::http::{header::CONTENT_TYPE, Request, Response};
use wry::{WebView, WebViewBuilder};

use crate::{calls, paths, watch};

mod activity;
mod assets;
mod backup;
pub(crate) mod browser;
pub(crate) mod browser_mcp;
mod call;
mod calendar;
mod export;
mod settings;
mod threads;
mod today;
mod plugins;
pub(crate) mod terminals;
#[cfg(feature = "intake")]
mod intake;
#[cfg(feature = "intake")]
mod search;

use self::call::act;
pub use self::settings::settings_action;
pub(crate) use self::terminals::copy_to_clipboard;

/// Where the page lives: WebView2 maps custom schemes to `http://<scheme>.localhost`.
pub fn base_url() -> &'static str {
    if cfg!(windows) {
        "http://echo.localhost/"
    } else {
        "echo://localhost/"
    }
}

/// An open Echo window. Dropping it closes the window.
pub struct EchoWindow {
    pub window: Window,
    pub webview: WebView,
    /// The Browser panel's own view (`browser`), and how it tells the page where it is.
    pub browser: browser::Browser,
    tell: std::rc::Rc<dyn Fn(String)>,
    /// Windows: Echo's own title bar is on, and the maximised state the page was last told (`report_maximized`).
    #[cfg(windows)]
    own: std::cell::Cell<bool>,
    #[cfg(windows)]
    told_maximized: std::cell::Cell<Option<bool>>,
}

/// The name of the plugin that hears the microphone now (`uses.microphone`): Echo's recording sign shows it.
pub fn plugin_mic() -> Option<String> {
    plugins::mic_holder()
}

impl Drop for EchoWindow {
    /// The page goes with the window: no plugin hears the microphone any more.
    fn drop(&mut self) {
        plugins::mic_release(None);
    }
}

impl EchoWindow {
    /// The plugin's microphone closed by Echo (a recording started): taken from the plugin, and the page told why.
    pub fn stop_plugin_mic(&self, why: &str) {
        if plugins::mic_release(None) {
            let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.micStopped({})", json!(why)));
        }
        self.follow_mic();
    }

    /// macOS: no plugin holds the microphone, yet the webview may hear it or keep its grant (a page's own `getUserMedia`
    /// WebKit let through on an earlier grant, a plugin that stopped its own tracks): reset — which stops any capture
    /// and makes WebKit ask Echo again next time. Once whenever a reset is owed (a grant given, the microphone released:
    /// `mic_reset_due`), whatever the capture state, and whenever a capture runs that no plugin holds. On every state
    /// tick and after each page command. (Windows asks Echo on every request: `gate_media`.)
    pub fn follow_mic(&self) {
        #[cfg(target_os = "macos")]
        {
            use objc2_web_kit::WKMediaCaptureState;
            use wry::WebViewExtMacOS;
            if plugins::mic_holder().is_none() {
                let wk = self.webview.webview();
                // SAFETY: on the main thread (the event loop), the webview alive for the call.
                unsafe {
                    if plugins::mic_reset_due() || wk.microphoneCaptureState() != WKMediaCaptureState::None {
                        wk.setMicrophoneCaptureState_completionHandler(WKMediaCaptureState::None, None);
                    }
                }
            }
        }
    }

    /// Ask the page to reload its data (after an action, or when the files changed).
    pub fn refresh(&self) {
        let _ = self.webview.evaluate_script("window.echo && window.echo.refresh()");
    }

    /// Go where an echo:// link points (the page asks `/api/link` and routes).
    pub fn open_link(&self, link: &str) {
        let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.openLink({})", json!(link)));
    }

    /// What's new over the view the window is on (as ⌘K opens it).
    pub fn whats_new(&self) {
        let _ = self.webview.evaluate_script("window.echo && window.echo.whatsNew()");
    }

    /// Show a call (`name` = its folder name).
    pub fn show_call(&self, name: &str) {
        let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.openCall({})", json!(name)));
    }

    /// What the page asks of the window itself (`window_cmd`).
    pub fn page_cmd(&self, msg: &str) {
        match window_cmd(msg) {
            Some(WindowCmd::Drag) => drop(self.window.drag_window()),
            Some(WindowCmd::Zoom) => self.window.set_maximized(!self.window.is_maximized()),
            Some(WindowCmd::Minimize) => self.window.set_minimized(true),
            Some(WindowCmd::ResizeTop(d)) => drop(self.window.drag_resize_window(d)),
            // The page (re)loaded: it learns the title bar and the maximised state afresh.
            #[cfg(windows)]
            Some(WindowCmd::Sync) => self.tell_page(),
            #[cfg(not(windows))]
            Some(WindowCmd::Sync) => {}
            Some(WindowCmd::BrowserPlace(at)) => self.browser.place(at),
            Some(WindowCmd::BrowserOpen(what, typed)) => drop(self.browser_open(&what, typed)),
            Some(WindowCmd::BrowserStop) => self.browser.stop(),
            // The page (re)loaded: the panel shows the page its view has open.
            Some(WindowCmd::BrowserSync) => {
                if let Some(url) = self.browser.url() {
                    let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.browserShow && window.echo.browserShow({})", json!(url)));
                }
            }
            Some(WindowCmd::BrowserNav(how)) => match how.as_str() {
                "back" => self.browser.back(),
                "forward" => self.browser.forward(),
                _ => self.browser.reload(),
            },
            Some(WindowCmd::BrowserSeen(v)) => {
                let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.browserSeen && window.echo.browserSeen({v})"));
            }
            None => {}
        }
    }

    /// Open a page in the Browser panel (a web address, or a file in a folder the user gave Echo) and show the panel:
    /// its address, or why not (the page says so too). `typed`: the user typed it into the panel's address bar.
    pub fn browser_open(&self, what: &str, typed: bool) -> Result<String, String> {
        let shown = browser::target(what).and_then(|url| {
            self.browser.open(&self.window, &self.tell, &url, typed)?;
            Ok(url)
        });
        let js = match &shown {
            Ok(url) => format!("window.echo && window.echo.browserShow && window.echo.browserShow({})", json!(url)),
            Err(e) => format!("window.echo && window.echo.notice && window.echo.notice({})", json!(format!("{e:#}"))),
        };
        let _ = self.webview.evaluate_script(&js);
        shown.map_err(|e| format!("{e:#}"))
    }

    /// One of Claude's tools (`echoctl browser`, `echo_browser`): the page shows "Claude is using the browser" while
    /// they come, and the answer goes back under `id`.
    pub fn browser_tool(&self, id: &str, req: &Value) {
        let op = req["op"].as_str().unwrap_or("");
        // A run Echo started in the background: local pages only — never a web page, where the user may be signed in.
        if req["bg"] == true {
            let to = req["args"]["to"].as_str().unwrap_or("");
            let refused = if !browser::background_may(op) {
                Some(format!("{op} isn't available in a run Echo started in the background"))
            } else if op == "open" && browser::target(to).map_or(true, |u| u.starts_with("http")) {
                Some("a run Echo started in the background opens only pages in the folders you gave Echo".to_string())
            } else if op != "open" && !self.browser.shows_local() {
                Some("the Browser panel shows a web page: a run Echo started in the background reads only local pages".to_string())
            } else {
                None
            };
            if let Some(why) = refused {
                return browser::answer(id, Err(why));
            }
        }
        let _ = self.webview.evaluate_script("window.echo && window.echo.browserBusy && window.echo.browserBusy()");
        if op == "open" {
            let r = self.browser_open(req["args"]["to"].as_str().unwrap_or(""), false).map(|url| json!({"url": url}));
            return browser::answer(id, r);
        }
        let id = id.to_string();
        self.browser.tool(op, &req["args"], move |r| browser::answer(&id, r));
    }

    /// Windows: after a page command, drop or bring back the system title bar if it set "Echo's own title bar" (the
    /// strip then holds minimise, maximise and close).
    #[cfg(windows)]
    pub fn follow_settings(&self, msg: &str) {
        if let Some(on) = own_title_bar_set(msg) {
            self.own.set(on);
            self.window.set_decorations(!on);
            self.tell_page();
        }
    }

    /// Windows: the page's view of the title bar, as saved (a save that failed puts its switch back), and the
    /// maximised state afresh.
    #[cfg(windows)]
    fn tell_page(&self) {
        let js = format!("window.echo && window.echo.ownTitleBar && window.echo.ownTitleBar({})", self.own.get());
        let _ = self.webview.evaluate_script(&js);
        self.told_maximized.set(None);
        self.report_maximized();
    }

    /// Windows, Echo's own title bar: tell the page when the window was maximised or restored (its maximise /
    /// restore button) — on a change only, as resizes come many a second while dragging an edge.
    #[cfg(windows)]
    pub fn report_maximized(&self) {
        let max = self.window.is_maximized();
        if !self.own.get() || self.told_maximized.get() == Some(max) {
            return;
        }
        self.told_maximized.set(Some(max));
        let _ = self.webview.evaluate_script(&format!("window.echo && window.echo.maximized && window.echo.maximized({max})"));
    }
}

/// Settings → Layout → "Echo's own title bar" (Windows; macOS always draws its own under the traffic lights): on
/// unless the user turned it off — a config without it, or none to read, counts as on.
fn own_title_bar() -> bool {
    cfg!(windows) && crate::config::Config::load().map_or(true, |c| c.own_title_bar.unwrap_or(true))
}

/// One size of `packaging/windows/echo.ico` (its entries are PNGs), as a window icon.
#[cfg(windows)]
fn exe_icon(size: u32) -> Option<tao::window::Icon> {
    static ICO: &[u8] = include_bytes!("../../../../packaging/windows/echo.ico");
    let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let entry = (0..count).map(|i| &ICO[6 + 16 * i..22 + 16 * i]).find(|e| e[0] as u32 == size % 256)?;
    let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let at = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let img = image::load_from_memory(ICO.get(at..at + len)?).ok()?.to_rgba8();
    tao::window::Icon::from_rgba(img.into_raw(), size, size).ok()
}

/// The tray's What's new, as the start of a window (`open`): the window's place for it (`route` in the window script
/// shows it over Today).
pub const WHATS_NEW: &str = "#whats-new";

/// Open the window. `ipc` receives each message the page posts (JSON text).
pub fn open<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    start_call: Option<&str>,
    ipc: impl Fn(String) + 'static,
) -> wry::Result<EchoWindow> {
    crate::signin::refresh_all(); // who each Claude profile is signed in to, now (in the background)
    let builder = WindowBuilder::new()
        .with_title("Echo")
        .with_inner_size(LogicalSize::new(1180.0, 760.0))
        .with_min_inner_size(LogicalSize::new(760.0, 480.0));
    // macOS: the page draws the title bar (the Record pill sits in it, `app.js` → `window_drag`).
    #[cfg(target_os = "macos")]
    let builder = {
        use tao::platform::macos::WindowBuilderExtMacOS;
        builder
            .with_titlebar_transparent(true)
            .with_title_hidden(true)
            .with_fullsize_content_view(true)
            .with_traffic_light_inset(tao::dpi::LogicalPosition::new(16.0, 20.0))
    };
    // Windows: Echo's icon (the one in echoctl.exe) on the title bar and the taskbar button
    // (macOS takes the bundle's).
    #[cfg(windows)]
    let own = own_title_bar();
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        // Settings → Layout → "Echo's own title bar": no system frame, its shadow kept (`follow_settings` switches it).
        builder
            .with_window_icon(exe_icon(32))
            .with_taskbar_icon(exe_icon(256))
            .with_decorations(!own)
            .with_undecorated_shadow(true)
    };
    let window = builder
        .build(target)
        .map_err(|e| wry::Error::Io(std::io::Error::other(e.to_string())))?;
    let url = match start_call {
        // An echo:// link: the page routes it as it loads (`#link=…`).
        Some(c) if c.starts_with("echo://") => format!("{}#link={}", base_url(), urlencode(c)),
        // The tray's What's new: the window opens on Today with it.
        Some(WHATS_NEW) => format!("{}{WHATS_NEW}", base_url()),
        Some(c) => format!("{}#call/{}", base_url(), urlencode(c)),
        None => base_url().to_string(),
    };
    let to_app = std::rc::Rc::new(ipc);
    let from_page_to_app = to_app.clone();
    let tell: std::rc::Rc<dyn Fn(String)> = to_app.clone();
    let builder = WebViewBuilder::new()
        // Answered off the main thread: a calendar request may wait on Microsoft 365.
        .with_asynchronous_custom_protocol("echo".into(), |_id, req, responder| {
            std::thread::spawn(move || responder.respond(respond(&req)));
        })
        // Only the window's own page: WebKit lets frames post to the handler too (the minutes page).
        .with_ipc_handler(move |req: Request<String>| {
            if from_page(&req.uri().to_string(), base_url()) {
                (*from_page_to_app)(req.into_body())
            }
        })
        // The page never navigates away from echo:// (links to the web open in the browser).
        .with_navigation_handler(|url| {
            let ours = url.starts_with(base_url()) || url.starts_with("about:");
            if !ours && (url.starts_with("https://") || url.starts_with("http://")) {
                open_external(&url);
            }
            ours
        });
    // macOS: files dropped on the window while a plugin's view is shown that listens for them (`ctx.onFileDrop`) are
    // that plugin's handles, the page told (`plugin_dropped`); any other drag is the webview's own (a logo tile's, a
    // card's). Windows: wry's handler would take every external drop from WebView2, the logo tiles' too — none there.
    #[cfg(all(target_os = "macos", feature = "js"))]
    let builder = {
        let files = std::cell::Cell::new(false);
        builder.with_drag_drop_handler(move |e| {
            let (ours, paths) = drag(e, &files, plugins::drops_wanted());
            if !paths.is_empty() && plugins::dropped(&paths) {
                (*to_app)(json!({"cmd": "plugin_dropped"}).to_string());
            }
            ours
        })
    };
    #[cfg(not(all(target_os = "macos", feature = "js")))]
    drop(to_app);
    // The microphone only for a plugin's opening Echo allowed (`uses.microphone`, on the user's click in its view), once
    // for each; the camera never. A display-capture request is refused if one comes, but WKWebView doesn't send a page's
    // `getDisplayMedia` through this handler, so it doesn't decide screen sharing. Windows: `gate_media` (wry's handler
    // would let WebView2 keep a grant).
    #[cfg(target_os = "macos")]
    let builder = builder.with_permission_handler(|kind| {
        use wry::{PermissionKind, PermissionResponse};
        match kind {
            PermissionKind::Microphone if plugins::mic_grant() => PermissionResponse::Allow,
            PermissionKind::Microphone | PermissionKind::Camera | PermissionKind::DisplayCapture => PermissionResponse::Deny,
            _ => PermissionResponse::Default,
        }
    });
    let webview = builder.with_url(url).with_devtools(cfg!(debug_assertions)).build(&window)?;
    #[cfg(windows)]
    gate_media(&webview)?;
    Ok(EchoWindow {
        window,
        webview,
        browser: Default::default(),
        tell,
        #[cfg(windows)]
        own: std::cell::Cell::new(own),
        #[cfg(windows)]
        told_maximized: std::cell::Cell::new(None),
    })
}

/// Windows: WebView2's permission requests — the microphone only for a plugin's opening Echo allowed, once for each; the
/// camera never — each decision for that request only (`SavesInProfile` off), so the next one asks Echo again. Any other
/// kind keeps WebView2's default (a page's `getDisplayMedia` shows WebView2's own picker).
#[cfg(windows)]
fn gate_media(webview: &WebView) -> wry::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::PermissionRequestedEventHandler;
    use windows_core::Interface;
    use wry::WebViewExtWindows;
    let err = |e: windows_core::Error| wry::Error::Io(std::io::Error::other(e.to_string()));
    let core = unsafe { webview.controller().CoreWebView2() }.map_err(err)?;
    let mut token = Default::default();
    let handler = PermissionRequestedEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        unsafe { args.PermissionKind(&mut kind)? };
        let state = match kind {
            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE if plugins::mic_grant() => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            COREWEBVIEW2_PERMISSION_KIND_MICROPHONE | COREWEBVIEW2_PERMISSION_KIND_CAMERA => COREWEBVIEW2_PERMISSION_STATE_DENY,
            _ => return Ok(()),
        };
        if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
            unsafe { a.SetSavesInProfile(false)? };
        }
        unsafe { args.SetState(state) }
    }));
    unsafe { core.add_PermissionRequested(&handler, &mut token) }.map_err(err)
}

/// A drag over the window: one carrying files while a plugin takes them (`wanted`) is Echo's from its start to its end
/// (`files`: the drag going on is), its files given on the drop; any other is the webview's own. Whether Echo takes the
/// event, and the files dropped.
#[cfg(all(target_os = "macos", feature = "js"))]
fn drag(e: wry::DragDropEvent, files: &std::cell::Cell<bool>, wanted: bool) -> (bool, Vec<PathBuf>) {
    match e {
        wry::DragDropEvent::Enter { paths, .. } => {
            files.set(wanted && !paths.is_empty());
            (files.get(), vec![])
        }
        wry::DragDropEvent::Over { .. } => (files.get(), vec![]),
        wry::DragDropEvent::Drop { paths, .. } => {
            let ours = files.replace(false) || (wanted && !paths.is_empty());
            (ours, if ours { paths } else { vec![] })
        }
        wry::DragDropEvent::Leave => (files.replace(false), vec![]),
        _ => (false, vec![]),
    }
}

/// Is a message from the window's own page — `base` with the path `/` or `/index.html` — rather
/// than from a frame inside it? wry gives the sending frame's URL on macOS
/// (`WKScriptMessage.frameInfo`) and the sending document's on Windows (`WebMessageReceived`).
fn from_page(uri: &str, base: &str) -> bool {
    let Some(rest) = uri.strip_prefix(base.trim_end_matches('/')) else { return false };
    let path = rest.split(['?', '#']).next().unwrap_or("");
    path == "/" || path == "/index.html"
}

fn open_external(url: &str) {
    open_external_with(url, |url| {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(url).status();
        #[cfg(windows)]
        let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).status();
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = url;
    });
}

/// `open_external` with what opens it given: test data (`ECHOCTL_TEST_OPEN_LOG_ONLY`) logs the link and never gets
/// there — any OS, the served window too.
fn open_external_with(url: &str, open: impl FnOnce(&str)) {
    if crate::app::open_log_only(url) {
        return;
    }
    open(url);
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// Shared by the areas: a query's parameter, a job's end marker.
fn query_param(q: &str, key: &str) -> Option<String> {
    q.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| urldecode(v)))
}

/// Runs its closure when dropped: a background job's end, a panic too (no marker left behind).
struct OnEnd<F: FnOnce()>(pub(super) Option<F>);
impl<F: FnOnce()> Drop for OnEnd<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f()
        }
    }
}

fn urldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(b[i + 1]) << 4 | hex(b[i + 2]));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ── echo:// ─────────────────────────────────────────────────────────────────────────────────

fn reply(status: u16, mime: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .header("Content-Security-Policy", window_csp(&[]))
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(body))
        .expect("valid response")
}

/// Echo's own page: echo:// (macOS) or http://echo.localhost (Windows), and 'self' (the served window).
const OWN: &str = "'self' echo: http://echo.localhost";

/// The window's content security policy. The page talks to echo:// itself; its connections and media (`fetch`,
/// WebSocket, EventSource, `<audio>`) reach also `reach`, the addresses the user listed for plugins that are on
/// (`plugins::window_sources`) — each checked again here, so nothing but a plain source expression gets in.
fn window_csp(reach: &[String]) -> String {
    let reach: String = reach.iter().filter(|s| crate::plugins::addresses::csp_source_ok(s)).map(|s| format!(" {s}")).collect();
    format!("default-src {OWN}; img-src {OWN} data:; style-src 'self' 'unsafe-inline' echo: http://echo.localhost; script-src {OWN}; connect-src {OWN}{reach}; media-src {OWN}{reach}")
}

/// What the page's policy lets it reach, as one short key: the page is served with it (`<meta name="echo-net">`) and
/// `/api/state` gives the current one, so the page loads again when they differ (a policy is fixed per document).
fn net_key(reach: &[String]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    reach.hash(&mut h);
    format!("{:x}", h.finish())
}

/// A page shown in a frame, under its own CSP (the window's would block its hashed inline scripts).
fn page_reply(html: String, csp: &str) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(200)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header("Content-Security-Policy", csp)
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(html.into_bytes()))
        .expect("valid response")
}

fn json_reply(v: Value) -> Response<Cow<'static, [u8]>> {
    reply(200, "application/json", serde_json::to_vec(&v).unwrap_or_default())
}

fn respond(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = urldecode(req.uri().path());
    // The areas in turn, the first answer wins. Some match a whole prefix (threads `/api/client/` and
    // `/api/project/`, call `/api/call/`, `/minutes/` and `/file/`, plugins `/plugin/`): a new path under one goes in
    // that area, or a later area never sees it.
    if let Some(r) = assets::route(&path, req) {
        return r;
    }
    if let Some(r) = call::route(&path, req) {
        return r;
    }
    if let Some(r) = calendar::route(&path, req) {
        return r;
    }
    if let Some(r) = settings::route(&path, req) {
        return r;
    }
    if let Some(r) = backup::route(&path, req) {
        return r;
    }
    if let Some(r) = activity::route(&path, req) {
        return r;
    }
    if let Some(r) = threads::route(&path, req) {
        return r;
    }
    if let Some(r) = today::route(&path, req) {
        return r;
    }
    if let Some(r) = plugins::route(&path, req) {
        return r;
    }
    if let Some(r) = terminals::route(&path, req) {
        return r;
    }
    #[cfg(feature = "intake")]
    if let Some(r) = intake::route(&path, req) {
        return r;
    }
    #[cfg(feature = "intake")]
    if let Some(r) = search::route(&path, req) {
        return r;
    }
    match path.as_str() {
        "/api/state" => json_reply(state()),
        // Colleagues' photos (`photos`): which of these names have one, then each photo by its address.
        "/api/photos" => {
            let q = req.uri().query().unwrap_or("");
            let names: Vec<String> = query_param(q, "n").and_then(|n| serde_json::from_str(&n).ok()).unwrap_or_default();
            json_reply(Value::Object(crate::photos::of_names(&names, query_param(q, "fetch").as_deref() == Some("1"))))
        }
        "/api/photo" => match query_param(req.uri().query().unwrap_or(""), "e").and_then(|e| crate::photos::bytes(&e)) {
            Some(b) => reply(200, "image/jpeg", b),
            None => reply(404, "text/plain", b"no photo".to_vec()),
        },
        // Where an echo:// link goes (the page routes it: `window.echo.openLink`).
        "/api/link" => {
            let q = req.uri().query().unwrap_or("");
            json_reply(crate::links::target(&query_param(q, "u").unwrap_or_default()).unwrap_or_else(|e| json!({ "error": format!("{e:#}") })))
        }
        "/selftest/frame" if SELFTEST.load(std::sync::atomic::Ordering::SeqCst) => {
            let (html, csp) = selftest_frame();
            page_reply(html, &csp)
        }
        _ => reply(404, "text/plain", b"not found".to_vec()),
    }
}

fn mime_of(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

/// A call folder by its name — only a direct child of the calls folder.
fn call_dir(name: &str) -> Option<PathBuf> {
    let name = name.trim_end_matches('/');
    let plain = !name.is_empty() && Path::new(name).components().count() == 1 && matches!(Path::new(name).components().next(), Some(Component::Normal(_)));
    if !plain {
        return None;
    }
    let dir = paths::calls_dir().join(name);
    dir.join("meta.json").exists().then_some(dir)
}

/// `/file/<call>/frames/<image>` → the file, if it really is a frame inside that call.
fn frame_file(rest: &str) -> Option<PathBuf> {
    let (call, rel) = rest.split_once('/')?;
    let dir = call_dir(call)?;
    let rel = Path::new(rel);
    let mut parts = rel.components();
    let ok = matches!(parts.next(), Some(Component::Normal(f)) if f == "frames")
        && matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none();
    if !ok {
        return None;
    }
    let file = dir.join(rel).canonicalize().ok()?;
    file.starts_with(dir.canonicalize().ok()?).then_some(file)
}

fn read_json(p: &Path) -> Value {
    fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

fn state() -> Value {
    let w = watch::running_watcher();
    let plugins = crate::plugins::stamp();
    #[cfg(feature = "js")]
    if let Some(s) = &plugins {
        crate::jshost::follow(s);
    }
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        // Moves when the Inbox may have changed (a sign-in check settled, a job ended): the window reads it again.
        "attention": crate::attention::generation(),
        // What is installed and on: the window's plugin parts follow its change.
        "plugins": plugins,
        // What the page's policy may reach now: a page served with another loads again (`netReload`).
        "net": net_key(&crate::plugins::window_sources()),
        "recording": w.as_ref().and_then(|w| w.recording.clone()),
        "recording_memo": w.as_ref().is_some_and(|w| w.memo),
        // The recording call's language, which the pill changes (`call_language::change`).
        "recording_language": w.as_ref().and_then(|w| w.recording.as_ref()).and_then(|d| std::fs::read(std::path::Path::new(d).join("meta.json")).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|m| m["language"].as_str().map(str::to_owned)),
        "armed": w.as_ref().is_some_and(|w| w.armed),
        "in_call": w.as_ref().and_then(|w| w.in_call),
        "home": paths::home(),
        "calendar": crate::graph::account(),
        "platform": std::env::consts::OS,
        "own_title_bar": own_title_bar(),
        "notes": crate::notes::readiness(),
        "languages": crate::config::Config::load().map(|c| c.languages).unwrap_or_default(),
        // A release's one-time banner, until answered (`announce.rs`).
        "announcement": crate::announce::current(),
        // After an update, what the versions since the last one seen bring (`whats_new.rs`), until the page shows it.
        "whats_new": crate::whats_new::pending(),
        "ai": crate::ai::summary(),
        // The Brain: built in and switched on (off hides it everywhere in the window).
        "brain": cfg!(feature = "intake") && { #[cfg(feature = "intake")] { crate::intake::enabled() } #[cfg(not(feature = "intake"))] { false } },
    })
}

// ── actions from the page ───────────────────────────────────────────────────────────────────

/// The language the page picked for a recording (`languages: "en"`); none = the configured ones.
fn languages(v: &Value) -> Option<Vec<String>> {
    v["languages"].as_str().filter(|l| !l.is_empty()).map(|l| vec![l.to_string()])
}

/// The AI profile the page picked for a recording or a run; none = the default / the call's own.
fn profile(v: &Value) -> Option<String> {
    v["profile"].as_str().filter(|p| !p.is_empty()).map(str::to_owned)
}

/// What running a page's action did: refresh the page (and the menu), and an answer for the page — `{fn, args}`, one of
/// the page's own handlers (`window.echo.<fn>(...args)`) run by its `window.echo.reply`, in the window
/// (`reply_script`) and served (`serve_conn`'s JSON) alike.
#[derive(Default)]
pub struct Handled {
    pub refresh: bool,
    pub reply: Option<Value>,
}

impl Handled {
    /// Answer the page with its handler `f` called with `args` (a JSON array).
    pub fn answer(refresh: bool, f: &str, args: Value) -> Self {
        Handled { refresh, reply: Some(json!({ "fn": f, "args": args })) }
    }
}

/// The script that hands a reply to the window's page (served, the page dispatches the same JSON itself: no script).
pub fn reply_script(reply: &Value) -> String {
    format!("window.echo && window.echo.reply({reply})")
}

impl From<bool> for Handled {
    fn from(refresh: bool) -> Self {
        Handled { refresh, reply: None }
    }
}

/// The close handshake (`tray.rs`): the page saved what it holds (`close_ready`), the user chose
/// to close without saving (`close_now`), or to try closing again (`close_request`).
pub enum Closing {
    /// The page saved its notes (`ok`) for handshake `n`, or couldn't.
    Ready { ok: bool, n: u64 },
    Now,
    Request,
}

pub fn closing(msg: &str) -> Option<Closing> {
    let v: Value = serde_json::from_str(msg).ok()?;
    match v["cmd"].as_str()? {
        "close_ready" => Some(Closing::Ready { ok: v["ok"] == true, n: v["n"].as_u64().unwrap_or(0) }),
        "close_now" => Some(Closing::Now),
        "close_request" => Some(Closing::Request),
        _ => None,
    }
}

/// What the page asks of the window itself (it draws the title bar: macOS, and Windows with Echo's own title bar;
/// its close button sends `close_request`).
pub enum WindowCmd {
    Drag,
    Zoom,
    Minimize,
    /// Windows, Echo's own title bar: resize from the top edge (the page covers the window's own border there).
    ResizeTop(tao::window::ResizeDirection),
    /// The page loaded: tell it the title bar and maximised state.
    Sync,
    /// The Browser panel: where the page placed it (`None`: hidden), a page to open, back / forward / reload, and what
    /// its view reports (the address it reached, its title) for the page's address bar.
    BrowserPlace(Option<(f64, f64, f64, f64)>),
    /// What to open; whether the user typed it into the address bar.
    BrowserOpen(String, bool),
    BrowserNav(String),
    BrowserSeen(Value),
    BrowserStop,
    BrowserSync,
}

pub fn window_cmd(msg: &str) -> Option<WindowCmd> {
    let v: Value = serde_json::from_str(msg).ok()?;
    match v["cmd"].as_str()? {
        "window_drag" => Some(WindowCmd::Drag),
        "window_zoom" => Some(WindowCmd::Zoom),
        "window_min" => Some(WindowCmd::Minimize),
        "window_sync" => Some(WindowCmd::Sync),
        "browser_place" => Some(WindowCmd::BrowserPlace(match (v["x"].as_f64(), v["y"].as_f64(), v["w"].as_f64(), v["h"].as_f64()) {
            (Some(x), Some(y), Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((x, y, w, h)),
            _ => None,
        })),
        "browser_open" => Some(WindowCmd::BrowserOpen(v["to"].as_str()?.to_string(), v["typed"] == true)),
        "browser_stop" => Some(WindowCmd::BrowserStop),
        "browser_sync" => Some(WindowCmd::BrowserSync),
        "browser_nav" => Some(WindowCmd::BrowserNav(v["how"].as_str()?.to_string())),
        "browser_seen" => Some(WindowCmd::BrowserSeen(json!({"url": v["url"], "title": v["title"]}))),
        "window_resize_top" => Some(WindowCmd::ResizeTop(match v["edge"].as_str()? {
            "n" => tao::window::ResizeDirection::North,
            "nw" => tao::window::ResizeDirection::NorthWest,
            "ne" => tao::window::ResizeDirection::NorthEast,
            _ => return None,
        })),
        _ => None,
    }
}

/// The page set Settings → Layout → "Echo's own title bar": the window follows at once, as saved.
#[cfg(windows)]
fn own_title_bar_set(msg: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(msg).ok()?;
    (v["cmd"] == "settings_set" && v["key"] == "own_title_bar").then(own_title_bar)
}

/// A call named by the page: by its folder name, else by its stamp (retitled since).
fn call_named(v: &Value) -> Option<PathBuf> {
    let name = v["call"].as_str()?;
    call_dir(name).or_else(|| calls::by_stamp(&calls::stamp_of(Path::new(name))))
}

/// A notice for the page (an action that couldn't be done).
fn notice(text: &str) -> Handled {
    Handled::answer(true, "notice", json!([text]))
}

/// Run an action the page posted.
pub fn handle(msg: &str) -> Handled {
    let v: Value = serde_json::from_str(msg).unwrap_or_default();
    if let Some(r) = call::handle(&v) {
        return r;
    }
    if let Some(r) = settings::handle(&v) {
        return r;
    }
    if let Some(r) = backup::handle(&v) {
        return r;
    }
    if let Some(r) = activity::handle(&v) {
        return r;
    }
    if let Some(r) = threads::handle(&v) {
        return r;
    }
    if let Some(r) = today::handle(&v) {
        return r;
    }
    if let Some(r) = plugins::handle(&v) {
        return r;
    }
    if let Some(r) = terminals::handle(&v) {
        return r;
    }
    if let Some(r) = export::handle(&v) {
        return r;
    }
    #[cfg(feature = "intake")]
    if let Some(r) = intake::handle(&v) {
        return r;
    }
    // Anything else is an action on a call.
    act(&v).into()
}

/// (dev) Write what echo:// serves — the page, its assets, the API responses it loads first and
/// each call's minutes page — into `dir`, so the UI can be reviewed in an ordinary browser
/// (`python3 -m http.server`).
/// `echoctl window --serve <port>` (dev): the page and its API answered live on 127.0.0.1, by the same `respond` as
/// the window, so a browser shows real data with paging and search working. With `ECHOCTL_SERVE_IPC=1` the page's
/// messages are taken too (`POST /ipc` → `handle`, as the window's), and its plugins' calls (`POST /api/plugin/…`),
/// from that page only: a per-run token in a SameSite=Strict cookie, and the request's Origin must be this server — a
/// dev data folder's actions, never the user's.
pub fn serve(port: u16) -> anyhow::Result<()> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    let origin = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let ipc = std::env::var("ECHOCTL_SERVE_IPC").is_ok_and(|v| v == "1");
    let token: String = if ipc { (0..32).map(|_| format!("{:x}", rand_nibble())).collect() } else { String::new() };
    // Cookies belong to the host, not the port: each server its own name, so two served windows don't log each other out.
    let name = format!("echo_serve_{}", listener.local_addr()?.port());
    // With IPC on and no app running on this data folder, the served window stands in for the app: its plugins load
    // as the app's do and hear what other processes queued for them (`echoctl project delete` → `threads_changed`).
    // While the app runs, the app keeps them.
    #[cfg(feature = "js")]
    let app = ipc && crate::watch::running_watcher().is_none();
    #[cfg(not(feature = "js"))]
    let app = false;
    #[cfg(feature = "js")]
    if app {
        crate::plugins::agent::sync_all();
        crate::jshost::as_app();
        crate::jshost::sync();
    }
    println!("{origin}/{}{}", if ipc { "  (IPC on)" } else { "" }, if app { "  (as the app: plugins' events here)" } else { "" });
    for conn in listener.incoming().flatten() {
        let (origin, token, name) = (origin.clone(), token.clone(), name.clone());
        std::thread::spawn(move || serve_conn(&conn, &origin, &token, &name));
    }
    Ok(())
}

/// One request to the served window (`serve`): `origin` this server, `token` the run's cookie value (empty: IPC off),
/// `name` the cookie's. A POST — the page's IPC, a plugin's call — is taken only from the page itself (the cookie and
/// the Origin), its body read up to its cap; any other method gets no body.
fn serve_conn(conn: &std::net::TcpStream, origin: &str, token: &str, name: &str) {
    use std::io::{BufRead, BufReader, Read, Write};
    let mut reader = BufReader::new(conn);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let (mut length, mut cookie_ok, mut origin_ok) = (0usize, false, false);
    let mut h = String::new();
    while reader.read_line(&mut h).is_ok_and(|n| n > 2) {
        let (k, v) = h.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).unwrap_or_default();
        match k.as_str() {
            "content-length" => length = v.parse().unwrap_or(0),
            "cookie" => cookie_ok = !token.is_empty() && v.split(';').any(|c| c.trim() == format!("{name}={token}")),
            "origin" => origin_ok = v == origin,
            _ => {}
        }
        h.clear();
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("GET").to_string(), parts.next().unwrap_or("/").to_string());
    let mut out = conn;
    let answer_json = |mut out: &std::net::TcpStream, status: u16, answer: &str| {
        let _ = write!(out, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{answer}", answer.len());
    };
    if method == "POST" && path == "/ipc" {
        let mut body = vec![0u8; length.min(1 << 20)];
        let ok = reader.read_exact(&mut body).is_ok() && cookie_ok && origin_ok;
        let answer = if ok {
            let h = handle(&String::from_utf8_lossy(&body));
            json!({"reply": h.reply, "refresh": h.refresh}).to_string()
        } else {
            "{\"error\":\"refused\"}".into()
        };
        answer_json(out, if ok { 200 } else { 403 }, &answer);
        return;
    }
    let mut body = Vec::new();
    if method != "POST" && length > 0 {
        // No body taken, but what was declared is read (up to 64 MB) before answering: closing on unread bytes would
        // reset the connection and lose the answer.
        let _ = std::io::copy(&mut (&mut reader).take(length.min(64 << 20) as u64), &mut std::io::sink());
    }
    if method == "POST" {
        if length > plugins::BODY_MAX {
            // Read (up to 64 MB) before answering, so the browser sees the answer, not a reset connection.
            let _ = std::io::copy(&mut reader.take(length.min(64 << 20) as u64), &mut std::io::sink());
            answer_json(out, 413, &json!({"error": plugins::TOO_MUCH}).to_string());
            return;
        }
        body = vec![0u8; length];
        if reader.read_exact(&mut body).is_err() || !cookie_ok || !origin_ok {
            answer_json(out, 403, "{\"error\":\"refused\"}");
            return;
        }
    }
    let req = Request::builder().method(if method == "POST" { "POST" } else { "GET" }).uri(format!("echo://localhost{path}")).body(body).expect("request");
    let res = respond(&req);
    let ctype = res.headers().get("Content-Type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
    let status = res.status().as_u16();
    // A page keeps its policy here too, as in the window: the window's, or the minutes page's own.
    let csp = match res.headers().get("Content-Security-Policy").and_then(|v| v.to_str().ok()) {
        Some(p) if ctype.starts_with("text/html") => format!("Content-Security-Policy: {p}\r\n"),
        _ => String::new(),
    };
    let store = match res.headers().get("Cache-Control").and_then(|v| v.to_str().ok()) {
        Some(c) => format!("Cache-Control: {c}\r\n"),
        None => String::new(),
    };
    let body = res.into_body();
    let cookie = if !token.is_empty() && ctype.starts_with("text/html") { format!("Set-Cookie: {name}={token}; SameSite=Strict; HttpOnly; Path=/\r\n") } else { String::new() };
    let _ = write!(out, "HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{csp}{store}{cookie}Connection: close\r\n\r\n", body.len());
    let _ = out.write_all(&body);
}

/// A random hex digit (the dev server's token), from the OS's randomness.
fn rand_nibble() -> u8 {
    let mut b = [0u8; 1];
    getrandom::fill(&mut b).expect("the OS's randomness");
    b[0] & 15
}

pub fn export(dir: &Path) -> anyhow::Result<()> {
    let fetch = |path: &str| respond(&Request::builder().uri(format!("echo://localhost{path}")).body(Vec::new()).expect("request"));
    let get = |path: &str| -> Vec<u8> { fetch(path).into_body().into_owned() };
    let write = |rel: &str, body: Vec<u8>| -> anyhow::Result<()> {
        let p = dir.join(rel.trim_start_matches('/'));
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(p, body)?;
        Ok(())
    };
    write("index.html", get("/"))?;
    for p in ["/assets/app.js", "/assets/app.css", "/assets/logo.png", "/assets/vendor/sigma.min.js", "/assets/vendor/graphology.umd.min.js", "/assets/vendor/graphology-library.min.js", "/api/state", "/api/calls", "/api/agenda", "/api/layout", "/api/settings", "/api/plugins", "/api/deliver", "/api/sessions", "/api/ptys"] {
        write(p, get(p))?;
    }
    let week_start = chrono::Local::now().date_naive().pred_opt().unwrap_or_default().format("%Y-%m-%d");
    write("/api/calendar", get(&format!("/api/calendar?start={week_start}&days=7")))?;
    write("/api/projects", get("/api/projects"))?;
    write("/api/found", get("/api/found"))?;
    write("/api/attention", get("/api/attention"))?;
    write("/api/tasks", get("/api/tasks"))?;
    #[cfg(feature = "intake")]
    {
        write("/api/brain/dictionary", get("/api/brain/dictionary"))?;
        write("/api/brain/browse/terms", get("/api/brain/browse/terms"))?;
        write("/api/brain/sources", get("/api/brain/sources"))?;
        write("/api/brain/files", get("/api/brain/files"))?;
    }
    for p in crate::projects::list() {
        // A folder (its work and logo live under it): the project itself as its index.
        write(&format!("/api/project/{}/index.html", p.id), get(&format!("/api/project/{}", p.id)))?;
        write(&format!("/api/project/{}/work", p.id), get(&format!("/api/project/{}/work", p.id)))?;
        write(&format!("/api/project/{}/people", p.id), get(&format!("/api/project/{}/people", p.id)))?;
        if crate::projects::logo(&p.id).is_some() {
            write(&format!("/api/project/{}/logo", p.id), get(&format!("/api/project/{}/logo", p.id)))?;
        }
    }
    for c in crate::projects::clients().unwrap_or_default() {
        write(&format!("/api/client/{}/index.html", c.id), get(&format!("/api/client/{}", c.id)))?;
        write(&format!("/api/client/{}/people", c.id), get(&format!("/api/client/{}/people", c.id)))?;
        if crate::projects::client_logo(&c.id).is_some() {
            write(&format!("/api/client/{}/logo", c.id), get(&format!("/api/client/{}/logo", c.id)))?;
        }
    }
    for d in calls::all_calls() {
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        write(&format!("/api/call/{name}"), get(&format!("/api/call/{}", urlencode(&name))))?;
        // The Minutes tab's frame (`minutes/<call>?v=…`): a folder's index.html, which a static
        // server answers as a page (it redirects to the folder, query kept).
        // One that can't be rendered is written as what the frame would show.
        let page = fetch(&format!("/minutes/{}", urlencode(&name)));
        if page.status() == 200 || d.join("notes.md").exists() {
            write(&format!("/minutes/{name}/index.html"), page.into_body().into_owned())?;
        }
    }
    println!("{}", dir.display());
    Ok(())
}

// ── self-test (`echoctl window --selftest`) ─────────────────────────────────────────────────

/// Set while `echoctl window --selftest` runs: `/selftest/frame` is served only then.
static SELFTEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The selftest's frame, sandboxed like the minutes page: it tells the page it ran, then posts to
/// the window's IPC directly — which `from_page` must drop.
const SELFTEST_FRAME_JS: &str = "window.parent.postMessage({ echo: 'ready', ipc: !!((window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc) || (window.chrome && window.chrome.webview)) }, '*');
try { window.webkit.messageHandlers.ipc.postMessage('{\"probe\":\"frame\"}'); } catch (e) {}
try { window.chrome.webview.postMessage('{\"probe\":\"frame\"}'); } catch (e) {}";

fn selftest_frame() -> (String, String) {
    use base64::Engine as _;
    use sha2::Digest as _;
    let hash = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(SELFTEST_FRAME_JS.as_bytes()));
    let csp = format!("default-src 'none'; script-src 'sha256-{hash}'");
    (format!("<!doctype html><html><head><meta charset=\"utf-8\"></head><body><script>{SELFTEST_FRAME_JS}</script></body></html>"), csp)
}

/// Open the window on its own event loop, let the page fetch through echo:// and report back
/// over IPC, print the report, exit. Proves the protocol, the API and IPC on this machine.
pub fn selftest() -> anyhow::Result<()> {
    use tao::event::{Event, StartCause};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    SELFTEST.store(true, std::sync::atomic::Ordering::SeqCst);
    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let mut win: Option<EchoWindow> = None; // kept alive for the loop's lifetime
    let mut probed = false; // a frame's message got through to IPC
    let mut report: Option<Value> = None; // the page's, waiting for the close handshake
    let t0 = std::time::Instant::now();
    event_loop.run(move |event, target, flow| {
        *flow = ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(200));
        match event {
            Event::NewEvents(StartCause::Init) => {
                let p = proxy.clone();
                match open(target, None, move |msg| drop(p.send_event(msg))) {
                    Ok(w) => {
                        let _ = w.webview.evaluate_script("setTimeout(() => window.echo && window.echo.selftest(), 300)");
                        win = Some(w);
                    }
                    Err(e) => {
                        println!("{{\"ok\":false,\"error\":{}}}", json!(e.to_string()));
                        *flow = ControlFlow::Exit;
                    }
                }
            }
            Event::UserEvent(msg) if msg.contains("\"probe\"") => probed = true,
            // The page's terminal check: open a shell, type into it (as the tray runs these).
            Event::UserEvent(msg) if msg.contains("\"cmd\":\"pty_") => {
                if let (Some(r), Some(w)) = (handle(&msg).reply, &win) {
                    let _ = w.webview.evaluate_script(&reply_script(&r));
                }
            }
            Event::UserEvent(msg) if msg.contains("\"selftest\"") => {
                let mut out: Value = serde_json::from_str(&msg).unwrap_or_default();
                out["frame_blocked"] = json!(!probed);
                report = Some(out);
                // Then the close handshake, as the tray runs it: the page saves and answers with its number.
                if let Some(w) = &win {
                    let _ = w.webview.evaluate_script("window.echo.prepareClose(7, false)");
                }
            }
            Event::UserEvent(msg) if report.is_some() && closing(&msg).is_some() => {
                let mut out = report.take().unwrap_or_default();
                out["close_handshake"] = json!(matches!(closing(&msg), Some(Closing::Ready { ok: true, n: 7 })));
                let ok = out["ok"] == true && out["frame_ready"] == true && !probed && out["close_handshake"] == true;
                out["ok"] = json!(ok);
                println!("{out}");
                *flow = ControlFlow::Exit;
            }
            _ if t0.elapsed() > std::time::Duration::from_secs(15) => {
                println!("{{\"ok\":false,\"error\":\"the page did not report within 15 s\"}}");
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::call::{call_detail, call_rev, calls_page};
    use super::terminals::{paste_bytes, shell_allowed};

    #[test]
    fn test_data_logs_an_outside_link_and_never_opens_it() {
        let (_env, root) = crate::paths::testenv::folders("window-open-log-only");
        let log = root.join("open.log");
        // Only ever set here, never unset: a test process opens nothing either way.
        std::env::set_var("ECHOCTL_TEST_OPEN_LOG_ONLY", "1");
        std::env::set_var("ECHOCTL_TEST_OPEN_LOG", &log);
        let mut opened = vec![];
        open_external_with("https://git.acme.example/pr/7", |u| opened.push(u.to_string()));
        open_external_with("obsidian://open?vault=v&file=f", |u| opened.push(u.to_string()));
        assert!(opened.is_empty(), "nothing opened: {opened:?}");
        assert_eq!(fs::read_to_string(&log).unwrap(), "https://git.acme.example/pr/7\nobsidian://open?vault=v&file=f\n", "each logged as the stand-in logs it");
        // A copy (the window's, a plugin's `ctx.ui.copy`): logged on one line, the computer's clipboard untouched.
        let mut copied = vec![];
        super::terminals::copy_to_clipboard_with("WDJB-MJHT", |t| copied.push(t.to_string()));
        super::terminals::copy_to_clipboard_with("two\nlines", |t| copied.push(t.to_string()));
        assert!(copied.is_empty(), "nothing copied: {copied:?}");
        assert!(fs::read_to_string(&log).unwrap().ends_with("copied: WDJB-MJHT\ncopied: two lines\n"));
    }

    #[test]
    fn the_clipboard_tools_speak_utf8_without_a_locale() {
        // Echo started from Finder has no LANG: pbpaste then gave "Исследование" as "????????????" (and pbcopy Mac Roman).
        #[cfg(target_os = "macos")]
        {
            let mut c = super::terminals::pasteboard("/bin/sh");
            // An inherited LC_ALL would override LC_CTYPE: the tools never get one.
            assert!(c.get_envs().any(|(k, v)| k == "LC_ALL" && v.is_none()), "LC_ALL removed");
            let out = c.args(["-c", "locale charmap"]).env_remove("LANG").output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "UTF-8");
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a desktop and replaces its clipboard: cargo test windows_copy -- --ignored"]
    fn windows_copy_puts_the_text_itself_on_the_clipboard() {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::System::Ole::CF_UNICODETEXT;
        for text in ["Исследование", "Hello", "🙂"] {
            super::terminals::put_on_clipboard(text);
            let got = unsafe {
                OpenClipboard(None).unwrap();
                let mem = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0.into()).unwrap().0);
                let at = GlobalLock(mem).cast::<u16>();
                let n = (0..).take_while(|&i| *at.add(i) != 0).count();
                let got = String::from_utf16(std::slice::from_raw_parts(at, n)).unwrap();
                let _ = GlobalUnlock(mem);
                let _ = CloseClipboard();
                got
            };
            assert_eq!(got, text, "exactly the text: no U+FEFF in front");
        }
    }

    #[test]
    fn paging_reaches_every_call_once_with_undated_folders_last() {
        let (_env, _root) = crate::paths::testenv::folders("window-calls-page-undated");
        for name in ["2026-10-20_100000-a", "2026-10-21_100000-b", "2026-10-22_100000-c", "old-dictation", "imported-standup"] {
            let d = crate::paths::calls_dir().join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("meta.json"), json!({"title": name}).to_string()).unwrap();
        }
        // Page by two, following `next` as the page does: every call once, newest dated first, undated ones last.
        let (mut seen, mut before) = (Vec::new(), String::new());
        for _ in 0..5 {
            let page = calls_page(&format!("limit=2{}", if before.is_empty() { String::new() } else { format!("&before={before}") }));
            seen.extend(page["calls"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()));
            match page["next"].as_str() { Some(n) => before = n.to_string(), None => break }
        }
        assert_eq!(seen, ["2026-10-22_100000-c", "2026-10-21_100000-b", "2026-10-20_100000-a", "old-dictation", "imported-standup"]);
    }

    #[test]
    fn the_calls_list_comes_a_page_at_a_time_and_searches_in_the_app() {
        let (_env, _root) = crate::paths::testenv::folders("window-calls-page");
        for (stamp, title, who) in [("2026-10-20_100000-a", "Harbor weekly", "Maya Lindqvist"), ("2026-10-21_100000-b", "Verdant discovery", "Hannah Brooks"), ("2026-10-22_100000-c", "Harbor depot data", "Tom Okafor")] {
            let d = crate::paths::calls_dir().join(stamp);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("meta.json"), json!({"title": title, "started_at": "2026-10-20T10:00:00+02:00"}).to_string()).unwrap();
            fs::write(d.join("meeting.json"), json!({"attendees": [{"name": who}]}).to_string()).unwrap();
        }
        let names = |v: &Value| v["calls"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let first = calls_page("limit=2");
        assert_eq!(names(&first), ["2026-10-22_100000-c", "2026-10-21_100000-b"], "newest first");
        assert_eq!((first["next"].as_str(), first["total"].as_u64()), (Some("2026-10-21_100000-b"), Some(3)));
        let rest = calls_page("limit=2&before=2026-10-21_100000-b");
        assert_eq!(names(&rest), ["2026-10-20_100000-a"]);
        assert!(rest["next"].is_null(), "the end");
        let found = calls_page("q=harbor");
        assert_eq!((names(&found).len(), found["total"].as_u64()), (2, Some(2)));
        assert_eq!(names(&calls_page("q=hannah")), ["2026-10-21_100000-b"], "by the people in it");
        assert_eq!(names(&calls_page("q=harbor%20tom")), ["2026-10-22_100000-c"], "every word");
    }

    #[test]
    fn a_calls_faces_are_who_joined_when_teams_listed_them_else_the_invite() {
        let (_env, _root) = crate::paths::testenv::folders("window-calls-joined");
        let invite = json!({"organizer": {"name": "Omar Haddad", "email": "omar@acme.example"}, "attendees": [{"name": "Ivan Petrov", "email": "ivan@acme.example"}]});
        for (name, log) in [("2026-10-20_100000-review", true), ("2026-10-21_100000-sync", false), ("2026-10-22_100000-alone", true)] {
            let d = crate::paths::calls_dir().join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("meta.json"), json!({"title": name, "started_at": "2026-10-20T10:00:00+02:00", "ended_at": "2026-10-20T10:30:00+02:00"}).to_string()).unwrap();
            fs::write(d.join("meeting.json"), invite.to_string()).unwrap();
            let lines: &[&str] = if name.ends_with("alone") {
                // The user alone in the call: their own tile and row; the invitees "No response".
                &[r#"{"v":2}"#, r#"{"t":0.5,"k":"tile:Sam Rivera","n":"Sam Rivera","me":true,"add":["a"],"del":[]}"#,
                  r#"{"t":0.5,"k":"roster:0","n":"Sam Rivera","add":["t:unmuted"],"del":[]}"#,
                  r#"{"t":0.5,"k":"roster:1","n":"Omar Haddad","add":["t:no response"],"del":[]}"#]
            } else {
                &[r#"{"v":2}"#, r#"{"t":0.5,"k":"roster:1","n":"Haddad, Omar (Acme)","add":["t:unmuted"],"del":[]}"#,
                  r#"{"t":0.5,"k":"roster:2","n":"Ivan Petrov","add":["t:no response"],"del":[]}"#,
                  r#"{"t":9.0,"k":"roster:3","n":"Gomez, Rita (Acme)","add":["t:muted"],"del":[]}"#]
            };
            if log {
                fs::write(d.join(crate::meeting::UI_LOG), lines.join("\n")).unwrap();
            }
        }
        let people = |v: &Value, name: &str| v["calls"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()["people"].clone();
        let page = calls_page("");
        // Ivan was invited and never came; Rita came uninvited; Omar by the invite's name.
        assert_eq!(people(&page, "2026-10-20_100000-review"), json!(["Omar Haddad", "Rita Gomez"]));
        assert_eq!(people(&page, "2026-10-21_100000-sync"), json!(["Omar Haddad", "Ivan Petrov"]), "no participants list: the invite");
        assert_eq!(people(&page, "2026-10-22_100000-alone"), json!([]), "nobody else joined: no faces, not the invite");
        assert_eq!(call_detail(&crate::paths::calls_dir().join("2026-10-20_100000-review"))["people"], json!(["Omar Haddad", "Rita Gomez"]), "the header: the same");
    }

    #[test]
    fn a_client_route_without_an_id_is_a_404_not_a_panic() {
        let (_env, _root) = crate::paths::testenv::folders("window-client-no-id");
        let get = |path: &str| respond(&Request::builder().uri(format!("echo://localhost{path}")).body(Vec::new()).expect("request")).status().as_u16();
        // #146: these cut `[12..11]` out of the path and panicked the request's thread.
        for path in ["/api/client/people", "/api/client/logo", "/api/client//people", "/api/client//logo"] {
            assert_eq!(get(path), 404, "{path}");
        }
        assert_eq!(get("/api/client/acme/logo"), 404, "an id with no logo: still 404");
        assert_eq!(get("/api/client/acme/people"), 200, "an id: the people view");
    }

    #[test]
    fn the_windows_policy_lets_its_connections_and_media_reach_only_the_listed_addresses() {
        let own = "'self' echo: http://echo.localhost";
        let fixed = format!("default-src {own}; img-src {own} data:; style-src 'self' 'unsafe-inline' echo: http://echo.localhost; script-src {own}; ");
        assert_eq!(window_csp(&[]), format!("{fixed}connect-src {own}; media-src {own}"), "nothing listed: Echo's own page only");
        let reach = ["http://*.local:*", "ws://*.local:*", "https://voicecho.local:443", "wss://voicecho.local:443"].map(String::from);
        let csp = window_csp(&reach);
        assert!(csp.starts_with(&fixed), "img-src, style-src and script-src stay as they were: {csp}");
        let list = format!("{own} http://*.local:* ws://*.local:* https://voicecho.local:443 wss://voicecho.local:443");
        assert!(csp.ends_with(&format!("connect-src {list}; media-src {list}")), "{csp}");
        // Whatever reaches the builder, only a plain source expression gets in: no new directive, keyword or scheme.
        let hostile = ["http://a.example:80; script-src *", "'unsafe-eval'", "*", "data:", "http://a.example:80 'unsafe-inline'", "https:", "http://*:*", "http://ok.local:80"].map(String::from);
        assert_eq!(window_csp(&hostile), format!("{fixed}connect-src {own} http://ok.local:80; media-src {own} http://ok.local:80"));
        assert_ne!(net_key(&reach), net_key(&[]), "another set, another key");
        assert_eq!(net_key(&reach), net_key(&reach.clone()));
    }

    #[test]
    fn the_page_is_served_under_the_policy_and_key_of_what_the_user_listed() {
        let (_env, _root) = crate::paths::testenv::folders("window-page-policy");
        let page = respond(&Request::builder().uri("echo://localhost/").body(Vec::new()).expect("request"));
        let csp = page.headers()["Content-Security-Policy"].to_str().unwrap().to_string();
        assert_eq!(csp, window_csp(&[]));
        let html = String::from_utf8(page.into_body().into_owned()).unwrap();
        assert!(html.contains(&format!("<meta name=\"echo-net\" content=\"{}\">", net_key(&[]))), "the page knows its key");
        assert_eq!(state()["net"], net_key(&[]), "and /api/state the current one: the same, so no reload");
    }

    #[test]
    fn a_paste_types_as_xterm_would() {
        assert_eq!(paste_bytes("a\r\nb\nc".into(), false), b"a\rb\rc");
        assert_eq!(paste_bytes("a\nb".into(), true), b"\x1b[200~a\rb\x1b[201~");
        // A forged end mark can't let the rest run as keys.
        assert_eq!(paste_bytes("x\x1b[201~rm -rf\n".into(), true), b"\x1b[200~xrm -rf\r\x1b[201~");
        assert_eq!(paste_bytes(String::new(), true), [0x16]);
    }

    #[test]
    fn a_normal_window_opens_no_shell() {
        assert!(!shell_allowed(false) && shell_allowed(true));
        // The page's own request outside the self-test: refused before anything starts.
        assert!(!SELFTEST.load(std::sync::atomic::Ordering::SeqCst));
        let reply = handle(r#"{"cmd":"pty_open","kind":"shell","key":"t","cols":80,"rows":24}"#).reply.unwrap();
        assert_eq!((&reply["fn"], &reply["args"][0]["ok"]), (&json!("ptyOpened"), &json!(false)), "{reply}");
        assert!(reply["args"][0]["error"].as_str().is_some_and(|e| e.contains("no terminal of kind")), "{reply}");
    }

    #[test]
    fn a_reply_reaches_the_page_as_its_handler_and_arguments_the_window_by_one_script_served_as_json() {
        let r = notice("a bad run id").reply.unwrap();
        assert_eq!(r, json!({"fn": "notice", "args": ["a bad run id"]}));
        // The window: one call of the page's dispatcher, the reply as a JSON literal (no script of its own).
        let js = reply_script(&r);
        let arg = js.strip_prefix("window.echo && window.echo.reply(").and_then(|s| s.strip_suffix(')')).unwrap();
        assert_eq!(serde_json::from_str::<Value>(arg).unwrap(), r, "{js}");
        // Served: the same JSON in /ipc's answer, which the page dispatches without evaluating anything (#725).
        let body = br#"{"cmd":"pty_open","kind":"shell","key":"t","cols":80,"rows":24}"#;
        let (status, answer) = served_ipc(body);
        assert_eq!((status, &answer["reply"]["fn"], &answer["reply"]["args"][0]["ok"]), (200, &json!("ptyOpened"), &json!(false)), "{answer}");
    }

    /// One POST to the served window's /ipc, from its page (the cookie and the Origin): the status and the JSON answer.
    fn served_ipc(body: &[u8]) -> (u16, Value) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let server = {
            let origin = origin.clone();
            std::thread::spawn(move || serve_conn(&listener.accept().unwrap().0, &origin, "t0k", "echo_serve_test"))
        };
        let mut c = std::net::TcpStream::connect(origin.trim_start_matches("http://")).unwrap();
        write!(c, "POST /ipc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nCookie: echo_serve_test=t0k\r\nOrigin: {origin}\r\n\r\n", body.len()).unwrap();
        c.write_all(body).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        server.join().unwrap();
        let status = out.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(out.split_once("\r\n\r\n").unwrap().1).unwrap())
    }

    #[test]
    fn only_frames_inside_a_call_are_served() {
        let (_env, _) = crate::paths::testenv::folders("window-frames");
        // Rejected before touching the disk: traversal, absolute paths, non-frame files.
        assert!(frame_file("../etc/passwd").is_none());
        assert!(frame_file("x/../../etc/passwd").is_none());
        assert!(frame_file("x/frames/../../meta.json").is_none());
        assert!(frame_file("x/notes.md").is_none());
        assert!(call_dir("../x").is_none() && call_dir("/abs").is_none() && call_dir("a/b").is_none() && call_dir("").is_none());
    }

    #[test]
    fn only_the_windows_own_page_reaches_its_actions() {
        for base in ["echo://localhost/", "http://echo.localhost/"] {
            let b = base.trim_end_matches('/');
            for ok in ["/", "/index.html", "/#call/2026-10-23_090000-x/minutes", "/?x=1"] {
                assert!(from_page(&format!("{b}{ok}"), base), "{b}{ok}");
            }
            for no in ["/minutes/2026-10-23_090000-x?v=1", "/selftest/frame", "/assets/app.js", "/index.html/x", ""] {
                assert!(!from_page(&format!("{b}{no}"), base), "{b}{no}");
            }
        }
        assert!(!from_page("https://localhost/", "echo://localhost/"));
        assert!(!from_page("echo://localhostx/", "echo://localhost/"));
        assert!(!from_page("about:blank", "echo://localhost/"));
    }

    #[test]
    fn a_calls_revision_changes_with_what_it_shows() {
        let (_env, root) = crate::paths::testenv::folders("window-rev");
        let d = root.join("home/calls/2026-10-23_090000-x");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("meta.json"), "{}").unwrap();
        let r0 = call_rev(&d);
        assert_eq!(call_rev(&d), r0);
        // An answer appended (no other file changes), a run's owner gone: both show.
        fs::write(d.join("live-asks.jsonl"), "{}\n").unwrap();
        let r1 = call_rev(&d);
        assert_ne!(r1, r0);
        let gone = std::process::Command::new("true").spawn().unwrap();
        let pid = gone.id();
        drop(gone.wait_with_output());
        fs::write(d.join(crate::notes::RUN), json!({ "state": "running", "pid": pid }).to_string()).unwrap();
        let r2 = call_rev(&d);
        assert_ne!(r2, r1);
    }

    #[test]
    fn an_update_is_offered_when_the_users_notes_changed_after_the_minutes() {
        let (_env, root) = crate::paths::testenv::folders("window-notes-changed");
        let d = root.join("home/calls/2026-10-23_090000-x");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("meta.json"), "{}").unwrap();
        let at = |f: &str, ago: u64| fs::File::options().write(true).open(d.join(f)).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(ago)).unwrap();
        // Minutes a session wrote (no run): compared with when they were written.
        fs::write(d.join("notes.md"), "# m").unwrap();
        fs::write(d.join(calls::USER_NOTES), "mine").unwrap();
        at("notes.md", 600);
        at(calls::USER_NOTES, 60);
        assert_eq!(call_detail(&d)["notes_changed"], true);
        at(calls::USER_NOTES, 900);
        assert_eq!(call_detail(&d)["notes_changed"], false);
        // Minutes a run wrote: compared with when that run started (it read the notes then).
        let started = chrono::Local::now() - chrono::Duration::seconds(300);
        fs::write(d.join(crate::notes::RUN), json!({ "state": "done", "started_at": started.to_rfc3339() }).to_string()).unwrap();
        at(calls::USER_NOTES, 400);
        assert_eq!(call_detail(&d)["notes_changed"], false);
        at(calls::USER_NOTES, 100);
        assert_eq!(call_detail(&d)["notes_changed"], true);
    }

    #[test]
    fn a_failed_transcription_gives_its_first_line_as_the_reason() {
        let (_env, root) = crate::paths::testenv::folders("window-transcribe-error");
        let d = root.join("home/calls/2026-10-23_090000-x");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("meta.json"), "{}").unwrap();
        assert_eq!(call_detail(&d)["transcribe_error"], Value::Null);
        fs::write(d.join("transcribe.error"), format!("\n  the model could not be loaded: {}  \nstack line 1\n", "x".repeat(400))).unwrap();
        let e = call_detail(&d)["transcribe_error"].as_str().unwrap().to_owned();
        assert!(e.starts_with("the model could not be loaded: x"));
        assert_eq!(e.chars().count(), 300);
        assert_eq!(call_detail(&d)["status"], "failed");
    }

    #[test]
    fn the_export_has_each_calls_minutes_page_where_its_frame_looks() {
        let (_env, root) = crate::paths::testenv::folders("window-export");
        let with = root.join("home/calls/2026-10-23_090000-with minutes");
        let without = root.join("home/calls/2026-10-23_100000-without");
        for d in [&with, &without] {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("meta.json"), "{}").unwrap();
        }
        fs::write(with.join("notes.md"), "# Kickoff\n\n- Budget agreed [01:02]\n").unwrap();
        let out = root.join("export");
        export(&out).unwrap();
        let page = fs::read_to_string(out.join("minutes/2026-10-23_090000-with minutes/index.html")).unwrap();
        assert!(page.contains("Budget agreed"), "the page itself");
        assert!(out.join("api/call/2026-10-23_100000-without").is_file() && !out.join("minutes/2026-10-23_100000-without").exists());
    }

    #[test]
    fn urls_round_trip() {
        assert_eq!(urldecode(&urlencode("2026-10-09_183453-lumen kickoff/é")), "2026-10-09_183453-lumen kickoff/é");
    }

    #[test]
    fn the_title_strip_minimises_and_resizes_from_its_top_edge() {
        use tao::window::ResizeDirection as D;
        assert!(matches!(window_cmd(r#"{"cmd":"window_min"}"#), Some(WindowCmd::Minimize)));
        assert!(matches!(window_cmd(r#"{"cmd":"window_resize_top","edge":"n"}"#), Some(WindowCmd::ResizeTop(D::North))));
        assert!(matches!(window_cmd(r#"{"cmd":"window_resize_top","edge":"nw"}"#), Some(WindowCmd::ResizeTop(D::NorthWest))));
        assert!(matches!(window_cmd(r#"{"cmd":"window_resize_top","edge":"ne"}"#), Some(WindowCmd::ResizeTop(D::NorthEast))));
        // No edge, or one the page never sends: not a resize.
        assert!(window_cmd(r#"{"cmd":"window_resize_top"}"#).is_none());
        assert!(window_cmd(r#"{"cmd":"window_resize_top","edge":"sw"}"#).is_none());
        // Closing isn't a window command: it goes the save-first way (`closing` → `close_request`).
        assert!(window_cmd(r#"{"cmd":"close_request"}"#).is_none());
        assert!(matches!(closing(r#"{"cmd":"close_request"}"#), Some(Closing::Request)));
    }
}
