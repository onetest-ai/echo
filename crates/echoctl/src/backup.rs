//! The backup: Echo's data folder and its per-computer settings, sealed file by file on this computer and pushed to a
//! git repository the user names, so a reinstalled or new computer gets them back with the recovery key.
//!
//! - What goes: every file of the data folder and the config dir but what `left_out` names — audio and video, speech
//!   models, indexes rebuilt from their sources, locks and working files, sign-ins and tokens (`ai.json` goes without
//!   its tokens: `without_tokens`), and this backup's own folder.
//! - How: each file is sealed with XChaCha20-Poly1305 under a key derived from the user's recovery key, its path the
//!   associated data, and stored under a name derived from its path (`files/<2>/<38>`): the repository shows neither
//!   names nor text. The list of files (`manifest`), sealed too, gives each one's path, size, time and hash; a file
//!   unchanged since the last backup keeps its sealed copy as it is, so git stores only what changed.
//! - Where: `<config dir>/backup/` — `settings.json` (the repository), `key` (owner-only), `status.json` (the last
//!   backup), `repo/` (the clone pushed). Git runs as the user's own, with their sign-in, never prompting.
//! - When: `echoctl backup now`, Settings → Backup's Back up now, and Echo's job `backup` (every 24 hours by default).
//! - Restore: `echoctl backup restore <repository>` with the key, before Echo runs, into a data folder with no calls or
//!   threads yet; every file checked before any is written.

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
/// A failed backup is tried again after this long, however long the job waits between backups.
const RETRY: Duration = Duration::from_secs(60 * 60);
const README: &str = "# Echo backup\n\nAn encrypted backup of an Echo setup: its data folder and settings, sealed file by file with \
the owner's recovery key. Nothing here can be read without that key.\n\nRestore on a computer without Echo's data yet, before Echo \
runs: `echoctl backup restore <this repository's address>`.\n";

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
    let skip: &[(&str, &str)] = match root {
        Root::Data => &[(".echo/trash", "trash"), (".echo/models", "speech model"), (".echo/plugins/.runs", "working file"), ("recall/intake/facts.bak", "index")],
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

/// Settings files that may hold a key or token beside what they set: backed up with those taken out (`without_tokens`).
const KEYED: [&str; 2] = ["ai.json", "brain.json"];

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

    /// Where the file at `logical` (`data/…`, `config/…`) is kept in the repository.
    fn blob(&self, logical: &str) -> String {
        let mut m = <HmacSha as Mac>::new_from_slice(&self.name).expect("any key length");
        m.update(logical.as_bytes());
        let h: String = m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("files/{}/{}", &h[..2], &h[2..40])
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
    paths::write_atomic(&dir().join("settings.json"), &serde_json::to_vec_pretty(&json!({ "remote": r }))?)?;
    if r.is_none() {
        let _ = fs::remove_dir_all(repo_dir());
    }
    Ok(view())
}

fn status() -> Value {
    fs::read(dir().join("status.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// A backup running now (here or in another process): its process wrote `run.pid` once it held `run.lock`.
fn running() -> bool {
    fs::read_to_string(dir().join("run.pid")).ok().and_then(|s| s.trim().parse().ok()).is_some_and(crate::app::process_alive)
}

/// What Settings → Backup and `echoctl backup status` show (never the key).
pub fn view() -> Value {
    json!({
        "remote": remote(),
        "key_made": stored_key().is_some(),
        "running": running(),
        "every_hours": crate::jobs::number("backup", "every"),
        "last": status(),
    })
}

// ── git ──────────────────────────────────────────────────────────────────────────────────────

/// Run git in `dir` as the user's own (their sign-in), never prompting; its output, or its error in its words.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    use crate::app::NoWindow as _;
    let mut c = Command::new("git").no_window();
    c.arg("-C").arg(dir).args(["-c", "core.hooksPath=", "-c", "commit.gpgsign=false"]).args(args);
    c.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|_| anyhow!("git isn't installed: install it (on a Mac, Xcode's command line tools: `xcode-select --install`), then try again"))?;
    let (mut out, mut err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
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
    let ok = match read_manifest(&tmp, keys) {
        Ok(Some(_)) => true,
        Ok(None) => theirs.iter().all(|n| n == "README.md" || n == ".gitattributes"),
        Err(_) => false,
    };
    if !ok {
        let _ = fs::remove_dir_all(&tmp);
        bail!("that repository holds files this computer's backup key didn't write: use an empty repository made for Echo's backup");
    }
    fs::rename(&tmp, &repo)?;
    Ok(repo)
}

/// Clone `remote` to `to` with links checked out as plain files; refused when the repository holds a link or a
/// submodule (a backup never does: one in it could point anywhere on this computer).
fn clone(remote: &str, to: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(to);
    let to_s = to.to_string_lossy().into_owned();
    git(&dir(), &["clone", "--quiet", "-c", "core.symlinks=false", "--", remote, &to_s])
        .map_err(|e| anyhow!("{e:#} — check the address and that git on this computer can reach it (`git clone {remote}`)"))?;
    let odd = git(to, &["ls-files", "--stage"])?.lines().any(|l| l.starts_with("120000") || l.starts_with("160000"));
    if odd {
        let _ = fs::remove_dir_all(to);
        bail!("that repository holds links or submodules, which an Echo backup never does: use an empty repository made for it");
    }
    Ok(())
}

fn repo_entries(repo: &Path) -> Vec<String> {
    fs::read_dir(repo).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != ".git").collect()).unwrap_or_default()
}

// ── the manifest ─────────────────────────────────────────────────────────────────────────────

/// A file as the last backup left it: its size, modification time (ns), SHA-256 of what was sealed.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
struct Entry {
    size: u64,
    mtime: i128,
    sha: String,
}

type Manifest = BTreeMap<String, Entry>;

/// The manifest in `repo`: None when there is none, an error when this key can't open it.
fn read_manifest(repo: &Path, keys: &Keys) -> Result<Option<Manifest>> {
    let Ok(bytes) = fs::read(repo.join("manifest")) else { return Ok(None) };
    let plain = keys.open("manifest", &bytes).ok_or_else(|| anyhow!("this recovery key doesn't open that backup"))?;
    let v: Value = serde_json::from_slice(&plain)?;
    Ok(Some(serde_json::from_value(v["files"].clone())?))
}

// ── backing up ───────────────────────────────────────────────────────────────────────────────

/// Every file of `root` at `base` that goes, by its path in the backup; what was left out, counted by why.
/// A file that goes: its path in the backup, where it is, its metadata.
type Found = (String, PathBuf, fs::Metadata);

fn collect(root: Root, base: &Path, skip_dir: Option<&Path>, files: &mut Vec<Found>, left: &mut BTreeMap<&'static str, u64>) {
    let mut stack = vec![(base.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().filter(|n| !n.contains('\\')).map(str::to_owned) else {
                *left.entry("name not in Unicode").or_default() += 1;
                continue;
            };
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let Ok(md) = fs::symlink_metadata(e.path()) else { continue };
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
                } else {
                    files.push((format!("{}/{r}", root.name()), e.path(), md));
                }
            }
        }
    }
}

