//! One pass of backup and sync: take what the other computers pushed, then push what changed here.
//!
//! - What the last pass left is `state.json`: each file's size, time and hash as last taken or sent (`Entry`), the
//!   commit it was at, the data folder it was for, and the hash of every sealed file of the repository with the
//!   manifest's number it saw.
//! - The repository is trusted only as its sealed `manifest` says: a number that only grows and a hash over every
//!   sealed file. A file removed, replaced or put back from an older commit by anyone without the key fails it, and
//!   nothing is taken.
//! - A file changed here since the last pass is sent; one changed in the repository since that commit is taken; one
//!   changed on both keeps the main computer's copy, the other set aside in `backup/conflicts/<time>/` — but a
//!   thread's work log, an append-only log, which keeps both computers' events (`ledger::merge_logs`). A file gone on
//!   one side goes on the other unless it changed there — moved aside (`removed_dir`), never deleted — and more than
//!   `MANY_GONE` gone here at once wait for the user's yes (the rest of the pass goes on).
//! - A file is taken only under the lock its writer in Echo holds (a thread's work, a call's meta.json), and only when it
//!   is still as the pass found it; else it waits (`State::waiting`): taken again at every pass, never sent from here
//!   meanwhile.

use super::*;
use std::collections::HashMap;

/// More files than this going at once (and more than a tenth of them) wait for the user's yes
/// (`back_up_allowing_deletions`): a folder that went missing must not empty every computer.
const MANY_GONE: usize = 25;
/// Conflicts and removed files are kept this many days.
const KEEP_DAYS: u64 = 30;

/// A file as the last pass left it: its size and time here (a size of `u64::MAX`: look again), the hash of what was
/// sealed, and whether it is this computer's own.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
pub(super) struct Entry {
    size: u64,
    mtime: i128,
    sha: String,
    #[serde(default)]
    mine: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub(super) struct State {
    commit: Option<String>,
    /// The data folder these files are of: another one is refused (its files would look gone).
    home: Option<PathBuf>,
    #[serde(default)]
    files: BTreeMap<String, Entry>,
    /// The manifest's number last seen, and the hash of each sealed file of the repository at that commit.
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    sealed: BTreeMap<String, String>,
    /// Files of the repository a pass couldn't take yet (Echo held them, they changed meanwhile): taken again at every
    /// pass, and never sent from here until they are.
    #[serde(default)]
    waiting: std::collections::BTreeSet<String>,
}

impl State {
    /// Forget what the last pass left — the files, its commit, its data folder — keeping only the manifest's number it
    /// saw (an older backup put back stays refused). The next pass compares every file.
    pub(super) fn forget() {
        let mut st = State::load();
        st = State { seq: st.seq, ..State::default() };
        let _ = st.save();
    }
    fn load() -> State {
        fs::read(dir().join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    fn save(&self) -> Result<()> {
        Ok(paths::write_atomic(&dir().join("state.json"), &serde_json::to_vec(self)?)?)
    }
}

/// A file here: where it is, its size and time, and whether it is this computer's own.
struct Local {
    path: PathBuf,
    size: u64,
    mtime: i128,
    mine: bool,
}

/// What one pass did.
pub(super) struct Done {
    pub files: usize,
    pub changed: usize,
    pub removed: usize,
    pub pulled: usize,
    pub conflicts: usize,
    /// Files changed on two computers whose changes were both kept.
    pub merged: usize,
    pub left: BTreeMap<&'static str, u64>,
    pub pushed: bool,
    /// Files gone here that wait for the user's yes before they go on every computer.
    pub held_deletions: usize,
}

/// The first pass on a computer restored or joined (`restore`): everything in the repository is taken over what is
/// here; `seed` is the computer whose own settings this one starts from. Kept in `backup/first.json` until it
/// succeeds, so a pass that failed is tried again as a first one.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct First {
    pub seed: Option<String>,
}

/// The data folder's settings without what is this computer's own (`MACHINE_KEYS`).
fn without_machine_keys(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(bytes).ok()?;
    if let Some(m) = v.as_object_mut() {
        MACHINE_KEYS.iter().for_each(|k| drop(m.remove(*k)));
    }
    serde_json::to_vec_pretty(&v).ok()
}

/// The bytes of a file as they are sealed (settings without their tokens and keys, the data folder's settings without
/// what is this computer's), or None when it can't be read.
fn content(logical: &str, path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    if logical.strip_prefix("config/").is_some_and(|r| KEYED.contains(&r)) {
        return without_tokens(&bytes);
    }
    if logical == "data/.echo/config.json" {
        return without_machine_keys(&bytes);
    }
    Some(bytes)
}

/// The data folder's settings taken from another computer, with this computer's own (`MACHINE_KEYS`) kept.
fn with_machine_keys(theirs: &[u8], here: &Path) -> Vec<u8> {
    let (Ok(mut v), Some(mine)) = (serde_json::from_slice::<Value>(theirs), fs::read(here).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())) else { return theirs.to_vec() };
    if let (Some(t), Some(m)) = (v.as_object_mut(), mine.as_object()) {
        for k in MACHINE_KEYS {
            if let Some(x) = m.get(k) {
                t.insert(k.to_string(), x.clone());
            }
        }
    }
    serde_json::to_vec_pretty(&v).unwrap_or_else(|_| theirs.to_vec())
}

pub(super) fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// Where a file of the backup lives here, never through a link in a folder on the way.
fn target(logical: &str) -> Option<PathBuf> {
    let (root, rel) = safe_rel(logical)?;
    let base = match root {
        Root::Data => paths::home(),
        Root::Config => paths::config_dir(),
    };
    let mut at = base.clone();
    for c in rel.parent().into_iter().flat_map(Path::components) {
        at.push(c);
        if fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return None;
        }
    }
    Some(base.join(rel))
}

