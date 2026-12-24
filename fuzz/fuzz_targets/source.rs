#![no_main]
//! Whatever is imported, as a file or picture (`read_source`) or as pasted text (`read_text`), is read or refused
//! cleanly, and never brings more accounts than one import may.
use keep_transfer::import::MAX_IMPORT_CANDIDATES;
use keep_transfer::source::{read_source, read_text};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // No password: a backup stops at `NeedsPassword`, before the slow key derivation (see the `backup` target).
    if let Ok(source) = read_source(data, None) {
        assert!(source.candidates.len() <= MAX_IMPORT_CANDIDATES);
    }
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(source) = read_text(text) {
            assert!(source.candidates.len() <= MAX_IMPORT_CANDIDATES);
        }
    }
});
