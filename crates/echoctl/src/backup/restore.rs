//! Restore or join: put a backup on this computer before Echo runs here, and keep it in sync from then on. The shared
//! files come as they are; this computer's own settings come from the computer it takes the place of (`--as`, a
//! reinstalled one), else start as the main computer's (a new one, a computer of its own from now on).

use super::*;

/// A data folder with a call or a thread in it is someone's: never restored over unless set aside (`--replace`).
fn has_data(home: &Path) -> bool {
    ["calls", "projects"].iter().any(|d| fs::read_dir(home.join(d)).is_ok_and(|mut r| r.any(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().starts_with('.')))))
}

/// The computers a cloned repository names: (id, name).
fn computers_in(repo: &Path, keys: &Keys) -> Vec<(String, String)> {
    let mut v = vec![];
    for e in fs::read_dir(repo.join("computers")).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let info = format!("computers/{id}/info");
        if let Some(i) = fs::read(repo.join(&info)).ok().and_then(|b| keys.open(&info, &b)).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            v.push((id, i["name"].as_str().unwrap_or("").to_string()));
        }
    }
    v
}

/// Restore the backup at `remote` with the recovery key `key_text` into the data folder `to` (else the one in use, or
/// the default) and this computer's config dir, as the computer `as_computer` (its name or id) or a new one. Echo must
/// not be running; a data folder with calls or threads is refused unless `replace` sets it aside; every file is opened
/// and checked before anything is written.
pub fn restore(remote: &str, key_text: &str, to: Option<PathBuf>, as_computer: Option<&str>, new: bool, replace: bool) -> Result<Value> {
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
    if has_data(&home) && !replace {
        bail!("{} already has calls or threads: restore into a new folder (--to <folder>), or set them aside (--replace)", home.display());
    }
    fs::create_dir_all(dir())?;
    let _lock = crate::app::FileLock::try_take(&dir().join("run.lock"))?.ok_or_else(|| anyhow!("a backup is running already"))?;
    let tmp = dir().join("restore.tmp");
    clone(remote, &tmp)?;
    let checked = check(&tmp, &keys, as_computer, new);
    let seed = match checked {
        Ok(s) => s,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    // From here on this computer is the restored one.
    let aside = (has_data(&home) && replace).then(|| home.with_file_name(format!("{}.before-restore-{}", home.file_name().unwrap_or_default().to_string_lossy(), chrono::Local::now().format("%Y%m%d-%H%M%S"))));
    if let Some(a) = &aside {
        fs::rename(&home, a)?;
    }
    paths::set_home(&home)?;
    if stored_key().is_some_and(|k| k != master) {
        let _ = fs::rename(dir().join("key"), dir().join(format!("key.replaced-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"))));
    }
    write_private(&dir().join("key"), format_key(&master).as_bytes())?;
    paths::write_atomic(&dir().join("settings.json"), &serde_json::to_vec_pretty(&json!({ "remote": remote }))?)?;
    if seed.taking_place {
        set_computer(&Computer { id: seed.id.clone(), name: seed.name.clone() })?;
    }
    let _ = fs::remove_file(dir().join("state.json"));
    let _ = fs::remove_dir_all(repo_dir());
    fs::rename(&tmp, repo_dir())?;
    // Until this first pass succeeds, the next one is a first one too (`back_up`).
    let first = sync::First { seed: Some(seed.id.clone()) };
    paths::write_atomic(&dir().join("first.json"), &serde_json::to_vec(&first)?)?;
    let done = sync::pass(remote, Some(&first))?;
    let _ = fs::remove_file(dir().join("first.json"));
    let me = computer()?;
    let g = group();
    Ok(json!({
        "restored": done.pulled,
        "files": done.files,
        "data_folder": home,
        "set_aside": aside,
        "this": { "id": me.id, "name": me.name },
        "settings_from": seed.name,
        "main": g.main,
        "computers": g.computers,
        "next": [
            "Start Echo",
            "Sign in again where you were signed in: Microsoft 365 (Settings → Calendar & chat), AI profiles with a token or account (Settings → AI & minutes), Intake's and the transcription server's keys, plugins' sign-ins",
            "Speech models download again when first used",
            "Folders your threads read from outside the data folder aren't in the backup: put them back where they were",
            "The main computer runs the jobs that read mail and chats; make this one main in Settings → Backup & sync if it should",
        ],
    }))
}

/// The computer whose own settings this one starts from: taking its place (`--as`) or only starting from its settings.
struct Seed {
    id: String,
    name: String,
    taking_place: bool,
}

/// Open every file of the backup cloned at `repo` (the shared ones, and the seed computer's own) before anything is
/// written; the seed: `as_computer` (taking its place), else the main computer (`new`: a computer of its own). Neither
/// asked: refused, naming the computers (taking a computer's place by mistake would make two of one).
fn check(repo: &Path, keys: &Keys, as_computer: Option<&str>, new: bool) -> Result<Seed> {
    let group = fs::read(repo.join("group")).map_err(|_| anyhow!("that repository holds no Echo backup"))?;
    let g = keys.open("group", &group).ok_or_else(|| anyhow!("this recovery key doesn't open that backup"))?;
    let main = serde_json::from_slice::<Value>(&g)?["main"].as_str().unwrap_or("").to_string();
    let all = computers_in(repo, keys);
    let named = |n: &str| all.iter().find(|(id, name)| id == n || name.eq_ignore_ascii_case(n)).cloned();
    let (seed, taking_place) = match as_computer {
        Some(n) => (named(n).ok_or_else(|| anyhow!("no computer “{n}” in that backup: {}", all.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ")))?, true),
        None if new => (named(&main).or_else(|| all.first().cloned()).ok_or_else(|| anyhow!("that backup names no computer"))?, false),
        None => bail!(
            "is this computer one of the backup's, reinstalled — `--as <name>` ({}) — or another one joining — `--new`?",
            all.iter().map(|(id, n)| if *id == main { format!("{n}, the main one") } else { n.clone() }).collect::<Vec<_>>().join("; ")
        ),
    };
    // The repository as its sealed manifest says.
    let mut sealed = BTreeMap::new();
    for p in git(repo, &["ls-files"])?.lines().filter(|p| sync::sealed_file(p)) {
        sealed.insert(p.to_string(), sync::sha(&fs::read(repo.join(p))?));
    }
    match sync::read_manifest(repo, keys)? {
        Some((_, root)) if root == sync::root_of(&sealed) => {}
        _ => bail!("the repository's files don't match its sealed manifest (removed or replaced without your key): nothing restored"),
    }
    let area = format!("computers/{}/", seed.0);
    for blob in git(repo, &["ls-files"])?.lines().filter(|p| p.starts_with("shared/") || (p.starts_with(&area) && !p.ends_with("/info"))) {
        let bytes = fs::read(repo.join(blob)).with_context(|| format!("{blob} is missing from the backup"))?;
        let (logical, _) = keys.open_file(blob, &bytes).ok_or_else(|| anyhow!("a file in the backup was changed ({blob}): nothing restored"))?;
        safe_rel(&logical).ok_or_else(|| anyhow!("the backup names a file outside Echo's folders: {logical}"))?;
    }
    Ok(Seed { id: seed.0, name: seed.1, taking_place })
}