fn mtime(md: &fs::Metadata) -> i128 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What one backup did.
struct Done {
    files: usize,
    changed: usize,
    removed: usize,
    left: BTreeMap<&'static str, u64>,
    pushed: bool,
}

/// Seal what changed into `repo`, drop what is gone; the new manifest.
fn write_files(repo: &Path, keys: &Keys, old: &Manifest) -> Result<(Manifest, Done)> {
    let (home, config) = (paths::home(), paths::config_dir());
    let mut found = Vec::new();
    let mut left = BTreeMap::new();
    collect(Root::Data, &home, Some(&config), &mut found, &mut left);
    collect(Root::Config, &config, Some(&home), &mut found, &mut left);
    let mut now = Manifest::new();
    let mut changed = 0;
    for (logical, path, md) in found {
        let blob = repo.join(keys.blob(&logical));
        let was = old.get(&logical);
        if let Some(w) = was.filter(|w| w.size == md.len() && w.mtime == mtime(&md) && blob.is_file()) {
            now.insert(logical, w.clone());
            continue;
        }
        let Ok(mut bytes) = fs::read(&path) else {
            // Kept as the last backup has it (read again next time).
            if let Some(w) = was.filter(|_| blob.is_file()) {
                now.insert(logical, w.clone());
            }
            *left.entry("unreadable").or_default() += 1;
            continue;
        };
        if logical.strip_prefix("config/").is_some_and(|r| KEYED.contains(&r)) {
            // One that can't be read as settings could hide a key anywhere: it waits for the next backup.
            let Some(b) = without_tokens(&bytes) else {
                *left.entry("unreadable").or_default() += 1;
                continue;
            };
            bytes = b;
        }
        let sha = hex(&Sha256::digest(&bytes));
        if was.is_none_or(|w| w.sha != sha) || !blob.is_file() {
            fs::create_dir_all(blob.parent().expect("files/xx"))?;
            fs::write(&blob, keys.seal(&logical, &bytes)?)?;
            changed += 1;
        }
        now.insert(logical, Entry { size: md.len(), mtime: mtime(&md), sha });
    }
    // Sealed copies of files no longer there go (git's history keeps them).
    let keep: std::collections::HashSet<PathBuf> = now.keys().map(|l| repo.join(keys.blob(l))).collect();
    let mut removed = 0;
    for d in fs::read_dir(repo.join("files")).into_iter().flatten().flatten() {
        if !d.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = fs::remove_file(d.path());
            continue;
        }
        for f in fs::read_dir(d.path()).into_iter().flatten().flatten() {
            if !keep.contains(&f.path()) && fs::remove_file(f.path()).is_ok() {
                removed += 1;
            }
        }
        let _ = fs::remove_dir(d.path());
    }
    let files = now.len();
    Ok((now, Done { files, changed, removed, left, pushed: false }))
}

