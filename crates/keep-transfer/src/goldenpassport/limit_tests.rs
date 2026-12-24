//! Hostile plists: shared objects that expand without bound, and how large written files can get.

use keep_keyuri::KeyUri;
use keep_passcode::{CodeSpec, SecretKey};
use plist::Value;
use zeroize::Zeroizing;

use super::{GpError, GpExportItem, archive_capacity, read_secrets, wipe_plist, write_secrets};

/// A binary plist of `depth` arrays, each holding the next one twice, ending in a one-letter string: about
/// `3 * depth` bytes that a tree reader expands to `2^depth` copies of the string.
pub(crate) fn reference_bomb(depth: u8) -> Vec<u8> {
    let mut bytes = b"bplist00".to_vec();
    let mut offsets = Vec::new();
    for level in 0..depth {
        offsets.push(u8::try_from(bytes.len()).unwrap());
        // An array of two one-byte references, both to the next object.
        bytes.extend([0xA2, level + 1, level + 1]);
    }
    offsets.push(u8::try_from(bytes.len()).unwrap());
    bytes.extend([0x51, b'A']);
    let table = bytes.len() as u64;
    bytes.extend(&offsets);
    // Trailer: unused, sort version, offset size, reference size, object count, top object, table offset.
    bytes.extend([0u8; 6]);
    bytes.extend([1, 1]);
    bytes.extend(u64::from(depth + 1).to_be_bytes());
    bytes.extend(0u64.to_be_bytes());
    bytes.extend(table.to_be_bytes());
    bytes
}

#[test]
fn a_small_plist_of_shared_objects_is_refused_before_it_is_built() {
    // 2^48 copies of the string: building it would run out of memory long before finishing.
    let bomb = reference_bomb(48);
    assert!(bomb.len() < 256);

    assert_eq!(read_secrets(&bomb).err(), Some(GpError::TooLarge));
}

#[test]
fn a_plist_that_shares_a_little_is_still_read_as_a_plist() {
    // 2^10 copies stay well under the limit: refused only because it is not an archive of accounts.
    let small = reference_bomb(10);

    assert_eq!(read_secrets(&small).err(), Some(GpError::NotRecognized));
}

#[test]
fn the_written_file_fits_the_buffer_sized_for_it() {
    let uris: Vec<KeyUri> = (1..=3u8)
        .map(|byte| KeyUri {
            secret: SecretKey::from_bytes(vec![byte; 64]).unwrap(),
            spec: CodeSpec::default(),
            counter: 0,
            issuer: "示例银行".repeat(20),
            account: "alex@example.com".repeat(10),
        })
        .collect();
    let items: Vec<GpExportItem<'_>> = uris
        .iter()
        .map(|uri| GpExportItem {
            name: "示例银行",
            uri,
        })
        .collect();
    // The longest names the export can give these accounts.
    let pairs: Vec<(String, Zeroizing<String>)> = uris
        .iter()
        .map(|uri| ("示例银行 (3)".to_owned(), keep_keyuri::write_key_uri(uri)))
        .collect();

    let export = write_secrets(&items);

    assert!(export.bytes.len() <= archive_capacity(&pairs));
}

#[test]
fn wiping_a_plist_tree_clears_its_text_and_data() {
    let mut tree = Value::Array(vec![
        Value::String("otpauth://totp/x?secret=JBSWY3DPEHPK3PXP".to_owned()),
        Value::Data(vec![7; 16]),
    ]);

    wipe_plist(&mut tree);

    let items = tree.as_array().unwrap();
    assert_eq!(items[0].as_string(), Some(""));
    assert_eq!(items[1].as_data(), Some(&[][..]));
}

/// A one-object binary plist whose array holds itself.
fn self_referencing() -> Vec<u8> {
    let mut bytes = b"bplist00".to_vec();
    bytes.extend([0xA1, 0x00]);
    bytes.push(8);
    bytes.extend([0u8; 6]);
    bytes.extend([1, 1]);
    bytes.extend(1u64.to_be_bytes());
    bytes.extend(0u64.to_be_bytes());
    bytes.extend(10u64.to_be_bytes());
    bytes
}

