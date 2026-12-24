//! The import preview every import goes through (PRD FR-6.6, design/05-transfer.md §1).
//!
//! Imports only add entries: nothing existing is changed or removed. Values longer than OTPKeep allows are cut
//! in the preview, with a note, so the final commit cannot fail half-way through.

use std::collections::{HashMap, HashSet};

use keep_passcode::{CodeSpec, SecretKey};
use keep_vault::edit::{
    EditError, NAME_MAX_CHARS, NOTE_MAX_CHARS, NewEntry, TAG_MAX_CHARS, TAGS_MAX, TITLE_MAX_CHARS,
    add_entry,
};
use keep_vault::{EntryId, Hlc, VaultDoc};

mod sources;

#[cfg(test)]
pub(crate) use sources::from_link;
pub use sources::{from_migration, from_sheet};

/// Name used when an account has no name, no service and no account name.
const FALLBACK_TITLE: &str = "OTP";
/// The most accounts one import may bring. Far more than anyone has, and small enough to preview at once.
pub const MAX_IMPORT_CANDIDATES: usize = 10_000;

/// Where a candidate came from in its source, for messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The n-th account (from 0).
    Item(usize),
    /// A line of a text file (from 1).
    Line(usize),
    /// Account `index` of transfer code `code` (both from 0).
    Code {
        /// Code position in the export.
        code: u32,
        /// Account position in the code.
        index: usize,
    },
}

/// One account read from an import source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Display name; may be empty, then the service or account name is used.
    pub title: String,
    /// Service name.
    pub issuer: String,
    /// Account name.
    pub account: String,
    /// The secret.
    pub secret: SecretKey,
    /// How codes are computed.
    pub spec: CodeSpec,
    /// HOTP counter.
    pub counter: u64,
    /// Note.
    pub note: String,
    /// Tags.
    pub tags: Vec<String>,
    /// Where it came from.
    pub origin: Origin,
}

/// Something the preview had to cut to fit OTPKeep's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The name was longer than allowed.
    TitleShortened,
    /// The service name was longer than allowed.
    IssuerShortened,
    /// The account name was longer than allowed.
    AccountShortened,
    /// The note was longer than allowed.
    NoteShortened,
    /// Some tags were too long and were shortened.
    TagsShortened,
    /// There were more tags than allowed; the rest were dropped.
    TagsDropped,
}

/// A candidate whose secret is not in the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    /// The fitted candidate.
    pub candidate: Candidate,
    /// Another entry already has this name (ignoring case); the user may want to rename it.
    pub title_taken: bool,
    /// What was cut to fit.
    pub lost: Vec<Lost>,
    position: usize,
}

/// A candidate whose secret is already present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    /// The fitted candidate.
    pub candidate: Candidate,
    /// The vault entry (including the trash) that has the secret.
    pub existing: Option<EntryId>,
    /// The earlier fresh candidate of this import that has the secret.
    pub same_as_fresh: Option<usize>,
    /// What was cut to fit.
    pub lost: Vec<Lost>,
    position: usize,
}

/// What an import would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    /// New accounts; selected by default.
    pub fresh: Vec<Fresh>,
    /// Accounts whose secret is already present; not selected by default.
    pub duplicates: Vec<Duplicate>,
    based_on: Hlc,
}

/// Which accounts to import, by position in [`ImportPreview::fresh`] and [`ImportPreview::duplicates`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// One flag per fresh candidate.
    pub fresh: Vec<bool>,
    /// One flag per duplicate; a chosen duplicate is added and marked "keep duplicate".
    pub duplicates: Vec<bool>,
}

impl Choice {
    /// The default: every fresh candidate, no duplicates.
    #[must_use]
    pub fn all(preview: &ImportPreview) -> Self {
        Self {
            fresh: vec![true; preview.fresh.len()],
            duplicates: vec![false; preview.duplicates.len()],
        }
    }
}

