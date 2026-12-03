//! What plugins may reach beyond their own folder, all of it granted by the user or kept by Echo — never
//! written by the plugin itself:
//! - **folders** the user picked for a plugin (Echo's own folder picker): its `ctx.fs` reads only inside them;
//! - what a plugin adds to **Claude in Echo** — skills (text only: Echo writes the Claude Code plugin around them
//!   itself, so no hooks, MCP servers, agents or `!` commands can ride along; given to Echo's sessions with
//!   `--plugin-dir`, never installed in the user's Claude Code) and folders those sessions may read;
//! - **hints** for the window's `<echo_view>` block: a line shown to Claude when a client or thread is open.
//!
//! Grants live in `<config dir>/plugins/grants/<id>.json`, hints in `<config dir>/plugins/hints/<id>.json`
//! (the view hook runs as its own process). Only enabled plugins count.

// Without plugin code (`js`) or the window (`tray`) only the view's hints are read.
#![cfg_attr(not(all(feature = "js", feature = "tray")), allow(dead_code))]

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use crate::paths;

fn grants_file(id: &str) -> PathBuf {
    paths::config_dir().join("plugins").join("grants").join(format!("{id}.json"))
}

pub(crate) fn session_dir(id: &str) -> PathBuf {
    paths::config_dir().join("plugins").join("session").join(id)
}

/// A plugin removed: what Echo kept for it goes too, so another plugin installed later under the same id
/// starts with nothing.
pub fn remove_plugin(id: &str) {
    drop_plugin(id);
    let _ = std::fs::remove_file(grants_file(id));
    let _ = std::fs::remove_file(hints_file(id));
    let _ = std::fs::remove_dir_all(session_dir(id));
}

fn hints_file(id: &str) -> PathBuf {
    paths::config_dir().join("plugins").join("hints").join(format!("{id}.json"))
}

fn enabled_ids() -> Vec<String> {
    crate::plugins::enabled().into_iter().map(|p| p.id).collect()
}

