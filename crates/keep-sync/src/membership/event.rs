//! Signing, naming and checking membership events.
//!
//! An event in the causal format names the events its author had seen (its parents) by their ids, and its
//! signature covers them, so no one can later claim an event was signed earlier or later than it was. The first
//! event of a group names the group's root marker as its only parent. Events in the old format have no
//! parents and are only read to migrate a group.

use keep_vault::{DeviceId, Hlc, MemberEvent, MemberKind, encode_member_kind};

use crate::identity::{DeviceIdentity, verify, verify_dx_cert};

/// Domain separation for signatures in the old, timestamp-ordered format.
const LEGACY_CONTEXT: &[u8] = b"otpkeep member v1";
/// Domain separation for signatures in the causal format.
const CAUSAL_CONTEXT: &[u8] = b"otpkeep member v2";
/// Domain separation for event ids.
const ID_CONTEXT: &str = "otpkeep member id v2";
/// Domain separation for the root marker.
const ROOT_CONTEXT: &str = "otpkeep group root v2";
/// Domain separation for a group id bound to its founder.
const BOUND_GROUP_CONTEXT: &str = "otpkeep group v2";

/// The most parents an event may name.
pub const MAX_PARENTS: usize = 256;

/// An event's id: a hash of everything its signature covers.
pub type EventId = [u8; 32];

/// The parent a group's first event names: it stands for the group itself.
#[must_use]
pub fn root_marker(group_id: &[u8; 16]) -> EventId {
    *blake3::Hasher::new_derive_key(ROOT_CONTEXT)
        .update(group_id)
        .finalize()
        .as_bytes()
}

/// The group id a founder creates a new group with, from its key and the group's secret `tag_key`. Binding the
/// id to the founder's key means no other device can ever found a group with this id; the secret means no one
/// outside the group can tell which group a device's id or certificate belongs to.
#[must_use]
pub fn bound_group_id(founder: DeviceId, tag_key: &[u8; 32]) -> [u8; 16] {
    let hash = blake3::Hasher::new_derive_key(BOUND_GROUP_CONTEXT)
        .update(&founder.0)
        .update(tag_key)
        .finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&hash.as_bytes()[..16]);
    id
}

/// Whether the event is in the causal format.
#[must_use]
pub fn is_causal(event: &MemberEvent) -> bool {
    !event.parents.is_empty()
}

/// Whether the event is a root of `group_id`: its author joins itself and names only the root marker.
#[must_use]
pub fn is_root(group_id: &[u8; 16], event: &MemberEvent) -> bool {
    event.parents.len() == 1
        && event.parents[0] == root_marker(group_id)
        && matches!(&event.kind, MemberKind::Join { device, .. } if *device == event.author)
}

/// Signs an event in the old, timestamp-ordered format. Only for reading and testing old groups: new events
/// are signed with [`sign_causal`].
#[must_use]
pub fn sign_event(
    author: &DeviceIdentity,
    group_id: &[u8; 16],
    kind: MemberKind,
    stamp: Hlc,
) -> MemberEvent {
    let signature = author.sign(&legacy_message(group_id, author.device_id(), &kind, stamp));
    MemberEvent {
        kind,
        author: author.device_id(),
        stamp,
        parents: Vec::new(),
        signature,
    }
}

/// Signs a causal event after `parents`, which are sorted and deduplicated first and never truncated; callers
/// keep them within [`MAX_PARENTS`] (see `membership::parents_for`).
#[must_use]
pub fn sign_causal(
    author: &DeviceIdentity,
    group_id: &[u8; 16],
    kind: MemberKind,
    stamp: Hlc,
    parents: &[EventId],
) -> MemberEvent {
    let mut parents = parents.to_vec();
    parents.sort_unstable();
    parents.dedup();
    let message = causal_message(group_id, author.device_id(), &kind, stamp, &parents);
    MemberEvent {
        signature: author.sign(&message),
        kind,
        author: author.device_id(),
        stamp,
        parents,
    }
}

/// The event's id. Two events with the same id say the same thing, signed by the same author.
#[must_use]
pub fn event_id(group_id: &[u8; 16], event: &MemberEvent) -> EventId {
    let message = if is_causal(event) {
        causal_message(
            group_id,
            event.author,
            &event.kind,
            event.stamp,
            &event.parents,
        )
    } else {
        legacy_message(group_id, event.author, &event.kind, event.stamp)
    };
    *blake3::Hasher::new_derive_key(ID_CONTEXT)
        .update(&message)
        .finalize()
        .as_bytes()
}

/// Whether the event is signed by its author for this group, a causal event's parents are in canonical order
/// and not too many, and a join's certificate is valid.
#[must_use]
pub fn verify_event(group_id: &[u8; 16], event: &MemberEvent) -> bool {
    let message = if is_causal(event) {
        let canonical = event.parents.windows(2).all(|pair| pair[0] < pair[1]);
        if event.parents.len() > MAX_PARENTS || !canonical {
            return false;
        }
        causal_message(
            group_id,
            event.author,
            &event.kind,
            event.stamp,
            &event.parents,
        )
    } else {
        legacy_message(group_id, event.author, &event.kind, event.stamp)
    };
    if !verify(event.author, &message, &event.signature) {
        return false;
    }
    match &event.kind {
        MemberKind::Join {
            device,
            dx_public,
            dx_cert,
            ..
        } => verify_dx_cert(*device, group_id, dx_public, dx_cert),
        _ => true,
    }
}

/// What an old-format signature covers: context, group, author, time and the canonical CBOR of the kind.
fn legacy_message(group_id: &[u8; 16], author: DeviceId, kind: &MemberKind, stamp: Hlc) -> Vec<u8> {
    [
        LEGACY_CONTEXT,
        group_id,
        &author.0,
        &stamp.wall_ms.to_be_bytes(),
        &stamp.logical.to_be_bytes(),
        &stamp.device.0,
        &encode_member_kind(kind),
    ]
    .concat()
}

/// What a causal signature covers: the same as the old format plus the parents, under its own context.
fn causal_message(
    group_id: &[u8; 16],
    author: DeviceId,
    kind: &MemberKind,
    stamp: Hlc,
    parents: &[EventId],
) -> Vec<u8> {
    let count = u32::try_from(parents.len()).unwrap_or(u32::MAX);
    [
        CAUSAL_CONTEXT,
        group_id,
        &author.0,
        &stamp.wall_ms.to_be_bytes(),
        &stamp.logical.to_be_bytes(),
        &stamp.device.0,
        &count.to_be_bytes(),
        &parents.concat(),
        &encode_member_kind(kind),
    ]
    .concat()
}