/// Where a file of the backup lives here (for `conflicts::resolve`).
pub(super) fn target_of(logical: &str) -> Option<PathBuf> {
    target(logical)
}

/// Write a file of the backup here as the user kept it (`conflicts::resolve`), under its writer's lock.
pub(super) fn write_local(logical: &str, to: &Path, bytes: &[u8]) -> Result<()> {
    let _lock = take_lock(logical).ok_or_else(|| anyhow!("Echo is busy with that file: try again in a moment"))?;
    fs::create_dir_all(to.parent().ok_or_else(|| anyhow!("no folder"))?)?;
    let bytes = if logical == "data/.echo/config.json" { with_machine_keys(bytes, to) } else { bytes.to_vec() };
    if logical.starts_with("config/") {
        write_private(to, &bytes)
    } else {
        Ok(paths::write_atomic(to, &bytes)?)
    }
}

/// The file as both computers last agreed (the commit of the last pass, from git's history), when it is the one this
/// computer has on record (`sha`).
fn base_of(repo: &Path, keys: &Keys, commit: Option<&str>, blob: &str, logical: &str, sha_was: &str) -> Option<Vec<u8>> {
    let b = git_bytes(repo, &["show", &format!("{}:{blob}", commit?)]).ok()?;
    let (l, content) = keys.open_file(blob, &b)?;
    (l == logical && sha(&content) == sha_was).then_some(content)
}

/// How a file changed on both computers is settled: (what this computer keeps, what the user decides, merged
/// without a clash).
struct Settled {
    bytes: Vec<u8>,
    clashes: Vec<conflicts::Clash>,
}

/// Settle a file changed on both: a thread's work merged event by event, a JSON file field by field against the version
/// both last agreed on; what both changed differently, and any other file, is the user's (the main computer's shows).
#[allow(clippy::too_many_arguments)]
fn settle(logical: &str, base: Option<&[u8]>, ours: &[u8], theirs: &[u8], i_am_main: bool, me: &str, them_name: Option<&str>) -> Settled {
    let clash = |kind: &'static str, path: Vec<String>, node: Option<String>, field: Option<String>, title: String, o: Value, t: Value| conflicts::Clash {
        file: logical.to_string(), kind, path, node, field, title, ours: o, theirs: t, me: me.to_string(), them_name: them_name.map(str::to_owned), ours_shown: i_am_main, shown_sha: None,
    };
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).map(Value::String).unwrap_or_else(|_| json!({ "too_large": true }));
    if let Some(thread) = work_log(logical) {
        if let Some((m, fc)) = crate::ledger::merge_logs(&String::from_utf8_lossy(theirs), &String::from_utf8_lossy(ours), i_am_main) {
            let name = |node: &str| work_title(&m, node);
            let clashes = fc.into_iter().map(|c| { let t = format!("Thread “{}” · {}", thread_name(thread), name(&c.node)); clash("work", vec![], Some(c.node), Some(c.field), t, c.ours, c.theirs) }).collect();
            return Settled { bytes: m.into_bytes(), clashes };
        }
    } else if logical.ends_with(".json") {
        let parse = |b: &[u8]| serde_json::from_slice::<Value>(b).ok();
        let ours_cmp = if logical == "data/.echo/config.json" { without_machine_keys(ours).unwrap_or_else(|| ours.to_vec()) } else { ours.to_vec() };
        if let (Some(b), Some(o), Some(t)) = (base.and_then(parse), parse(&ours_cmp), parse(theirs)) {
            let (m, cs) = conflicts::merge_json(&b, &o, &t, i_am_main);
            let title = conflicts::title_of(logical, Some(&m));
            let clashes = cs.into_iter().map(|(p, o, t)| clash("field", p, None, None, title.clone(), o, t)).collect();
            // Written in the order its keys were in: this computer's copy's, then the other's new ones.
            let (oo, to) = (serde_json::from_slice::<conflicts::Ordered>(&ours_cmp).ok(), serde_json::from_slice::<conflicts::Ordered>(theirs).ok());
            return Settled { bytes: conflicts::pretty_in_order(&m, oo.as_ref(), to.as_ref()).into_bytes(), clashes };
        }
    }
    let title = match work_log(logical) {
        Some(thread) => format!("Thread “{}” · its work (an item linked to another thread)", thread_name(thread)),
        None => conflicts::title_of(logical, None),
    };
    let shown = if i_am_main { ours } else { theirs };
    // This computer's side as it would be sealed (never its own settings or tokens).
    let ours_sealed = sealed_form(logical, ours);
    let mut c = clash("file", vec![], None, None, title, text(&ours_sealed), text(theirs));
    c.shown_sha = Some(sha(&sealed_form(logical, shown)));
    Settled { bytes: shown.to_vec(), clashes: vec![c] }
}

