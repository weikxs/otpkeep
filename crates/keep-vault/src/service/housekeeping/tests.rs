use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use keep_passcode::CodeSpec;

use super::super::tests::{TestClock, WAIT, new_entry, reopen_after_drop, service};
use super::ServiceError;
use crate::edit::TRASH_RETENTION_MS;
use crate::open::{Startup, StopReason, start};
use crate::sealed::{FileKind, read_header};
use crate::store::{SET_ASIDE_RETENTION_MS, VaultPaths, pairing_backups};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn kind_of(path: &Path) -> FileKind {
    read_header(&fs::read(path).unwrap()).unwrap().kind
}

/// Sets a file's modification time, in milliseconds since the Unix epoch.
fn touch(path: &Path, modified_ms: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(modified_ms))
        .unwrap();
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
fn a_pre_pairing_backup_is_a_backup_and_a_new_one_replaces_the_last() {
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
fn the_entries_of_a_pre_pairing_backup_can_be_read_back() {
    let clock = TestClock::at(DAY_MS);
    let (dir, _keystore, mut service) = service(&clock);
    let id = service
        .add(new_entry("Before pairing", 1, CodeSpec::default()))
        .unwrap();
    let backup = service.backup_before_pairing().unwrap();
    // Earlier versions sealed it as "vault": exactly a copy of vault.okv at the time.
    let legacy = dir.path().join("legacy.okv");
    fs::copy(VaultPaths::new(dir.path()).vault(), &legacy).unwrap();
    service.purge(id).unwrap();

    for file in [&backup, &legacy] {
        let entries = service.read_own_backup(&fs::read(file).unwrap()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title.value, "Before pairing");
    }
    let (_other_dir, _other_keystore, other) = super::super::tests::service(&clock);
    assert_eq!(
        other.read_own_backup(&fs::read(&backup).unwrap()).err(),
        Some(ServiceError::NotOwnBackup),
        "another vault's key cannot open it"
    );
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
fn opening_keeps_young_backups_reseals_old_kind_ones_and_removes_them_after_30_days() {
    let clock = TestClock::at(DAY_MS);
    let (dir, keystore, mut service) = service(&clock);
    service.add(new_entry("a", 1, CodeSpec::default())).unwrap();
    let paths = VaultPaths::new(dir.path());
    let current = service.backup_before_pairing().unwrap();
    drop(service);
    // Earlier versions kept every pre-pairing backup, sealed as "vault": copies of vault.okv.
    let legacy = paths.backups().join("pre-pairing-5.okv");
    fs::copy(paths.vault(), &legacy).unwrap();
    let made = 10 * DAY_MS;
    touch(&current, made);
    touch(&legacy, made);
    clock.set(made + SET_ASIDE_RETENTION_MS);

    drop(reopen_after_drop(&dir, &keystore, &clock));

    assert!(current.exists(), "younger than 30 days: kept on upgrade");
    assert!(legacy.exists(), "younger than 30 days: kept on upgrade");
    assert_eq!(kind_of(&legacy), FileKind::Backup);
    clock.set(made + SET_ASIDE_RETENTION_MS + 1);
    drop(reopen_after_drop(&dir, &keystore, &clock));
    assert!(!current.exists() && !legacy.exists());
}

#[test]
fn damaged_copies_are_kept_for_30_days_whatever_is_saved() {
    let clock = TestClock::at(DAY_MS);
    let (dir, keystore, service) = service(&clock);
    drop(service);
    let vault_copy = dir.path().join("vault.okv.damaged-1");
    let local_copy = dir.path().join("local.okv.damaged-2");
    let made = 10 * DAY_MS;
    for copy in [&vault_copy, &local_copy] {
        fs::write(copy, b"damaged").unwrap();
        touch(copy, made);
    }
    clock.set(made + SET_ASIDE_RETENTION_MS);

    let mut service = reopen_after_drop(&dir, &keystore, &clock);
    let id = service.add(new_entry("a", 1, CodeSpec::default())).unwrap();
    service.purge(id).unwrap();
    assert!(vault_copy.exists() && local_copy.exists());
    drop(service);

    clock.set(made + SET_ASIDE_RETENTION_MS + 1);
    drop(reopen_after_drop(&dir, &keystore, &clock));
    assert!(!vault_copy.exists() && !local_copy.exists());
}
