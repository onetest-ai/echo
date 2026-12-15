//! Backup and sync: Echo's data folder and settings, sealed file by file on this computer and pushed to a git
//! repository the user names. One computer backs up there; several share it and stay the same.
//!
//! - What goes: every file of the data folder and the config dir but what `left_out` names — audio and video, speech
//!   models, indexes rebuilt from their sources, locks and working files, sign-ins and tokens (`ai.json` and
//!   `brain.json` go without their tokens: `without_tokens`), and this backup's own folder.
//! - Shared or a computer's own (`place`): the data folder and the settings every computer keeps alike (plugins,
//!   dashboards, the Today layout, the jobs' settings) are shared — `shared/`; the rest of the config dir (AI profiles,
//!   the window, …) and what one running Echo keeps for itself (its heartbeat, sessions, a call's minutes run and
//!   transcription markers) are that computer's own — `computers/<id>/`.
//! - How: each file is sealed with XChaCha20-Poly1305 under a key derived from the user's recovery key — its path
//!   inside, the place it is kept the associated data — and kept under a name derived from its path
//!   (`<area>/<2>/<38>`): the repository shows neither names nor text, and git merges what two computers changed file by
//!   file. `group` (sealed) names the main computer; `computers/<id>/info` (sealed) each computer's name and last sync.
//! - A pass (`sync::pass`): fetch, take what the others changed (a file changed on both: a `.jsonl` log merged line by
//!   line, else the main computer's copy wins and the other is set aside in `backup/conflicts/`), then push what changed
//!   here. A file unchanged keeps its sealed copy as it is.
//! - The main computer runs the jobs that read mail, chats and calendars or write for everyone (`runs_shared_jobs`);
//!   a call that came from another computer gets no automatic minutes here (`from_elsewhere`).
//! - Where: `<config dir>/backup/` — `settings.json` (the repository), `key` (owner-only), `computer.json` (this
//!   computer's id and name), `state.json` (what the last pass left), `group.json` (the computers, the main one),
//!   `status.json` (the last pass), `repo/` (the clone). Git runs as the user's own, with their sign-in, never prompting.
//! - When: `echoctl backup now`, Settings → Backup & sync's Sync now, and Echo's job `backup` (every 10 minutes by
//!   default).
//! - Restore or join: `echoctl backup restore <repository>` (`restore`) with the key, before Echo runs.

use crate::paths;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type HmacSha = Hmac<Sha256>;

/// What every sealed file starts with.
const MAGIC: &[u8] = b"EchoBackup1\n";
/// The recovery key as the user keeps it: this, then the key's 32 bytes in URL-safe base64.
const KEY_PREFIX: &str = "echo-backup-1-";
/// A larger file is left out (and counted): git hosts refuse files over 100 MB.
const FILE_MAX: u64 = 50 << 20;
/// One git command at most (a first push of a large data folder is the longest).
const GIT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The file that marks a call folder as come from another computer (never synced).
const SYNCED: &str = ".synced";
const README: &str = "# Echo backup\n\nAn encrypted backup of an Echo setup, shared by the owner's computers: its data folder and \
settings, sealed file by file with the owner's recovery key. Nothing here can be read without that key.\n\nRestore or join on \
another computer, before Echo runs there: `echoctl backup restore <this repository's address>`.\n";

fn dir() -> PathBuf {
    paths::config_dir().join("backup")
}
fn repo_dir() -> PathBuf {
    dir().join("repo")
}

/// The two folders backed up, as they are named in the backup.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Root {
    Data,
    Config,
}

impl Root {
    fn name(self) -> &'static str {
        match self {
            Root::Data => "data",
            Root::Config => "config",
        }
    }
    fn of(name: &str) -> Option<Root> {
        [Root::Data, Root::Config].into_iter().find(|r| r.name() == name)
    }
}

/// Why a file of `root` at `rel` (`/`-separated) stays out of the backup, or None when it goes.
fn left_out(root: Root, rel: &str) -> Option<&'static str> {
    let low = rel.to_lowercase();
    let name = low.rsplit('/').next().unwrap_or("");
    let under = |p: &str| low == p || low.starts_with(&format!("{p}/"));
    if low.split('/').any(|c| c == ".git") {
        return Some("git");
    }
    if name == ".ds_store" || [".lock", ".pid", ".tmp", ".part", ".request", ".taking"].iter().any(|e| name.ends_with(e)) {
        return Some("working file");
    }
    const MEDIA: [&str; 14] = ["wav", "m4a", "mp3", "flac", "ogg", "opus", "webm", "aac", "caf", "aif", "aiff", "mp4", "mov", "mkv"];
    if name.rsplit_once('.').is_some_and(|(_, ext)| MEDIA.contains(&ext)) {
        return Some("audio");
    }
    if name.contains(".sqlite") || name.ends_with(".db") {
        return Some("index");
    }
    // What one running Echo keeps for itself — its heartbeat, sessions, events, log, health, calendar, armed
    // recordings, a call's minutes run, claim and transcription marker, a call's mark of coming from another
    // computer: never backed up nor shared (on another computer it would be "recovered", or record a call).
    if root == Root::Data {
        const RUNNING: [&str; 21] = [
            ".echo/watch.json", ".echo/sessions.json", ".echo/session-history.json", ".echo/plugin-events.jsonl", ".echo/claude-versions", ".echo/ax",
            ".echo/agenda.json", ".echo/calendar-failed.json", ".echo/series-armed.json", ".echo/armed.json", ".echo/scheduled.json", ".echo/events.jsonl",
            ".echo/events.1.jsonl", ".echo/app.log", ".echo/health.json", ".echo/quit.asking", ".echo/quit.cancelled", ".echo/attention.json", "bin", ".echo/app.log.1",
            // The Browser panel's tool requests, answers, screenshots and Claude's call log.
            ".echo/browser",
        ];
        let in_call = low.starts_with("calls/") && low.matches('/').count() >= 2;
        let call_state = in_call && (["notes-run.json", ".claimed", ".notes-before-run.md", ".actions-before-run.json", SYNCED, ".transcribing"].contains(&name) || name.starts_with("actions.new"));
        if RUNNING.iter().any(|p| under(p)) || call_state {
            return Some("this computer's");
        }
    }
    let skip: &[(&str, &str)] = match root {
        Root::Data => &[(".echo/trash", "trash"), (".echo/sync-removed", "trash"), (".echo/models", "speech model"), (".echo/plugins/.runs", "working file"), ("recall/intake/facts.bak", "index")],
        Root::Config => &[
            ("backup", "the backup itself"),
            ("jobs-runs/backup.jsonl", "the backup itself"),
            ("models", "speech model"),
            ("nemo-speech", "speech model"),
            ("pdfium", "program"),
            ("bin", "program"),
            ("telemetry", "trace"),
            ("plugins/markets", "downloaded copy"),
            ("minutes-run", "working file"),
            ("claude", "sign-in"),
            ("signin", "sign-in"),
            ("plugins/secrets", "sign-in"),
            ("graph.json", "sign-in"),
            ("transcription-serve.json", "sign-in"),
            ("transcription-server.json", "sign-in"),
            ("telemetry-export.json", "sign-in"),
            ("home.json", "this computer's"),
        ],
    };
    skip.iter().find(|(p, _)| under(p)).map(|(_, why)| *why)
}

/// Where a file that goes is kept: shared by every computer, or this computer's own.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Shared,
    Mine,
}

/// Where the file of `root` at `rel` goes, or None when it stays out (`left_out`).
fn place(root: Root, rel: &str) -> Option<Place> {
    left_out(root, rel).is_none().then_some(())?;
    let low = rel.to_lowercase();
    let name = low.rsplit('/').next().unwrap_or("");
    let under = |p: &str| low == p || low.starts_with(&format!("{p}/"));
    let _ = name;
    let shared = match root {
        // The data folder is everyone's (what a running Echo keeps for itself stays out: `left_out`).
        Root::Data => true,
        // The settings every computer keeps alike; the rest of the config dir is this computer's.
        Root::Config => ["plugins.json", "dashboards", "today-layout.json", "jobs.json"].iter().any(|p| under(p)) || (under("plugins") && !under("plugins/grants")),
    };
    Some(if shared { Place::Shared } else { Place::Mine })
}

/// Settings files that may hold a key or token beside what they set: backed up with those taken out (`without_tokens`).
const KEYED: [&str; 2] = ["ai.json", "brain.json"];

