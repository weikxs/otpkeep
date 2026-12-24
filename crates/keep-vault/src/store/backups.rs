//! Copies OTPKeep sets aside by itself: the backup made before a pairing replaces the local entries
//! (`backups/pre-pairing-<milliseconds>.okv`, design/06-sync.md §4.2) and damaged files kept for diagnosis
//! (`vault.okv.damaged-<time>`, `local.okv.damaged-<time>`).
//!
//! Each is kept for 30 days, the same time as the trash: long enough to get back what it holds, short enough
//! that entries deleted for good do not linger in it. Age is taken from the file's modification time, not from
//! the time in its name, so a clock that was wrong when the name was made cannot keep a copy forever.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::VaultPaths;

/// How long a set-aside copy is kept: 30 days.
pub(crate) const SET_ASIDE_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

const PAIRING_PREFIX: &str = "pre-pairing-";
const BACKUP_EXTENSION: &str = ".okv";

/// One set-aside copy found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetAside {
    /// The file.
    pub(crate) path: PathBuf,
    /// Its modification time, in milliseconds since the Unix epoch (0 when the system cannot tell).
    pub(crate) modified_ms: u64,
}

impl SetAside {
    /// Whether it is older than [`SET_ASIDE_RETENTION_MS`] at `now_ms`. A modification time in the future
    /// counts as new.
    pub(crate) const fn expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.modified_ms) > SET_ASIDE_RETENTION_MS
    }
}

/// The path of a pre-pairing backup made at `now_ms`.
pub(crate) fn pairing_backup_path(paths: &VaultPaths, now_ms: u64) -> PathBuf {
    paths
        .backups()
        .join(format!("{PAIRING_PREFIX}{now_ms}{BACKUP_EXTENSION}"))
}

/// The pre-pairing backups in `backups/`. Files with other names are not OTPKeep's to touch and are left out.
///
/// # Errors
///
/// Returns the I/O error when `backups/` exists but cannot be read.
pub(crate) fn pairing_backups(paths: &VaultPaths) -> io::Result<Vec<SetAside>> {
    files_named(&paths.backups(), |name| {
        name.strip_prefix(PAIRING_PREFIX)
            .and_then(|n| n.strip_suffix(BACKUP_EXTENSION))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The files in `dir` whose names `wanted` accepts, with their modification times.
pub(crate) fn files_named(dir: &Path, wanted: impl Fn(&str) -> bool) -> io::Result<Vec<SetAside>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(&wanted) {
            continue;
        }
        let metadata = entry.metadata()?;
        if !metadata.is_file() {
            continue;
        }
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        found.push(SetAside {
            path: entry.path(),
            modified_ms,
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