/// Back up now: seal what changed, commit and push. One at a time (`run.lock`); never inside a run Echo started but a
/// routine's.
pub fn back_up() -> Result<Value> {
    let remote = remote().ok_or_else(|| anyhow!("no backup repository is set: `echoctl backup set <repository>` or Settings → Backup"))?;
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
    let r = back_up_to(&remote);
    let s = match &r {
        Ok(d) => json!({ "at": started.to_rfc3339(), "ok": true, "files": d.files, "changed": d.changed, "removed": d.removed, "left_out": d.left, "pushed": d.pushed }),
        Err(e) => json!({ "at": started.to_rfc3339(), "ok": false, "error": format!("{e:#}") }),
    };
    paths::write_atomic(&dir().join("status.json"), &serde_json::to_vec_pretty(&s)?)?;
    r.map(|_| s)
}

fn back_up_to(remote: &str) -> Result<Done> {
    if paths::home() == paths::config_dir() {
        bail!("Echo has no data folder of its own yet: choose one first (`echoctl home set <folder>`)");
    }
    let keys = Keys::of(&key()?);
    let repo = open_repo(remote, &keys)?;
    let old = read_manifest(&repo, &keys)?.unwrap_or_default();
    let (now, mut done) = write_files(&repo, &keys, &old)?;
    if now != old || !repo.join("manifest").is_file() {
        let m = json!({ "version": 1, "made": chrono::Local::now().to_rfc3339(), "echo": env!("CARGO_PKG_VERSION"), "files": now });
        fs::write(repo.join("manifest"), keys.seal("manifest", &serde_json::to_vec(&m)?)?)?;
    }
    for (name, text) in [("README.md", README), (".gitattributes", "* -text -diff -filter -merge\n")] {
        if fs::read_to_string(repo.join(name)).ok().as_deref() != Some(text) {
            fs::write(repo.join(name), text)?;
        }
    }
    git(&repo, &["add", "--all", "--force"])?;
    if !git(&repo, &["status", "--porcelain"])?.trim().is_empty() {
        let msg = format!("Echo backup {}", chrono::Local::now().format("%Y-%m-%d %H:%M"));
        git(&repo, &["-c", "user.name=Echo", "-c", "user.email=backup@echo.invalid", "commit", "--quiet", "-m", &msg])?;
    }
    // What isn't on the repository yet goes (a push that failed last time too).
    let ahead = git(&repo, &["rev-list", "--count", "HEAD", "--not", "--remotes"]).map(|s| s.trim() != "0").unwrap_or(true);
    if ahead {
        git(&repo, &["push", "--quiet", "origin", "HEAD"]).map_err(|e| {
            if format!("{e:#}").contains("rejected") || format!("{e:#}").contains("fetch first") {
                anyhow!("the repository has changes this computer didn't make: give each computer a repository of its own")
            } else {
                e
            }
        })?;
        done.pushed = true;
    }
    Ok(done)
}

