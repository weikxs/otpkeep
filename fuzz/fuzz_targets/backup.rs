#![no_main]
//! Backups are opened with a password, so their header and contents must survive anything. Files whose key
//! derivation would be slow are skipped; the rest of the input also builds a real backup with weak test
//! parameters and damages it, so the decryption and decoding paths are reached too.
use keep_passcode::{CodeSpec, SecretKey};
use keep_transfer::backup::{read_backup, write_backup};
use keep_vault::VaultDoc;
use keep_vault::edit::{NewEntry, add_entry};
use keep_vault::sealed::{KdfParams, read_header};
use libfuzzer_sys::fuzz_target;

const PASSWORD: &str = "fuzz password";
/// Argon2id costs small enough to run thousands of times a second.
const WEAK: KdfParams = KdfParams {
    salt: [3; 16],
    m_cost_kib: 64,
    t_cost: 1,
    p_cost: 1,
};

fn is_weak(params: &KdfParams) -> bool {
    params.m_cost_kib <= WEAK.m_cost_kib
        && params.t_cost <= WEAK.t_cost
        && params.p_cost <= WEAK.p_cost
}

/// A real backup of one entry named after the input.
fn real_backup(name: &str) -> Vec<u8> {
    let entry = NewEntry {
        title: if name.trim().is_empty() {
            "Example Cloud".to_owned()
        } else {
            name.to_owned()
        },
        issuer: "Example Cloud".to_owned(),
        account: "alex@example.com".to_owned(),
        secret: SecretKey::from_bytes(b"12345678901234567890".to_vec()).expect("not empty"),
        spec: CodeSpec::default(),
        counter: 0,
        note: String::new(),
        tags: Vec::new(),
        keep_duplicate: false,
    };
    let Ok((doc, _)) = add_entry(&VaultDoc::blank(), entry, 1) else {
        return Vec::new();
    };
    let entries: Vec<_> = doc.entries.iter().collect();
    write_backup(&entries, PASSWORD, WEAK).unwrap_or_default()
}

fuzz_target!(|input: (&[u8], &str, Vec<(u16, u8)>)| {
    let (file, name, damage) = input;
    if read_header(file).is_ok_and(|header| header.kdf.as_ref().is_some_and(is_weak)) {
        let _ = read_backup(file, PASSWORD);
    }
    let mut backup = real_backup(name);
    if backup.is_empty() {
        return;
    }
    for (at, byte) in damage {
        let at = usize::from(at) % backup.len();
        backup[at] ^= byte;
    }
    if read_header(&backup).is_ok_and(|header| header.kdf.as_ref().is_some_and(is_weak)) {
        let _ = read_backup(&backup, PASSWORD);
    }
});
