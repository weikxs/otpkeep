use ciborium::Value;

use super::{Data, ENVELOPE, wipe};

#[test]
fn every_message_kind_reads_back_as_written() {
    let messages = [
        Data::Summary(vec![(keep_vault::EntryId([7; 16]), [9; 32])]),
        Data::Done,
        Data::Digest([3; 32]),
        Data::Certificate([5; 64]),
    ];

    for message in messages {
        assert_eq!(Data::decode(&message.encode()), Some(message));
    }
}

#[test]
fn malformed_messages_are_refused() {
    assert_eq!(Data::decode(b""), None);
    assert_eq!(Data::decode(&[0xa1, 0x00, 0x63]), None);
    let digest = Data::Digest([3; 32]).encode();
    assert_eq!(Data::decode(&digest[..digest.len() - 1]), None);
}

#[test]
fn wiping_a_decoded_value_clears_every_string_inside_it() {
    let mut value = Value::Map(vec![(
        Value::Integer(1.into()),
        Value::Array(vec![
            Value::Bytes(vec![0x5a; 16]),
            Value::Tag(24, Box::new(Value::Text("JBSWY3DPEHPK3PXP".to_owned()))),
        ]),
    )]);

    wipe(&mut value);

    let Value::Map(pairs) = &value else {
        unreachable!()
    };
    let Value::Array(items) = &pairs[0].1 else {
        unreachable!()
    };
    assert_eq!(items[0], Value::Bytes(Vec::new()));
    assert_eq!(
        items[1],
        Value::Tag(24, Box::new(Value::Text(String::new())))
    );
}

#[test]
fn a_message_is_encoded_into_a_buffer_reserved_for_it() {
    for message in [Data::Digest([3; 32]), Data::Certificate([5; 64])] {
        let bytes = message.encode();

        // A buffer that grew while encoding would have moved, leaving copies behind, and would be about
        // twice as large as needed.
        assert!(
            bytes.capacity() - bytes.len() <= ENVELOPE,
            "{} of {}",
            bytes.len(),
            bytes.capacity()
        );
    }
}