/// The folders the user picked for plugin `id` (canonical; gone ones left out).
pub fn folders(id: &str) -> Vec<PathBuf> {
    let v: Value = std::fs::read(grants_file(id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    v["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(PathBuf::from).filter(|p| p.is_dir()).collect()
}

/// The folders given to any plugin, switched on or off.
pub fn all_folders() -> Vec<PathBuf> {
    std::fs::read_dir(paths::config_dir().join("plugins").join("grants"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
        .flat_map(|id| folders(&id))
        .collect()
}

fn save_folders(id: &str, list: &[PathBuf]) -> Result<()> {
    let f = grants_file(id);
    std::fs::create_dir_all(f.parent().expect("a parent"))?;
    let v = json!({"folders": list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()});
    paths::write_atomic(&f, &serde_json::to_vec_pretty(&v)?)?;
    Ok(())
}

/// Grant `dir` to plugin `id` (the user picked it in Echo's own picker). Its canonical path.
pub fn grant(id: &str, dir: &Path) -> Result<PathBuf> {
    let dir = dunce::canonicalize(dir).map_err(|e| anyhow!("{}: {e}", dir.display()))?;
    if !dir.is_dir() {
        bail!("{} isn't a folder", dir.display());
    }
    if let Some(h) = hidden_in(&dir) {
        bail!("{} is a hidden folder or inside one (“{h}”), where other programs keep their settings: pick a folder that isn't hidden", dir.display());
    }
    if holds_echo(&dir) {
        bail!("{} holds Echo's own files (its settings, grants and secrets): pick a folder inside it, apart from those", dir.display());
    }
    let mut list = folders(id);
    if !list.contains(&dir) {
        list.push(dir.clone());
        save_folders(id, &list)?;
    }
    Ok(dir)
}

/// The first hidden name of `dir` (its real path), if any. Inside a hidden folder (`~/.claude`, `.git`) nothing is hidden
/// relative to the folder given, so `hidden_ok` would guard nothing there: other programs' settings and code.
fn hidden_in(dir: &Path) -> Option<String> {
    dir.components().find_map(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().into_owned()).filter(|n| n.starts_with('.')),
        _ => None,
    })
}

/// Whether `dir` is, or holds, Echo's settings folder or the data folder's own `.echo`.
fn holds_echo(dir: &Path) -> bool {
    // Each by its real path, also before it exists (its parent's real path and its name).
    let real = |d: PathBuf| dunce::canonicalize(&d).ok().or_else(|| Some(dunce::canonicalize(d.parent()?).ok()?.join(d.file_name()?)));
    [crate::paths::config_dir(), crate::paths::home().join(".echo")].into_iter().filter_map(real).any(|d| dir.starts_with(&d) || d.starts_with(dir))
}

/// Take a folder back from plugin `id`.
pub fn forget(id: &str, dir: &Path) -> Result<()> {
    let dir = dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let list: Vec<PathBuf> = folders(id).into_iter().filter(|p| *p != dir).collect();
    save_folders(id, &list)?;
    SESSION_READ.lock().map_err(|_| anyhow!("busy"))?.entry(id.into()).or_default().retain(|p| *p != dir);
    Ok(())
}

/// `root` (one of the plugin's folders) joined with `rel` (relative, plain names), checked to stay inside it
/// once links are followed.
pub fn resolve(id: &str, root: &str, rel: &str) -> Result<PathBuf> {
    let root = dunce::canonicalize(root).map_err(|_| anyhow!("{root} isn't one of this plugin's folders"))?;
    if !folders(id).contains(&root) {
        bail!("{} isn't one of the folders you gave this plugin", root.display());
    }
    inside(&root, rel)
}

/// Whether plugin `id`, on, asked to read the folders of the user's threads (`uses.echo.read: ["thread_folders"]`).
pub fn reads_thread_folders(id: &str) -> bool {
    crate::plugins::enabled().into_iter().find(|p| p.id == id).and_then(|p| crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p)).ok()).is_some_and(|m| {
        m.uses.get("echo").and_then(|e| e["read"].as_array()).is_some_and(|a| a.iter().any(|k| k.as_str() == Some("thread_folders")))
    })
}

/// The folders of the user's open threads plugin `id` may read under `thread_folders`: each folder source's real path
/// with what it leaves out (its globs) — never one hidden or holding Echo's own files, which `grant` refuses too, nor
/// Echo's data folder, a folder in it or one holding it.
pub fn thread_folders(id: &str) -> Vec<(PathBuf, Vec<String>)> {
    if !reads_thread_folders(id) {
        return vec![];
    }
    let mut out = vec![];
    for p in crate::projects::list().into_iter().filter(|p| !p.stage.closed()) {
        for s in p.sources.iter().filter(|s| s.kind == "folder") {
            let Ok(dir) = dunce::canonicalize(&s.id) else { continue };
            // Never Echo's data folder or a folder in it (its calls, threads, transcripts): those are read through
            // `echo.read`, each kind as the sheet names it.
            let data = dunce::canonicalize(paths::home()).unwrap_or_else(|_| paths::home());
            if dir.is_dir() && hidden_in(&dir).is_none() && !holds_echo(&dir) && !dir.starts_with(&data) && !data.starts_with(&dir) {
                out.push((dir, s.exclude.clone()));
            }
        }
    }
    out
}

/// A folder plugin `id` may read: one the user gave it (everything in it), or a folder of the user's threads under
/// `thread_folders` — read only, and without what the thread leaves out (`left_out`: each thread's globs that hold it;
/// a path is kept out only when every one of them leaves it out) nor anything hidden, as the Brain reads it.
pub struct Readable {
    pub root: PathBuf,
    left_out: Option<Vec<Vec<String>>>,
}

impl Readable {
    /// Whether `rel` (a path under the root, `/`-separated; a folder or a file) is kept from the plugin: it, or a folder
    /// it is in, is left out — as the Brain never enters a folder its globs leave out (`HR/*` keeps out `HR/2026/x`).
    pub fn skips(&self, rel: &str) -> bool {
        let rel = rel.trim_matches('/');
        let Some(lists) = self.left_out.as_ref().filter(|_| !rel.is_empty()) else { return false };
        let parts: Vec<&str> = rel.split('/').collect();
        lists.iter().all(|ex| {
            // Each folder on the way as the Brain asks of it ("<folder>/x"), then the path itself, file or folder.
            (1..parts.len()).any(|i| left_out(&format!("{}/x", parts[..i].join("/")), ex)) || left_out(rel, ex) || left_out(&format!("{rel}/x"), ex)
        })
    }

    /// `rel` inside the root once links are followed, refused when it is kept from the plugin — by its real path, so a
    /// link inside the folder, another spelling or case of a name doesn't reach around what the thread leaves out.
    pub fn file(&self, rel: &str) -> Result<PathBuf> {
        let p = inside(&self.root, rel)?;
        if self.left_out.is_some() && self.skips(&self.under(&p)) {
            bail!("“{rel}” is left out of that thread's folder");
        }
        Ok(p)
    }

    /// `p`'s path under the root, `/`-separated: its real one where it exists (its folder's real one and its name else).
    pub fn under(&self, p: &Path) -> String {
        let real = dunce::canonicalize(p)
            .ok()
            .or_else(|| Some(dunce::canonicalize(p.parent()?).ok()?.join(p.file_name()?)))
            .unwrap_or_else(|| p.to_path_buf());
        real.strip_prefix(&self.root).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_default()
    }
}

/// What a thread's folder leaves out, as the Brain reads it (`intake::files::skip_reason`): anything hidden, and what
/// its globs name — here in any case, Cyrillic too (the Brain's own match folds only Latin letters), so a name spelt in
/// another case on a disk that ignores case is left out as well. Without the Brain's reader in this build, all of it:
/// nothing of a thread's folder is read.
fn left_out(rel: &str, globs: &[String]) -> bool {
    #[cfg(feature = "intake")]
    return crate::intake::files::skip_reason(&rel.to_lowercase(), &globs.iter().map(|g| g.to_lowercase()).collect::<Vec<_>>()).is_some();
    #[cfg(not(feature = "intake"))]
    {
        let _ = (rel, globs);
        true
    }
}

/// `root` as a folder plugin `id` may read (see `Readable`).
pub fn readable_root(id: &str, root: &str) -> Result<Readable> {
    let real = dunce::canonicalize(root).map_err(|_| anyhow!("{root} isn't one of this plugin's folders"))?;
    if folders(id).contains(&real) {
        return Ok(Readable { root: real, left_out: None });
    }
    let lists: Vec<Vec<String>> = thread_folders(id).into_iter().filter(|(d, _)| *d == real).map(|(_, ex)| ex).collect();
    if lists.is_empty() {
        bail!("{} isn't one of the folders you gave this plugin{}", real.display(), if reads_thread_folders(id) { " nor one of your open threads' folders" } else { "" });
    }
    Ok(Readable { root: real, left_out: Some(lists) })
}

/// A file or folder plugin `id` may read: `root` (see `Readable`) joined with `rel` (`Readable::file`).
pub fn readable(id: &str, root: &str, rel: &str) -> Result<PathBuf> {
    readable_root(id, root)?.file(rel)
}

/// A file plugin `id` may write in one of its granted folders (`uses.folders.write`): the checks of `resolve`, and
/// never a link itself — the deepest folder of it that exists already is, once links are followed, inside the root.
/// What exists of it by its real names (a link inside the root followed, an 8.3 alias like `OBSIDI~1` as its long
/// name), the rest as typed — and nothing of that hidden but the files `hidden_ok` takes. Written by renaming a file
/// into it, which replaces a file, never follows one.
pub fn writable(id: &str, root: &str, rel: &str) -> Result<PathBuf> {
    writable_as(id, root, rel, Shape::File)
}

/// A folder plugin `id` may make (`ctx.fs.mkdir`) or remove when empty: `writable`'s checks, with the hidden folders
/// `hidden_ok` takes for a folder.
pub fn writable_folder(id: &str, root: &str, rel: &str) -> Result<PathBuf> {
    writable_as(id, root, rel, Shape::Folder)
}

/// What a hidden path is checked as: a file written, or a folder made.
#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    File,
    Folder,
}