/// Why an import was not committed. Nothing was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    /// The choice does not match the preview.
    #[error("the selection does not match the preview")]
    ChoiceMismatch,
    /// The vault changed after the preview; preview again.
    #[error("the vault changed since the preview; please review the import again")]
    VaultChanged,
    /// An entry was rejected.
    #[error(transparent)]
    Edit(#[from] EditError),
}

/// How one fitted candidate is sorted.
enum Sorted {
    Fresh {
        title_taken: bool,
    },
    Duplicate {
        existing: Option<EntryId>,
        same_as_fresh: Option<usize>,
    },
}

/// Sorts candidates into new accounts and duplicates, and fits them to OTPKeep's limits.
///
/// The vault's secrets and names are looked up in maps built once, so the work grows with the number of
/// candidates plus the number of entries, not with their product. The maps borrow the secrets; nothing is copied.
#[must_use]
pub fn preview(candidates: Vec<Candidate>, doc: &VaultDoc) -> ImportPreview {
    let fitted: Vec<(Candidate, Vec<Lost>)> = candidates.into_iter().map(fit).collect();
    let sorted = sort(&fitted, doc);
    let mut fresh: Vec<Fresh> = Vec::new();
    let mut duplicates = Vec::new();
    for (position, ((candidate, lost), sorted)) in fitted.into_iter().zip(sorted).enumerate() {
        match sorted {
            Sorted::Fresh { title_taken } => fresh.push(Fresh {
                candidate,
                title_taken,
                lost,
                position,
            }),
            Sorted::Duplicate {
                existing,
                same_as_fresh,
            } => duplicates.push(Duplicate {
                candidate,
                existing,
                same_as_fresh,
                lost,
                position,
            }),
        }
    }
    ImportPreview {
        fresh,
        duplicates,
        based_on: doc.clock,
    }
}

/// Sorts each fitted candidate: a duplicate of a vault entry (the first with the secret, trash included) or of
/// an earlier fresh candidate, or fresh, noting whether an entry already has its name (ignoring case).
fn sort(fitted: &[(Candidate, Vec<Lost>)], doc: &VaultDoc) -> Vec<Sorted> {
    let mut in_vault: HashMap<&[u8], EntryId> = HashMap::with_capacity(doc.entries.len());
    for entry in &doc.entries {
        in_vault
            .entry(entry.key.value.secret.expose())
            .or_insert(entry.id);
    }
    let titles: HashSet<String> = doc
        .entries
        .iter()
        .map(|e| e.title.value.to_lowercase())
        .collect();
    let mut fresh_at: HashMap<&[u8], usize> = HashMap::new();
    fitted
        .iter()
        .map(|(candidate, _)| {
            let secret = candidate.secret.expose();
            let existing = in_vault.get(secret).copied();
            let same_as_fresh = fresh_at.get(secret).copied();
            if existing.is_some() || same_as_fresh.is_some() {
                return Sorted::Duplicate {
                    existing,
                    same_as_fresh,
                };
            }
            fresh_at.insert(secret, fresh_at.len());
            Sorted::Fresh {
                title_taken: titles.contains(&candidate.title.to_lowercase()),
            }
        })
        .collect()
}

/// Adds the chosen candidates, in their original order, all or nothing.
///
/// # Errors
///
/// Returns [`ImportError`]; the document is unchanged on failure.
pub fn commit_import(
    doc: &VaultDoc,
    preview: &ImportPreview,
    choice: &Choice,
    now_ms: u64,
) -> Result<(VaultDoc, Vec<EntryId>), ImportError> {
    if choice.fresh.len() != preview.fresh.len()
        || choice.duplicates.len() != preview.duplicates.len()
    {
        return Err(ImportError::ChoiceMismatch);
    }
    if doc.clock != preview.based_on {
        return Err(ImportError::VaultChanged);
    }
    let mut chosen: Vec<(usize, &Candidate, bool)> = Vec::new();
    chosen.extend(
        preview
            .fresh
            .iter()
            .zip(&choice.fresh)
            .filter(|(_, c)| **c)
            .map(|(f, _)| (f.position, &f.candidate, false)),
    );
    chosen.extend(
        preview
            .duplicates
            .iter()
            .zip(&choice.duplicates)
            .filter(|(_, c)| **c)
            .map(|(d, _)| (d.position, &d.candidate, true)),
    );
    chosen.sort_by_key(|(position, _, _)| *position);
    let mut current = doc.clone();
    let mut added = Vec::with_capacity(chosen.len());
    for (_, candidate, keep_duplicate) in chosen {
        let (next, id) = add_entry(&current, new_entry(candidate, keep_duplicate), now_ms)?;
        current = next;
        added.push(id);
    }
    tracing::info!(added = added.len(), "import committed");
    Ok((current, added))
}

