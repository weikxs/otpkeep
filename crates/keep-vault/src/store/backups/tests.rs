use std::fs;

use super::{pairing_backup_path, pairing_backups};
use crate::store::{VaultPaths, test_dir};

#[test]
fn lists_pre_pairing_backups_oldest_first_and_nothing_else() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    fs::create_dir_all(paths.backups()).unwrap();
    for name in [
        "pre-pairing-300.okv",
        "pre-pairing-20.okv",
        "pre-pairing-x.okv",
        "pre-migration-v1-2026-01-01.okv",
        "notes.txt",
    ] {
        fs::write(paths.backups().join(name), b"x").unwrap();
    }
    fs::create_dir(paths.backups().join("pre-pairing-5.okv")).unwrap();

    let found: Vec<u64> = pairing_backups(&paths)
        .unwrap()
        .iter()
        .map(|b| b.made_ms)
        .collect();

    assert_eq!(found, [20, 300]);
    assert_eq!(
        pairing_backup_path(&paths, 20),
        paths.backups().join("pre-pairing-20.okv")
    );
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
