//! Backups OTPKeep makes by itself in `backups/` (design/06-sync.md §4.2): their names, and which exist.
//!
//! A pre-pairing backup is `backups/pre-pairing-<milliseconds>.okv`. At most one is kept, for 30 days, the
//! same time as the trash: long enough to get back entries a pairing replaced, short enough that entries
//! deleted for good do not linger in it.

use std::fs;
use std::io;
use std::path::PathBuf;

use super::VaultPaths;

/// How long a pre-pairing backup is kept: 30 days.
pub(crate) const PAIRING_BACKUP_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

const PAIRING_PREFIX: &str = "pre-pairing-";
const BACKUP_EXTENSION: &str = ".okv";

/// One pre-pairing backup found in `backups/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PairingBackup {
    /// When it was made, in milliseconds since the Unix epoch, from its name.
    pub(crate) made_ms: u64,
    /// The file.
    pub(crate) path: PathBuf,
}

/// The path of a pre-pairing backup made at `now_ms`.
pub(crate) fn pairing_backup_path(paths: &VaultPaths, now_ms: u64) -> PathBuf {
    paths
        .backups()
        .join(format!("{PAIRING_PREFIX}{now_ms}{BACKUP_EXTENSION}"))
}

/// The pre-pairing backups in `backups/`, oldest first. Files with other names are not OTPKeep's to touch
/// and are left out.
///
/// # Errors
///
/// Returns the I/O error when `backups/` exists but cannot be read.
pub(crate) fn pairing_backups(paths: &VaultPaths) -> io::Result<Vec<PairingBackup>> {
    let entries = match fs::read_dir(paths.backups()) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let made_ms = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_prefix(PAIRING_PREFIX))
            .and_then(|n| n.strip_suffix(BACKUP_EXTENSION))
            .and_then(|n| n.parse::<u64>().ok());
        let Some(made_ms) = made_ms else {
            continue;
        };
        if entry.file_type()?.is_file() {
            found.push(PairingBackup {
                made_ms,
                path: entry.path(),
            });
        }
    }
    found.sort_by_key(|backup| backup.made_ms);
    Ok(found)
}

#[cfg(test)]
mod tests;