/// A file's bytes as they would be sealed: settings without their tokens and keys, the data folder's settings without
/// this computer's own (as they are when they can't be read: nothing of them is lost).
pub(super) fn sealed_form(logical: &str, bytes: &[u8]) -> Vec<u8> {
    if logical.strip_prefix("config/").is_some_and(|r| KEYED.contains(&r)) {
        return without_tokens(bytes).unwrap_or_default();
    }
    if logical == "data/.echo/config.json" {
        return without_machine_keys(bytes).unwrap_or_else(|| bytes.to_vec());
    }
    bytes.to_vec()
}

/// Is a file of the backup a thread's work log?
pub(super) fn is_work_log(logical: &str) -> bool {
    work_log(logical).is_some()
}

/// The computer that last wrote `blob` in the repository as of `rev`, by its name (`Echo: <name> <day> <time>`).
fn last_writer(repo: &Path, rev: Option<&str>, blob: &str) -> Option<String> {
    let s = git(repo, &["log", "-1", "--format=%s", rev?, "--", blob]).ok()?;
    let s = s.trim().strip_prefix("Echo: ")?;
    let mut w: Vec<&str> = s.split(' ').collect();
    (w.len() > 2).then(|| {
        w.truncate(w.len() - 2);
        w.join(" ")
    })
}

/// A thread's name, for a conflict's title.
fn thread_name(id: &str) -> String {
    crate::projects::load(id).map(|p| p.name).unwrap_or_else(|_| id.to_string())
}

/// A node's latest title in a work log, for a conflict's title.
fn work_title(log: &str, node: &str) -> String {
    let mut title = node.to_string();
    for e in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let t = if e["type"] == "create" && e["id"] == node { e["fields"]["title"].as_str() } else if e["node"] == node { e["set"]["title"].as_str() } else { None };
        if let Some(t) = t {
            title = format!("“{t}”");
        }
    }
    title
}

/// The lock Echo's writer of a file holds while it changes it: a thread's work, the threads' list, a call's meta.json.
fn lock_of(logical: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = logical.split('/').collect();
    let home = paths::home();
    match parts.as_slice() {
        ["data", "projects", id, "ledger", ..] => Some(home.join("projects").join(id).join("ledger").join(".lock")),
        ["data", "projects", ..] => Some(home.join("projects").join(".lock")),
        ["data", "calls", call, "meta.json"] => Some(home.join("calls").join(call).join(".meta.lock")),
        _ => None,
    }
}

/// Take `logical`'s writer's lock, waiting a moment; None when Echo holds it longer (the file waits for the next pass).
fn take_lock(logical: &str) -> Option<Option<crate::app::FileLock>> {
    let Some(p) = lock_of(logical) else { return Some(None) };
    if !p.parent().is_some_and(Path::is_dir) {
        return Some(None);
    }
    let t = Instant::now();
    loop {
        match crate::app::FileLock::try_take(&p) {
            Ok(Some(l)) => return Some(Some(l)),
            Ok(None) if t.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(50)),
            _ => return None,
        }
    }
}

/// Is the file at `path` still as the pass found it (`l`), or still missing?
fn unchanged_since_scan(path: &Path, l: Option<&Local>) -> bool {
    match (fs::symlink_metadata(path), l) {
        (Err(e), None) => e.kind() == std::io::ErrorKind::NotFound,
        (Ok(m), Some(l)) => m.len() == l.size && mtime(&m) == l.mtime,
        _ => false,
    }
}

/// Write `bytes` at `to` (under `logical`'s writer's lock, the file still as found): false when it must wait. A call
/// folder new here is marked as come from another computer (no automatic minutes here: a reinstalled computer's old
/// calls neither).
fn put(logical: &str, to: &Path, bytes: &[u8], found: Option<&Local>) -> Result<bool> {
    let Some(_lock) = take_lock(logical) else { return Ok(false) };
    if !unchanged_since_scan(to, found) {
        return Ok(false);
    }
    let parent = to.parent().ok_or_else(|| anyhow!("no folder"))?;
    if logical.starts_with("data/calls/") {
        if let Some(call) = logical.split('/').nth(2).map(|f| paths::home().join("calls").join(f)).filter(|c| !c.exists()) {
            fs::create_dir_all(&call)?;
            fs::write(call.join(SYNCED), "")?;
        }
    }
    fs::create_dir_all(parent)?;
    let bytes = if logical == "data/.echo/config.json" { with_machine_keys(bytes, to) } else { bytes.to_vec() };
    if logical.starts_with("config/") {
        write_private(to, &bytes)?;
    } else {
        paths::write_atomic(to, &bytes)?;
    }
    Ok(true)
}

/// Where a file removed here is kept for `KEEP_DAYS`: beside its own folder's files, on the same volume — the data
/// folder's `.echo/sync-removed/<at>/`, the config dir's `backup/removed/<at>/`.
fn removed_dir(logical: &str, at: &str) -> PathBuf {
    if logical.starts_with("data/") { paths::state_dir().join(REMOVED).join(at) } else { dir().join("removed").join(at) }
}

