//! `echoctl backup`: the encrypted backup of the data folder and settings to a git repository, shared by the user's
//! computers to keep Echo the same on each (`backup`).

use super::print_json;
use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum BackupCmd {
    /// What is set and how the last backup went (JSON; never the key)
    Status,
    /// Back up to this repository from now on (an empty, private one made for it: its URL, `git@host:owner/name.git`
    /// or a folder); --off stops backing up (the key stays)
    Set {
        repository: Option<String>,
        #[arg(long, conflicts_with = "repository")]
        off: bool,
    },
    /// Back up and sync now: what the other computers changed is taken, what changed here encrypted and pushed
    Now {
        /// Let many files go at once (a pass refuses more than 25 and a tenth of them by itself)
        #[arg(long)]
        allow_deletions: bool,
    },
    /// Make this computer the main one: it runs the jobs that read mail, chats and calendars for every computer
    Main,
    /// Print the recovery key: keep it in your password manager — restoring needs it
    Key,
    /// What changed on two computers and waits for your choice (JSON)
    Conflicts,
    /// Settle a change made on two computers: `--keep` one value — its number (0, 1), its computer's id or name — or
    /// `both` (a note's two texts, Markdown or plain text) or `dismiss` (leave it as it is now)
    Resolve {
        id: String,
        #[arg(long)]
        keep: String,
    },
    /// Restore a backup onto this computer before Echo runs, or join the computers sharing it; the key is read from
    /// the terminal (or standard input)
    Restore {
        repository: String,
        /// The data folder to restore into (default: the one set, else the default)
        #[arg(long)]
        to: Option<std::path::PathBuf>,
        /// Take the place of this computer of the backup (its name or id: a reinstalled one), its own settings with it
        #[arg(long = "as", conflicts_with = "new")]
        as_computer: Option<String>,
        /// Join as another computer, starting from the main computer's settings
        #[arg(long)]
        new: bool,
        /// Set this computer's calls and threads aside (`<folder>.before-restore-<time>`) instead of refusing
        #[arg(long)]
        replace: bool,
    },
}

pub fn backup(cmd: Option<BackupCmd>) -> Result<()> {
    let v = match cmd.unwrap_or(BackupCmd::Status) {
        BackupCmd::Status => crate::backup::view(),
        BackupCmd::Set { repository, off } => {
            anyhow::ensure!(off || repository.is_some(), "give the repository's address, or --off");
            crate::backup::set_remote(repository.as_deref().filter(|_| !off))?
        }
        BackupCmd::Now { allow_deletions: false } => crate::backup::back_up()?,
        BackupCmd::Now { allow_deletions: true } => crate::backup::back_up_allowing_deletions()?,
        BackupCmd::Main => crate::backup::make_main()?,
        BackupCmd::Conflicts => crate::backup::conflicts(),
        BackupCmd::Resolve { id, keep } => crate::backup::resolve(&id, &keep)?,
        BackupCmd::Key => {
            println!("{}", crate::backup::recovery_key()?);
            return Ok(());
        }
        BackupCmd::Restore { repository, to, as_computer, new, replace } => {
            use std::io::{BufRead, IsTerminal, Write};
            let tty = std::io::stdin().is_terminal();
            if tty {
                eprint!("Recovery key (not shown as you paste it): ");
                let _ = std::io::stderr().flush();
            }
            // Not echoed in a terminal (its scrollback keeps no key).
            #[cfg(unix)]
            let echo_off = tty && std::process::Command::new("stty").arg("-echo").stdin(std::process::Stdio::inherit()).status().is_ok_and(|s| s.success());
            let mut key = String::new();
            let read = std::io::stdin().lock().read_line(&mut key);
            #[cfg(unix)]
            if echo_off {
                let _ = std::process::Command::new("stty").arg("echo").stdin(std::process::Stdio::inherit()).status();
                eprintln!();
            }
            read?;
            crate::backup::restore(&repository, &key, to, as_computer.as_deref(), new, replace)?
        }
    };
    print_json(&v);
    Ok(())
}