/// Echo's job `backup`: a backup when a repository is set and the last one is older than the job's hours (an hour
/// after one that failed).
fn due(now: chrono::DateTime<chrono::Local>) -> bool {
    if remote().is_none() {
        return false;
    }
    let last = status();
    let Some(at) = last["at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else { return true };
    let wait = if last["ok"] == true { Duration::from_secs(crate::jobs::number("backup", "every") * 3600) } else { RETRY };
    now.signed_duration_since(at).to_std().unwrap_or_default() >= wait
}

/// One backup as Echo's job: its run recorded in counts only.
pub fn run_job() {
    let run = crate::jobs::begin("backup");
    match back_up() {
        Ok(s) => run.done(Some(format!("{} files, {} changed", s["files"], s["changed"]))),
        Err(e) => {
            eprintln!("backup: {e:#}");
            run.failed(&format!("{e:#}"));
        }
    }
}

/// The app: a backup when one is due, looked at every ten minutes.
pub fn start_scheduler() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        loop {
            if !crate::notes::quitting() && due(chrono::Local::now()) && !running() {
                run_job();
            }
            std::thread::sleep(Duration::from_secs(600));
        }
    });
}

// ── restoring ────────────────────────────────────────────────────────────────────────────────

/// A path from the manifest as a folder's relative path: plain parts only, else None.
fn safe_rel(logical: &str) -> Option<(Root, PathBuf)> {
    let (root, rel) = logical.split_once('/')?;
    let root = Root::of(root)?;
    let p = Path::new(rel);
    let plain = !rel.is_empty() && !rel.contains('\\') && p.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then(|| (root, p.to_path_buf()))
}

/// A data folder with a call or a thread in it is someone's: never restored over.
fn has_data(home: &Path) -> bool {
    ["calls", "projects"].iter().any(|d| fs::read_dir(home.join(d)).is_ok_and(|mut r| r.any(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().starts_with('.')))))
}

/// Restore the backup at `remote` with the recovery key `key_text` into the data folder `to` (else the one in use, or
/// the default) and this computer's config dir. Echo must not be running; every file is opened and checked before any
/// is written; a settings file it replaces is set aside first (`backup/replaced-<time>/`). A restore that stopped part
/// way may run again (`restoring`). The backup goes on to the same repository from here.
pub fn restore(remote: &str, key_text: &str, to: Option<PathBuf>) -> Result<Value> {
    not_in_run()?;
    check_remote(remote)?;
    let master = parse_key(key_text)?;
    let keys = Keys::of(&master);
    let app_lock = paths::config_dir().join("app.lock");
    if crate::watch::running_watcher().is_some() || app_lock.is_file() && crate::app::FileLock::try_take(&app_lock).is_ok_and(|l| l.is_none()) {
        bail!("quit Echo first (its menu → Quit Echo), then restore");
    }
    let home = match to {
        Some(p) => std::path::absolute(p)?,
        None if paths::home_chosen() => paths::home(),
        None => paths::default_home(),
    };
    let marker = dir().join("restoring");
    // A restore that stopped part way, into this folder, within the day (later the folder may be in use).
    let fresh = fs::metadata(&marker).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() < Duration::from_secs(24 * 3600));
    let again = fresh && fs::read_to_string(&marker).is_ok_and(|h| Path::new(h.trim()) == home);
    if !again && has_data(&home) {
        bail!("{} already has calls or threads: restore into a new folder (--to <folder>)", home.display());
    }
    fs::create_dir_all(dir())?;
    let tmp = dir().join("restore.tmp");
    clone(remote, &tmp)?;
    let plan = match check_backup(&tmp, &keys) {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    paths::write_atomic(&marker, home.to_string_lossy().as_bytes())?;
    let set_aside = write_restored(&tmp, &keys, &home, &plan.files)?;
    paths::set_home(&home)?;
    if stored_key().is_some_and(|k| k != master) {
        let _ = fs::rename(dir().join("key"), dir().join(format!("key.replaced-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"))));
    }
    write_private(&dir().join("key"), format_key(&master).as_bytes())?;
    paths::write_atomic(&dir().join("settings.json"), &serde_json::to_vec_pretty(&json!({ "remote": remote }))?)?;
    let _ = fs::remove_dir_all(repo_dir());
    fs::rename(&tmp, repo_dir())?;
    let _ = fs::remove_file(&marker);
    Ok(json!({
        "restored": plan.files.len(),
        "skipped": plan.skipped,
        "made": plan.made,
        "made_by": plan.echo,
        "data_folder": home,
        "settings_set_aside": set_aside,
        "next": [
            "Start Echo",
            "Sign in again where you were signed in: Microsoft 365 (Settings → Calendar & chat), AI profiles with a token or account (Settings → AI & minutes), Intake's and the transcription server's keys, plugins' sign-ins",
            "Speech models download again when first used",
            "Folders your threads read from outside the data folder aren't in the backup: put them back where they were",
        ],
    }))
}

