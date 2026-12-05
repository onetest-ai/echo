//! `echoctl backup`: the encrypted backup of the data folder and settings to a git repository (`backup`).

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
    /// Back up now: what changed is encrypted here and pushed
    Now,
    /// Print the recovery key: keep it in your password manager — restoring needs it
    Key,
    /// Restore a backup onto this computer before Echo runs, into a data folder with no calls or threads yet; the key is
    /// read from the terminal (or standard input)
    Restore {
        repository: String,
        /// The data folder to restore into (default: the one set, else the default)
        #[arg(long)]
        to: Option<std::path::PathBuf>,
    },
}

pub fn backup(cmd: Option<BackupCmd>) -> Result<()> {
    let v = match cmd.unwrap_or(BackupCmd::Status) {
        BackupCmd::Status => crate::backup::view(),
        BackupCmd::Set { repository, off } => {
            anyhow::ensure!(off || repository.is_some(), "give the repository's address, or --off");
            crate::backup::set_remote(repository.as_deref().filter(|_| !off))?
        }
        BackupCmd::Now => crate::backup::back_up()?,
        BackupCmd::Key => {
            println!("{}", crate::backup::recovery_key()?);
            return Ok(());
        }
        BackupCmd::Restore { repository, to } => {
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
            crate::backup::restore(&repository, &key, to)?
        }
    };
    print_json(&v);
    Ok(())
}
