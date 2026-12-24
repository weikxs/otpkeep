//! A check of a PNG's palette before the PNG decoder sees it.
//!
//! The PNG decoder used by `image` trusts the `PLTE` chunk's length when it expands palette images: a length
//! that is not a multiple of three, or longer than 256 entries, makes it index past the palette and panic, which
//! aborts the app in release builds. The chunks are walked here and such a palette refuses the file.

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const PALETTE: &[u8] = b"PLTE";
const END: &[u8] = b"IEND";
/// Length, type and checksum around each chunk's data.
const LENGTH_BYTES: usize = 4;
const TYPE_BYTES: usize = 4;
const CHECKSUM_BYTES: usize = 4;
const RGB_BYTES: usize = 3;
const MAX_PALETTE_ENTRIES: usize = 256;

/// Whether `bytes`, if they are a PNG, have no palette or a palette of whole entries, at most 256 of them.
/// Anything that is not a PNG, or ends early, is left to the decoder, which refuses it cleanly.
pub(super) fn palette_is_sound(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes.strip_prefix(SIGNATURE) else {
        return true;
    };
    while let Some((length, kind)) = chunk_header(rest) {
        if kind == PALETTE && !palette_length_is_sound(length) {
            return false;
        }
        if kind == END {
            return true;
        }
        let skip = (LENGTH_BYTES + TYPE_BYTES)
            .checked_add(length)
            .and_then(|n| n.checked_add(CHECKSUM_BYTES));
        match skip.and_then(|skip| rest.get(skip..)) {
            Some(next) => rest = next,
            None => return true,
        }
    }
    true
}

/// A chunk's data length and type, when its header is complete.
fn chunk_header(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let length = bytes.get(..LENGTH_BYTES)?;
    let kind = bytes.get(LENGTH_BYTES..LENGTH_BYTES + TYPE_BYTES)?;
    let length = u32::from_be_bytes(length.try_into().ok()?);
    Some((usize::try_from(length).ok()?, kind))
}

fn palette_length_is_sound(length: usize) -> bool {
    length > 0 && length.is_multiple_of(RGB_BYTES) && length <= MAX_PALETTE_ENTRIES * RGB_BYTES
}

#[cfg(test)]
mod tests {
    use super::{SIGNATURE, palette_is_sound};

    fn png_with_palette_of(length: u32) -> Vec<u8> {
        let mut bytes = SIGNATURE.to_vec();
        // IHDR: 13 bytes of data, then a checksum (not checked here).
        bytes.extend(13u32.to_be_bytes());
        bytes.extend(b"IHDR");
        bytes.extend([0u8; 13 + 4]);
        bytes.extend(length.to_be_bytes());
        bytes.extend(b"PLTE");
        bytes.extend(vec![0u8; usize::try_from(length).unwrap() + 4]);
        bytes.extend(0u32.to_be_bytes());
        bytes.extend(b"IEND");
        bytes.extend([0u8; 4]);
        bytes
    }

    #[test]
    fn a_palette_of_whole_entries_is_sound() {
        assert!(palette_is_sound(&png_with_palette_of(3)));
        assert!(palette_is_sound(&png_with_palette_of(768)));
    }

    #[test]
    fn a_palette_with_a_partial_or_extra_entry_is_refused() {
        assert!(!palette_is_sound(&png_with_palette_of(1)));
        assert!(!palette_is_sound(&png_with_palette_of(4)));
        assert!(!palette_is_sound(&png_with_palette_of(0)));
        assert!(!palette_is_sound(&png_with_palette_of(771)));
    }

    #[test]
    fn what_is_not_a_png_or_ends_early_is_left_to_the_decoder() {
        assert!(palette_is_sound(b"GIF89a"));
        assert!(palette_is_sound(SIGNATURE));
        let mut cut = png_with_palette_of(4);
        cut.truncate(SIGNATURE.len() + 10);
        assert!(palette_is_sound(&cut));
    }
}