/// A file gone in the repository goes here too: moved aside (`removed_dir`), with the folders it leaves empty (a call
/// folder left with only its mark or its lock too) — never a top folder (`calls/`, `projects/`). False when it must
/// wait.
fn remove_here(logical: &str, base: &Path, to: &Path, at: &str) -> bool {
    {
        let Some(_lock) = take_lock(logical) else { return false };
        let keep = removed_dir(logical, at).join(logical);
        if keep.parent().is_some_and(|p| fs::create_dir_all(p).is_err()) {
            return false;
        }
        if fs::rename(to, &keep).is_err() && (fs::copy(to, &keep).is_err() || fs::remove_file(to).is_err()) {
            return false;
        }
    }
    let mut d = to.parent().map(Path::to_path_buf);
    while let Some(dir) = d.filter(|d| d.starts_with(base) && d.parent().is_some_and(|p| p != base) && d != base) {
        let left: Vec<_> = fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        if !left.is_empty() && left.iter().all(|n| n == SYNCED || n == ".meta.lock") {
            left.iter().for_each(|n| drop(fs::remove_file(dir.join(n))));
        }
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        d = dir.parent().map(Path::to_path_buf);
    }
    true
}

/// Keep the losing copy of a conflict in `backup/conflicts/<at>/<path>`.
fn set_aside(at: &str, logical: &str, bytes: &[u8]) {
    let to = dir().join("conflicts").join(at).join(logical);
    if let Some(p) = to.parent() {
        let _ = fs::create_dir_all(p);
    }
    let _ = write_private(&to, bytes);
}

/// Conflicts and removed files older than `KEEP_DAYS` go.
fn prune_kept() {
    for d in [dir().join("conflicts"), dir().join("removed"), paths::state_dir().join(REMOVED)] {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(KEEP_DAYS * 86400));
            if old {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}

/// The repository's changed files since `from`, as (status, path); or all of them, without one or when it is gone
/// (history rewritten) — then the first is true.
fn changes(repo: &Path, from: Option<&str>, to: &str) -> Result<(bool, Vec<(char, String)>)> {
    let all = |r: &Path| -> Result<(bool, Vec<(char, String)>)> { Ok((true, git(r, &["ls-tree", "-r", "--name-only", to])?.lines().map(|l| ('A', l.to_string())).collect())) };
    let Some(from) = from else { return all(repo) };
    match git(repo, &["diff", "--name-status", "--no-renames", from, to]) {
        Ok(out) => Ok((false, out.lines().filter_map(|l| l.split_once('\t')).map(|(s, p)| (s.chars().next().unwrap_or('M'), p.to_string())).collect())),
        Err(_) => all(repo),
    }
}

/// Is `path` one of the repository's sealed files (the manifest covers them)?
pub(super) fn sealed_file(path: &str) -> bool {
    path == "group" || path.starts_with("shared/") || path.starts_with("computers/")
}

/// The hash over every sealed file's hash, as the manifest holds it.
pub(super) fn root_of(sealed: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    for (p, s) in sealed {
        h.update(format!("{p}\t{s}\n").as_bytes());
    }
    hex(&h.finalize())
}

/// The manifest at `repo`: (its number, its root), or None when there is none.
pub(super) fn read_manifest(repo: &Path, keys: &Keys) -> Result<Option<(u64, String)>> {
    Ok(manifest_value(repo, keys)?.map(|v| (v["seq"].as_u64().unwrap_or(0), v["root"].as_str().unwrap_or("").to_string())))
}

fn manifest_value(repo: &Path, keys: &Keys) -> Result<Option<Value>> {
    let Ok(b) = fs::read(repo.join("manifest")) else { return Ok(None) };
    Ok(Some(keys.open("manifest", &b).and_then(|p| serde_json::from_slice(&p).ok()).ok_or_else(|| anyhow!("the repository's manifest isn't this key's: nothing taken"))?))
}

/// Fetch, and take the repository as it is there; the files it changed since the last pass (all of them for a first
/// one) and the hash of every sealed file, checked against the sealed manifest: (changes, sealed, manifest).
#[allow(clippy::type_complexity)]
fn fetch_checked(repo: &Path, keys: &Keys, st: &State) -> Result<(Option<String>, Vec<(char, String)>, BTreeMap<String, String>, Option<(u64, String)>)> {
    git(repo, &["fetch", "--quiet", "origin"])?;
    let branch = git(repo, &["symbolic-ref", "--short", "HEAD"])?.trim().to_string();
    let theirs = git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{branch}")]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(t) = &theirs {
        no_links(repo, t)?;
        git(repo, &["reset", "--hard", "--quiet", t])?;
        git(repo, &["clean", "-fdq"])?;
    }
    let (afresh, all_changes) = match &theirs {
        Some(t) if st.commit.as_deref() != Some(t.as_str()) => changes(repo, st.commit.as_deref(), t)?,
        _ => (false, vec![]),
    };
    // Every file listed afresh (a first pass, a history rewritten): the hashes start over.
    let mut sealed = if afresh { BTreeMap::new() } else { st.sealed.clone() };
    for (s, p) in all_changes.iter().filter(|(_, p)| sealed_file(p)) {
        match (s, fs::read(repo.join(p))) {
            ('D', _) | (_, Err(_)) => drop(sealed.remove(p)),
            (_, Ok(b)) => drop(sealed.insert(p.clone(), sha(&b))),
        }
    }
    let manifest = read_manifest(repo, keys)?;
    match &manifest {
        Some((seq, root)) => {
            if *seq < st.seq {
                bail!("the repository went back to an older backup (number {seq}, this computer saw {}): nothing taken — someone without your key may have changed it", st.seq);
            }
            if *root != root_of(&sealed) {
                bail!("the repository's files don't match its sealed manifest (removed or replaced without your key): nothing taken");
            }
        }
        None if !sealed.is_empty() => bail!("the repository holds files but no sealed manifest: nothing taken"),
        None => {}
    }
    Ok((theirs, all_changes, sealed, manifest))
}

