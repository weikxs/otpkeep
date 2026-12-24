//! The data-phase messages of a session, carried in [`crate::channel::message::Message::Data`].
//!
//! Partial states travel as vault documents (the vault's own encoding, so fields from newer versions survive):
//! membership events in one, entries and tombstones in batches.

use ciborium::Value;
use keep_vault::{
    DeviceTag, Entry, EntryId, Extra, Hlc, SyncGroup, Tombstone, VaultDoc, decode_vault,
    encode_vault,
};
use zeroize::{Zeroize, Zeroizing};

const KEY_KIND: u64 = 0;
const KEY_BODY: u64 = 1;
const KIND_EVENTS: u64 = 1;
const KIND_SUMMARY: u64 = 2;
const KIND_ENTRIES: u64 = 3;
const KIND_DONE: u64 = 4;
const KIND_DIGEST: u64 = 5;
const KIND_CERTIFICATE: u64 = 6;
const SUMMARY_ITEM: usize = 16 + 32;
/// Bytes a message needs besides its body: the map header, two keys, the kind and the body's length prefix.
const ENVELOPE: usize = 16;

/// One data-phase message.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// The sender's group: membership events and presence.
    Events(VaultDoc),
    /// A hash of each of the sender's entries.
    Summary(Vec<(EntryId, [u8; 32])>),
    /// Entries the receiver lacks or holds differently, and tombstones.
    Entries(VaultDoc),
    /// No more entries in this step.
    Done,
    /// The sender's state digest.
    Digest([u8; 32]),
    /// Pairing: the joiner's certificate for its exchange key, made once it knows the group.
    Certificate([u8; 64]),
}

impl Data {
    /// The bytes to send.
    #[must_use]
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        let int = |n: u64| Value::Integer(n.into());
        let (kind, body) = match self {
            Self::Events(doc) => (KIND_EVENTS, Some(Value::Bytes(owned(encode_vault(doc))))),
            Self::Summary(items) => {
                let mut flat = Vec::with_capacity(items.len() * SUMMARY_ITEM);
                for (id, hash) in items {
                    flat.extend_from_slice(&id.0);
                    flat.extend_from_slice(hash);
                }
                (KIND_SUMMARY, Some(Value::Bytes(flat)))
            }
            Self::Entries(doc) => (KIND_ENTRIES, Some(Value::Bytes(owned(encode_vault(doc))))),
            Self::Done => (KIND_DONE, None),
            Self::Digest(digest) => (KIND_DIGEST, Some(Value::Bytes(digest.to_vec()))),
            Self::Certificate(cert) => (KIND_CERTIFICATE, Some(Value::Bytes(cert.to_vec()))),
        };
        let mut pairs = vec![(int(KEY_KIND), int(kind))];
        pairs.extend(body.map(|b| (int(KEY_BODY), b)));
        let body_len = pairs.iter().map(|(_, v)| match v {
            Value::Bytes(b) => b.len(),
            _ => 0,
        });
        // The map, two small keys, a kind and the body's length prefix fit in this much.
        let capacity = body_len.sum::<usize>() + ENVELOPE;
        let value = Wiped(Value::Map(pairs));
        // Reserved up front, so the encoding never moves and leaves no copy behind.
        let mut bytes = Zeroizing::new(Vec::with_capacity(capacity));
        // Serializing an in-memory value into a Vec cannot fail.
        let _ = ciborium::ser::into_writer(&value.0, &mut *bytes);
        bytes
    }

    /// Reads a message; `None` for anything malformed. The decoded bytes are wiped before they are dropped.
    #[must_use]
    pub fn decode(input: &[u8]) -> Option<Self> {
        let mut value = Wiped(ciborium::de::from_reader(input).ok()?);
        let Value::Map(pairs) = &mut value.0 else {
            return None;
        };
        let kind = match pairs
            .iter()
            .find(|(k, _)| *k == Value::Integer(KEY_KIND.into()))
        {
            Some((_, Value::Integer(kind))) => u64::try_from(*kind).ok()?,
            _ => return None,
        };
        // Moved out, not copied: the only copy of the body is the one wiped on drop.
        let mut body = || match pairs
            .iter_mut()
            .find(|(k, _)| *k == Value::Integer(KEY_BODY.into()))
        {
            Some((_, Value::Bytes(bytes))) => Some(Zeroizing::new(std::mem::take(bytes))),
            _ => None,
        };
        match kind {
            KIND_EVENTS => Some(Self::Events(decode_vault(&body()?).ok()?)),
            KIND_SUMMARY => {
                let flat = body()?;
                if flat.len() % SUMMARY_ITEM != 0 {
                    return None;
                }
                let items = flat
                    .chunks(SUMMARY_ITEM)
                    .map(|item| {
                        let id: [u8; 16] = item[..16].try_into().ok()?;
                        let hash: [u8; 32] = item[16..].try_into().ok()?;
                        Some((EntryId(id), hash))
                    })
                    .collect::<Option<_>>()?;
                Some(Self::Summary(items))
            }
            KIND_ENTRIES => Some(Self::Entries(decode_vault(&body()?).ok()?)),
            KIND_DONE => Some(Self::Done),
            KIND_DIGEST => Some(Self::Digest(body()?.as_slice().try_into().ok()?)),
            KIND_CERTIFICATE => Some(Self::Certificate(body()?.as_slice().try_into().ok()?)),
            _ => None,
        }
    }
}

/// The bytes, moved out of their wiping wrapper rather than copied; the caller wipes them (here: [`Wiped`]).
fn owned(mut bytes: Zeroizing<Vec<u8>>) -> Vec<u8> {
    std::mem::take(&mut *bytes)
}

/// A CBOR value whose byte and text strings are wiped when it is dropped.
struct Wiped(Value);

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(value: &mut Value) {
    match value {
        Value::Bytes(bytes) => bytes.zeroize(),
        Value::Text(text) => text.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe),
        Value::Map(pairs) => {
            for (key, item) in pairs {
                wipe(key);
                wipe(item);
            }
        }
        Value::Tag(_, inner) => wipe(inner),
        _ => {}
    }
}

/// A document holding only what is sent: no vault id, device keys or local fields.
#[must_use]
pub fn partial(
    entries: Vec<Entry>,
    tombstones: Vec<Tombstone>,
    group: Option<SyncGroup>,
    clock: Hlc,
) -> VaultDoc {
    VaultDoc {
        vault_id: [0; 16],
        entries,
        tombstones,
        group,
        device: None,
        clock,
        device_tag: DeviceTag([0; 8]),
        extra: Extra::new(),
    }
}

#[cfg(test)]
mod tests;
