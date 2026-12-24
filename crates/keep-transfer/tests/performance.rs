//! Reading a QR code from a large photo or screenshot, and previewing a large import. Measured on release builds
//! only (`cargo test --release`); debug builds are not representative.
#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    reason = "a test harness that reports its timings"
)]

use std::io::Cursor;
use std::time::{Duration, Instant};

use image::{GrayImage, ImageFormat, Luma};
use keep_passcode::{CodeSpec, SecretKey};
use keep_transfer::import::{Candidate, MAX_IMPORT_CANDIDATES, Origin, preview};
use keep_transfer::qr::decode_qr_image;
use keep_vault::edit::{NewEntry, add_entry};
use keep_vault::{DeviceTag, EntryId, Extra, Hlc, VaultDoc};
use qrcode::{Color, QrCode};

const LINK: &str =
    "otpauth://totp/Example%20Cloud:alex?secret=JBSWY3DPEHPK3PXP&issuer=Example%20Cloud";
/// A 12-megapixel photo, as phone cameras take them.
const PHOTO_WIDTH: u32 = 4000;
const PHOTO_HEIGHT: u32 = 3000;
/// Pixels per module of the code in the photo: it fills about a third of the picture.
const PHOTO_SCALE: u32 = 30;
/// The import waits on this; it must not feel stuck.
const BUDGET: Duration = Duration::from_secs(1);
const RUNS: usize = 3;

/// A grey photo with `text` as a QR code in its middle.
fn photo(text: &str) -> Vec<u8> {
    let code = QrCode::new(text.as_bytes()).unwrap();
    let width = u32::try_from(code.width()).unwrap();
    let side = width * PHOTO_SCALE;
    let (left, top) = ((PHOTO_WIDTH - side) / 2, (PHOTO_HEIGHT - side) / 2);
    let mut canvas = GrayImage::from_pixel(PHOTO_WIDTH, PHOTO_HEIGHT, Luma([230]));
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color != Color::Dark {
            continue;
        }
        let i = u32::try_from(i).unwrap();
        let (mx, my) = (i % width, i / width);
        for dy in 0..PHOTO_SCALE {
            for dx in 0..PHOTO_SCALE {
                canvas.put_pixel(
                    left + mx * PHOTO_SCALE + dx,
                    top + my * PHOTO_SCALE + dy,
                    Luma([20]),
                );
            }
        }
    }
    let mut bytes = Vec::new();
    canvas
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    bytes
}

#[cfg_attr(
    debug_assertions,
    ignore = "timing is only meaningful in release builds"
)]
#[test]
fn reads_a_code_from_a_12_megapixel_photo_within_a_second() {
    let bytes = photo(LINK);
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            let found = decode_qr_image(&bytes).unwrap();
            let took = start.elapsed();
            assert_eq!(found.len(), 1);
            assert_eq!(*found[0], LINK);
            took
        })
        .collect();
    times.sort();
    let took = times[RUNS / 2];

    println!("12 MP photo: {took:?}");
    assert!(took <= BUDGET, "took {took:?}");
}

/// Entries in the vault an import is previewed against.
const VAULT_ENTRIES: usize = 1000;
/// Previewing the largest import must stay well under a second: it used to compare every candidate with every
/// entry and every earlier candidate.
const PREVIEW_BUDGET: Duration = Duration::from_millis(250);

fn secret(n: usize) -> SecretKey {
    let n = u32::try_from(n).unwrap();
    SecretKey::from_bytes([n.to_be_bytes(), [7; 4]].concat().repeat(3)).unwrap()
}

fn vault(entries: usize) -> VaultDoc {
    let blank = VaultDoc {
        vault_id: [0; 16],
        entries: vec![],
        tombstones: vec![],
        group: None,
        device: None,
        clock: Hlc {
            wall_ms: 0,
            logical: 0,
            device: DeviceTag([0; 8]),
        },
        device_tag: DeviceTag([1; 8]),
        extra: Extra::new(),
    };
    let new = NewEntry {
        title: "Example Cloud".to_owned(),
        issuer: "Example Cloud".to_owned(),
        account: "alex@example.com".to_owned(),
        secret: secret(0),
        spec: CodeSpec::default(),
        counter: 0,
        note: String::new(),
        tags: Vec::new(),
        keep_duplicate: false,
    };
    let mut doc = add_entry(&blank, new, 1).unwrap().0;
    let template = doc.entries[0].clone();
    doc.entries = (0..entries)
        .map(|n| {
            let mut entry = template.clone();
            entry.id = EntryId([u8::try_from(n % 256).unwrap(); 16]);
            entry.title.value = format!("Example Cloud {n}");
            entry.key.value.secret = secret(n);
            entry
        })
        .collect();
    doc
}

fn candidates(count: usize) -> Vec<Candidate> {
    (0..count)
        .map(|n| Candidate {
            title: format!("Demo Git {n}"),
            issuer: "Demo Git".to_owned(),
            account: format!("demo{n}@example.com"),
            // Every tenth one is already in the vault; the rest are new.
            secret: secret(if n % 10 == 0 {
                n % VAULT_ENTRIES
            } else {
                n + VAULT_ENTRIES
            }),
            spec: CodeSpec::default(),
            counter: 0,
            note: String::new(),
            tags: Vec::new(),
            origin: Origin::Item(n),
        })
        .collect()
}

#[cfg_attr(
    debug_assertions,
    ignore = "timing is only meaningful in release builds"
)]
#[test]
fn previews_the_largest_import_against_a_large_vault_quickly() {
    let doc = vault(VAULT_ENTRIES);
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let input = candidates(MAX_IMPORT_CANDIDATES);
            let start = Instant::now();
            let p = preview(input, &doc);
            let took = start.elapsed();
            assert_eq!(p.duplicates.len(), MAX_IMPORT_CANDIDATES / 10);
            took
        })
        .collect();
    times.sort();
    let took = times[RUNS / 2];

    println!("preview of {MAX_IMPORT_CANDIDATES} accounts: {took:?}");
    assert!(took <= PREVIEW_BUDGET, "took {took:?}");
}