/// One pass. `first`: a computer restored or joined (`First`).
pub(super) fn pass(remote: &str, first: Option<&First>) -> Result<Done> {
    let me = computer()?;
    let keys = Keys::of(&key()?);
    let repo = open_repo(remote, &keys)?;
    let mut st = if first.is_some() { State::default() } else { State::load() };
    let (home, config) = (paths::home(), paths::config_dir());
    if st.home.as_ref().is_some_and(|h| *h != home) {
        bail!("the data folder is another one since the last sync ({}): set the repository again (Save in Settings → Backup & sync, or `echoctl backup set <repository>`) to start over from this one", st.home.as_ref().map(|h| h.display().to_string()).unwrap_or_default());
    }
    let allowed = fs::read(dir().join("allow-deletions")).is_ok();
    prune_kept();
    let (theirs, all_changes, sealed, manifest) = fetch_checked(&repo, &keys, &st)?;
    let my_area = format!("computers/{}", me.id);
    let main = fs::read(repo.join("group")).ok().and_then(|b| keys.open("group", &b)).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["main"].as_str().map(str::to_owned));
    let i_am_main = main.as_deref().is_none_or(|m| m == me.id);
    // What is here.
    let mut left = BTreeMap::new();
    let mut found = Vec::new();
    collect(Root::Data, &home, Some(&config), &mut found, &mut left)?;
    collect(Root::Config, &config, Some(&home), &mut found, &mut left)?;
    let mut local: BTreeMap<String, Local> = found.into_iter().map(|(l, path, md, at)| (l, Local { path, size: md.len(), mtime: mtime(&md), mine: at == Place::Mine })).collect();
    let (pulled, conflicts, merged, held) = take(&repo, &keys, &mut st, &mut local, &mut left, Taking { all_changes: &all_changes, first, my_area: &my_area, i_am_main, me: &me.id, theirs: theirs.as_deref() })?;
    if !st.waiting.is_empty() {
        *left.entry("waiting for the next pass").or_default() += st.waiting.len() as u64;
    }
    if let Some(t) = &theirs {
        st.commit = Some(t.clone());
    }
    st.seq = manifest.as_ref().map_or(st.seq, |m| m.0.max(st.seq));
    st.sealed = sealed.clone();
    st.home = Some(home);
    send(&repo, &keys, &me, st, local, left, Sending { sealed, manifest: manifest.is_some(), main: main.as_deref(), allowed, pulled, conflicts, merged, held })
}

/// How a pass takes what the others changed.
struct Taking<'a> {
    all_changes: &'a [(char, String)],
    first: Option<&'a First>,
    my_area: &'a str,
    i_am_main: bool,
    /// This computer's id, and the repository's commit taken (whose history names who last wrote a file).
    me: &'a str,
    theirs: Option<&'a str>,
}