/// A skill's folder name (`.claude/skills/<name>`): 1–64 of `a-z`, `0-9` and `-`.
pub fn skill_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The only hidden paths a plugin writes in a folder it may change, by their exact names (`.Claude` is not `.claude`):
/// a file `.gitignore` in any folder that isn't hidden, Obsidian's `.obsidian/<name>.json` in any folder that isn't hidden (not its plugins, themes or
/// snippets, nor `community-plugins.json` / `core-plugins.json` / `core-plugins-migration.json`: code and what switches it on; ASCII names only), and Markdown in a skill of the folder's own Claude Code project,
/// `.claude/skills/<name>/<file>.md` — never Claude Code's settings, hooks, agents, commands or anything else under
/// `.claude`, never `.git` or `.mcp.json`. A folder: `.obsidian` (in any folder that isn't hidden), `.claude`, `.claude/skills` and
/// `.claude/skills/<name>`. Nothing else hidden.
pub fn hidden_ok(rel: &Path, shape: Shape) -> bool {
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if !parts.iter().any(|s| s.starts_with('.')) {
        return true;
    }
    // A file's own name: not hidden, no data stream (Windows), its extension as written here.
    let named = |n: &str, ext: &str| n.len() > ext.len() && n.ends_with(ext) && !n.starts_with('.') && !n.contains(':');
    let p: Vec<&str> = parts.iter().map(String::as_str).collect();
    match (shape, p.as_slice()) {
        (Shape::File, [above @ .., ".gitignore"]) => !above.iter().any(|s| s.starts_with('.')),
        // Not the lists of Obsidian plugins switched on: switching one on runs its code.
        // Compared ignoring case, as APFS and NTFS find them.
        // At any depth (a vault in a subfolder of the folder given), under plain folders only.
        (Shape::File, [above @ .., ".obsidian", n]) => {
            // ASCII only: APFS folds other letters too (`ſ` as `s`), so no other name can reach the refused ones.
            !above.iter().any(|s| s.starts_with('.'))
                && n.is_ascii()
                && named(n, ".json")
                && !["community-plugins.json", "core-plugins.json", "core-plugins-migration.json"].iter().any(|r| n.eq_ignore_ascii_case(r))
        }
        (Shape::File, [".claude", "skills", s, f]) => skill_name(s) && named(f, ".md"),
        (Shape::Folder, [above @ .., ".obsidian"]) => !above.iter().any(|s| s.starts_with('.')),
        (Shape::Folder, [".claude"] | [".claude", "skills"]) => true,
        (Shape::Folder, [".claude", "skills", s]) => skill_name(s),
        _ => false,
    }
}

/// Is `rel` as typed, or `real` (the path `writable` gave for it) inside `root`, in the folder's own Claude Code skills,
/// `.claude/skills` or under it? Compared ignoring case, as APFS and NTFS find it. What goes there is a skill's
/// Markdown, checked by `plugins::claude_skills::skill_md_ok`.
pub fn in_skills(root: &str, rel: &str, real: &Path) -> bool {
    let under = |p: &Path| {
        let mut c = p.components().filter(|c| matches!(c, Component::Normal(_))).map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase());
        c.next().as_deref() == Some(".claude") && c.next().as_deref() == Some("skills")
    };
    under(Path::new(rel)) || dunce::canonicalize(root).ok().and_then(|r| real.strip_prefix(r).ok().map(under)).unwrap_or(false)
}