/// What a backup restores: its files (checked), how many it holds that this Echo leaves out, when and by which Echo
/// it was made.
struct Plan {
    files: Vec<(Root, PathBuf)>,
    skipped: usize,
    made: Value,
    echo: Value,
}

/// Open and check every file of the backup cloned at `repo` before anything is written.
fn check_backup(repo: &Path, keys: &Keys) -> Result<Plan> {
    let bytes = fs::read(repo.join("manifest")).map_err(|_| anyhow!("that repository holds no Echo backup"))?;
    let plain = keys.open("manifest", &bytes).ok_or_else(|| anyhow!("this recovery key doesn't open that backup"))?;
    let v: Value = serde_json::from_slice(&plain)?;
    let manifest: Manifest = serde_json::from_value(v["files"].clone())?;
    let (mut files, mut skipped) = (Vec::new(), 0);
    for (logical, e) in &manifest {
        let (root, rel) = safe_rel(logical).ok_or_else(|| anyhow!("the backup names a file outside Echo's folders: {logical}"))?;
        if left_out(root, &rel.to_string_lossy().replace('\\', "/")).is_some() {
            skipped += 1;
            continue;
        }
        let bytes = fs::read(repo.join(keys.blob(logical))).with_context(|| format!("{logical} is missing from the backup"))?;
        let plain = keys.open(logical, &bytes).ok_or_else(|| anyhow!("{logical} in the backup was changed: nothing restored"))?;
        if hex(&Sha256::digest(&plain)) != e.sha {
            bail!("{logical} in the backup doesn't match its list: nothing restored");
        }
        files.push((root, rel));
    }
    Ok(Plan { files, skipped, made: v["made"].clone(), echo: v["echo"].clone() })
}