/// Take what the others changed — and what waited from earlier passes: (taken, conflicts, work logs merged, the paths
/// that wait, so this pass never sends its own copy over them).
#[allow(clippy::type_complexity)]
fn take(repo: &Path, keys: &Keys, st: &mut State, local: &mut BTreeMap<String, Local>, left: &mut BTreeMap<&'static str, u64>, t: Taking) -> Result<(usize, usize, usize, std::collections::BTreeSet<String>)> {
    let (home, config) = (paths::home(), paths::config_dir());
    let seed_area = t.first.and_then(|f| f.seed.as_ref()).map(|s| format!("computers/{s}/"));
    let wanted = |p: &str| p.starts_with("shared/") || seed_area.as_deref().is_some_and(|s| p.starts_with(s) && !p.ends_with("/info"));
    let mut changed: BTreeMap<String, char> = t.all_changes.iter().filter(|(_, p)| wanted(p)).map(|(s, p)| (p.clone(), *s)).collect();
    for blob in std::mem::take(&mut st.waiting) {
        changed.entry(blob.clone()).or_insert(if repo.join(&blob).is_file() { 'M' } else { 'D' });
    }
    let at = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let blob_of = |logical: &str, mine: bool| keys.blob(if mine { t.my_area } else { "shared" }, logical);
    let by_blob: HashMap<String, String> = st.files.iter().map(|(l, e)| (blob_of(l, e.mine), l.clone())).collect();
    let (mut pulled, mut conflicts, mut merged) = (0, 0, 0);
    let commit = st.commit.clone();
    let mut held = std::collections::BTreeSet::new();
    let mut wait = |st: &mut State, blob: &str, logical: Option<&str>| {
        st.waiting.insert(blob.to_string());
        if let Some(l) = logical {
            held.insert(l.to_string());
        }
    };
    for (blob, status) in &changed {
        if *status == 'D' {
            let Some(logical) = by_blob.get(blob) else { continue };
            let Some(base) = st.files.get(logical).cloned() else { continue };
            // Out of what goes now (an Echo of before synced it): forgotten, never removed here.
            let rel = safe_rel(logical).map(|(r, p)| (r, p.to_string_lossy().replace('\\', "/")));
            if rel.is_none_or(|(r, p)| place(r, &p).is_none()) {
                st.files.remove(logical);
                continue;
            }
            let here = local.get(logical).map(|l| (l.path.clone(), here_sha(l, Some(&base), logical)));
            match here {
                Some((path, sha_here)) if sha_here.as_deref() == Some(base.sha.as_str()) => {
                    let root_dir = if logical.starts_with("data/") { &home } else { &config };
                    if remove_here(logical, root_dir, &path, &at) {
                        local.remove(logical);
                        st.files.remove(logical);
                        pulled += 1;
                    } else {
                        wait(st, blob, Some(logical));
                    }
                }
                Some(_) => {} // changed here since: it goes back
                None => drop(st.files.remove(logical)),
            }
            continue;
        }
        let Ok(bytes) = fs::read(repo.join(blob)) else { continue };
        let Some((logical, theirs)) = keys.open_file(blob, &bytes) else {
            *left.entry("unreadable").or_default() += 1;
            wait(st, blob, by_blob.get(blob).map(String::as_str));
            continue;
        };
        let Some((root, rel)) = safe_rel(&logical) else { continue };
        let seeded = blob.starts_with("computers/");
        // Taken only where it belongs: a shared file as shared, a computer's own from its own area.
        if place(root, &rel.to_string_lossy().replace('\\', "/")).is_none_or(|p| (p == Place::Mine) != seeded) {
            continue;
        }
        let Some(to) = target(&logical) else {
            *left.entry("unreadable").or_default() += 1;
            wait(st, blob, Some(&logical));
            continue;
        };
        let their_sha = sha(&if logical == "data/.echo/config.json" { without_machine_keys(&theirs).unwrap_or_else(|| theirs.clone()) } else { theirs.clone() });
        let base = st.files.get(&logical).cloned();
        let found_here = local.get(&logical);
        let here = found_here.and_then(|l| here_sha(l, base.as_ref(), &logical));
        let changed_here = here.as_ref().is_some_and(|h| base.as_ref().is_none_or(|b| &b.sha != h));
        let mut look_again = false;
        if here.as_deref() == Some(their_sha.as_str()) {
            // The same on both.
        } else if changed_here && t.first.is_none() && !logical.starts_with(&format!("data/.echo/{}/", conflicts::DIR)) {
            // Changed on both: merged against the version both last agreed on; what both changed differently waits for
            // the user (`conflicts`), the main computer's showing meanwhile.
            let ours = found_here.and_then(|l| fs::read(&l.path).ok()).unwrap_or_default();
            let was = base.as_ref().map(|b| b.sha.clone()).unwrap_or_default();
            let agreed = base_of(repo, keys, commit.as_deref(), blob, &logical, &was);
            let them_name = last_writer(repo, t.theirs, blob);
            let s = settle(&logical, agreed.as_deref(), &ours, &theirs, t.i_am_main, t.me, them_name.as_deref());
            if s.bytes != ours && !put(&logical, &to, &s.bytes, found_here)? {
                wait(st, blob, Some(&logical));
                continue;
            }
            // Merged: both computers' changes kept, a field waiting for the user or not.
            let same = |a: &[u8], b: &[u8]| a == b || matches!((serde_json::from_slice::<Value>(a), serde_json::from_slice::<Value>(b)), (Ok(x), Ok(y)) if x == y);
            // This computer's own settings in config.json aren't in the settled copy.
            let ours_shared = if logical == "data/.echo/config.json" { without_machine_keys(&ours).unwrap_or_else(|| ours.clone()) } else { ours.clone() };
            if s.clashes.is_empty() || (!same(&s.bytes, &ours_shared) && !same(&s.bytes, &theirs)) {
                merged += 1;
            }
            if !s.clashes.is_empty() {
                // The copy not shown is kept aside too (a large or binary one, a value too large for the record).
                if !t.i_am_main {
                    set_aside(&at, &logical, &ours);
                } else if s.clashes.iter().any(|c| c.kind == "file") {
                    set_aside(&at, &logical, &theirs);
                }
                conflicts += s.clashes.len();
                for c in s.clashes {
                    let (l, path) = conflicts::record(c)?;
                    let md = fs::metadata(&path)?;
                    local.insert(l, Local { path, size: md.len(), mtime: mtime(&md), mine: false });
                }
            }
            look_again = true;
        } else {
            let ours = found_here.filter(|_| here.is_some()).and_then(|l| fs::read(&l.path).ok());
            if !put(&logical, &to, &theirs, found_here)? {
                wait(st, blob, Some(&logical));
                continue;
            }
            if let Some(ours) = ours {
                set_aside(&at, &logical, &ours);
            }
            pulled += 1;
        }
        let md = fs::metadata(&to)?;
        local.insert(logical.clone(), Local { path: to, size: md.len(), mtime: mtime(&md), mine: seeded });
        // Another computer's own settings this one starts from are this one's to send, into its own area.
        if seeded && seed_area.as_deref() != Some(&format!("{}/", t.my_area)) {
            continue;
        }
        let e = if look_again { Entry { size: u64::MAX, mtime: 0, sha: their_sha, mine: seeded } } else { Entry { size: md.len(), mtime: mtime(&md), sha: their_sha, mine: seeded } };
        st.files.insert(logical, e);
    }
    Ok((pulled, conflicts, merged, held))
}

