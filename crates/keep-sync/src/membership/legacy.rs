//! Membership in the old, timestamp-ordered format, kept only to show groups made by earlier versions.
//!
//! The rules run over the events in one total order — by timestamp, then author, then content. Timestamps are
//! chosen by each event's author, so a device could sign an event dated before its own removal, or a self-join
//! dated before the group existed. Such a group therefore neither syncs nor changes; its devices pair again.

use std::collections::BTreeMap;

use keep_vault::{Hlc, MemberEvent, MemberKind, encode_member_kind};

use super::event::{is_causal, verify_event};
use super::{Member, Membership};
use crate::channel::hello::is_valid_lan_name;

/// Orders events totally: time, author, content, signature.
type SortKey = (Hlc, keep_vault::DeviceId, Vec<u8>, [u8; 64]);

fn sort_key(event: &MemberEvent) -> SortKey {
    (
        event.stamp,
        event.author,
        encode_member_kind(&event.kind),
        event.signature,
    )
}

/// The union of our old-format events and theirs, in canonical order. Each of theirs that is new here is
/// checked, and dropped when its signature or certificate is invalid; causal events are dropped too.
pub(super) fn merge(
    group_id: &[u8; 16],
    ours: &[MemberEvent],
    theirs: &[MemberEvent],
) -> Vec<MemberEvent> {
    let mut merged: BTreeMap<SortKey, MemberEvent> = ours
        .iter()
        .filter(|e| !is_causal(e))
        .map(|e| (sort_key(e), e.clone()))
        .collect();
    for event in theirs.iter().filter(|e| !is_causal(e)) {
        let key = sort_key(event);
        if merged.contains_key(&key) {
            continue;
        }
        if !verify_event(group_id, event) {
            tracing::warn!("dropped a membership event with an invalid signature");
            continue;
        }
        merged.insert(key, event.clone());
    }
    merged.into_values().collect()
}

/// The members by the old rules.
pub(super) fn membership(events: &[MemberEvent]) -> Membership {
    let mut events: Vec<(SortKey, &MemberEvent)> = events
        .iter()
        .filter(|e| !is_causal(e))
        .map(|e| (sort_key(e), e))
        .collect();
    events.sort_by(|a, b| a.0.cmp(&b.0));
    let mut state = Membership::default();
    for (_, event) in &events {
        apply(&mut state, event);
    }
    // Names last: a new device signs its name with its own clock, which may sort before the join another
    // device stamped. Only current members' names count; the latest in the order wins.
    for (_, event) in &events {
        if let MemberKind::Rename { device, lan_name } = &event.kind
            && *device == event.author
            && is_valid_lan_name(lan_name)
            && let Some(member) = state.members.get_mut(device)
        {
            member.lan_name = Some(lan_name.clone());
        }
    }
    let removed = state.removed.clone();
    for member in state.members.values_mut() {
        member.added_by_removed = removed.contains(&member.added_by);
    }
    state
}

fn apply(state: &mut Membership, event: &MemberEvent) {
    let author_is_member = state.is_member(event.author);
    match &event.kind {
        MemberKind::Join {
            device,
            dx_public,
            dx_cert,
            platform,
        } => {
            let founding = state.founder.is_none() && *device == event.author;
            if (founding || author_is_member)
                && !state.is_removed(*device)
                && !state.is_member(*device)
            {
                if founding {
                    state.founder = Some(*device);
                }
                state.members.insert(
                    *device,
                    Member {
                        device: *device,
                        dx_public: *dx_public,
                        dx_cert: *dx_cert,
                        platform: *platform,
                        lan_name: None,
                        added_by: event.author,
                        added_by_removed: false,
                        joined_at: event.stamp,
                    },
                );
            }
        }
        MemberKind::Remove { device } => {
            if author_is_member {
                if state.members.remove(device).is_some() {
                    state.former.insert(*device);
                }
                state.removed.insert(*device);
            }
        }
        MemberKind::Rename { .. } | MemberKind::Other { .. } => {}
    }
}
