use std::fs;

use keep_passcode::CodeSpec;

use super::super::tests::{TestClock, WAIT, new_entry, reopen_after_drop, service};
use crate::edit::TRASH_RETENTION_MS;
use crate::open::{Startup, StopReason, start};
use crate::sealed::{FileKind, read_header};
use crate::store::{PAIRING_BACKUP_RETENTION_MS, VaultPaths, pairing_backups};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn kind_of(path: &std::path::Path) -> FileKind {
    read_header(&fs::read(path).unwrap()).unwrap().kind
}

#[test]
fn a_permanent_delete_leaves_no_earlier_version_with_the_secret() {
    let clock = TestClock::at(DAY_MS);
    let (dir, _keystore, mut service) = service(&clock);
    let paths = VaultPaths::new(dir.path());
    let keep = service
        .add(new_entry("keep", 1, CodeSpec::default()))
        .unwrap();
    let gone = service
        .add(new_entry("gone", 2, CodeSpec::default()))
        .unwrap();
    service.trash(gone).unwrap();
    service.restore(gone).unwrap();
    assert_ne!(
        fs::read(paths.prev()).unwrap(),
        fs::read(paths.vault()).unwrap(),
        "an ordinary save keeps the previous version"
    );

    service.purge(gone).unwrap();

    assert_eq!(
        fs::read(paths.prev()).unwrap(),
        fs::read(paths.vault()).unwrap()
    );
    assert!(service.entry(keep).is_some() && service.entry(gone).is_none());
}

#[test]
fn the_trash_emptying_itself_also_leaves_no_earlier_version() {
    let clock = TestClock::at(DAY_MS);
    let (dir, _keystore, mut service) = service(&clock);
    let paths = VaultPaths::new(dir.path());
    let old = service
        .add(new_entry("old", 1, CodeSpec::default()))
        .unwrap();
    service.trash(old).unwrap();
    clock.set(DAY_MS + TRASH_RETENTION_MS + 1);

    service.purge_expired_trash().unwrap();

    assert!(service.entry(old).is_none());
    assert_eq!(
        fs::read(paths.prev()).unwrap(),
        fs::read(paths.vault()).unwrap()
    );
}

#[test]
fn a_pre_pairing_backup_is_a_backup_and_only_the_newest_is_kept() {
    let clock = TestClock::at(DAY_MS);
    let (dir, _keystore, mut service) = service(&clock);
    service.add(new_entry("a", 1, CodeSpec::default())).unwrap();
    let first = service.backup_before_pairing().unwrap();
    clock.set(DAY_MS + 1);

    let second = service.backup_before_pairing().unwrap();

    assert!(!first.exists());
    assert_eq!(kind_of(&second), FileKind::Backup);
    let paths = VaultPaths::new(dir.path());
    assert_eq!(pairing_backups(&paths).unwrap().len(), 1);
}

#[test]
fn a_backup_copied_over_the_vault_is_not_opened_as_the_vault() {
    let clock = TestClock::at(DAY_MS);
    let (dir, keystore, mut service) = service(&clock);
    service.add(new_entry("a", 1, CodeSpec::default())).unwrap();
    let backup = service.backup_before_pairing().unwrap();
    drop(service);
    let paths = VaultPaths::new(dir.path());

    fs::copy(&backup, paths.vault()).unwrap();

    assert!(matches!(
        start(&paths, &keystore, WAIT),
        Startup::Stopped(StopReason::Damaged { .. })
    ));
}

#[test]
fn opening_removes_expired_backups_and_reseals_one_made_as_a_vault() {
    let clock = TestClock::at(DAY_MS);
    let (dir, keystore, mut service) = service(&clock);
    service.add(new_entry("a", 1, CodeSpec::default())).unwrap();
    let paths = VaultPaths::new(dir.path());
    let expired = service.backup_before_pairing().unwrap();
    drop(service);
    // Earlier versions sealed pre-pairing backups as "vault": exactly a copy of vault.okv.
    let now = DAY_MS + PAIRING_BACKUP_RETENTION_MS + 1;
    let legacy = paths.backups().join(format!("pre-pairing-{now}.okv"));
    fs::copy(paths.vault(), &legacy).unwrap();
    assert_eq!(kind_of(&legacy), FileKind::Vault);
    clock.set(now);

    let service = reopen_after_drop(&dir, &keystore, &clock);

    assert!(!expired.exists());
    assert_eq!(kind_of(&legacy), FileKind::Backup);
    let (kind, _) = service
        .open
        .open_backup(&fs::read(&legacy).unwrap())
        .unwrap();
    assert_eq!(kind, FileKind::Backup);
    drop(service);
    clock.set(now + PAIRING_BACKUP_RETENTION_MS + 1);
    drop(reopen_after_drop(&dir, &keystore, &clock));
    assert!(!legacy.exists(), "it expires like any other");
}

#[test]
fn damaged_copies_go_with_the_first_save() {
    let clock = TestClock::at(DAY_MS);
    let (dir, keystore, service) = service(&clock);
    drop(service);
    let vault_copy = dir.path().join("vault.okv.damaged-1");
    let local_copy = dir.path().join("local.okv.damaged-2");
    fs::write(&vault_copy, b"damaged").unwrap();
    fs::write(&local_copy, b"damaged").unwrap();

    let mut service = reopen_after_drop(&dir, &keystore, &clock);
    assert!(
        vault_copy.exists() && local_copy.exists(),
        "kept until a save"
    );
    service.add(new_entry("a", 1, CodeSpec::default())).unwrap();

    assert!(!vault_copy.exists() && !local_copy.exists());
}
