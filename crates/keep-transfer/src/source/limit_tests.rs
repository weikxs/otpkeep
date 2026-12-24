//! Sources too large to import at once are refused with a clear reason, before they cost much.

use std::fmt::Write as _;

use super::{MAX_TEXT_BYTES, SourceError, find_ignoring_ascii_case, read_source, read_text};
use crate::goldenpassport::limit_tests::reference_bomb;
use crate::import::MAX_IMPORT_CANDIDATES;

const DEMO: &str = "JBSWY3DPEHPK3PXP";

fn links(count: usize) -> String {
    let mut text = String::new();
    for n in 0..count {
        let _ = writeln!(text, "otpauth://totp/Demo:demo{n}?secret={DEMO}");
    }
    text
}

#[test]
fn text_longer_than_the_limit_is_refused_before_it_is_read() {
    let text = "#".repeat(MAX_TEXT_BYTES + 1);

    assert_eq!(read_text(&text).err(), Some(SourceError::TooLarge));
    assert_eq!(
        read_source(text.as_bytes(), None).err(),
        Some(SourceError::TooLarge)
    );
}

#[test]
fn as_many_accounts_as_allowed_are_read() {
    let source = read_text(&links(MAX_IMPORT_CANDIDATES)).unwrap();

    assert_eq!(source.candidates.len(), MAX_IMPORT_CANDIDATES);
}

#[test]
fn more_accounts_than_allowed_are_refused() {
    let text = links(MAX_IMPORT_CANDIDATES + 1);

    assert_eq!(read_text(&text).err(), Some(SourceError::TooLarge));
    assert_eq!(
        read_source(text.as_bytes(), None).err(),
        Some(SourceError::TooLarge)
    );
}

#[test]
fn a_plist_of_shared_objects_is_too_large_not_unknown() {
    assert_eq!(
        read_source(&reference_bomb(48), None).err(),
        Some(SourceError::TooLarge)
    );
}

#[test]
fn a_transfer_code_is_found_in_any_case_without_copying_the_line() {
    assert_eq!(
        find_ignoring_ascii_case("码：OTPAUTH-Migration://x", "otpauth-migration://"),
        Some("码：".len())
    );
    assert_eq!(
        find_ignoring_ascii_case("otpauth://", "otpauth-migration://"),
        None
    );
    assert_eq!(find_ignoring_ascii_case("", "a"), None);
}
