use std::fs;

use super::{
    VaultPaths, damaged_copy, remove_damaged_copies, replace_vault,
    replace_vault_forgetting_previous,
};
use crate::store::test_dir;

#[test]
fn the_first_write_creates_the_vault_without_a_previous_copy() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());

    replace_vault(&paths, b"first").unwrap();

    assert_eq!(fs::read(paths.vault()).unwrap(), b"first");
    assert!(!paths.prev().exists());
    assert!(!paths.tmp().exists());
}

#[test]
fn a_later_write_keeps_the_previous_version() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());

    replace_vault(&paths, b"first").unwrap();
    replace_vault(&paths, b"second").unwrap();
    replace_vault(&paths, b"third").unwrap();

    assert_eq!(fs::read(paths.vault()).unwrap(), b"third");
    assert_eq!(fs::read(paths.prev()).unwrap(), b"second");
}

#[test]
fn a_failed_write_leaves_the_vault_untouched() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"good").unwrap();
    // Make the temporary path unusable: a directory cannot be opened as a file.
    fs::create_dir(paths.tmp()).unwrap();

    let result = replace_vault(&paths, b"never written");

    assert!(result.is_err());
    assert_eq!(fs::read(paths.vault()).unwrap(), b"good");
}

#[test]
fn a_crash_before_the_final_rename_leaves_the_old_vault_readable() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"old").unwrap();
    // A crash after writing the temporary file but before renaming it.
    fs::write(paths.tmp(), b"half written").unwrap();

    assert_eq!(fs::read(paths.vault()).unwrap(), b"old");
    replace_vault(&paths, b"new").unwrap();
    assert_eq!(fs::read(paths.vault()).unwrap(), b"new");
    assert!(!paths.tmp().exists());
}

#[cfg(unix)]
#[test]
fn files_and_the_directory_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;

    use super::write_private;
    let dir = test_dir();
    let paths = VaultPaths::new(&dir.path().join("data"));

    replace_vault(&paths, b"x").unwrap();
    replace_vault(&paths, b"y").unwrap();
    write_private(&paths.local(), b"local").unwrap();

    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(paths.dir()), 0o700);
    assert_eq!(mode(&paths.vault()), 0o600);
    assert_eq!(mode(&paths.prev()), 0o600);
    assert_eq!(mode(&paths.local()), 0o600);
}

#[test]
fn finds_vault_files_written_by_newer_versions() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"v1").unwrap();

    assert_eq!(paths.newer_vault_versions().unwrap(), Vec::<u32>::new());
    fs::write(dir.path().join("vault-v3.okv"), b"x").unwrap();
    fs::write(dir.path().join("vault-v2.okv"), b"x").unwrap();
    fs::write(dir.path().join("vault-vX.okv"), b"x").unwrap();
    assert_eq!(paths.newer_vault_versions().unwrap(), vec![2, 3]);
}

#[test]
fn forgetting_the_previous_version_leaves_only_the_new_one() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"with a secret").unwrap();
    replace_vault(&paths, b"still with it").unwrap();

    replace_vault_forgetting_previous(&paths, b"without it").unwrap();

    assert_eq!(fs::read(paths.vault()).unwrap(), b"without it");
    assert_eq!(fs::read(paths.prev()).unwrap(), b"without it");
    assert!(!paths.tmp().exists());
    replace_vault(&paths, b"next").unwrap();
    assert_eq!(fs::read(paths.prev()).unwrap(), b"without it");
}

#[test]
fn forgetting_fails_without_touching_the_vault_when_it_cannot_be_written() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"good").unwrap();
    fs::create_dir(paths.tmp()).unwrap();

    assert!(replace_vault_forgetting_previous(&paths, b"never written").is_err());
    assert_eq!(fs::read(paths.vault()).unwrap(), b"good");
}

#[test]
fn damaged_copies_are_named_beside_the_file_and_removed_together() {
    let dir = test_dir();
    let paths = VaultPaths::new(dir.path());
    replace_vault(&paths, b"good").unwrap();
    let vault_copy = damaged_copy(&paths.vault(), 17);
    let local_copy = damaged_copy(&paths.local(), 18);
    for copy in [&vault_copy, &local_copy] {
        fs::write(copy, b"damaged").unwrap();
    }
    fs::write(dir.path().join("vault.okv.damaged-notes"), b"x").unwrap();
    fs::write(dir.path().join("other.okv.damaged-1"), b"x").unwrap();

    assert_eq!(
        vault_copy,
        dir.path().join("vault.okv.damaged-17"),
        "the name the restore and history code have always used"
    );
    assert_eq!(remove_damaged_copies(&paths).unwrap(), 3);
    assert!(!vault_copy.exists() && !local_copy.exists());
    assert!(dir.path().join("other.okv.damaged-1").exists());
    assert!(paths.vault().exists());
    assert_eq!(remove_damaged_copies(&paths).unwrap(), 0);
}