/// The settings in the data folder's `config.json` that belong to one computer (its speech model and GPU, its window,
/// its folders and calendar command, its capture): never shared, each computer keeps its own (`sync::content`).
const MACHINE_KEYS: [&str; 13] = ["model", "use_gpu", "hide_dock_icon", "own_title_bar", "calendar_command", "notes_in", "drafts", "onedrive", "echo_cancel", "follow_app_mute", "capture_ui", "capture_chat", "capture_frames"];

/// A settings file as backed up: every `token`, `key` and `api_key` in it taken out (signed in again after a restore).
fn without_tokens(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut v = serde_json::from_slice::<Value>(bytes).ok()?;
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for k in ["token", "key", "api_key"] {
                    m.remove(k);
                }
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    serde_json::to_vec_pretty(&v).ok()
}

// ── the key ──────────────────────────────────────────────────────────────────────────────────

/// What the recovery key opens: the sealing key and the naming key.
struct Keys {
    seal: XChaCha20Poly1305,
    name: [u8; 32],
}

fn derive(master: &[u8; 32], label: &str) -> [u8; 32] {
    let mut m = <HmacSha as Mac>::new_from_slice(master).expect("any key length");
    m.update(label.as_bytes());
    let mut k = [0u8; 32];
    k.copy_from_slice(&m.finalize().into_bytes());
    k
}

impl Keys {
    fn of(master: &[u8; 32]) -> Keys {
        Keys { seal: XChaCha20Poly1305::new(chacha20poly1305::Key::from_slice(&derive(master, "echo backup: seal"))), name: derive(master, "echo backup: name") }
    }

    /// Where the file at `logical` (`data/…`, `config/…`) is kept in the repository, under `area` (`shared`,
    /// `computers/<id>`).
    fn blob(&self, area: &str, logical: &str) -> String {
        let mut m = <HmacSha as Mac>::new_from_slice(&self.name).expect("any key length");
        m.update(logical.as_bytes());
        let h: String = m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("{area}/{}/{}", &h[..2], &h[2..40])
    }

    /// A file sealed for `blob`: its path inside, then its bytes.
    fn seal_file(&self, blob: &str, logical: &str, content: &[u8]) -> Result<Vec<u8>> {
        self.seal(blob, &[logical.as_bytes(), b"\n", content].concat())
    }

    /// The path and bytes sealed at `blob`, or None when this key didn't seal them there or the path inside isn't the
    /// one `blob` is named by.
    fn open_file(&self, blob: &str, bytes: &[u8]) -> Option<(String, Vec<u8>)> {
        let plain = self.open(blob, bytes)?;
        let at = plain.iter().position(|b| *b == b'\n')?;
        let logical = String::from_utf8(plain[..at].to_vec()).ok()?;
        let (area, _) = blob.rsplit_once('/')?.0.rsplit_once('/')?;
        (self.blob(area, &logical) == blob).then(|| (logical, plain[at + 1..].to_vec()))
    }

    fn seal(&self, aad: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).map_err(|e| anyhow!("no randomness: {e}"))?;
        let sealed = self.seal.encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: aad.as_bytes() }).map_err(|_| anyhow!("can't seal"))?;
        Ok([MAGIC, &nonce[..], &sealed].concat())
    }

    /// The text sealed as `aad`, or None when this key didn't seal it there (another key, another file, changed).
    fn open(&self, aad: &str, bytes: &[u8]) -> Option<Vec<u8>> {
        let rest = bytes.strip_prefix(MAGIC)?;
        (rest.len() > 24).then_some(())?;
        self.seal.decrypt(XNonce::from_slice(&rest[..24]), Payload { msg: &rest[24..], aad: aad.as_bytes() }).ok()
    }
}

/// The recovery key as typed or pasted (spaces and line breaks ignored).
fn parse_key(text: &str) -> Result<[u8; 32]> {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let b64 = t.strip_prefix(KEY_PREFIX).ok_or_else(|| anyhow!("that isn't an Echo recovery key (it starts with {KEY_PREFIX})"))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b64).map_err(|_| anyhow!("that recovery key is mistyped"))?;
    bytes.try_into().map_err(|_| anyhow!("that recovery key is mistyped"))
}

fn format_key(k: &[u8; 32]) -> String {
    format!("{KEY_PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(k))
}

/// A file only the user may read, written in one step.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or_else(|| anyhow!("no folder"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let written = opts.open(&tmp).and_then(|mut f| f.write_all(bytes)).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(written?)
}

fn stored_key() -> Option<[u8; 32]> {
    parse_key(&fs::read_to_string(dir().join("key")).ok()?).ok()
}

/// This computer's key, made the first time it is asked for (never over a key file that can't be read).
fn key() -> Result<[u8; 32]> {
    match fs::read_to_string(dir().join("key")) {
        Ok(t) => return parse_key(&t).with_context(|| format!("the backup's key file {} is damaged: put the recovery key back in it", dir().join("key").display())),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        Err(_) => {}
    }
    let mut k = [0u8; 32];
    getrandom::fill(&mut k).map_err(|e| anyhow!("no randomness: {e}"))?;
    write_private(&dir().join("key"), format_key(&k).as_bytes())?;
    Ok(k)
}

/// The recovery key to keep (made if there is none yet). Never inside a run Echo started.
pub fn recovery_key() -> Result<String> {
    not_in_run()?;
    Ok(format_key(&key()?))
}

fn not_in_run() -> Result<()> {
    if crate::notes::headless() {
        bail!("refused inside a run Echo started: only you set up, restore or read the backup's key");
    }
    Ok(())
}

// ── settings and status ──────────────────────────────────────────────────────────────────────

