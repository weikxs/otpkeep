//! QR codes: reading them from images and drawing them as SVG (design/05-transfer.md §8).
//!
//! Images are decoded in memory only. Their size, and the memory their pixels need, is checked from the header
//! before any pixels are decoded, so a small file that claims huge dimensions cannot exhaust memory. The decoded
//! pixels show the code, so they are wiped after the search.
//!
//! A large picture is first searched at a reduced size: a code in a photo still has several pixels per module
//! there, and the detector's work grows with the number of pixels. When that finds nothing, or finds a code it
//! cannot read, the picture is searched again at full size, or at [`MAX_SCAN_PIXELS`] when it is larger, so a
//! small code in a large screenshot is still found without the detector's memory growing with the picture.
//!
//! PNG files are checked for a malformed palette before decoding: the PNG decoder panics on one, which would
//! abort the app.

use std::io::Cursor;

use image::{DynamicImage, GrayImage, ImageDecoder, ImageError, ImageReader, Limits};
use qrcode::{EcLevel, QrCode};
use zeroize::{Zeroize, Zeroizing};

/// Widest or tallest image that is decoded.
const MAX_IMAGE_SIDE: u32 = 10_000;
/// Most pixels an image may have: 40 megapixels, as large screenshots and phone photos are.
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// Most bytes the decoded pixels may take: the largest image as 8-bit RGBA. A 16-bit image may have half as
/// many pixels (RGBA) or more (grey); it is turned into 8-bit grey right after decoding.
const MAX_DECODED_BYTES: u64 = MAX_IMAGE_PIXELS * 4;
/// Most pixels the detector searches at once; larger pictures are reduced to this first.
const MAX_SCAN_PIXELS: u64 = 16_000_000;
/// Longest side of the reduced copy a large picture is searched in first.
const SCAN_SIDE: u32 = 1600;
/// Smallest side of a drawn code, in SVG units.
const SVG_MIN_SIDE: u32 = 256;

/// Error correction of a drawn code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrEcc {
    /// About 7% recoverable: the most data per code (transfer codes).
    Low,
    /// About 15% recoverable (single links).
    Medium,
}

/// Why a code could not be read or drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QrError {
    /// The bytes are not a PNG, JPEG or WebP image.
    #[error("this is not a supported image")]
    NotAnImage,
    /// The image is too large to decode safely.
    #[error("the image is too large")]
    TooLarge,
    /// The text does not fit in one QR code.
    #[error("the text is too long for one QR code")]
    TooLong,
}

/// Every QR code in an image, top to bottom, left to right.
///
/// # Errors
///
/// Returns [`QrError::NotAnImage`] or [`QrError::TooLarge`].
pub fn decode_qr_image(bytes: &[u8]) -> Result<Vec<Zeroizing<String>>, QrError> {
    let luma = decode_luma(bytes)?;
    let found = scan_picture(&luma);
    luma.into_raw().zeroize();
    Ok(found)
}

/// The image in grey, after checking from its header that it is small enough to decode. Every intermediate
/// copy of the pixels is wiped.
fn decode_luma(bytes: &[u8]) -> Result<GrayImage, QrError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| QrError::NotAnImage)?;
    if reader.format().is_none() || !png_check::palette_is_sound(bytes) {
        return Err(QrError::NotAnImage);
    }
    reader.limits(decode_limits());
    let decoder = reader.into_decoder().map_err(|error| image_error(&error))?;
    let (width, height) = decoder.dimensions();
    if !fits(width, height, decoder.total_bytes()) {
        return Err(QrError::TooLarge);
    }
    let image = DynamicImage::from_decoder(decoder).map_err(|error| image_error(&error))?;
    let luma = image.to_luma8();
    wipe(image);
    Ok(luma)
}

/// The decoder's own limits, a second line of defence behind [`fits`].
fn decode_limits() -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits
}

/// Whether an image of this size, whose pixels take `decoded_bytes`, may be decoded.
fn fits(width: u32, height: u32, decoded_bytes: u64) -> bool {
    width <= MAX_IMAGE_SIDE
        && height <= MAX_IMAGE_SIDE
        && u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS
        && decoded_bytes <= MAX_DECODED_BYTES
}

fn image_error(error: &ImageError) -> QrError {
    match error {
        ImageError::Limits(_) => QrError::TooLarge,
        _ => QrError::NotAnImage,
    }
}

