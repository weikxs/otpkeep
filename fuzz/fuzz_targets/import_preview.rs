#![no_main]
//! The import preview sorts and fits any accounts: every candidate lands in exactly one list, cut to OTPKeep's
//! limits, and committing the default choice never panics.
use keep_passcode::{CodeSpec, SecretKey};
use keep_transfer::import::{Candidate, Choice, Origin, commit_import, preview};
use keep_vault::VaultDoc;
use keep_vault::edit::{
    NAME_MAX_CHARS, NOTE_MAX_CHARS, NewEntry, TAG_MAX_CHARS, TAGS_MAX, TITLE_MAX_CHARS, add_entry,
};
use libfuzzer_sys::fuzz_target;

/// Title, issuer, account, note (its words become tags) and secret of one account.
type Account<'a> = (&'a str, &'a str, &'a str, &'a str, &'a [u8]);

fn secret(bytes: &[u8]) -> SecretKey {
    let bytes = if bytes.is_empty() { &[1][..] } else { bytes };
    SecretKey::from_bytes(bytes.to_vec()).expect("not empty")
}

fn candidate(index: usize, (title, issuer, account, note, key): Account<'_>) -> Candidate {
    Candidate {
        title: title.to_owned(),
        issuer: issuer.to_owned(),
        account: account.to_owned(),
        secret: secret(key),
        spec: CodeSpec::default(),
        counter: 0,
        note: note.to_owned(),
        tags: note.split(' ').map(str::to_owned).collect(),
        origin: Origin::Item(index),
    }
}

/// A vault holding the first account, so some candidates are duplicates of an entry.
fn vault(first: Option<&Account<'_>>) -> VaultDoc {
    let blank = VaultDoc::blank();
    let Some((_, _, _, _, key)) = first else {
        return blank;
    };
    let entry = NewEntry {
        title: "Example Cloud".to_owned(),
        issuer: String::new(),
        account: String::new(),
        secret: secret(key),
        spec: CodeSpec::default(),
        counter: 0,
        note: String::new(),
        tags: Vec::new(),
        keep_duplicate: false,
    };
    add_entry(&blank, entry, 1).map_or(blank, |(doc, _)| doc)
}

fuzz_target!(|accounts: Vec<Account<'_>>| {
    let doc = vault(accounts.first());
    let candidates: Vec<Candidate> = accounts
        .iter()
        .enumerate()
        .map(|(index, account)| candidate(index, *account))
        .collect();

    let p = preview(candidates, &doc);

    assert_eq!(p.fresh.len() + p.duplicates.len(), accounts.len());
    let fitted = p
        .fresh
        .iter()
        .map(|f| &f.candidate)
        .chain(p.duplicates.iter().map(|d| &d.candidate));
    for c in fitted {
        assert!(!c.title.is_empty() && c.title.chars().count() <= TITLE_MAX_CHARS);
        assert!(c.issuer.chars().count() <= NAME_MAX_CHARS);
        assert!(c.account.chars().count() <= NAME_MAX_CHARS);
        assert!(c.note.chars().count() <= NOTE_MAX_CHARS);
        assert!(c.tags.len() <= TAGS_MAX);
        assert!(c.tags.iter().all(|t| t.chars().count() <= TAG_MAX_CHARS));
    }
    let _ = commit_import(&doc, &p, &Choice::all(&p), 2);
});