fn writable_as(id: &str, root: &str, rel: &str, shape: Shape) -> Result<PathBuf> {
    let root = dunce::canonicalize(root).map_err(|_| anyhow!("{root} isn't one of the folders you gave this plugin"))?;
    if !folders(id).contains(&root) {
        bail!("{} isn't one of the folders you gave this plugin", root.display());
    }
    // A folder inside a hidden one, granted by an older Echo: still read, never written.
    if let Some(h) = hidden_in(&root) {
        bail!("{} is a hidden folder or inside one (“{h}”): nothing in it is changed", root.display());
    }
    inside(&root, rel)?;
    let full = root.join(rel.trim_start_matches("./"));
    if full == root {
        bail!("not the folder itself");
    }
    // Hidden files and folders (`.git`, `.obsidian/plugins`, `.claude/settings.json`…) hold other programs' code and
    // settings: never written, but for the few `hidden_ok` takes.
    if !hidden_ok(Path::new(rel.trim_start_matches("./")), shape) {
        bail!("“{rel}” is hidden: a plugin changes notes, not other programs' files");
    }
    // Never Echo's own folders (a grant from before they were refused).
    if holds_echo(&root) {
        bail!("{} holds Echo's own files: a plugin doesn't change them", root.display());
    }
    if std::fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("“{rel}” is a link: a plugin changes files, not links");
    }
    let mut existing = full.parent();
    while let Some(a) = existing.filter(|a| !a.exists()) {
        existing = a.parent();
    }
    let (Some(at), Some(Ok(real_dir))) = (existing, existing.map(dunce::canonicalize)) else { bail!("“{rel}” leads outside {}", root.display()) };
    if !real_dir.starts_with(&root) {
        bail!("“{rel}” leads outside {}", root.display());
    }
    // The real path: a link inside the root to its hidden folder (`hooks` → `.git/hooks`), or a Windows short name
    // (`OBSIDI~1`, `GIT~1`), is checked as what it reaches; what is there already by its own name, not an alias of it
    // (never a link itself: refused above).
    let real = match dunce::canonicalize(&full) {
        Ok(f) if f.starts_with(&root) => f,
        _ => real_dir.join(full.strip_prefix(at).unwrap_or(Path::new(""))),
    };
    if real.strip_prefix(&root).is_ok_and(|r| !hidden_ok(r, shape)) {
        bail!("“{rel}” is hidden: a plugin changes notes, not other programs' files");
    }
    Ok(real)
}

/// A name Windows opens as a device, not a file, in any folder: CON, PRN, AUX, NUL, COM1–9, LPT1–9 — with any
/// extension (`con.example.json`).
pub fn device_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let stem = n.split('.').next().unwrap_or("").trim_end();
    matches!(stem, "CON" | "PRN" | "AUX" | "NUL") || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit())
}

/// A plain file opened for reading, never waiting on a FIFO, socket or device put in its place: opened without
/// blocking (macOS), then refused when it isn't a regular file.
pub fn open_regular(path: &Path) -> Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    let f = o.open(path)?;
    if !f.metadata()?.is_file() {
        bail!("{} isn't a file", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    }
    // A regular file: read as any other, blocking again.
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let fd = f.as_raw_fd();
        // SAFETY: `fd` is the open file's own descriptor; F_GETFL / F_SETFL only read and set its status flags.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
            }
        }
    }
    Ok(f)
}

/// `rel` (relative, plain names, no Windows device names) joined to the canonical `root`, kept inside it once links are
/// followed.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.trim_start_matches("./");
    let full = root.join(plain(root, rel)?);
    // A link inside may point anywhere: what it resolves to must stay inside too — and that resolved path is
    // what is used, so a link swapped in afterwards isn't followed again.
    match dunce::canonicalize(&full) {
        Ok(real) if real.starts_with(root) => Ok(real),
        Ok(_) => bail!("“{rel}” leads outside {}", root.display()),
        Err(_) => Ok(full),
    }
}

/// `rel` as a path under `root`, checked by its names alone (relative, plain names, no Windows device names), nothing
/// on the disk followed.
pub fn plain<'a>(root: &Path, rel: &'a str) -> Result<&'a Path> {
    let rel = rel.trim_start_matches("./");
    let p = Path::new(rel);
    // A name ending in a dot or a space is another name on Windows (`...` is the folder itself, `CON .txt` a device).
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().ends_with(['.', ' ']))) {
        bail!("“{rel}” isn't a path inside {}", root.display());
    }
    // Windows' device names (CON, NUL, COM1…) open a device, not a file, in any folder.
    if p.components().any(|c| device_name(&c.as_os_str().to_string_lossy())) {
        bail!("“{rel}” is a device name, not a file");
    }
    // Windows: `:` names a file's data stream (`a.md:x` makes an empty `a.md`), and `<>"|?*` aren't in names at all.
    #[cfg(windows)]
    if p.components().any(|c| c.as_os_str().to_string_lossy().chars().any(|ch| matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*') || ch.is_control())) {
        bail!("“{rel}” isn't a file name Windows takes");
    }
    Ok(p)
}

// ── Claude in Echo ──

/// Plugin → its Claude Code plugin folder for Echo's sessions.
static SESSION_PLUGINS: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());
/// Plugin → folders Echo's sessions may read (each one of its granted folders).
static SESSION_READ: Mutex<BTreeMap<String, Vec<PathBuf>>> = Mutex::new(BTreeMap::new());

/// What Echo copied from a plugin's package into its session folder: `{files, skills}` — the installed files' hash it
/// came from and the skill folders that are the package's (the others are its runtime skills).
const PACKAGE_MARK: &str = ".package.json";