/// The thread a work log (`data/projects/<id>/ledger/events.jsonl`) is of.
fn work_log(logical: &str) -> Option<&str> {
    logical.strip_prefix("data/projects/")?.strip_suffix("/ledger/events.jsonl").filter(|id| !id.contains('/'))
}

/// A file's hash as it would be sealed: the last pass's when its size and time are as they were.
fn here_sha(l: &Local, base: Option<&Entry>, logical: &str) -> Option<String> {
    match base {
        Some(b) if b.size == l.size && b.mtime == l.mtime => Some(b.sha.clone()),
        _ => content(logical, &l.path).map(|c| sha(&c)),
    }
}

/// How a pass sends what changed here.
struct Sending<'a> {
    sealed: BTreeMap<String, String>,
    manifest: bool,
    main: Option<&'a str>,
    allowed: bool,
    pulled: usize,
    conflicts: usize,
    merged: usize,
    /// What waits to be taken: never sent from here meanwhile.
    held: std::collections::BTreeSet<String>,
}

/// Seal what changed here, drop what is gone, write the manifest, commit and push.
fn send(repo: &Path, keys: &Keys, me: &Computer, mut st: State, local: BTreeMap<String, Local>, mut left: BTreeMap<&'static str, u64>, s: Sending) -> Result<Done> {
    let my_area = format!("computers/{}", me.id);
    let blob_of = |logical: &str, mine: bool| keys.blob(if mine { &my_area } else { "shared" }, logical);
    let mut touched: Vec<String> = vec![];
    let mut sent: Vec<(String, Entry)> = vec![];
    for (logical, l) in &local {
        let base = st.files.get(logical);
        if s.held.contains(logical) || base.is_some_and(|b| b.size == l.size && b.mtime == l.mtime && b.mine == l.mine) {
            continue;
        }
        let Some(bytes) = content(logical, &l.path) else {
            *left.entry("unreadable").or_default() += 1;
            continue;
        };
        let e = Entry { size: l.size, mtime: l.mtime, sha: sha(&bytes), mine: l.mine };
        if base.is_some_and(|b| b.sha == e.sha && b.mine == e.mine) {
            sent.push((logical.clone(), e));
            continue;
        }
        if let Some(b) = base.filter(|b| b.mine != l.mine) {
            let old = blob_of(logical, b.mine);
            let _ = fs::remove_file(repo.join(&old));
            touched.push(old);
        }
        let blob = blob_of(logical, l.mine);
        let path = repo.join(&blob);
        fs::create_dir_all(path.parent().expect("<area>/xx"))?;
        let _ = fs::remove_file(&path);
        fs::write(&path, keys.seal_file(&blob, logical, &bytes)?)?;
        touched.push(blob);
        sent.push((logical.clone(), e));
    }
    // Gone here: only what is truly missing — a file still there but left out now (too large, behind a link, out of
    // what goes) keeps its copy in the repository.
    let missing = |l: &str| target(l).is_some_and(|p| fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
    let mut gone: Vec<String> = st.files.keys().filter(|l| !local.contains_key(*l) && !s.held.contains(*l) && missing(l)).cloned().collect();
    // Many at once wait for the user's yes, the rest of the pass goes on (`back_up_allowing_deletions`).
    let held_gone = if !s.allowed && gone.len() > MANY_GONE && gone.len() * 10 > st.files.len() { std::mem::take(&mut gone).len() } else { 0 };
    // Out of what goes now (an Echo of before synced it): its copy leaves the repository, the file here stays.
    let retired: Vec<String> = st.files.keys().filter(|l| safe_rel(l).is_none_or(|(r, p)| place(r, &p.to_string_lossy().replace('\\', "/")).is_none())).cloned().collect();
    for logical in &retired {
        let blob = blob_of(logical, st.files[logical].mine);
        let _ = fs::remove_file(repo.join(&blob));
        touched.push(blob);
    }
    for logical in &gone {
        let blob = blob_of(logical, st.files[logical].mine);
        let _ = fs::remove_file(repo.join(&blob));
        touched.push(blob);
    }
    let real_changes = sent.iter().filter(|(l, e)| st.files.get(l).is_none_or(|b| b.sha != e.sha || b.mine != e.mine)).count();
    touched.extend(write_group(repo, keys, me, s.main, real_changes + gone.len() > 0)?);
    for (name, text) in [("README.md", README), (".gitattributes", "* -text -diff -filter -merge\n")] {
        if fs::read_to_string(repo.join(name)).ok().as_deref() != Some(text) {
            let _ = fs::remove_file(repo.join(name));
            fs::write(repo.join(name), text)?;
        }
    }
    // The manifest over every sealed file as it now is, its number one past the last.
    let mut sealed_now = s.sealed;
    for p in &touched {
        match fs::read(repo.join(p)) {
            Ok(b) => drop(sealed_now.insert(p.clone(), sha(&b))),
            Err(_) => drop(sealed_now.remove(p)),
        }
    }
    let new_manifest = !touched.is_empty() || !s.manifest;
    if new_manifest {
        let m = json!({ "seq": st.seq + 1, "root": root_of(&sealed_now), "by": me.id });
        fs::write(repo.join("manifest"), keys.seal("manifest", &serde_json::to_vec(&m)?)?)?;
    }
    git(repo, &["add", "--all", "--force"])?;
    if !git(repo, &["status", "--porcelain"])?.trim().is_empty() {
        let msg = format!("Echo: {} {}", me.name, chrono::Local::now().format("%Y-%m-%d %H:%M"));
        git(repo, &["-c", "user.name=Echo", "-c", "user.email=backup@echo.invalid", "commit", "--quiet", "-m", &msg])?;
    }
    let ahead = git(repo, &["rev-list", "--count", "HEAD", "--not", "--remotes"]).map(|s| s.trim() != "0").unwrap_or(true);
    let mut pushed = false;
    if ahead {
        if let Err(e) = git(repo, &["push", "--quiet", "origin", "HEAD"]) {
            // What was taken stays taken; what was to go goes at the next pass.
            st.save()?;
            let why = format!("{e:#}");
            if why.contains("rejected") || why.contains("fetch first") {
                bail!("another computer sent its changes at the same moment: this computer's go at the next pass");
            }
            return Err(e);
        }
        pushed = true;
    }
    if new_manifest && (pushed || !ahead) {
        st.seq += 1;
        st.sealed = sealed_now;
    }
    for (logical, e) in sent {
        st.files.insert(logical, e);
    }
    for logical in gone.iter().chain(&retired) {
        st.files.remove(logical);
    }
    st.commit = git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok().map(|s| s.trim().to_string()).or(st.commit);
    st.save()?;
    save_group(repo, keys)?;
    Ok(Done { files: st.files.len(), changed: real_changes, removed: gone.len(), pulled: s.pulled, conflicts: s.conflicts, merged: s.merged, left, pushed, held_deletions: held_gone })
}

/// This computer's `info` (its name, when it last synced, its Echo) when something changed or hours passed, and the
/// main computer: the one asked for (`make-main`), else the first computer that sends. The files it wrote.
fn write_group(repo: &Path, keys: &Keys, me: &Computer, main: Option<&str>, changed: bool) -> Result<Vec<String>> {
    let mut wrote = vec![];
    let info = format!("computers/{}/info", me.id);
    let old = fs::read(repo.join(&info)).ok().and_then(|b| keys.open(&info, &b)).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let stale = old.as_ref().and_then(|v| v["seen"].as_str()).and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).is_none_or(|t| chrono::Local::now().signed_duration_since(t) > chrono::Duration::hours(6));
    if changed || stale || old.as_ref().is_some_and(|v| v["name"] != me.name.as_str()) {
        let v = json!({ "name": me.name, "seen": chrono::Local::now().to_rfc3339(), "echo": env!("CARGO_PKG_VERSION") });
        fs::create_dir_all(repo.join("computers").join(&me.id))?;
        fs::write(repo.join(&info), keys.seal(&info, &serde_json::to_vec(&v)?)?)?;
        wrote.push(info);
    }
    let asked = fs::read_to_string(dir().join("make-main")).ok().filter(|id| *id == me.id);
    if asked.is_some() || main.is_none() {
        if main != Some(me.id.as_str()) {
            fs::write(repo.join("group"), keys.seal("group", &serde_json::to_vec(&json!({ "main": me.id }))?)?)?;
            wrote.push("group".into());
        }
        let _ = fs::remove_file(dir().join("make-main"));
    }
    Ok(wrote)
}

/// The computers and the main one as the repository now says, for this computer's view and its jobs (`group.json`).
fn save_group(repo: &Path, keys: &Keys) -> Result<()> {
    let main = fs::read(repo.join("group")).ok().and_then(|b| keys.open("group", &b)).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["main"].as_str().map(str::to_owned));
    let mut computers = vec![];
    for e in fs::read_dir(repo.join("computers")).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let info = format!("computers/{id}/info");
        if let Some(v) = fs::read(repo.join(&info)).ok().and_then(|b| keys.open(&info, &b)).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            computers.push(json!({ "id": id, "name": v["name"], "seen": v["seen"], "echo": v["echo"] }));
        }
    }
    computers.sort_by(|a, b| b["seen"].as_str().cmp(&a["seen"].as_str()));
    let g = Group { main, computers };
    Ok(paths::write_atomic(&dir().join("group.json"), &serde_json::to_vec_pretty(&g)?)?)
}

/// The data folder's folder of files removed by a sync (never synced itself: `left_out`).
pub(super) const REMOVED: &str = "sync-removed";