#[test]
fn a_plist_that_contains_itself_is_refused() {
    assert_eq!(
        read_secrets(&self_referencing()).err(),
        Some(GpError::NotRecognized)
    );
}

#[test]
fn the_expansion_counts_every_copy_of_a_shared_object() {
    use super::expansion::{Expanded, check_expansion};
    // Depth 10: 2^10 one-letter strings, and 2^10 - 1 arrays with a start and an end each.
    let events = (1u64 << 10) + 2 * ((1u64 << 10) - 1);
    let at_limit = Expanded {
        events,
        text_bytes: 1 << 10,
    };

    assert_eq!(check_expansion(&reference_bomb(10), at_limit), Ok(()));
    assert_eq!(
        check_expansion(
            &reference_bomb(10),
            Expanded {
                events: events - 1,
                ..at_limit
            }
        ),
        Err(GpError::TooLarge)
    );
    assert_eq!(
        check_expansion(
            &reference_bomb(10),
            Expanded {
                text_bytes: (1 << 10) - 1,
                ..at_limit
            }
        ),
        Err(GpError::TooLarge)
    );
}

#[test]
fn a_broken_binary_plist_is_not_recognized() {
    let mut bomb = reference_bomb(4);
    let len = bomb.len();
    // Point the top object past the end of the object list.
    bomb[len - 9] = 99;

    assert_eq!(read_secrets(&bomb).err(), Some(GpError::NotRecognized));
    assert_eq!(
        read_secrets(b"bplist00").err(),
        Some(GpError::NotRecognized)
    );
}

/// A binary plist of one empty string listed `count` times in the object table.
fn many_objects(count: u64) -> Vec<u8> {
    let mut bytes = b"bplist00".to_vec();
    bytes.push(0x50);
    let table = bytes.len() as u64;
    bytes.extend((0..count).map(|_| 8u8));
    bytes.extend([0u8; 6]);
    bytes.extend([1, 1]);
    bytes.extend(count.to_be_bytes());
    bytes.extend(0u64.to_be_bytes());
    bytes.extend(table.to_be_bytes());
    bytes
}

#[test]
fn a_plist_with_more_objects_than_values_allowed_is_refused_before_walking() {
    use super::expansion::{Expanded, check_expansion};
    let limit = Expanded {
        events: 10,
        text_bytes: 1024,
    };

    assert_eq!(check_expansion(&many_objects(10), limit), Ok(()));
    assert_eq!(
        check_expansion(&many_objects(11), limit),
        Err(GpError::TooLarge)
    );
    assert_eq!(
        read_secrets(&many_objects(super::MAX_PLIST_EVENTS + 1)).err(),
        Some(GpError::TooLarge)
    );
}

#[test]
fn a_secrets_file_larger_than_any_export_is_refused_unread() {
    let mut huge = b"bplist00".to_vec();
    huge.resize(super::MAX_SECRETS_FILE_BYTES + 1, 0);

    assert_eq!(read_secrets(&huge).err(), Some(GpError::TooLarge));
}

#[test]
fn the_largest_import_round_trips_through_a_secrets_file() {
    let count = crate::import::MAX_IMPORT_CANDIDATES;
    let uris: Vec<KeyUri> = (0..count)
        .map(|i| KeyUri {
            secret: SecretKey::from_bytes(u32::try_from(i).unwrap().to_be_bytes().repeat(5))
                .unwrap(),
            spec: CodeSpec::default(),
            counter: 0,
            issuer: "Example Cloud".to_owned(),
            account: format!("alex{i}@example.com"),
        })
        .collect();
    let names: Vec<String> = (0..count).map(|i| format!("Example Cloud {i}")).collect();
    let items: Vec<GpExportItem<'_>> = names
        .iter()
        .zip(&uris)
        .map(|(name, uri)| GpExportItem { name, uri })
        .collect();

    let export = write_secrets(&items);

    assert!(export.bytes.len() <= super::MAX_SECRETS_FILE_BYTES);
    assert_eq!(read_secrets(&export.bytes).unwrap().candidates.len(), count);
}