/// The repository backed up to, if one is set.
pub fn remote() -> Option<String> {
    let v: Value = serde_json::from_slice(&fs::read(dir().join("settings.json")).ok()?).ok()?;
    v["remote"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

/// A repository's address as git takes it: a URL, `user@host:path` or a folder; never one git would read as an option.
fn check_remote(r: &str) -> Result<()> {
    if r.is_empty() || r.len() > 500 || r.starts_with('-') || r.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("that isn't a repository's address: give its URL (https://… or git@host:owner/name.git) or a folder");
    }
    if let Some((scheme, rest)) = r.split_once("://") {
        let user = rest.split('/').next().and_then(|auth| auth.rsplit_once('@')).map(|(u, _)| u);
        if user.is_some_and(|u| u.contains(':') || scheme.to_lowercase().starts_with("http")) {
            bail!("leave the password or token out of the address: git signs in on its own (`gh auth login`, an SSH key)");
        }
    }
    Ok(())
}

/// Set the repository (`None`: stop backing up; the key stays). The key is made now if there is none.
pub fn set_remote(r: Option<&str>) -> Result<Value> {
    not_in_run()?;
    let r = r.map(str::trim).filter(|s| !s.is_empty());
    if let Some(r) = r {
        check_remote(r)?;
        key()?;
    }
    fs::create_dir_all(dir())?;
    // Another repository, or none: what the last pass left is forgotten (the next one compares file by file). The same
    // one set again: started over from this data folder, an older backup put back still refused (`State::forget`).
    if r.map(str::to_owned) != remote() {
        let _ = fs::remove_dir_all(repo_dir());
        let _ = fs::remove_file(dir().join("state.json"));
        let _ = fs::remove_file(dir().join("group.json"));
    } else if r.is_some() {
        sync::State::forget();
    }
    paths::write_atomic(&dir().join("settings.json"), &serde_json::to_vec_pretty(&json!({ "remote": r }))?)?;
    Ok(view())
}

fn status() -> Value {
    fs::read(dir().join("status.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// A backup running now (here or in another process): its process wrote `run.pid` once it held `run.lock`.
fn running() -> bool {
    fs::read_to_string(dir().join("run.pid")).ok().and_then(|s| s.trim().parse().ok()).is_some_and(crate::app::process_alive)
}

/// What Settings → Backup & sync and `echoctl backup status` show (never the key): the repository, the last pass, the
/// computers sharing it, which is the main one and which is this one.
pub fn view() -> Value {
    let g = group();
    let me = computer().ok();
    json!({
        "remote": remote(),
        "key_made": stored_key().is_some(),
        "running": running(),
        "every_minutes": crate::jobs::number("backup", "every"),
        "last": status(),
        "this": me.as_ref().map(|c| json!({ "id": c.id, "name": c.name })),
        "main": g.main,
        "computers": g.computers,
        "conflicts": conflicts::list(),
    })
}

// ── this computer and the others ─────────────────────────────────────────────────────────────

/// This computer in the group: a random id of its own, and its name.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
struct Computer {
    id: String,
    name: String,
}

/// This computer's name as its system gives it.
fn computer_name() -> String {
    #[cfg(windows)]
    let n = std::env::var("COMPUTERNAME").unwrap_or_default();
    #[cfg(not(windows))]
    let n = {
        use crate::app::NoWindow as _;
        let mac = Command::new("scutil").no_window().args(["--get", "ComputerName"]).output().ok().filter(|o| o.status.success());
        let host = || Command::new("hostname").no_window().output().ok().filter(|o| o.status.success());
        mac.or_else(host).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
    };
    let n: String = n.chars().filter(|c| !c.is_control()).take(64).collect();
    if n.is_empty() { "This computer".into() } else { n }
}

/// This computer's id and name, made the first time.
fn computer() -> Result<Computer> {
    if let Some(c) = fs::read(dir().join("computer.json")).ok().and_then(|b| serde_json::from_slice::<Computer>(&b).ok()).filter(|c| valid_id(&c.id)) {
        return Ok(c);
    }
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|e| anyhow!("no randomness: {e}"))?;
    let c = Computer { id: hex(&b), name: computer_name() };
    set_computer(&c)?;
    Ok(c)
}

fn set_computer(c: &Computer) -> Result<()> {
    fs::create_dir_all(dir())?;
    Ok(paths::write_atomic(&dir().join("computer.json"), &serde_json::to_vec_pretty(c)?)?)
}

/// A computer's id as Echo makes them: 16 hex digits.
fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// The computers sharing the repository as the last pass saw them, and the main one.
#[derive(serde::Serialize, serde::Deserialize, Default, Clone, Debug)]
struct Group {
    main: Option<String>,
    #[serde(default)]
    computers: Vec<Value>,
}

fn group() -> Group {
    fs::read(dir().join("group.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Does this computer run the jobs that read mail, chats and calendars and write for every computer (the thread sync,
/// the fetch, Needs you now, prep, Intake's reading, plugins' routines)? Yes without a repository, as the main
/// computer, or while no computer is main yet.
pub fn runs_shared_jobs() -> bool {
    if remote().is_none() {
        return true;
    }
    match group().main {
        None => true,
        Some(m) => computer().is_ok_and(|c| c.id == m),
    }
}

/// Did the call in `dir` come from another computer (its minutes are that computer's to write)?
pub fn from_elsewhere(dir: &Path) -> bool {
    dir.join(SYNCED).exists()
}

/// Make this computer the main one: it runs the shared jobs from its next pass, the others stop.
pub fn make_main() -> Result<Value> {
    not_in_run()?;
    let me = computer()?;
    remote().ok_or_else(|| anyhow!("no repository is set: `echoctl backup set <repository>` or Settings → Backup & sync"))?;
    fs::create_dir_all(dir())?;
    paths::write_atomic(&dir().join("make-main"), me.id.as_bytes())?;
    back_up()
}

// ── git ──────────────────────────────────────────────────────────────────────────────────────

/// Run git in `dir` as the user's own (their sign-in), never prompting; its output, or its error in its words.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_bytes(dir, args).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// `git`, its output as bytes (a file as a commit held it).
fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    use crate::app::NoWindow as _;
    let mut c = Command::new("git").no_window();
    // No hooks, no signing, no filters (LFS) nor line-ending changes, no links: what the repository holds, as it is.
    let off = ["-c", "core.hooksPath=", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "core.symlinks=false", "-c", "filter.lfs.smudge=", "-c", "filter.lfs.process=", "-c", "filter.lfs.required=false"];
    c.arg("-C").arg(dir).args(off).args(args);
    c.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|_| anyhow!("git isn't installed: install it (on a Mac, Xcode's command line tools: `xcode-select --install`), then try again"))?;
    let (mut out, mut err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let out_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let t0 = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if t0.elapsed() > GIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("git {} took longer than {} minutes", args.first().copied().unwrap_or(""), GIT_TIMEOUT.as_secs() / 60);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (out, err) = (out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default());
    if !status.success() {
        let why = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        bail!("git {} failed: {}", args.first().copied().unwrap_or(""), if why.is_empty() { format!("{status}") } else { why });
    }
    Ok(out)
}

/// The clone of `remote` backups go to, cloned the first time; refused when the repository holds a backup this key
/// can't open (another computer's, another key's) or anything that isn't a backup.
fn open_repo(remote: &str, keys: &Keys) -> Result<PathBuf> {
    let repo = repo_dir();
    if repo.join(".git").is_dir() {
        if git(&repo, &["remote", "get-url", "origin"]).is_ok_and(|u| u.trim() == remote) {
            return Ok(repo);
        }
        fs::remove_dir_all(&repo)?;
    }
    fs::create_dir_all(dir())?;
    let tmp = dir().join("clone.tmp");
    clone(remote, &tmp)?;
    let theirs = repo_entries(&tmp);
    let ok = match fs::read(tmp.join("group")) {
        Ok(b) => keys.open("group", &b).is_some(),
        Err(_) => theirs.iter().all(|n| n == "README.md" || n == ".gitattributes"),
    };
    if !ok {
        let _ = fs::remove_dir_all(&tmp);
        bail!("that repository holds files this computer's backup key didn't write: use an empty repository made for Echo's backup");
    }
    fs::rename(&tmp, &repo)?;
    Ok(repo)
}

/// Clone `remote` to `to` with links checked out as plain files; refused when the repository holds a link or a
/// submodule (`no_links`).
fn clone(remote: &str, to: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(to);
    let to_s = to.to_string_lossy().into_owned();
    git(&dir(), &["clone", "--quiet", "-c", "core.symlinks=false", "--", remote, &to_s])
        .map_err(|e| anyhow!("{e:#} — check the address and that git on this computer can reach it (`git clone {remote}`)"))?;
    if let Err(e) = no_links(to, "HEAD") {
        let _ = fs::remove_dir_all(to);
        return Err(e);
    }
    Ok(())
}

/// Refused when the commit `rev` holds a link or a submodule: a backup never does, and one could point anywhere on this
/// computer. (An empty repository has no commit: nothing to refuse.)
fn no_links(repo: &Path, rev: &str) -> Result<()> {
    let Ok(tree) = git(repo, &["ls-tree", "-r", rev]) else { return Ok(()) };
    if tree.lines().any(|l| l.starts_with("120000") || l.starts_with("160000")) {
        bail!("that repository holds links or submodules, which an Echo backup never does: use an empty repository made for it");
    }
    Ok(())
}

fn repo_entries(repo: &Path) -> Vec<String> {
    fs::read_dir(repo).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".git").collect()).unwrap_or_default()
}

// ── backing up ───────────────────────────────────────────────────────────────────────────────

/// A file that goes: its path in the backup, where it is, its metadata, where it is kept.
type Found = (String, PathBuf, fs::Metadata, Place);

/// Every file of `root` at `base` that goes; what was left out, counted by why. A folder that can't be read stops the
/// pass: what it holds would look gone, and go on every computer.
fn collect(root: Root, base: &Path, skip_dir: Option<&Path>, files: &mut Vec<Found>, left: &mut BTreeMap<&'static str, u64>) -> Result<()> {
    let mut stack = vec![(base.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        let rd = fs::read_dir(&d).with_context(|| format!("{} can't be read: nothing synced", d.display()))?;
        for e in rd {
            let e = e.with_context(|| format!("{} can't be read: nothing synced", d.display()))?;
            let Some(name) = e.file_name().to_str().filter(|n| !n.contains('\\') && !n.contains('\n')).map(str::to_owned) else {
                *left.entry("name not in Unicode").or_default() += 1;
                continue;
            };
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let md = match fs::symlink_metadata(e.path()) {
                Ok(m) => m,
                Err(x) if x.kind() == std::io::ErrorKind::NotFound => continue,
                Err(x) => return Err(x).with_context(|| format!("{} can't be read: nothing synced", e.path().display())),
            };
            if md.file_type().is_symlink() || skip_dir.is_some_and(|s| e.path() == s) {
                continue;
            }
            if let Some(why) = left_out(root, &r) {
                // What isn't the user's (git's own files, the backup's, this computer's pointers) isn't counted.
                if !matches!(why, "git" | "the backup itself" | "this computer's") {
                    *left.entry(why).or_default() += 1;
                }
                continue;
            }
            if md.is_dir() {
                stack.push((e.path(), r));
            } else if md.is_file() {
                if md.len() > FILE_MAX {
                    *left.entry("over 50 MB").or_default() += 1;
                } else if let Some(at) = place(root, &r) {
                    files.push((format!("{}/{r}", root.name()), e.path(), md, at));
                }
            }
        }
    }
    Ok(())
}

fn mtime(md: &fs::Metadata) -> i128 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A path from the backup as a folder's relative path: plain parts only, else None.
fn safe_rel(logical: &str) -> Option<(Root, PathBuf)> {
    let (root, rel) = logical.split_once('/')?;
    let root = Root::of(root)?;
    let p = Path::new(rel);
    let plain = !rel.is_empty() && !rel.contains('\\') && p.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then(|| (root, p.to_path_buf()))
}

/// Back up and sync now, letting more files go than a pass lets go by itself (`sync::MANY_GONE`): the user's yes.
pub fn back_up_allowing_deletions() -> Result<Value> {
    not_in_run()?;
    fs::create_dir_all(dir())?;
    // A pass running now ends first (the yes is for the next one), ten minutes at most.
    let t = Instant::now();
    while running() && t.elapsed() < Duration::from_secs(600) {
        std::thread::sleep(Duration::from_millis(500));
    }
    paths::write_atomic(&dir().join("allow-deletions"), b"yes")?;
    let r = back_up();
    let _ = fs::remove_file(dir().join("allow-deletions"));
    r
}

/// Back up and sync now: take what the other computers changed, push what changed here. One at a time (`run.lock`).
pub fn back_up() -> Result<Value> {
    let remote = remote().ok_or_else(|| anyhow!("no backup repository is set: `echoctl backup set <repository>` or Settings → Backup & sync"))?;
    if paths::home() == paths::config_dir() {
        bail!("Echo has no data folder of its own yet: choose one first (`echoctl home set <folder>`)");
    }
    fs::create_dir_all(dir())?;
    let _lock = crate::app::FileLock::try_take(&dir().join("run.lock"))?.ok_or_else(|| anyhow!("a backup is running already"))?;
    /// `run.pid` goes with the run, a panic too.
    struct Pid;
    impl Drop for Pid {
        fn drop(&mut self) {
            let _ = fs::remove_file(dir().join("run.pid"));
        }
    }
    let _ = fs::write(dir().join("run.pid"), std::process::id().to_string());
    let _pid = Pid;
    let started = chrono::Local::now();
    // A restore whose first pass didn't end: this one is a first one too.
    let first: Option<sync::First> = fs::read(dir().join("first.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let r = sync::pass(&remote, first.as_ref());
    if r.is_ok() && first.is_some() {
        let _ = fs::remove_file(dir().join("first.json"));
    }
    let s = match &r {
        Ok(d) => json!({ "at": started.to_rfc3339(), "ok": true, "files": d.files, "changed": d.changed, "removed": d.removed, "pulled": d.pulled, "conflicts": d.conflicts, "merged": d.merged, "held_deletions": d.held_deletions, "left_out": d.left, "pushed": d.pushed }),
        Err(e) => json!({ "at": started.to_rfc3339(), "ok": false, "error": format!("{e:#}") }),
    };
    paths::write_atomic(&dir().join("status.json"), &serde_json::to_vec_pretty(&s)?)?;
    r.map(|_| s)
}

/// Echo's job `backup`: a pass when a repository is set and the last one is older than the job's minutes.
fn due(now: chrono::DateTime<chrono::Local>) -> bool {
    if remote().is_none() {
        return false;
    }
    let Some(at) = status()["at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else { return true };
    now.signed_duration_since(at).to_std().unwrap_or_default() >= Duration::from_secs(crate::jobs::number("backup", "every") * 60)
}

/// One pass as Echo's job: its run recorded in counts only (a pass with nothing to do leaves none).
pub fn run_job() {
    let run = crate::jobs::begin("backup");
    match back_up() {
        Ok(s) if s["changed"] == 0 && s["pulled"] == 0 && s["removed"] == 0 && s["merged"] == 0 && s["held_deletions"] == 0 => run.done(None),
        Ok(s) => run.done(Some(format!("{} files: {} sent, {} taken, {} merged, {} conflicts", s["files"], s["changed"], s["pulled"], s["merged"], s["conflicts"]))),
        Err(e) => {
            eprintln!("backup: {e:#}");
            run.failed(&format!("{e:#}"));
        }
    }
}

/// The app: a pass when one is due, looked at every minute.
pub fn start_scheduler() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        loop {
            if !crate::notes::quitting() && due(chrono::Local::now()) && !running() {
                run_job();
            }
            std::thread::sleep(Duration::from_secs(60));
        }
    });
}

pub use conflicts::{list as conflicts, resolve};
pub use restore::restore;

mod conflicts;
mod restore;
mod sync;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::testenv;

    /// A bare repository in the test folder, as the user's remote.
    fn bare(root: &Path) -> String {
        let r = root.join("remote.git");
        let st = Command::new("git").args(["init", "--quiet", "--bare"]).arg(&r).status().unwrap();
        assert!(st.success());
        r.to_string_lossy().into_owned()
    }

    fn put(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap_or_default()
    }

    /// A file's text changed, its time moved on (a test writes faster than a file system's clock moves).
    fn edit(p: &Path, text: &str) {
        put(p, text);
        let later = std::time::SystemTime::now() + Duration::from_secs(2);
        fs::File::options().write(true).open(p).unwrap().set_modified(later).unwrap();
    }

    fn all_bytes(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut v = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                if e.file_name() == ".git" {
                    continue;
                }
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    v.push((e.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()));
                }
            }
        }
        v
    }

    fn commits(repo: &Path) -> usize {
        git(repo, &["rev-list", "--count", "HEAD"]).unwrap().trim().parse().unwrap()
    }

    /// Computer A with a call, a thread, an AI profile with a token and a dashboard, backed up to a new repository.
    fn computer_a(root: &Path) -> (String, String) {
        testenv::computer(root, "a");
        let remote = bare(root);
        put(&paths::home().join("calls/2026-11-09_100000-acme-weekly/transcript.md"), "Jane Doe: the Acme renewal is due Friday");
        put(&paths::home().join("calls/2026-11-09_100000-acme-weekly/mic.wav"), "RIFF audio");
        put(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops"}"#);
        put(&paths::config_dir().join("ai.json"), r#"{"profiles":[{"id":"q","name":"Q","token":"sk-acme-token"}]}"#);
        put(&paths::config_dir().join("dashboards/main.json"), r#"{"board":"acme"}"#);
        set_computer(&Computer { id: "aaaaaaaaaaaaaaaa".into(), name: "Studio".into() }).unwrap();
        set_remote(Some(&remote)).unwrap();
        let s = back_up().unwrap();
        assert_eq!(s["ok"], true, "{s}");
        (remote, recovery_key().unwrap())
    }

    /// Computer B joins: a new computer, its own id, starting from A's own settings.
    fn computer_b(root: &Path, remote: &str, key: &str) -> Value {
        testenv::computer(root, "b");
        set_computer(&Computer { id: "bbbbbbbbbbbbbbbb".into(), name: "Laptop".into() }).unwrap();
        restore(remote, key, None, None, true, false).unwrap()
    }

    #[test]
    fn audio_models_indexes_working_files_and_sign_ins_stay_out() {
        for (root, rel) in [
            (Root::Data, "calls/2026-11-09_100000-x/mic.wav"),
            (Root::Data, "calls/x/remote.WAV"),
            (Root::Data, "calls/x/.synced"),
            (Root::Data, "calls/x/.claimed"),
            (Root::Data, "calls/x/notes-run.json"),
            (Root::Data, "calls/x/actions.new-run-2.json"),
            (Root::Data, ".echo/armed.json"),
            (Root::Data, ".echo/scheduled.json"),
            (Root::Data, ".echo/watch.json"),
            (Root::Data, ".echo/events.jsonl"),
            (Root::Data, ".echo/app.log"),
            (Root::Data, ".echo/browser/calls.jsonl"),
            (Root::Data, ".echo/browser/1-2-3.request"),
            (Root::Data, "calls/x/.transcribing"),
            (Root::Data, "recall/intake/knowledge.sqlite-wal"),
            (Root::Data, "recall/intake/facts.bak/2026-11-09/a.json"),
            (Root::Data, ".echo/trash/x.frames/1.png"),
            (Root::Data, ".echo/new-call.lock"),
            (Root::Data, ".plugins/acme/.git/config"),
            (Root::Config, "graph.json"),
            (Root::Config, "claude/p1/.credentials.json"),
            (Root::Config, "plugins/secrets/acme.json"),
            (Root::Config, "plugins/markets/acme/catalog.json"),
            (Root::Config, "signin/acme/token"),
            (Root::Config, "models/parakeet/model.bin"),
            (Root::Config, "backup/key"),
            (Root::Config, "jobs-runs/backup.jsonl"),
            (Root::Config, "home.json"),
            (Root::Config, "transcription-serve.json"),
            (Root::Config, "transcription-server.json"),
        ] {
            assert!(left_out(root, rel).is_some(), "{rel} stays out");
            assert_eq!(place(root, rel), None, "{rel} stays out");
        }
    }

    #[test]
    fn the_data_and_settings_kept_alike_are_shared_and_what_one_echo_keeps_for_itself_is_its_own() {
        for (root, rel) in [
            (Root::Data, "calls/2026-11-09_100000-x/transcript.md"),
            (Root::Data, "calls/2026-11-09_100000-x/notes.md"),
            (Root::Data, "projects/acme-ops/ledger/events.jsonl"),
            (Root::Data, "recall/intake/facts/mail/a.json"),
            (Root::Data, ".echo/config.json"),
            (Root::Data, ".plugins/acme/main.js"),
            (Root::Config, "plugins.json"),
            (Root::Config, "plugins/settings/acme.json"),
            (Root::Config, "dashboards/main.json"),
            (Root::Config, "today-layout.json"),
            (Root::Config, "jobs.json"),
        ] {
            assert_eq!(place(root, rel), Some(Place::Shared), "{rel}");
        }
        for (root, rel) in [
            (Root::Config, "ai.json"),
            (Root::Config, "brain.json"),
            (Root::Config, "window-layout.json"),
            (Root::Config, "plugins/grants/acme.json"),
        ] {
            assert_eq!(place(root, rel), Some(Place::Mine), "{rel}");
        }
    }

    #[test]
    fn settings_go_without_their_tokens_and_keys() {
        let s = String::from_utf8(without_tokens(br#"{"profiles":[{"id":"q","token":"sk-secret","base_url":"http://localhost:11434"}],"key":"k-acme","api_key":"a"}"#).unwrap()).unwrap();
        assert!(!s.contains("sk-secret") && !s.contains("k-acme") && !s.contains("api_key") && s.contains("localhost:11434"), "{s}");
        assert!(without_tokens(b"not json token=x").is_none(), "a file that can't be read never goes as it is");
    }

    #[test]
    fn a_recovery_key_reads_back_as_written_and_a_mistyped_one_is_refused() {
        let k = [7u8; 32];
        let text = format_key(&k);
        assert_eq!(parse_key(&format!("  {}\n{} ", &text[..20], &text[20..])).unwrap(), k);
        assert!(parse_key("hello").is_err());
        assert!(parse_key(&text[..text.len() - 2]).is_err());
    }

    #[test]
    fn a_repository_address_that_git_would_read_as_an_option_or_that_holds_a_token_is_refused() {
        for bad in ["", "--upload-pack=touch x", "-c", "https://acme.example/a b", "a\nb", "https://jane:ghp_secret@github.com/acme/b.git", "https://ghp_secret@github.com/acme/b.git"] {
            assert!(check_remote(bad).is_err(), "{bad:?}");
        }
        for good in ["https://github.com/acme/echo-backup.git", "git@github.com:acme/echo-backup.git", "ssh://git@github.com/acme/b.git", "/Volumes/Disk/echo.git"] {
            assert!(check_remote(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn a_file_sealed_for_one_place_opens_only_there() {
        let keys = Keys::of(&[3u8; 32]);
        let blob = keys.blob("shared", "data/calls/a/transcript.md");
        let sealed = keys.seal_file(&blob, "data/calls/a/transcript.md", b"hello").unwrap();
        assert_eq!(keys.open_file(&blob, &sealed), Some(("data/calls/a/transcript.md".into(), b"hello".to_vec())));
        let other = keys.blob("shared", "data/calls/b/transcript.md");
        assert_eq!(keys.open_file(&other, &sealed), None, "moved to another file's place");
        assert_eq!(Keys::of(&[4u8; 32]).open_file(&blob, &sealed), None, "another key");
    }

    #[test]
    fn a_backup_seals_every_file_and_shows_no_name_or_text() {
        let (_env, root) = testenv::folders("backup-sealed");
        let (remote, _) = computer_a(&root);
        assert!(status()["left_out"]["audio"].as_u64().unwrap() >= 1);
        let check = root.join("check");
        git(&root, &["clone", "--quiet", &remote, &check.to_string_lossy()]).unwrap();
        let files = all_bytes(&check);
        assert!(files.iter().any(|(p, _)| p.starts_with("shared/")) && files.iter().any(|(p, _)| p.starts_with("computers/aaaaaaaaaaaaaaaa/")), "{files:?}");
        for (path, bytes) in &files {
            for secret in ["acme", "Acme", "Jane", "transcript", "token", "RIFF", "profile", "Studio"] {
                assert!(!path.contains(secret), "{path} names {secret}");
                if !path.ends_with("README.md") {
                    assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "{path} holds {secret}");
                }
            }
        }
    }

    #[test]
    fn an_unchanged_file_keeps_its_sealed_copy_so_git_stores_only_what_changed() {
        let (_env, root) = testenv::folders("backup-changes");
        let (_, _) = computer_a(&root);
        put(&paths::home().join("calls/b/transcript.md"), "two");
        back_up().unwrap();
        let repo = repo_dir();
        let before = (commits(&repo), all_bytes(&repo));
        let s = back_up().unwrap();
        assert_eq!((s["changed"].as_u64(), s["pushed"].as_bool()), (Some(0), Some(false)), "{s}");
        assert_eq!((commits(&repo), all_bytes(&repo)), before);
        edit(&paths::home().join("calls/2026-11-09_100000-acme-weekly/transcript.md"), "edited");
        fs::remove_dir_all(paths::home().join("calls/b")).unwrap();
        let s = back_up().unwrap();
        assert_eq!((s["changed"].as_u64(), s["removed"].as_u64()), (Some(1), Some(1)), "{s}");
        let changed = git(&repo, &["diff", "--name-only", "HEAD~1", "HEAD"]).unwrap();
        assert_eq!(changed.lines().filter(|l| l.starts_with("shared/")).count(), 2, "the edited copy and the gone one: {changed}");
    }

    #[test]
    fn a_second_computer_joins_with_the_data_and_starts_from_the_main_computers_settings_as_its_own() {
        let (_env, root) = testenv::folders("backup-join");
        let (remote, key) = computer_a(&root);
        let v = computer_b(&root, &remote, &key);
        assert_eq!(v["this"]["name"], "Laptop", "{v}");
        assert_eq!(v["settings_from"], "Studio");
        assert_eq!(v["main"], "aaaaaaaaaaaaaaaa");
        assert_eq!(read(&paths::home().join("calls/2026-11-09_100000-acme-weekly/transcript.md")), "Jane Doe: the Acme renewal is due Friday");
        assert!(!paths::home().join("calls/2026-11-09_100000-acme-weekly/mic.wav").exists(), "no audio");
        assert!(read(&paths::config_dir().join("dashboards/main.json")).contains("acme"));
        let ai = read(&paths::config_dir().join("ai.json"));
        assert!(ai.contains("\"Q\"") && !ai.contains("sk-acme-token"), "{ai}");
        // Its own: a call from A gets no automatic minutes here, and A runs the shared jobs.
        assert!(from_elsewhere(&paths::home().join("calls/2026-11-09_100000-acme-weekly")));
        assert!(!runs_shared_jobs());
        let noon = chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap();
        assert!(["needs", "thread_sync", "fetch", "prep"].iter().all(|j| crate::jobs::paused(j, noon)), "the main computer's jobs");
        assert!(!crate::jobs::paused("brain_reader", noon), "its own index is built here");
        assert_eq!(view()["computers"].as_array().unwrap().len(), 2);
        // B's own settings went to its own place: A's stay A's.
        let repo = repo_dir();
        assert!(git(&repo, &["ls-files", "computers/bbbbbbbbbbbbbbbb"]).unwrap().lines().count() >= 2);
        testenv::computer(&root, "a");
        assert!(runs_shared_jobs());
        assert!(!from_elsewhere(&paths::home().join("calls/2026-11-09_100000-acme-weekly")));
    }

    #[test]
    fn what_one_computer_changes_the_other_takes_and_a_gone_call_leaves_no_folder() {
        let (_env, root) = testenv::folders("backup-two-way");
        let (remote, key) = computer_a(&root);
        computer_b(&root, &remote, &key);
        // B writes notes on A's call and records a call of its own.
        put(&paths::home().join("calls/2026-11-09_100000-acme-weekly/my-notes.md"), "from the laptop");
        put(&paths::home().join("calls/2026-11-10_090000-b-call/transcript.md"), "recorded on the laptop");
        back_up().unwrap();
        testenv::computer(&root, "a");
        let s = back_up().unwrap();
        assert!(s["pulled"].as_u64().unwrap() >= 2, "{s}");
        assert_eq!(read(&paths::home().join("calls/2026-11-09_100000-acme-weekly/my-notes.md")), "from the laptop");
        assert!(from_elsewhere(&paths::home().join("calls/2026-11-10_090000-b-call")), "B's call: B writes its minutes");
        // A renames its call (a minutes run does) and changes the thread.
        fs::rename(paths::home().join("calls/2026-11-09_100000-acme-weekly"), paths::home().join("calls/2026-11-09_100000-acme-renewal")).unwrap();
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops 2"}"#);
        back_up().unwrap();
        testenv::computer(&root, "b");
        back_up().unwrap();
        assert!(!paths::home().join("calls/2026-11-09_100000-acme-weekly").exists(), "the old folder is gone, its mark too");
        assert_eq!(read(&paths::home().join("calls/2026-11-09_100000-acme-renewal/my-notes.md")), "from the laptop");
        assert!(read(&paths::home().join("projects/acme-ops/profile.json")).contains("ops 2"));
    }

    #[test]
    fn a_file_changed_on_both_keeps_the_main_computers_copy_a_threads_work_log_keeps_both_and_own_settings_stay() {
        let (_env, root) = testenv::folders("backup-conflict");
        let (remote, key) = computer_a(&root);
        put(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n");
        put(&paths::home().join(".echo/config.json"), r#"{"languages":["en"],"use_gpu":true}"#);
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        assert_eq!(read(&paths::home().join(".echo/config.json")).contains("use_gpu"), false, "A's own GPU setting isn't B's");
        edit(&paths::home().join(".echo/config.json"), r#"{"languages":["en"],"use_gpu":false}"#);
        assert_eq!(back_up().unwrap()["changed"], 0, "B's GPU setting is its own: not sent");
        // B and A change the same files before either syncs.
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"laptop's"}"#);
        edit(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n{\"n\":\"b\"}\n");
        testenv::computer(&root, "a");
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"studio's"}"#);
        edit(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n{\"n\":\"a\"}\n");
        edit(&paths::home().join(".echo/config.json"), r#"{"languages":["en","uk"],"use_gpu":true}"#);
        back_up().unwrap();
        testenv::computer(&root, "b");
        let s = back_up().unwrap();
        assert_eq!((s["conflicts"].as_u64(), s["merged"].as_u64()), (Some(1), Some(1)), "{s}");
        let doc = |p: &str| serde_json::from_str::<Value>(&read(&paths::home().join(p))).unwrap();
        assert_eq!(doc("projects/acme-ops/profile.json")["name"], "studio's", "the main computer's value shows");
        assert_eq!(read(&paths::home().join("projects/acme-ops/ledger/events.jsonl")), "{\"n\":1}\n{\"n\":\"a\"}\n{\"n\":\"b\"}\n", "a thread's work log keeps both computers' events");
        let waiting = conflicts();
        assert_eq!(waiting.as_array().unwrap().len(), 1, "{waiting}");
        let c = &waiting[0];
        assert_eq!((c["kind"].as_str(), c["path"][0].as_str()), (Some("field"), Some("name")), "{c}");
        let vals: Vec<(&str, &str, bool)> = c["values"].as_array().unwrap().iter().map(|v| (v["name"].as_str().unwrap(), v["value"].as_str().unwrap(), v["shown"] == true)).collect();
        assert!(vals.contains(&("Laptop", "laptop's", false)) && vals.contains(&("Studio", "studio's", true)), "{vals:?}");
        let cfg = read(&paths::home().join(".echo/config.json"));
        assert!(cfg.contains("uk") && cfg.contains("\"use_gpu\": false"), "A's languages, B's own GPU setting: {cfg}");
        testenv::computer(&root, "a");
        back_up().unwrap();
        assert_eq!(read(&paths::home().join("projects/acme-ops/ledger/events.jsonl")), "{\"n\":1}\n{\"n\":\"a\"}\n{\"n\":\"b\"}\n", "the same log on both");
        assert_eq!(serde_json::from_str::<Value>(&read(&paths::home().join("projects/acme-ops/profile.json"))).unwrap()["name"], "studio's");
        assert_eq!(conflicts().as_array().unwrap().len(), 1, "the record reached the main computer too");
        assert_eq!(serde_json::from_str::<Value>(&read(&paths::home().join(".echo/config.json"))).unwrap()["use_gpu"], true, "A keeps its own");
    }

    #[test]
    fn many_files_gone_at_once_wait_for_the_users_yes_and_a_folder_that_cant_be_read_stops_the_pass() {
        let (_env, root) = testenv::folders("backup-many-gone");
        let (remote, key) = computer_a(&root);
        for i in 0..40 {
            put(&paths::home().join(format!("calls/2026-11-0{}_1000{i:02}-x/transcript.md", 1 + i % 8)), "t");
        }
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        testenv::computer(&root, "a");
        // A folder that can't be read: nothing sent, nothing removed.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let calls = paths::home().join("calls");
            fs::set_permissions(&calls, fs::Permissions::from_mode(0o000)).unwrap();
            let e = back_up().unwrap_err();
            fs::set_permissions(&calls, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(format!("{e:#}").contains("can't be read"), "{e:#}");
        }
        // Forty calls gone at once: they wait for the user's yes, the rest goes on.
        for e in fs::read_dir(paths::home().join("calls")).unwrap().flatten() {
            if e.file_name().to_string_lossy().ends_with("-x") {
                fs::remove_dir_all(e.path()).unwrap();
            }
        }
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"still sent"}"#);
        let s = back_up().unwrap();
        assert_eq!((s["held_deletions"].as_u64(), s["removed"].as_u64(), s["changed"].as_u64()), (Some(40), Some(0), Some(1)), "{s}");
        testenv::computer(&root, "b");
        back_up().unwrap();
        assert!(read(&paths::home().join("projects/acme-ops/profile.json")).contains("still sent"));
        assert_eq!(fs::read_dir(paths::home().join("calls")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with("-x")).count(), 40, "nothing removed on B yet");
        // The user's yes on A: they go on B too — moved aside, not deleted.
        testenv::computer(&root, "a");
        assert_eq!(back_up_allowing_deletions().unwrap()["removed"], 40);
        testenv::computer(&root, "b");
        let s = back_up().unwrap();
        assert!(s["pulled"].as_u64().unwrap() >= 40, "{s}");
        assert!(fs::read_dir(paths::home().join("calls")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with("-x")), "no folder left behind");
        assert!(all_bytes(&paths::state_dir().join("sync-removed")).len() >= 40, "kept aside in the data folder");
    }

    #[test]
    fn a_file_echo_holds_waits_and_is_taken_at_a_later_pass_never_sent_over_meanwhile() {
        let (_env, root) = testenv::folders("backup-waits");
        let (remote, key) = computer_a(&root);
        put(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n");
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        testenv::computer(&root, "a");
        edit(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n{\"n\":\"a\"}\n");
        back_up().unwrap();
        testenv::computer(&root, "b");
        // B's Echo holds the thread's work while the pass runs, and changes the log meanwhile.
        let lock = crate::app::FileLock::try_take(&paths::home().join("projects/acme-ops/ledger/.lock")).unwrap().unwrap();
        let s = back_up().unwrap();
        assert_eq!(s["left_out"]["waiting for the next pass"], 1, "{s}");
        edit(&paths::home().join("projects/acme-ops/ledger/events.jsonl"), "{\"n\":1}\n{\"n\":\"b\"}\n");
        let s = back_up().unwrap();
        assert_eq!(s["changed"], 0, "B's copy isn't sent over A's while it waits: {s}");
        drop(lock);
        let s = back_up().unwrap();
        assert_eq!(s["merged"], 1, "{s}");
        assert_eq!(read(&paths::home().join("projects/acme-ops/ledger/events.jsonl")), "{\"n\":1}\n{\"n\":\"a\"}\n{\"n\":\"b\"}\n", "A's events, then B's");
        testenv::computer(&root, "a");
        back_up().unwrap();
        assert!(read(&paths::home().join("projects/acme-ops/ledger/events.jsonl")).ends_with("{\"n\":\"b\"}\n"), "B's edit reached the main computer");
    }

    #[test]
    fn a_repository_changed_without_the_key_is_refused_before_anything_is_taken() {
        let (_env, root) = testenv::folders("backup-untrusted");
        let (remote, key) = computer_a(&root);
        computer_b(&root, &remote, &key);
        testenv::computer(&root, "a");
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"later"}"#);
        back_up().unwrap();
        let old = git(&repo_dir(), &["rev-parse", "HEAD~1"]).unwrap();
        // B takes the newer backup.
        testenv::computer(&root, "b");
        back_up().unwrap();
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"later still"}"#);
        testenv::computer(&root, "a");
        // Someone without the key removes a sealed file.
        let other = root.join("other");
        git(&root, &["clone", "--quiet", &remote, &other.to_string_lossy()]).unwrap();
        let victim = git(&other, &["ls-files", "shared"]).unwrap().lines().next().unwrap().to_string();
        git(&other, &["rm", "--quiet", &victim]).unwrap();
        git(&other, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-m", "x"]).unwrap();
        git(&other, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        testenv::computer(&root, "b");
        let before = read(&paths::home().join("projects/acme-ops/profile.json"));
        let e = back_up().unwrap_err();
        assert!(format!("{e:#}").contains("manifest"), "{e:#}");
        assert_eq!(read(&paths::home().join("projects/acme-ops/profile.json")), before, "nothing taken");
        // …or puts an older backup back.
        git(&other, &["push", "--quiet", "--force", "origin", &format!("{}:refs/heads/{}", old.trim(), git(&other, &["symbolic-ref", "--short", "HEAD"]).unwrap().trim())]).unwrap();
        let e = back_up().unwrap_err();
        assert!(format!("{e:#}").contains("older backup"), "{e:#}");
        assert!(read(&paths::home().join("projects/acme-ops/profile.json")).contains("later still"), "nothing taken");
    }

    #[test]
    fn a_restore_asks_whether_this_is_a_reinstalled_computer_or_another_one() {
        let (_env, root) = testenv::folders("backup-which");
        let (remote, key) = computer_a(&root);
        testenv::computer(&root, "b");
        let e = restore(&remote, &key, None, None, false, false).unwrap_err();
        assert!(format!("{e:#}").contains("Studio, the main one") && format!("{e:#}").contains("--new"), "{e:#}");
        assert!(fs::read_dir(paths::home().join("calls")).unwrap().next().is_none());
    }

    #[test]
    fn a_json_file_merges_what_each_side_changed_and_clashes_only_where_both_changed_one_field_differently() {
        let base = json!({"name": "Acme", "stage": "active", "people": {"owner": "Dana", "sponsor": "Ravi"}, "gone": 1});
        let ours = json!({"name": "Acme", "stage": "wrap_up", "people": {"owner": "Jane", "sponsor": "Ravi"}, "gone": 1});
        let theirs = json!({"name": "Acme Corp", "stage": "active", "people": {"owner": "Max", "sponsor": "Ravi"}});
        let (m, c) = conflicts::merge_json(&base, &ours, &theirs, false);
        assert_eq!(m, json!({"name": "Acme Corp", "stage": "wrap_up", "people": {"owner": "Max", "sponsor": "Ravi"}}), "each side's own change, theirs where both changed");
        assert_eq!(c, vec![(vec!["people".to_string(), "owner".to_string()], json!("Jane"), json!("Max"))]);
        assert_eq!(conflicts::merge_json(&base, &ours, &theirs, true).0["people"]["owner"], "Jane", "the main computer's value shows");
    }

    #[test]
    fn a_merged_json_file_keeps_its_keys_in_the_order_they_were_in() {
        let ours = r#"{"zeta":1,"alpha":{"z":true,"a":[{"y":1,"b":2}]},"mid":"x"}"#;
        let theirs = r#"{"zeta":1,"alpha":{"z":true,"a":[{"y":1,"b":2}]},"mid":"y","beta":null}"#;
        let (oo, to) = (serde_json::from_str::<conflicts::Ordered>(ours).unwrap(), serde_json::from_str::<conflicts::Ordered>(theirs).unwrap());
        let (m, _) = conflicts::merge_json(&serde_json::from_str(ours).unwrap(), &serde_json::from_str(ours).unwrap(), &serde_json::from_str(theirs).unwrap(), false);
        let out = conflicts::pretty_in_order(&m, Some(&oo), Some(&to));
        let keys: Vec<&str> = out.lines().filter_map(|l| l.trim().strip_prefix('"').and_then(|r| r.split_once('"')).map(|(k, _)| k)).collect();
        assert_eq!(keys, ["zeta", "alpha", "z", "a", "y", "b", "mid", "beta"], "{out}");
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), m, "the same document");
        // A document already in sorted order comes out as Echo's own pretty writer gives it.
        let sorted = json!({"a": [1, {"b": "x"}], "c": {}, "d": []});
        assert_eq!(conflicts::pretty_in_order(&sorted, None, None), serde_json::to_string_pretty(&sorted).unwrap());
    }

    #[test]
    fn a_file_merged_from_both_computers_counts_as_merged_even_when_a_field_in_it_waits_for_the_user() {
        let (_env, root) = testenv::folders("backup-merged-count");
        let (remote, key) = computer_a(&root);
        put(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops","owner":"Dana"}"#);
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"laptop's","owner":"Lee"}"#);
        testenv::computer(&root, "a");
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"studio's","owner":"Dana"}"#);
        back_up().unwrap();
        testenv::computer(&root, "b");
        let s = back_up().unwrap();
        assert_eq!((s["conflicts"].as_u64(), s["merged"].as_u64()), (Some(1), Some(1)), "the owner kept from B, the name waits: {s}");
        let doc = serde_json::from_str::<Value>(&read(&paths::home().join("projects/acme-ops/profile.json"))).unwrap();
        assert_eq!((doc["name"].as_str(), doc["owner"].as_str()), (Some("studio's"), Some("Lee")), "{doc}");
    }

    #[test]
    fn a_settings_clash_on_the_main_computer_keeps_only_its_side_and_is_not_counted_as_merged() {
        let (_env, root) = testenv::folders("backup-merged-config");
        let (remote, key) = computer_a(&root);
        put(&paths::home().join(".echo/config.json"), r#"{"languages":["en"],"use_gpu":true}"#);
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        edit(&paths::home().join(".echo/config.json"), r#"{"languages":["en","uk"]}"#);
        back_up().unwrap();
        testenv::computer(&root, "a");
        edit(&paths::home().join(".echo/config.json"), r#"{"languages":["en","ru"],"use_gpu":true}"#);
        let s = back_up().unwrap();
        assert_eq!((s["conflicts"].as_u64(), s["merged"].as_u64()), (Some(1), Some(0)), "only the main computer's side kept: {s}");
    }

    #[test]
    fn a_change_made_on_two_computers_waits_for_the_users_choice_which_reaches_every_computer() {
        let (_env, root) = testenv::folders("backup-resolve");
        let (remote, key) = computer_a(&root);
        put(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops","stage":"active","owner":"Dana"}"#);
        put(&paths::home().join(".echo/me.md"), "Studio's notes\n");
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        // Different fields on each computer: merged, no question asked.
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops","stage":"wrap_up","owner":"Dana"}"#);
        edit(&paths::home().join(".echo/me.md"), "Laptop's notes\n");
        testenv::computer(&root, "a");
        edit(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme operations","stage":"active","owner":"Max"}"#);
        edit(&paths::home().join(".echo/me.md"), "Studio's new notes\n");
        back_up().unwrap();
        testenv::computer(&root, "b");
        let s = back_up().unwrap();
        assert_eq!(s["conflicts"], 1, "only me.md, a whole text file: {s}");
        let doc = serde_json::from_str::<Value>(&read(&paths::home().join("projects/acme-ops/profile.json"))).unwrap();
        assert_eq!((doc["name"].as_str(), doc["stage"].as_str(), doc["owner"].as_str()), (Some("Acme operations"), Some("wrap_up"), Some("Max")), "{doc}");
        // The user keeps both copies of the text, on the laptop.
        let id = conflicts()[0]["id"].as_str().unwrap().to_string();
        assert!(format!("{:#}", resolve(&id, "nobody").unwrap_err()).contains("Laptop"));
        // The file changed again since: a choice made on the old copies is refused.
        let shown_now = read(&paths::home().join(".echo/me.md"));
        put(&paths::home().join(".echo/me.md"), "edited meanwhile\n");
        assert!(format!("{:#}", resolve(&id, "both").unwrap_err()).contains("changed since"));
        put(&paths::home().join(".echo/me.md"), &shown_now);
        assert_eq!(resolve(&id, "both").unwrap().as_array().unwrap().len(), 0);
        let both = read(&paths::home().join(".echo/me.md"));
        assert!(both.contains("Laptop's notes") && both.contains("Studio's new notes") && both.contains("— from Studio —"), "{both}");
        back_up().unwrap();
        testenv::computer(&root, "a");
        back_up().unwrap();
        assert_eq!(read(&paths::home().join(".echo/me.md")), both, "the choice reached the main computer");
        assert_eq!(conflicts().as_array().unwrap().len(), 0, "and the record is gone there too");
        let doc = serde_json::from_str::<Value>(&read(&paths::home().join("projects/acme-ops/profile.json"))).unwrap();
        assert_eq!(doc["stage"], "wrap_up", "the laptop's own change reached the main computer");
    }

    #[test]
    fn a_tasks_field_set_on_two_computers_waits_and_the_users_choice_is_their_own_edit_everywhere() {
        let (_env, root) = testenv::folders("backup-work-clash");
        let (remote, key) = computer_a(&root);
        let p = crate::projects::create("Aurora", None, None).unwrap();
        crate::ledger::ensure_first_epic(&crate::ledger::Ledger::of(&p.id).unwrap()).unwrap();
        let story = crate::ledger::human_event(&p.id, &json!({"op": "create", "kind": "story", "title": "Single sign-on", "parent": "E01", "ac": ["SAML works", "Users log in"]})).unwrap();
        let task = crate::ledger::human_event(&p.id, &json!({"op": "create", "kind": "task", "title": "Send the SAML config", "parent": story["id"], "internal_owner": "Me"})).unwrap();
        let t = task["id"].as_str().unwrap().to_string();
        back_up().unwrap();
        computer_b(&root, &remote, &key);
        crate::ledger::human_event(&p.id, &json!({"op": "edit", "node": t, "set": {"due": "2026-12-12"}})).unwrap();
        testenv::computer(&root, "a");
        crate::ledger::human_event(&p.id, &json!({"op": "edit", "node": t, "set": {"due": "2026-12-10"}})).unwrap();
        back_up().unwrap();
        testenv::computer(&root, "b");
        let s = back_up().unwrap();
        assert_eq!(s["conflicts"], 1, "{s}");
        let due = || crate::ledger::fold(&crate::ledger::Ledger::of(&p.id).unwrap()).unwrap().nodes[&t].due.clone();
        assert_eq!(due().as_deref(), Some("2026-12-10"), "the main computer's date shows meanwhile");
        let c = conflicts()[0].clone();
        assert_eq!((c["kind"].as_str(), c["field"].as_str()), (Some("work"), Some("due")), "{c}");
        assert!(c["title"].as_str().unwrap().contains("Aurora") && c["title"].as_str().unwrap().contains("Send the SAML config"), "{c}");
        assert!(c["values"].as_array().unwrap().iter().any(|v| v["name"] == "Studio" && v["shown"] == true), "named after who wrote it: {c}");
        resolve(c["id"].as_str().unwrap(), "Laptop").unwrap();
        assert_eq!(due().as_deref(), Some("2026-12-12"), "the user's choice, as their own edit");
        back_up().unwrap();
        testenv::computer(&root, "a");
        back_up().unwrap();
        assert_eq!(due().as_deref(), Some("2026-12-12"), "on the main computer too");
        assert!(conflicts().as_array().unwrap().is_empty());
    }

    #[test]
    fn another_computer_made_main_takes_the_shared_jobs() {
        let (_env, root) = testenv::folders("backup-main");
        let (remote, key) = computer_a(&root);
        computer_b(&root, &remote, &key);
        assert!(!runs_shared_jobs());
        make_main().unwrap();
        assert!(runs_shared_jobs());
        testenv::computer(&root, "a");
        back_up().unwrap();
        assert!(!runs_shared_jobs(), "A learns it at its next pass");
    }

    #[test]
    fn a_reinstalled_computer_takes_its_own_place_and_settings_back() {
        let (_env, root) = testenv::folders("backup-reinstall");
        let (remote, key) = computer_a(&root);
        put(&paths::config_dir().join("window-layout.json"), r#"{"wide":true}"#);
        back_up().unwrap();
        testenv::computer(&root, "a-again");
        // A wrong key opens nothing and writes nothing.
        let e = restore(&remote, &format_key(&[1u8; 32]), None, Some("Studio"), false, false).unwrap_err();
        assert!(format!("{e:#}").contains("doesn't open"), "{e:#}");
        assert!(fs::read_dir(paths::home().join("calls")).unwrap().next().is_none());
        assert!(format!("{:#}", restore(&remote, &key, None, Some("Nope"), false, false).unwrap_err()).contains("Studio"));
        let v = restore(&remote, &key, None, Some("studio"), false, false).unwrap();
        assert_eq!(v["this"]["id"], "aaaaaaaaaaaaaaaa", "{v}");
        assert!(runs_shared_jobs(), "still the main computer");
        assert!(read(&paths::config_dir().join("window-layout.json")).contains("wide"));
        // A data folder with calls is never restored over, unless set aside.
        assert!(format!("{:#}", restore(&remote, &key, None, Some("studio"), false, false).unwrap_err()).contains("already has"));
        let v = restore(&remote, &key, None, Some("studio"), false, true).unwrap();
        assert!(v["set_aside"].as_str().is_some_and(|p| Path::new(p).join("calls").is_dir()), "{v}");
    }

    #[test]
    fn a_changed_sealed_file_is_refused_before_anything_is_restored() {
        let (_env, root) = testenv::folders("backup-tampered");
        let (remote, key) = computer_a(&root);
        let keys = Keys::of(&parse_key(&key).unwrap());
        let repo = repo_dir();
        let a = keys.blob("shared", "data/calls/2026-11-09_100000-acme-weekly/transcript.md");
        let b = keys.blob("shared", "data/projects/acme-ops/profile.json");
        fs::copy(repo.join(&a), repo.join(&b)).unwrap();
        git(&repo, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-am", "swap"]).unwrap();
        git(&repo, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        testenv::computer(&root, "b");
        let e = restore(&remote, &key, None, None, true, false).unwrap_err();
        assert!(format!("{e:#}").contains("manifest") || format!("{e:#}").contains("was changed"), "{e:#}");
        assert!(fs::read_dir(paths::home().join("calls")).unwrap().next().is_none(), "nothing written");
    }

    #[test]
    fn a_repository_with_other_files_or_a_link_is_refused_and_nothing_follows_the_link() {
        let (_env, root) = testenv::folders("backup-foreign");
        let remote = bare(&root);
        let other = root.join("other");
        git(&root, &["clone", "--quiet", &remote, &other.to_string_lossy()]).unwrap();
        let outside = root.join("outside.txt");
        fs::write(&outside, "keep me").unwrap();
        put(&other.join("notes.txt"), "someone's");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, other.join("README.md")).unwrap();
        git(&other, &["add", "."]).unwrap();
        git(&other, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-m", "x"]).unwrap();
        git(&other, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        testenv::computer(&root, "a");
        put(&paths::home().join("calls/a/transcript.md"), "one");
        set_remote(Some(&remote)).unwrap();
        let e = back_up().unwrap_err();
        assert!(format!("{e:#}").contains("links") || format!("{e:#}").contains("didn't write"), "{e:#}");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep me");
        assert_eq!(status()["ok"], false);
    }

    #[test]
    fn a_damaged_key_file_is_never_replaced_by_a_new_key() {
        let (_env, _root) = testenv::folders("backup-damaged-key");
        put(&dir().join("key"), "echo-backup-1-damaged");
        assert!(key().is_err());
        assert_eq!(fs::read_to_string(dir().join("key")).unwrap(), "echo-backup-1-damaged");
    }

    #[test]
    fn the_job_syncs_when_its_minutes_passed() {
        let (_env, root) = testenv::folders("backup-due");
        let now = chrono::Local::now();
        assert!(!due(now), "no repository: never");
        set_remote(Some(&bare(&root))).unwrap();
        assert!(due(now), "never synced: now");
        let at = |m: i64| {
            let s = json!({ "at": (now - chrono::Duration::minutes(m)).to_rfc3339(), "ok": true });
            paths::write_atomic(&dir().join("status.json"), s.to_string().as_bytes()).unwrap();
        };
        at(2);
        assert!(!due(now));
        at(11);
        assert!(due(now));
    }
}
