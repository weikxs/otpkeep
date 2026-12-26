//! `otpkeep import`: adding the accounts of a file through the import preview (PRD FR-6.6). This is also how
//! the backup made before a pairing is restored.

use std::path::Path;

use keep_transfer::backup::candidates;
use keep_transfer::import::{Choice, ImportPreview, commit_import, preview};
use keep_vault::sealed::{FileKind, KeySource, read_header};
use serde_json::json;

use crate::args::{Options, Transfer};
use crate::ask::{backup_password, confirm};
use crate::commands::{Printed, service_error};
use crate::open::open_service;
use crate::sources::{Source, read_source};
use crate::{CliError, Context, EXIT_INVALID_INPUT, EXIT_VAULT_ERROR};

/// Larger files are no import source OTPKeep writes or reads.
const MAX_IMPORT_BYTES: u64 = 32 * 1024 * 1024;

/// Reads `path`, shows what is new, and adds it after confirmation; nothing existing changes.
pub(crate) fn import(
    context: &mut Context<'_>,
    path: &Path,
    transfer: &Transfer,
    options: Options,
) -> Result<Printed, CliError> {
    let bytes = read_file(path)?;
    let (source, mut service) = if sealed_with_this_device_key(&bytes) {
        let service = open_service(context, options)?;
        let entries = service.read_own_backup(&bytes).map_err(service_error)?;
        let source = Source {
            candidates: candidates(&entries),
            skipped: Vec::new(),
        };
        (source, service)
    } else {
        let source = read_source(&bytes, || {
            backup_password(context, transfer.backup_password_file.as_deref(), false)
        })?;
        (source, open_service(context, options)?)
    };
    let preview = preview(source.candidates, service.doc());
    let mut notes = source.skipped;
    notes.extend(shortened(&preview));
    let summary = format!(
        "{} new, {} already in the vault",
        preview.fresh.len(),
        preview.duplicates.len()
    );
    let titles: Vec<&str> = preview
        .fresh
        .iter()
        .map(|f| f.candidate.title.as_str())
        .collect();
    if !titles.is_empty() {
        confirm(
            context,
            transfer.yes,
            &format!("{summary}. Add {}?", titles.join(", ")),
        )?;
        let (doc, _) = commit_import(
            service.doc(),
            &preview,
            &Choice::all(&preview),
            (context.now_ms)(),
        )
        .map_err(|error| CliError::new(EXIT_VAULT_ERROR, "VAULT_ERROR", &error.to_string()))?;
        service.commit_derived(doc).map_err(service_error)?;
    }
    let text = titles.iter().fold(format!("{summary}\n"), |text, title| {
        text + "+ " + title + "\n"
    });
    Ok(Printed {
        text,
        json: json!({
            "added": titles,
            "already_present": preview.duplicates.len(),
            "skipped": notes,
        }),
        notes,
    })
}

/// Whether `bytes` are a sealed file whose key is this device's data key rather than a backup password: a
/// pre-pairing backup (kind "backup", key from the keystore) or a copy of the vault itself (kind "vault", which
/// is also how earlier versions sealed pre-pairing backups). A pre-pairing backup of a master-password vault
/// is read like any password backup, with the master password.
fn sealed_with_this_device_key(bytes: &[u8]) -> bool {
    read_header(bytes).is_ok_and(|header| {
        header.kind == FileKind::Vault
            || (header.kind == FileKind::Backup && header.key_source == KeySource::Keystore)
    })
}

fn read_file(path: &Path) -> Result<Vec<u8>, CliError> {
    let unreadable = || {
        CliError::new(
            EXIT_INVALID_INPUT,
            "INVALID_INPUT",
            &format!("cannot read '{}'", path.display()),
        )
    };
    let size = std::fs::metadata(path).map_err(|_| unreadable())?.len();
    if size > MAX_IMPORT_BYTES {
        return Err(CliError::new(
            EXIT_INVALID_INPUT,
            "INVALID_INPUT",
            "the file is too large to be an import source",
        ));
    }
    std::fs::read(path).map_err(|_| unreadable())
}

fn shortened(preview: &ImportPreview) -> Vec<String> {
    preview
        .fresh
        .iter()
        .filter(|f| !f.lost.is_empty())
        .map(|f| {
            format!(
                "'{}' was shortened to fit OTPKeep's limits",
                f.candidate.title
            )
        })
        .collect()
}
