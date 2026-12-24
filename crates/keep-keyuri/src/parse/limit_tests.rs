//! Size limits on what a link may hold: they keep a hostile paste or QR code from costing much time or memory.

use keep_passcode::{MAX_SECRET_BYTES, base32};

use super::{MAX_LINK_BYTES, MAX_LINK_PARAMS, MAX_NAME_BYTES, parse_key_uri, parse_secret};
use crate::{KeyUriFault, KeyUriNote, write_key_uri};

fn link_with_secret_of(len: usize) -> String {
    format!(
        "otpauth://totp/Demo:alex?secret={}",
        base32::encode(&vec![7; len]).as_str()
    )
}

fn out_of_range(name: &'static str, value: &str) -> KeyUriFault {
    KeyUriFault::ParamOutOfRange {
        name,
        value: value.to_owned(),
    }
}

#[test]
fn a_secret_as_long_as_the_limit_is_read() {
    let parsed = parse_key_uri(&link_with_secret_of(MAX_SECRET_BYTES)).unwrap();

    assert_eq!(parsed.uri.secret.expose().len(), MAX_SECRET_BYTES);
}

#[test]
fn a_secret_longer_than_the_limit_is_refused_by_its_length_only() {
    let len = MAX_SECRET_BYTES + 1;

    let fault = parse_key_uri(&link_with_secret_of(len)).unwrap_err();

    assert_eq!(fault, out_of_range("secret", &format!("{len} bytes")));
}

#[test]
fn a_typed_secret_longer_than_the_limit_is_refused() {
    let typed = base32::encode(&[7; MAX_SECRET_BYTES + 1]);

    assert!(matches!(
        parse_secret(&typed),
        Err(KeyUriFault::ParamOutOfRange { name: "secret", .. })
    ));
    assert!(parse_secret(&base32::encode(&[7; 20])).is_ok());
}

#[test]
fn a_text_longer_than_a_link_can_be_is_refused_before_it_is_read() {
    let mut text = link_with_secret_of(20);
    text.push_str(&"&x=1".repeat(MAX_LINK_BYTES));

    let fault = parse_key_uri(&text).unwrap_err();

    assert_eq!(
        fault,
        out_of_range("link", &format!("{} bytes", text.len()))
    );
}

#[test]
fn a_link_with_more_parameters_than_allowed_is_refused() {
    let base = link_with_secret_of(20);
    let at_limit = format!("{base}{}", "&x=1".repeat(MAX_LINK_PARAMS - 1));
    let over = format!("{at_limit}&x=1");

    assert!(parse_key_uri(&at_limit).is_ok());
    assert_eq!(
        parse_key_uri(&over).unwrap_err(),
        out_of_range("parameters", &(MAX_LINK_PARAMS + 1).to_string())
    );
}

#[test]
fn each_repeated_parameter_is_noted_once_in_the_order_seen() {
    let link = format!(
        "{}&b=1&a=1&B=2&a=2&b=3&issuer=Demo",
        link_with_secret_of(20)
    );

    let notes = parse_key_uri(&link).unwrap().notes;

    assert_eq!(
        notes,
        [
            KeyUriNote::DuplicateParam {
                name: "b".to_owned()
            },
            KeyUriNote::DuplicateParam {
                name: "a".to_owned()
            },
        ]
    );
}

#[test]
fn the_link_is_found_in_any_case_after_other_text() {
    let parsed = parse_key_uri(&format!(
        "Scan this: OtPaUtH://TOTP/Demo:alex?SECRET={}",
        base32::encode(&[7; 20]).as_str()
    ))
    .unwrap();

    assert_eq!(parsed.uri.account, "alex");
}

/// A link whose names are `len` bytes of a character that is written percent-encoded (three bytes per byte).
fn link_with_names_of(len: usize) -> String {
    let name = "!".repeat(len);
    format!(
        "otpauth://totp/{name}?secret={}&issuer={name}",
        base32::encode(&[7; MAX_SECRET_BYTES]).as_str()
    )
}

/// Found by fuzzing: a link under the length limit whose names, written back percent-encoded, made a link over
/// it, so an account that imported could not be exported and imported again.
#[test]
fn every_link_that_parses_writes_a_link_that_parses_back() {
    let parsed = parse_key_uri(&link_with_names_of(MAX_NAME_BYTES)).unwrap();

    let written = write_key_uri(&parsed.uri);
    let again = parse_key_uri(&written).unwrap();

    assert!(written.len() <= MAX_LINK_BYTES, "{}", written.len());
    assert_eq!(again.uri, parsed.uri);
}

#[test]
fn the_longest_names_of_any_characters_write_back_under_the_limit() {
    // Four-byte characters, 256 of them, are the longest names an entry can have.
    let name = "\u{1f511}".repeat(MAX_NAME_BYTES / 4);
    let uri = crate::KeyUri {
        issuer: name.clone(),
        account: name,
        ..parse_key_uri(&link_with_names_of(1)).unwrap().uri
    };

    let written = write_key_uri(&uri);

    assert!(written.len() <= MAX_LINK_BYTES, "{}", written.len());
    assert_eq!(parse_key_uri(&written).unwrap().uri, uri);
}

#[test]
fn a_name_longer_than_allowed_is_refused_by_its_length_only() {
    let len = MAX_NAME_BYTES + 1;

    assert_eq!(
        parse_key_uri(&link_with_names_of(len)).unwrap_err(),
        out_of_range("issuer", &format!("{len} bytes"))
    );
    let account_only = format!(
        "otpauth://totp/{}?secret={}",
        "!".repeat(len),
        base32::encode(&[7; 20]).as_str()
    );
    assert_eq!(
        parse_key_uri(&account_only).unwrap_err(),
        out_of_range("account", &format!("{len} bytes"))
    );
}