/// Wipes decoded pixels, whatever their sample type.
fn wipe(image: DynamicImage) {
    match image {
        DynamicImage::ImageLuma8(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageLumaA8(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgb8(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgba8(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageLuma16(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageLumaA16(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgb16(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgba16(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgb32F(pixels) => pixels.into_raw().zeroize(),
        DynamicImage::ImageRgba32F(pixels) => pixels.into_raw().zeroize(),
        _ => {}
    }
}

/// Every code in a grey picture: a large one is searched at a reduced size first.
fn scan_picture(luma: &GrayImage) -> Vec<Zeroizing<String>> {
    let (width, height) = luma.dimensions();
    if let Some((small_width, small_height)) = scan_size(width, height) {
        let small = image::imageops::thumbnail(luma, small_width, small_height);
        let (found, unreadable) = scan(small_width, small_height, small.as_raw());
        small.into_raw().zeroize();
        if !found.is_empty() && unreadable == 0 {
            return found;
        }
    }
    let Some((scan_width, scan_height)) = full_scan_size(width, height) else {
        return decode_qr_luma(width, height, luma.as_raw());
    };
    let reduced = image::imageops::thumbnail(luma, scan_width, scan_height);
    let found = decode_qr_luma(scan_width, scan_height, reduced.as_raw());
    reduced.into_raw().zeroize();
    found
}

/// The size to search a picture at when the first, reduced search found nothing readable: the full size, or
/// `None`, unless the picture has more than [`MAX_SCAN_PIXELS`].
fn full_scan_size(width: u32, height: u32) -> Option<(u32, u32)> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels <= MAX_SCAN_PIXELS {
        return None;
    }
    let (target, actual) = (MAX_SCAN_PIXELS.isqrt(), pixels.isqrt());
    let reduced = |side: u32| {
        let scaled = u64::from(side) * target / actual;
        u32::try_from(scaled).unwrap_or(side).max(1)
    };
    Some((reduced(width), reduced(height)))
}

/// The size of the reduced copy to search first, or `None` when the picture is small enough already.
fn scan_size(width: u32, height: u32) -> Option<(u32, u32)> {
    let longest = width.max(height);
    if longest <= SCAN_SIDE {
        return None;
    }
    let reduced = |side: u32| {
        let scaled = u64::from(side) * u64::from(SCAN_SIDE) / u64::from(longest);
        u32::try_from(scaled).unwrap_or(SCAN_SIDE).max(1)
    };
    Some((reduced(width), reduced(height)))
}

/// Every QR code in a grey-scale frame (one byte per pixel, row by row), for example from a camera or a screen
/// capture. A frame whose size does not match yields nothing.
#[must_use]
pub fn decode_qr_luma(width: u32, height: u32, luma: &[u8]) -> Vec<Zeroizing<String>> {
    scan(width, height, luma).0
}

/// The codes read from a frame, and how many codes were found but could not be read.
fn scan(width: u32, height: u32, luma: &[u8]) -> (Vec<Zeroizing<String>>, usize) {
    let (Ok(w), Ok(h)) = (usize::try_from(width), usize::try_from(height)) else {
        return (Vec::new(), 0);
    };
    if w.checked_mul(h) != Some(luma.len()) {
        return (Vec::new(), 0);
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    let mut grids = prepared.detect_grids();
    grids.sort_by_key(|grid| {
        let top_left = grid
            .bounds
            .iter()
            .fold((i32::MAX, i32::MAX), |(x, y), p| (x.min(p.x), y.min(p.y)));
        (top_left.1, top_left.0)
    });
    let found: Vec<Zeroizing<String>> = grids
        .iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, text)| Zeroizing::new(text)))
        .collect();
    let unreadable = grids.len() - found.len();
    (found, unreadable)
}

/// Draws `text` as an SVG QR code with a quiet zone. The SVG holds the code's modules only, so it is as secret as
/// the text and is wiped when dropped.
///
/// # Errors
///
/// Returns [`QrError::TooLong`] when the text does not fit in one code.
pub fn qr_svg(text: &str, ecc: QrEcc) -> Result<Zeroizing<String>, QrError> {
    let level = match ecc {
        QrEcc::Low => EcLevel::L,
        QrEcc::Medium => EcLevel::M,
    };
    let code = QrCode::with_error_correction_level(text.as_bytes(), level)
        .map_err(|_| QrError::TooLong)?;
    Ok(Zeroizing::new(
        code.render::<qrcode::render::svg::Color<'_>>()
            .min_dimensions(SVG_MIN_SIDE, SVG_MIN_SIDE)
            .quiet_zone(true)
            .build(),
    ))
}

mod png_check;

#[cfg(test)]
pub(crate) mod tests;
