//! Settings → Backup & sync: the repository, Sync now and Make this the main computer (on their own thread; the page
//! polls), the recovery key.

use super::*;

/// The echo:// requests of this area (`respond` asks each area in turn).
pub(super) fn route(path: &str, _req: &Request<Vec<u8>>) -> Option<Response<Cow<'static, [u8]>>> {
    Some(match path {
        "/api/backup" => json_reply(crate::backup::view()),
        _ => return None,
    })
}

/// The page's commands of this area (`handle` asks each area in turn).
pub(super) fn handle(v: &Value) -> Option<Handled> {
    Some(match v["cmd"].as_str().unwrap_or("") {
        "backup_set" => match crate::backup::set_remote(v["remote"].as_str()) {
            Ok(_) => true.into(),
            Err(e) => notice(&format!("{e:#}")),
        },
        "backup_now" => {
            std::thread::spawn(crate::backup::run_job);
            true.into()
        }
        // Settings → Backup & sync's or Today's "Changed on two computers": the value the user keeps.
        "backup_resolve" => match crate::backup::resolve(v["id"].as_str().unwrap_or(""), v["keep"].as_str().unwrap_or("")) {
            Ok(_) => true.into(),
            Err(e) => notice(&format!("{e:#}")),
        },
        // The user's yes to files gone here going from every computer.
        "backup_allow_deletions" => {
            std::thread::spawn(|| {
                if let Err(e) = crate::backup::back_up_allowing_deletions() {
                    eprintln!("backup: {e:#}");
                }
            });
            true.into()
        }
        "backup_main" => {
            std::thread::spawn(|| {
                if let Err(e) = crate::backup::make_main() {
                    eprintln!("backup: {e:#}");
                }
            });
            true.into()
        }
        // Show: the key through IPC only (never a GET), on the user's own click.
        "backup_show_key" => match crate::backup::recovery_key() {
            Ok(k) => Handled::answer(false, "backupKey", json!([k])),
            Err(e) => notice(&format!("{e:#}")),
        },
        "backup_copy_key" => match crate::backup::recovery_key() {
            Ok(k) => {
                terminals::copy_to_clipboard(&k);
                false.into()
            }
            Err(e) => notice(&format!("{e:#}")),
        },
        _ => return None,
    })
}
