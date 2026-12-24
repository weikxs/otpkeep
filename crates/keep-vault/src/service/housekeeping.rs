//! Backups the service makes by itself before a pairing replaces the local entries, and their cleanup.

use std::fs;
use std::path::{Path, PathBuf};

use super::{ServiceError, VaultService};
use crate::open::SaveError;
use crate::sealed::{FileKind, read_header};
use crate::store::{
    PAIRING_BACKUP_RETENTION_MS, PairingBackup, pairing_backup_path, pairing_backups, write_private,
};

impl VaultService {
    /// Writes the current vault, encrypted with this vault's key, to `backups/` before pairing replaces the
    /// local entries (design/06-sync.md §4.2), and removes any earlier pre-pairing backup: at most one is kept,
    /// for 30 days. Returns its path.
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
        remove_backups(earlier.iter().filter(|backup| backup.path != path));
        Ok(path)
    }

    /// Removes pre-pairing backups older than 30 days, and all but the newest of the rest. A remaining backup
    /// made before backups had their own kind is sealed again as a backup, so it can no longer be put in place
    /// of the vault. Failures are logged and otherwise ignored: tidying must never keep the vault from opening.
    pub(super) fn tidy_pairing_backups(&self) {
        if self.open.is_read_only() {
            return;
        }
        let mut backups = match pairing_backups(self.open.paths()) {
            Ok(backups) => backups,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "pre-pairing backups not checked");
                return;
            }
        };
        let Some(newest) = backups.pop() else {
            return;
        };
        remove_backups(backups.iter());
        if self.now().saturating_sub(newest.made_ms) > PAIRING_BACKUP_RETENTION_MS {
            remove_backups(std::iter::once(&newest));
        } else {
            self.reseal_legacy_backup(&newest.path);
        }
    }

    /// Seals a pre-pairing backup written as kind "vault" (by earlier versions) again as kind "backup".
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
        match write_private(path, &resealed) {
            Ok(()) => tracing::info!("pre-pairing backup sealed again as a backup"),
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "pre-pairing backup not sealed again");
            }
        }
    }
}

/// Removes `backups`, logging (without paths) any that cannot be removed.
fn remove_backups<'a>(backups: impl Iterator<Item = &'a PairingBackup>) {
    for backup in backups {
        if let Err(error) = fs::remove_file(&backup.path) {
            tracing::warn!(kind = ?error.kind(), "pre-pairing backup not removed");
        }
    }
}

#[cfg(test)]
mod tests;