fn new_entry(candidate: &Candidate, keep_duplicate: bool) -> NewEntry {
    NewEntry {
        title: candidate.title.clone(),
        issuer: candidate.issuer.clone(),
        account: candidate.account.clone(),
        secret: candidate.secret.clone(),
        spec: candidate.spec,
        counter: candidate.counter,
        note: candidate.note.clone(),
        tags: candidate.tags.clone(),
        keep_duplicate,
    }
}

/// A title like `Issuer:account` whose part after the first `:` is the account (ignoring case) becomes `Issuer`,
/// which also becomes the issuer when there is none; any other title and issuer stay as they are.
fn without_account(title: &str, issuer: &str, account: &str) -> (String, String) {
    let Some((head, rest)) = title.split_once(':') else {
        return (title.to_owned(), issuer.to_owned());
    };
    let head = head.trim();
    let account = account.trim();
    if head.is_empty() || account.is_empty() || rest.trim().to_lowercase() != account.to_lowercase()
    {
        return (title.to_owned(), issuer.to_owned());
    }
    let issuer = if issuer.trim().is_empty() {
        head
    } else {
        issuer
    };
    (head.to_owned(), issuer.to_owned())
}

/// Names an untitled candidate and cuts values to OTPKeep's limits.
fn fit(candidate: Candidate) -> (Candidate, Vec<Lost>) {
    let mut lost = Vec::new();
    let mut cut = |text: &str, max: usize, what: Lost| {
        let text = text.trim();
        if text.chars().count() > max {
            lost.push(what);
            text.chars()
                .take(max)
                .collect::<String>()
                .trim_end()
                .to_owned()
        } else {
            text.to_owned()
        }
    };
    let account = cut(&candidate.account, NAME_MAX_CHARS, Lost::AccountShortened);
    let (title, issuer) = without_account(candidate.title.trim(), &candidate.issuer, &account);
    let issuer = cut(&issuer, NAME_MAX_CHARS, Lost::IssuerShortened);
    let named = [title.as_str(), issuer.as_str(), account.as_str()]
        .into_iter()
        .find(|t| !t.is_empty())
        .unwrap_or(FALLBACK_TITLE)
        .to_owned();
    let title = cut(&named, TITLE_MAX_CHARS, Lost::TitleShortened);
    let note = if candidate.note.chars().count() > NOTE_MAX_CHARS {
        lost.push(Lost::NoteShortened);
        candidate.note.chars().take(NOTE_MAX_CHARS).collect()
    } else {
        candidate.note.clone()
    };
    let mut tags: Vec<String> = candidate
        .tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    if tags.iter().any(|t| t.chars().count() > TAG_MAX_CHARS) {
        lost.push(Lost::TagsShortened);
        tags = tags
            .into_iter()
            .map(|t| t.chars().take(TAG_MAX_CHARS).collect())
            .collect();
    }
    if tags.len() > TAGS_MAX {
        lost.push(Lost::TagsDropped);
        tags.truncate(TAGS_MAX);
    }
    // Keep the order of `lost` stable for callers: title, issuer, account, note, tags.
    lost.sort_by_key(|l| *l as u8);
    (
        Candidate {
            title,
            issuer,
            account,
            note,
            tags,
            ..candidate
        },
        lost,
    )
}

#[cfg(test)]
mod tests;
