//! Copies the service sets aside by itself (the backup before a pairing replaces the local entries, damaged
//! files kept for diagnosis), restoring from such a backup, and removing them after 30 days.

use std::fs;
use std::path::{Path, PathBuf};

use super::{ServiceError, VaultService};
use crate::codec::decode_vault;
use crate::model::Entry;
use crate::open::SaveError;
use crate::sealed::{FileKind, read_header};
use crate::store::{SetAside, damaged_copies, pairing_backup_path, pairing_backups, write_private};

impl VaultService {
    /// Writes the current vault, encrypted with this vault's key, to `backups/` before pairing replaces the
    /// local entries (design/06-sync.md §4.2), and removes any earlier pre-pairing backup: at most one is kept,
    /// for 30 days. Its entries can be brought back with [`VaultService::read_own_backup`] (on the command
    /// line, `otpkeep import <file>`). Returns its path.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Save`] when it cannot be written; the earlier backups are then kept.
    pub fn backup_before_pairing(&self) -> Result<PathBuf, ServiceError> {
        if self.open.is_read_only() {
            return Err(ServiceError::Save(SaveError::ReadOnly));
        }
        let sealed = self
            .open
            .seal_copy()
            .map_err(|_| ServiceError::Save(SaveError::Seal))?;
        let path = pairing_backup_path(self.open.paths(), self.now());
        write_private(&path, &sealed).map_err(|_| ServiceError::Save(SaveError::Io))?;
        let earlier = pairing_backups(self.open.paths()).unwrap_or_default();
        remove_all(earlier.iter().filter(|backup| backup.path != path));
        Ok(path)
    }

    /// The entries of a backup sealed with this vault's key, such as a pre-pairing backup, so they can be
    /// added back through the import preview. Backups from earlier versions, sealed as kind "vault", are read
    /// too.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::NotOwnBackup`] when the file was not sealed with this vault's key (or was
    /// changed), or cannot be read as a vault document.
    pub fn read_own_backup(&self, bytes: &[u8]) -> Result<Vec<Entry>, ServiceError> {
        let (_, plaintext) = self
            .open
            .open_backup(bytes)
            .ok_or(ServiceError::NotOwnBackup)?;
        decode_vault(&plaintext)
            .map(|doc| doc.entries)
            .map_err(|_| ServiceError::NotOwnBackup)
    }

    /// Removes pre-pairing backups and damaged copies older than 30 days. A pre-pairing backup made before
    /// backups had their own kind is sealed again as a backup, so it can no longer be put in place of the
    /// vault. Failures are logged and otherwise ignored: tidying must never keep the vault from opening.
    pub(super) fn tidy_set_aside(&self) {
        if self.open.is_read_only() {
            return;
        }
        let now = self.now();
        for found in [
            pairing_backups(self.open.paths()),
            damaged_copies(self.open.paths()),
        ] {
            match found {
                Ok(copies) => remove_all(copies.iter().filter(|copy| copy.expired(now))),
                Err(error) => tracing::warn!(kind = ?error.kind(), "set-aside copies not checked"),
            }
        }
        for backup in pairing_backups(self.open.paths()).unwrap_or_default() {
            self.reseal_legacy_backup(&backup.path);
        }
    }

    /// Seals a pre-pairing backup written as kind "vault" (by earlier versions) again as kind "backup". The new
    /// file keeps the old modification time, so it does not live longer than the 30 days.
    fn reseal_legacy_backup(&self, path: &Path) {
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        if read_header(&bytes).map(|h| h.kind) != Ok(FileKind::Vault) {
            return;
        }
        let resealed = self
            .open
            .open_backup(&bytes)
            .and_then(|(_, plaintext)| self.open.seal_backup(&plaintext).ok());
        // One sealed with another key cannot be read, or put in place of this vault, at all.
        let Some(resealed) = resealed else {
            return;
        };
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        if let Err(error) = write_private(path, &resealed) {
            tracing::warn!(kind = ?error.kind(), "pre-pairing backup not sealed again");
            return;
        }
        if let Some(modified) = modified {
            let _ = fs::File::options()
                .write(true)
                .open(path)
                .and_then(|file| file.set_modified(modified));
        }
        tracing::info!("pre-pairing backup sealed again as a backup");
    }
}

/// Removes `copies`, logging (without paths) any that cannot be removed.
fn remove_all<'a>(copies: impl Iterator<Item = &'a SetAside>) {
    for copy in copies {
        if let Err(error) = fs::remove_file(&copy.path) {
            tracing::warn!(kind = ?error.kind(), "set-aside copy not removed");
        }
    }
}

#[cfg(test)]
mod tests;