/// Write the checked files; a settings file already here is moved aside first. Where those went, if any.
fn write_restored(repo: &Path, keys: &Keys, home: &Path, files: &[(Root, PathBuf)]) -> Result<Option<PathBuf>> {
    let config = paths::config_dir();
    let aside = dir().join(format!("replaced-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let mut moved = false;
    for (root, rel) in files {
        let logical = format!("{}/{}", root.name(), rel.to_string_lossy().replace('\\', "/"));
        let plain = keys.open(&logical, &fs::read(repo.join(keys.blob(&logical)))?).ok_or_else(|| anyhow!("{logical} changed while restoring"))?;
        let to = match root {
            Root::Data => home.join(rel),
            Root::Config => config.join(rel),
        };
        fs::create_dir_all(to.parent().expect("a file's folder"))?;
        if fs::symlink_metadata(&to).is_ok_and(|m| m.file_type().is_symlink()) {
            fs::remove_file(&to)?;
        }
        if *root == Root::Config {
            if to.is_file() && fs::read(&to).ok().as_deref() != Some(plain.as_slice()) {
                let keep = aside.join(rel);
                fs::create_dir_all(keep.parent().expect("a file's folder"))?;
                fs::rename(&to, &keep)?;
                moved = true;
            }
            // Settings stay the user's own to read (some held keys before they were taken out).
            write_private(&to, &plain)?;
        } else {
            paths::write_atomic(&to, &plain)?;
        }
    }
    Ok(moved.then_some(aside))
}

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
                    v.push((e.path().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()));
                }
            }
        }
        v
    }

    fn commits(repo: &Path) -> usize {
        git(repo, &["rev-list", "--count", "HEAD"]).unwrap().trim().parse().unwrap()
    }

    #[test]
    fn audio_models_indexes_working_files_and_sign_ins_stay_out() {
        for (root, rel) in [
            (Root::Data, "calls/2026-11-09_100000-x/mic.wav"),
            (Root::Data, "calls/x/remote.WAV"),
            (Root::Data, "recall/intake/knowledge.sqlite-wal"),
            (Root::Data, "recall/intake/facts.bak/2026-11-09/a.json"),
            (Root::Data, ".echo/trash/x.frames/1.png"),
            (Root::Data, ".echo/new-call.lock"),
            (Root::Data, ".plugins/acme/.git/config"),
            (Root::Config, "graph.json"),
            (Root::Config, "claude/p1/.credentials.json"),
            (Root::Config, "plugins/secrets/acme.json"),
            (Root::Config, "signin/acme/token"),
            (Root::Config, "models/parakeet/model.bin"),
            (Root::Config, "backup/key"),
            (Root::Config, "jobs-runs/backup.jsonl"),
            (Root::Config, "home.json"),
            (Root::Config, "plugins/markets/acme/catalog.json"),
        ] {
            assert!(left_out(root, rel).is_some(), "{rel} stays out");
        }
        for (root, rel) in [
            (Root::Data, "calls/2026-11-09_100000-x/transcript.md"),
            (Root::Data, "calls/2026-11-09_100000-x/notes.md"),
            (Root::Data, "projects/acme-ops/profile.json"),
            (Root::Data, "recall/intake/facts/mail/a.json"),
            (Root::Data, ".echo/config.json"),
            (Root::Data, ".plugins/acme/main.js"),
            (Root::Config, "ai.json"),
            (Root::Config, "plugins.json"),
            (Root::Config, "dashboards/main.json"),
        ] {
            assert!(left_out(root, rel).is_none(), "{rel} goes");
        }
    }

    #[test]
    fn ai_profiles_go_without_their_tokens() {
        let out = without_tokens(br#"{"profiles":[{"id":"q","name":"Q","token":"sk-secret","base_url":"http://localhost:11434"}]}"#).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(!s.contains("sk-secret") && !s.contains("token"));
        assert!(s.contains("localhost:11434"));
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
    fn a_repository_address_that_git_would_read_as_an_option_is_refused() {
        for bad in ["", "--upload-pack=touch x", "-c", "https://acme.example/a b", "a\nb"] {
            assert!(check_remote(bad).is_err(), "{bad:?}");
        }
        for good in ["https://github.com/acme/echo-backup.git", "git@github.com:acme/echo-backup.git", "/Volumes/Disk/echo.git"] {
            assert!(check_remote(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn a_backup_seals_every_file_and_shows_no_name_or_text() {
        let (_env, root) = testenv::folders("backup-sealed");
        let remote = bare(&root);
        put(&paths::home().join("calls/2026-11-09_100000-acme-weekly/transcript.md"), "Jane Doe: the Acme renewal is due Friday");
        put(&paths::home().join("calls/2026-11-09_100000-acme-weekly/mic.wav"), "RIFF audio");
        put(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops"}"#);
        put(&paths::config_dir().join("ai.json"), r#"{"profiles":[{"id":"q","token":"sk-acme-token"}]}"#);
        put(&paths::config_dir().join("graph.json"), r#"{"refresh":"acme-refresh"}"#);
        set_remote(Some(&remote)).unwrap();
        let s = back_up().unwrap();
        assert_eq!(s["ok"], true);
        assert!(s["left_out"]["audio"].as_u64().unwrap() >= 1, "{s}");
        // A fresh clone of what was pushed: no name, no text, no token, sealed or not.
        let check = root.join("check");
        git(&root, &["clone", "--quiet", &remote, &check.to_string_lossy()]).unwrap();
        let files = all_bytes(&check);
        assert!(files.len() >= 4, "manifest, readme and the files: {files:?}");
        for (path, bytes) in &files {
            let path = path.strip_prefix(&*check.to_string_lossy()).unwrap();
            for secret in ["acme", "Acme", "Jane", "transcript", "token", "RIFF", "profile"] {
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
        let remote = bare(&root);
        put(&paths::home().join("calls/a/transcript.md"), "one");
        put(&paths::home().join("calls/b/transcript.md"), "two");
        set_remote(Some(&remote)).unwrap();
        back_up().unwrap();
        let repo = repo_dir();
        let first = all_bytes(&repo);
        assert_eq!(commits(&repo), 1);
        // Nothing changed: no commit, nothing pushed.
        let s = back_up().unwrap();
        assert_eq!((s["changed"].as_u64(), s["pushed"].as_bool()), (Some(0), Some(false)), "{s}");
        assert_eq!(commits(&repo), 1);
        assert_eq!(all_bytes(&repo), first);
        // One file changed, one gone: that file's copy and the list change, the other copy stays as it was.
        std::thread::sleep(Duration::from_millis(20));
        put(&paths::home().join("calls/a/transcript.md"), "one, edited");
        fs::remove_dir_all(paths::home().join("calls/b")).unwrap();
        let s = back_up().unwrap();
        assert_eq!((s["changed"].as_u64(), s["removed"].as_u64()), (Some(1), Some(1)), "{s}");
        assert_eq!(commits(&repo), 2);
        let changed = git(&repo, &["diff", "--name-only", "HEAD~1", "HEAD"]).unwrap();
        assert_eq!(changed.lines().count(), 3, "a's copy, b's copy gone, the manifest: {changed}");
    }

    #[test]
    fn restore_brings_every_file_back_and_the_backup_goes_on_to_the_same_repository() {
        let (_env, root) = testenv::folders("backup-restore");
        let remote = bare(&root);
        put(&paths::home().join("calls/2026-11-09_100000-x/transcript.md"), "Acme: hello");
        put(&paths::home().join("projects/acme-ops/profile.json"), r#"{"name":"Acme ops"}"#);
        put(&paths::config_dir().join("ai.json"), r#"{"profiles":[{"id":"q","token":"sk-x","name":"Q"}]}"#);
        put(&paths::config_dir().join("dashboards/main.json"), "{}");
        set_remote(Some(&remote)).unwrap();
        back_up().unwrap();
        let key = recovery_key().unwrap();
        // A new computer: an empty data folder and config dir.
        let home = paths::home();
        for d in [home.clone(), paths::config_dir()] {
            fs::remove_dir_all(&d).unwrap();
            fs::create_dir_all(&d).unwrap();
        }
        // A wrong key opens nothing and writes nothing.
        let wrong = format_key(&[1u8; 32]);
        assert!(format!("{:#}", restore(&remote, &wrong, None).unwrap_err()).contains("doesn't open"));
        assert!(!home.join("calls").exists());
        let v = restore(&remote, &key, None).unwrap();
        assert_eq!(v["restored"], 4, "{v}");
        assert_eq!(fs::read_to_string(home.join("calls/2026-11-09_100000-x/transcript.md")).unwrap(), "Acme: hello");
        let ai = fs::read_to_string(paths::config_dir().join("ai.json")).unwrap();
        assert!(ai.contains("\"Q\"") && !ai.contains("sk-x"), "{ai}");
        assert!(paths::config_dir().join("dashboards/main.json").is_file());
        // A full data folder is never restored over.
        assert!(format!("{:#}", restore(&remote, &key, None).unwrap_err()).contains("already has"));
        // The next backup goes to the same repository, on top of its history.
        put(&home.join("calls/2026-11-10_100000-y/transcript.md"), "new");
        let s = back_up().unwrap();
        assert_eq!((s["changed"].as_u64(), s["pushed"].as_bool()), (Some(1), Some(true)), "{s}");
        assert_eq!(commits(&repo_dir()), 2);
    }

    #[test]
    fn a_changed_sealed_file_is_refused_before_anything_is_restored() {
        let (_env, root) = testenv::folders("backup-tampered");
        let remote = bare(&root);
        put(&paths::home().join("calls/a/transcript.md"), "one");
        put(&paths::home().join("calls/b/transcript.md"), "two");
        set_remote(Some(&remote)).unwrap();
        back_up().unwrap();
        let keys = Keys::of(&key().unwrap());
        // Someone swaps b's sealed copy for a's in the repository.
        let repo = repo_dir();
        fs::copy(repo.join(keys.blob("data/calls/a/transcript.md")), repo.join(keys.blob("data/calls/b/transcript.md"))).unwrap();
        git(&repo, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-am", "swap"]).unwrap();
        git(&repo, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        let fresh = root.join("fresh-home");
        let e = restore(&remote, &recovery_key().unwrap(), Some(fresh.clone())).unwrap_err();
        assert!(format!("{e:#}").contains("was changed"), "{e:#}");
        assert!(!fresh.join("calls").exists(), "nothing written");
    }

    #[test]
    fn a_repository_with_another_backup_or_other_files_is_not_written_over() {
        let (_env, root) = testenv::folders("backup-foreign");
        let remote = bare(&root);
        let other = root.join("other");
        git(&root, &["clone", "--quiet", &remote, &other.to_string_lossy()]).unwrap();
        put(&other.join("notes.txt"), "someone's");
        git(&other, &["add", "."]).unwrap();
        git(&other, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-m", "x"]).unwrap();
        git(&other, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        put(&paths::home().join("calls/a/transcript.md"), "one");
        set_remote(Some(&remote)).unwrap();
        let e = back_up().unwrap_err();
        assert!(format!("{e:#}").contains("didn't write"), "{e:#}");
        assert_eq!(status()["ok"], false);
    }

    #[test]
    fn keys_in_intakes_and_the_transcription_servers_settings_stay_out_and_addresses_with_passwords_are_refused() {
        let s = String::from_utf8(without_tokens(br#"{"endpoint":"https://acme.example/v1","key":"k-acme","api_key":"a"}"#).unwrap()).unwrap();
        assert!(s.contains("acme.example/v1") && !s.contains("k-acme") && !s.contains("api_key"), "{s}");
        assert!(without_tokens(b"not json token=x").is_none(), "a file that can't be read never goes as it is");
        assert!(left_out(Root::Config, "transcription-serve.json").is_some() && left_out(Root::Config, "transcription-server.json").is_some());
        assert!(check_remote("https://jane:ghp_secret@github.com/acme/b.git").is_err());
        assert!(check_remote("https://ghp_secret@github.com/acme/b.git").is_err());
        assert!(check_remote("https://github.com/acme/b.git").is_ok() && check_remote("ssh://git@github.com/acme/b.git").is_ok());
    }

    #[test]
    fn a_repository_with_a_link_in_it_is_refused_and_nothing_follows_it() {
        let (_env, root) = testenv::folders("backup-link");
        let remote = bare(&root);
        let other = root.join("other");
        git(&root, &["clone", "--quiet", &remote, &other.to_string_lossy()]).unwrap();
        let outside = root.join("outside.txt");
        fs::write(&outside, "keep me").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, other.join("README.md")).unwrap();
        #[cfg(not(unix))]
        return;
        git(&other, &["add", "."]).unwrap();
        git(&other, &["-c", "user.name=x", "-c", "user.email=x@acme.example", "commit", "--quiet", "-m", "x"]).unwrap();
        git(&other, &["push", "--quiet", "origin", "HEAD"]).unwrap();
        put(&paths::home().join("calls/a/transcript.md"), "one");
        set_remote(Some(&remote)).unwrap();
        let e = back_up().unwrap_err();
        assert!(format!("{e:#}").contains("links"), "{e:#}");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep me");
    }

    #[test]
    fn a_damaged_key_file_is_never_replaced_by_a_new_key() {
        let (_env, _root) = testenv::folders("backup-damaged-key");
        put(&dir().join("key"), "echo-backup-1-damaged");
        assert!(key().is_err());
        assert_eq!(fs::read_to_string(dir().join("key")).unwrap(), "echo-backup-1-damaged");
    }

    #[test]
    fn restore_sets_aside_the_settings_it_replaces_and_may_run_again_after_stopping_part_way() {
        let (_env, root) = testenv::folders("backup-again");
        let remote = bare(&root);
        put(&paths::home().join("calls/a/transcript.md"), "one");
        put(&paths::config_dir().join("plugins.json"), r#"{"from":"backup"}"#);
        set_remote(Some(&remote)).unwrap();
        back_up().unwrap();
        let key = recovery_key().unwrap();
        let home = paths::home();
        for d in [home.clone(), paths::config_dir()] {
            fs::remove_dir_all(&d).unwrap();
            fs::create_dir_all(&d).unwrap();
        }
        // The new computer's Echo already wrote its own settings.
        put(&paths::config_dir().join("plugins.json"), r#"{"from":"this computer"}"#);
        // A restore that stopped part way: one call written, the marker left.
        put(&home.join("calls/a/transcript.md"), "one");
        put(&dir().join("restoring"), &home.to_string_lossy());
        let v = restore(&remote, &key, None).unwrap();
        assert_eq!(v["restored"], 2, "{v}");
        assert!(v["made"].is_string(), "{v}");
        assert_eq!(fs::read_to_string(paths::config_dir().join("plugins.json")).unwrap(), r#"{"from":"backup"}"#);
        let aside = PathBuf::from(v["settings_set_aside"].as_str().unwrap());
        assert_eq!(fs::read_to_string(aside.join("plugins.json")).unwrap(), r#"{"from":"this computer"}"#);
        assert!(!dir().join("restoring").exists());
    }

    #[test]
    fn the_job_backs_up_when_its_hours_passed_and_an_hour_after_a_failure() {
        let (_env, root) = testenv::folders("backup-due");
        let now = chrono::Local::now();
        assert!(!due(now), "no repository: never");
        set_remote(Some(&bare(&root))).unwrap();
        assert!(due(now), "never backed up: now");
        let at = |h: i64, ok: bool| {
            let s = json!({ "at": (now - chrono::Duration::hours(h)).to_rfc3339(), "ok": ok });
            paths::write_atomic(&dir().join("status.json"), s.to_string().as_bytes()).unwrap();
        };
        at(2, true);
        assert!(!due(now));
        at(25, true);
        assert!(due(now));
        at(2, false);
        assert!(due(now));
    }
}
