use super::{MAX_SECRET_BYTES, SHORT_SECRET_BYTES, SecretError, SecretKey};

fn key(bytes: &[u8]) -> SecretKey {
    SecretKey::from_bytes(bytes.to_vec()).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn an_empty_secret_is_rejected() {
    assert_eq!(
        SecretKey::from_bytes(Vec::new()).err(),
        Some(SecretError::Empty)
    );
}

#[test]
fn a_secret_keeps_its_bytes() {
    assert_eq!(
        key(b"12345678901234567890").expose(),
        b"12345678901234567890"
    );
}

#[test]
fn secrets_shorter_than_ten_bytes_are_short() {
    assert!(key(&[7; SHORT_SECRET_BYTES - 1]).is_short());
    assert!(!key(&[7; SHORT_SECRET_BYTES]).is_short());
}

#[test]
fn debug_output_never_shows_the_secret() {
    let shown = format!("{:?}", key(b"ABCDEFGHIJ"));

    assert!(!shown.contains("ABCDEFGHIJ"), "{shown}");
    assert!(!shown.contains("65"), "{shown}"); // no byte values either
    assert!(shown.contains("redacted"), "{shown}");
}

#[test]
fn an_untrusted_secret_may_be_as_long_as_the_limit() {
    let secret = SecretKey::from_untrusted_bytes(vec![7; MAX_SECRET_BYTES]).unwrap();

    assert_eq!(secret.expose().len(), MAX_SECRET_BYTES);
}

#[test]
fn an_untrusted_secret_longer_than_the_limit_is_rejected() {
    assert_eq!(
        SecretKey::from_untrusted_bytes(vec![7; MAX_SECRET_BYTES + 1]).err(),
        Some(SecretError::TooLong)
    );
    assert_eq!(
        SecretKey::from_untrusted_bytes(Vec::new()).err(),
        Some(SecretError::Empty)
    );
}

#[test]
fn a_secret_from_the_vault_is_not_limited() {
    assert!(SecretKey::from_bytes(vec![7; MAX_SECRET_BYTES + 1]).is_ok());
}
