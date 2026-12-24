use std::fs;
use std::time::{Duration, UNIX_EPOCH};

use super::{SET_ASIDE_RETENTION_MS, SetAside, pairing_backup_path, pairing_backups};
use crate::store::{VaultPaths, test_dir};

#[test]
fn lists_pre_pairing_backups_and_nothing_else() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    fs::create_dir_all(paths.backups()).unwrap();
    for name in [
        "pre-pairing-300.okv",
        "pre-pairing-20.okv",
        "pre-pairing-x.okv",
        "pre-pairing-.okv",
        "pre-migration-v1-2026-01-01.okv",
        "notes.txt",
    ] {
        fs::write(paths.backups().join(name), b"x").unwrap();
    }
    fs::create_dir(paths.backups().join("pre-pairing-5.okv")).unwrap();

    let mut found: Vec<_> = pairing_backups(&paths)
        .unwrap()
        .into_iter()
        .map(|b| b.path)
        .collect();
    found.sort();

    assert_eq!(
        found,
        [
            pairing_backup_path(&paths, 20),
            pairing_backup_path(&paths, 300)
        ]
    );
}

#[test]
fn age_comes_from_the_modification_time() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    // The name claims a time far in the future; the file itself was written long ago.
    let path = pairing_backup_path(&paths, u64::MAX / 2);
    fs::create_dir_all(paths.backups()).unwrap();
    fs::write(&path, b"x").unwrap();
    let long_ago = UNIX_EPOCH + Duration::from_millis(1_000);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();

    let found = pairing_backups(&paths).unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].modified_ms, 1_000);
    assert!(found[0].expired(1_000 + SET_ASIDE_RETENTION_MS + 1));
    assert!(!found[0].expired(1_000 + SET_ASIDE_RETENTION_MS));
}

#[test]
fn a_modification_time_in_the_future_counts_as_new() {
    let copy = SetAside {
        path: "x".into(),
        modified_ms: 5_000,
    };

    assert!(!copy.expired(1_000));
}

#[test]
fn no_backups_folder_means_no_backups() {
    let dir = test_dir();

    assert!(
        pairing_backups(&VaultPaths::new(dir.path()))
            .unwrap()
            .is_empty()
    );
}