fn package_mark(dir: &Path) -> (String, Vec<String>) {
    let v: Value = std::fs::read(dir.join(PACKAGE_MARK)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    (v["files"].as_str().unwrap_or("").to_string(), v["skills"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect())
}

/// How many of the package's skills there are from its `agent/skills/` (they don't count against `MAX_SKILLS`).
fn agent_skill_count(dir: &Path) -> usize {
    let v: Value = std::fs::read(dir.join(PACKAGE_MARK)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    v["agent"].as_u64().unwrap_or(0) as usize
}

/// One writer of a plugin's session folder at a time, across processes (the app, a terminal's `plugin install`).
fn session_lock(id: &str) -> Result<crate::app::FileLock> {
    let locks = paths::config_dir().join("plugins").join("session").join(".locks");
    std::fs::create_dir_all(&locks)?;
    crate::plugins::wait_lock(&locks.join(format!("{id}.lock")))
}

/// The skill folders in a session folder.
fn skill_dirs(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join("skills")).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect()
}

/// The Claude Code plugin around the skills: its `plugin.json` and the Echo CLI launcher, as Echo's own skills reach
/// it (`${CLAUDE_PLUGIN_ROOT}/scripts/echoctl`).
fn write_session_base(id: &str, dir: &Path) -> Result<()> {
    let manifest = json!({"name": format!("echo-{id}"), "version": "1.0.0", "description": format!("Skills from the Echo plugin {id}, for Claude in Echo")});
    let f = dir.join(".claude-plugin").join("plugin.json");
    std::fs::create_dir_all(f.parent().expect("a parent"))?;
    paths::write_atomic(&f, serde_json::to_string_pretty(&manifest)?.as_bytes())?;
    write_launchers(&dir.join("scripts"))
}

/// The Echo CLI launchers in `scripts` (`echoctl`, runnable, and `echoctl.cmd`), as Echo's own skills reach it.
pub(crate) fn write_launchers(scripts: &Path) -> Result<()> {
    std::fs::create_dir_all(scripts)?;
    paths::write_atomic(&scripts.join("echoctl"), include_str!("../../../plugin/scripts/echoctl").as_bytes())?;
    paths::write_atomic(&scripts.join("echoctl.cmd"), include_str!("../../../plugin/scripts/echoctl.cmd").as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(scripts.join("echoctl"), std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Plugin `id`'s runtime skills in its session folder: `(name, folder)` of each one not its package's (`package`).
pub(crate) fn runtime_skill_dirs(id: &str, package: &[String]) -> Vec<(String, PathBuf)> {
    let dir = session_dir(id);
    let mut out: Vec<(String, PathBuf)> = skill_dirs(&dir).into_iter().filter(|n| !package.contains(n)).map(|n| (n.clone(), dir.join("skills").join(n))).filter(|(_, d)| d.join("SKILL.md").is_file()).collect();
    out.sort();
    out
}

/// Plugin `id`'s runtime skills for Echo's sessions: `[{name, description, body}]` (an empty list takes them away).
/// Echo writes the Claude Code plugin itself, in its own config folder: a `plugin.json` and one `SKILL.md` per skill
/// with only `name` and `description` in its frontmatter — nothing else a Claude Code plugin could carry. Its
/// package skills (`copy_package_skills`) stay beside them; a name is never both.
pub fn set_session_skills(id: &str, skills: &Value) -> Result<()> {
    let list = skills.as_array().ok_or_else(|| anyhow!("skills are a list"))?;
    // Named with its prefix in Echo's sessions. Without one (a plugin from before prefixes) its session copy still
    // updates — routines and Yolo use it —; the folder session just doesn't get them (`agent::lay_out` says why).
    let prefix = if list.is_empty() { None } else { crate::plugins::agent::installed_prefix(id).ok() };
    if list.len() > crate::plugins::MAX_SKILLS {
        bail!("at most {} skills", crate::plugins::MAX_SKILLS);
    }
    let mut files = vec![];
    for sk in list {
        let name = sk["name"].as_str().unwrap_or("");
        let description = sk["description"].as_str().unwrap_or("").trim();
        let body = sk["body"].as_str().unwrap_or("");
        if !crate::plugins::valid_skill_name(name) {
            bail!("a skill's name is a few lowercase words with dashes");
        }
        if let Some(p) = &prefix {
            crate::plugins::agent::check_skill_length(p, name).map_err(|e| anyhow!("skill {name}: {e}"))?;
        }
        if description.is_empty() || description.chars().count() > 1024 || description.contains(['\n', '\r']) {
            bail!("skill {name}: a description of one line, up to 1024 characters");
        }
        if body.chars().count() > 20_000 {
            bail!("skill {name}: its text is longer than 20,000 characters");
        }
        // Claude Code runs `!`…`` in a skill as a shell command when the skill loads: never from a plugin.
        if body.contains("!`") {
            bail!("skill {name}: “!`…`” runs a command in Claude Code; a plugin's skill is text only");
        }
        let md = format!("---\nname: {name}\ndescription: {}\n---\n\n{body}\n", serde_json::to_string(description)?);
        // Nor a `!` code block or `!$` (`claude_skills::skill_md_ok`, as any skill a plugin writes).
        crate::plugins::claude_skills::skill_md_ok(&md).map_err(|e| anyhow!("skill {name}: {e}"))?;
        files.push((name.to_string(), md));
    }
    let _lock = session_lock(id)?;
    let dir = session_dir(id);
    let (_, package) = package_mark(&dir);
    if let Some((name, _)) = files.iter().find(|(n, _)| package.contains(n)) {
        bail!("skill {name}: the plugin's package has a skill of that name");
    }
    // No name another enabled plugin lays out (`<prefix>-<name>`).
    let all: Vec<String> = package.iter().cloned().chain(files.iter().map(|(n, _)| n.clone())).collect();
    if let Some(p) = prefix.as_ref().filter(|_| !files.is_empty()) {
        crate::plugins::agent::clash(id, p, &all)?;
    }
    let counted = package.len().saturating_sub(agent_skill_count(&dir));
    if files.len() + counted > crate::plugins::MAX_SKILLS {
        bail!("at most {} skills, with the {counted} of its package", crate::plugins::MAX_SKILLS);
    }
    // Its runtime skills are replaced whole; the package's stay.
    for old in skill_dirs(&dir).into_iter().filter(|n| !package.contains(n)) {
        std::fs::remove_dir_all(dir.join("skills").join(old))?;
    }
    if files.is_empty() {
        SESSION_PLUGINS.lock().map_err(|_| anyhow!("busy"))?.remove(id);
        if package.is_empty() && !dir.join("agent.json").is_file() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    } else {
        for (name, md) in files {
            let f = dir.join("skills").join(name).join("SKILL.md");
            std::fs::create_dir_all(f.parent().expect("a parent"))?;
            paths::write_atomic(&f, md.as_bytes())?;
        }
        write_session_base(id, &dir)?;
        SESSION_PLUGINS.lock().map_err(|_| anyhow!("busy"))?.insert(id.into(), dir);
    }
    drop(_lock);
    // The folder session finds them in the plugin's folder in the data folder too.
    // Its own reason, if it isn't, said once by `lay_out` and kept for Settings.
    let _ = crate::plugins::agent::lay_out(id);
    Ok(())
}

/// Copy installed plugin `id`'s package skills (the manifest's `skills`) into its session folder, beside its runtime
/// skills, replacing what an earlier version copied; a version without any takes them away. Only Echo writes there:
/// the host half reaches neither the folder nor the installed package.
pub fn copy_package_skills(id: &str) -> Result<()> {
    let p = crate::plugins::Registry::load()?.installed.get(id).cloned().ok_or_else(|| anyhow!("“{id}” isn't installed"))?;
    let pdir = crate::plugins::plugin_dir(&p);
    let m = crate::plugins::read_manifest(&pdir)?;
    let package = crate::plugins::package_skills(&pdir, &m)?;
    let _lock = session_lock(id)?;
    let dir = session_dir(id);
    for old in package_mark(&dir).1 {
        let _ = std::fs::remove_dir_all(dir.join("skills").join(old));
    }
    for (name, from) in &package {
        let to = dir.join("skills").join(name);
        // A runtime skill of the same name gives way to the package's.
        let _ = std::fs::remove_dir_all(&to);
        crate::plugins::copy_tree(from, &to)?;
    }
    if package.is_empty() {
        let _ = std::fs::remove_file(dir.join(PACKAGE_MARK));
        if skill_dirs(&dir).is_empty() && !dir.join("agent.json").is_file() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        return Ok(());
    }
    write_session_base(id, &dir)?;
    // At each declared script's path, Echo's launcher of it: in a session it runs as every script does (`scripts::run`).
    let launcher = dir.join("scripts").join("echoctl");
    for s in crate::plugins::scripts::declared(&m.uses)? {
        let f = inside(&dunce::canonicalize(dir.join("skills").join(&s.skill))?, &s.script)?;
        paths::write_atomic(&f, crate::plugins::scripts::wrapper(id, &s, &launcher).as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let agent = if crate::plugins::agent::has_guide(&m) { crate::plugins::agent::skill_folders(&pdir).len() } else { 0 };
    let mark = json!({"files": p.files, "skills": package.iter().map(|(n, _)| n).collect::<Vec<_>>(), "agent": agent});
    paths::write_atomic(&dir.join(PACKAGE_MARK), serde_json::to_string_pretty(&mark)?.as_bytes())?;
    Ok(())
}

/// Plugin `id`'s package skill `skill` in its session folder, copied again first when the installed files changed.
pub fn session_skill_dir(id: &str, skill: &str) -> Result<PathBuf> {
    let p = crate::plugins::Registry::load()?.installed.get(id).cloned().ok_or_else(|| anyhow!("“{id}” isn't installed"))?;
    let dir = session_dir(id);
    if package_mark(&dir).0 != p.files {
        copy_package_skills(id)?;
    }
    let d = dir.join("skills").join(skill);
    if !package_mark(&dir).1.iter().any(|s| s == skill) || !d.is_dir() {
        bail!("{skill} isn't one of {id}'s skills");
    }
    Ok(d)
}

/// Enabled plugins' declared scripts as Echo's sessions run them: the launcher at each one's path in the session
/// copy, by its full path (both slash forms on Windows).
#[cfg(test)]
pub fn session_scripts() -> Vec<String> {
    let dirs = session_plugins();
    let mut out = vec![];
    for p in crate::plugins::enabled() {
        let dir = session_dir(&p.id);
        if !dirs.contains(&dir) {
            continue;
        }
        let Ok(m) = crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p)) else { continue };
        for s in crate::plugins::scripts::declared(&m.uses).unwrap_or_default() {
            let f = dir.join("skills").join(&s.skill).join(&s.script);
            if f.is_file() {
                for form in [f.display().to_string(), f.display().to_string().replace('\\', "/")] {
                    if !out.contains(&form) {
                        out.push(form);
                    }
                }
            }
        }
    }
    out
}

/// Echo's sessions may read these folders of plugin `id` (each must be granted to it).
pub fn set_session_read(id: &str, dirs: &[String]) -> Result<()> {
    let granted = folders(id);
    let mut list = vec![];
    for d in dirs {
        let p = dunce::canonicalize(d).map_err(|_| anyhow!("{d} isn't one of this plugin's folders"))?;
        if !granted.contains(&p) {
            bail!("{} isn't one of the folders you gave this plugin", p.display());
        }
        list.push(p);
    }
    SESSION_READ.lock().map_err(|_| anyhow!("busy"))?.insert(id.into(), list);
    Ok(())
}

/// A plugin unloaded: what it added to the sessions goes with it.
pub fn drop_plugin(id: &str) {
    if let Ok(mut m) = SESSION_PLUGINS.lock() {
        m.remove(id);
    }
    if let Ok(mut m) = SESSION_READ.lock() {
        m.remove(id);
    }
}

/// The Claude Code plugin folders Echo's sessions get: enabled plugins' runtime skills set in this run and their
/// package skills, copied again first when the installed files changed since (an update, an install from a terminal).
pub fn session_plugins() -> Vec<PathBuf> {
    let runtime = SESSION_PLUGINS.lock().map(|m| m.clone()).unwrap_or_default();
    let mut out = vec![];
    for p in crate::plugins::enabled() {
        let dir = session_dir(&p.id);
        let package = crate::plugins::read_manifest(&crate::plugins::plugin_dir(&p)).is_ok_and(|m| !m.skill_names.is_empty());
        if (package || dir.join(PACKAGE_MARK).is_file()) && package_mark(&dir).0 != p.files {
            if let Err(e) = copy_package_skills(&p.id) {
                eprintln!("plugin {}: its skills can't be copied: {e:#}", p.id);
            }
        }
        if (package || runtime.contains_key(&p.id)) && dir.join(".claude-plugin").join("plugin.json").is_file() {
            out.push(dir);
        }
    }
    out
}

/// The Echo CLI as the skills of these plugin folders name it (`<dir>/scripts/echoctl`, both slash forms).
pub fn session_clis(dirs: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = dirs.iter().flat_map(|d| crate::notes::run_clis(d)).filter(|c| c != "echoctl").collect();
    out.dedup();
    out
}

/// The skills in these Claude Code plugin folders, as Claude Code names them: `<plugin name>:<skill>`.
#[cfg(test)]
pub fn skill_names(dirs: &[PathBuf]) -> Vec<String> {
    let mut out = vec![];
    for d in dirs {
        let manifest: Value = std::fs::read(d.join(".claude-plugin/plugin.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let Some(plugin) = manifest["name"].as_str() else { continue };
        for e in std::fs::read_dir(d.join("skills")).into_iter().flatten().flatten() {
            if e.path().join("SKILL.md").is_file() {
                out.push(format!("{plugin}:{}", e.file_name().to_string_lossy()));
            }
        }
    }
    out
}

/// The folders Echo's sessions may read for enabled plugins (still granted, still there).
pub fn session_read() -> Vec<PathBuf> {
    let on = enabled_ids();
    let m = SESSION_READ.lock().map(|m| m.clone()).unwrap_or_default();
    let mut out: Vec<PathBuf> = vec![];
    for (id, dirs) in m.into_iter().filter(|(id, _)| on.contains(id)) {
        let granted = folders(&id);
        for d in dirs {
            if granted.contains(&d) && !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

// ── hints for the window's view block ──

/// Replace plugin `id`'s hints: `[{client?, thread?, text}]`, text ≤ 600 characters, at most 200.
pub fn set_hints(id: &str, hints: &Value) -> Result<()> {
    let list = hints.as_array().ok_or_else(|| anyhow!("hints are a list"))?;
    if list.len() > 200 {
        bail!("at most 200 hints");
    }
    let mut out = vec![];
    for h in list {
        let text = h["text"].as_str().unwrap_or("").trim();
        let (client, thread) = (h["client"].as_str().unwrap_or(""), h["thread"].as_str().unwrap_or(""));
        if text.is_empty() || (client.is_empty() && thread.is_empty()) {
            bail!("a hint needs a client or a thread, and its text");
        }
        // One line of plain text inside `<echo_view>`: no line breaks, no tags that could close the block.
        let text: String = text.chars().map(|c| match c {
            '<' => '‹',
            '>' => '›',
            c if c.is_control() => ' ',
            c => c,
        }).take(600).collect();
        out.push(json!({"client": client, "thread": thread, "text": text}));
    }
    let f = hints_file(id);
    std::fs::create_dir_all(f.parent().expect("a parent"))?;
    paths::write_atomic(&f, &serde_json::to_vec_pretty(&Value::Array(out))?)?;
    Ok(())
}

/// The hints of enabled plugins for an open client and / or thread.
pub fn hints_for(client: Option<&str>, thread: Option<&str>) -> Vec<String> {
    let mut out = vec![];
    for id in enabled_ids() {
        let v: Value = std::fs::read(hints_file(&id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        for h in v.as_array().into_iter().flatten() {
            let hit = |k: &str, want: Option<&str>| want.is_some_and(|w| !w.is_empty() && h[k].as_str() == Some(w));
            if hit("client", client) || hit("thread", thread) {
                if let Some(t) = h["text"].as_str() {
                    if !out.iter().any(|x| x == t) {
                        out.push(t.to_string());
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_reads_only_the_folders_it_was_given() {
        let (_env, root) = crate::paths::testenv::folders("grants");
        let vault = root.join("vault");
        std::fs::create_dir_all(vault.join("People")).unwrap();
        std::fs::write(vault.join("People/Dana.md"), "x").unwrap();
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let v = grant("obsidian-test", &vault).unwrap();
        let vs = v.display().to_string();
        assert!(resolve("obsidian-test", &vs, "People/Dana.md").is_ok());
        assert!(resolve("obsidian-test", &vs, "../other").is_err(), "no way up");
        assert!(resolve("obsidian-test", &vs, "/etc/passwd").is_err());
        assert!(resolve("obsidian-test", &other.display().to_string(), "x").is_err(), "not given");
        assert!(resolve("someone-else", &vs, "People/Dana.md").is_err(), "given to one plugin only");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, vault.join("out")).unwrap();
            assert!(resolve("obsidian-test", &vs, "out").is_err(), "a link leading out");
        }
        // Sessions read only granted folders; forgetting takes it back.
        assert!(set_session_read("obsidian-test", &[other.display().to_string()]).is_err());
        set_session_read("obsidian-test", std::slice::from_ref(&vs)).unwrap();
        forget("obsidian-test", &v).unwrap();
        assert!(resolve("obsidian-test", &vs, "People/Dana.md").is_err());
        assert!(SESSION_READ.lock().unwrap()["obsidian-test"].is_empty());
    }

    #[test]
    fn hints_need_a_scope_and_text() {
        let (_env, _root) = crate::paths::testenv::folders("hints");
        assert!(set_hints("obsidian-test", &json!([{"text": "x"}])).is_err());
        set_hints("obsidian-test", &json!([{"client": "acme", "text": "Vault Team wiki"}, {"thread": "pilot", "text": "Vault Pilot"}])).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(hints_file("obsidian-test")).unwrap()).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 2);
    }

    /// A runtime skill's text runs nothing when it loads: checked as any skill a plugin writes.
    #[test]
    fn a_runtime_skill_runs_no_command_when_it_loads() {
        let (_env, _root) = crate::paths::testenv::folders("grants-runtime-skill");
        for body in ["Today: !`date`", "```!\nid\n```", "~~~!\nid\n~~~", "Run !$ARGUMENTS", "a\rhooks: x"] {
            let e = set_session_skills("acme-notes", &json!([{"name": "notes", "description": "Notes.", "body": body}])).expect_err(body).to_string();
            assert!(e.starts_with("skill notes: "), "{body:?}: {e}");
        }
        assert!(!session_dir("acme-notes").join("skills/notes").exists());
    }

    /// A folder at or inside a hidden one (`~/.claude`, `vault/.claude/skills`, `.git/info`) holds other programs'
    /// settings and code, and nothing in it is hidden relative to it: never given to a plugin. A plain folder holding
    /// `.claude` and `.obsidian` is, and `~/Library`-like folders too.
    #[test]
    fn a_hidden_folder_or_one_inside_it_is_never_given_to_a_plugin() {
        let (_env, root) = crate::paths::testenv::folders("grants-hidden");
        let vault = root.join("vault");
        for d in [".claude/skills/acme", ".obsidian", ".git/info", "Library/Notes"] {
            std::fs::create_dir_all(vault.join(d)).unwrap();
        }
        for d in [root.join("user/.claude"), vault.join(".claude"), vault.join(".claude/skills"), vault.join(".claude/skills/acme"), vault.join(".obsidian"), vault.join(".git/info")] {
            let e = grant("acme-notes", &d).expect_err(&d.display().to_string()).to_string();
            assert!(e.contains("is a hidden folder or inside one"), "{}: {e}", d.display());
        }
        assert!(folders("acme-notes").is_empty());
        #[cfg(unix)]
        {
            // A link to a hidden folder is that folder.
            std::os::unix::fs::symlink(vault.join(".claude"), root.join("plain-name")).unwrap();
            assert!(grant("acme-notes", &root.join("plain-name")).is_err());
        }
        grant("acme-notes", &vault).unwrap();
        grant("acme-notes", &vault.join("Library/Notes")).unwrap();
        assert_eq!(folders("acme-notes").len(), 2);
        // One granted by an older Echo: still read, never written.
        let skills = dunce::canonicalize(vault.join(".claude/skills")).unwrap();
        let mut list = folders("acme-notes");
        list.push(skills.clone());
        save_folders("acme-notes", &list).unwrap();
        let s = skills.display().to_string();
        assert!(resolve("acme-notes", &s, "acme").is_ok());
        for e in [writable("acme-notes", &s, "acme/SKILL.md").unwrap_err(), writable_folder("acme-notes", &s, "other").unwrap_err()] {
            assert!(e.to_string().contains("nothing in it is changed"), "{e}");
        }
    }
}
