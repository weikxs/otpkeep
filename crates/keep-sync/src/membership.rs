//! Membership events and the member list (design/06-sync.md §1.2–1.3).
//!
//! Events merge as a set, and every device computes the members from the set with the same rules, so devices
//! that hold the same events agree. A group in the causal format (it has an anchor) follows the causal rules
//! (module `causal`): events name the events their authors had seen, and no timestamp decides anything. A
//! group made by an earlier version still has old-format events ordered by timestamp (module `legacy`). Those
//! timestamps were chosen by each event's author, so nothing built on them can be trusted: such a group is
//! shown as it was but neither syncs nor changes, and its devices pair again (`group::needs_repair`).

use std::collections::{BTreeMap, BTreeSet};

use keep_vault::{DeviceId, Hlc, MemberEvent, MemberKind, Platform, SyncGroup};

use crate::identity::DeviceIdentity;

mod causal;
mod event;
mod legacy;

pub use causal::{AUTHOR_EVENTS_MAX, MAX_GROUP_EVENTS};
pub use event::{
    EventId, MAX_PARENTS, bound_group_id, event_id, is_causal, is_root, root_marker, sign_causal,
    sign_event, verify_event,
};

/// The most devices a group may have (design/10-reference.md §2).
pub const MAX_GROUP_MEMBERS: usize = 16;

/// A device in the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Its identity.
    pub device: DeviceId,
    /// Its X25519 key for handshakes.
    pub dx_public: [u8; 32],
    /// Its signature binding `dx_public` to it and the group.
    pub dx_cert: [u8; 64],
    /// Its platform.
    pub platform: Platform,
    /// Its latest LAN name, if it has set one.
    pub lan_name: Option<String>,
    /// The member that added it; the founder added itself.
    pub added_by: DeviceId,
    /// The member that added it has since been removed: ask the user whether to keep it (08-security T13).
    pub added_by_removed: bool,
    /// When it was added.
    pub joined_at: Hlc,
}

/// Who is in the group, as computed from its events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Membership {
    /// The device that created the group.
    pub founder: Option<DeviceId>,
    /// Current members.
    pub members: BTreeMap<DeviceId, Member>,
    /// Devices removed for good.
    pub removed: BTreeSet<DeviceId>,
    /// Members that were later removed. In the causal format every removed device counts, since a group moved
    /// from the old format does not carry who among them had joined.
    pub former: BTreeSet<DeviceId>,
}

impl Membership {
    /// Whether `device` is a current member.
    #[must_use]
    pub fn is_member(&self, device: DeviceId) -> bool {
        self.members.contains_key(&device)
    }

    /// Whether `device` was removed.
    #[must_use]
    pub fn is_removed(&self, device: DeviceId) -> bool {
        self.removed.contains(&device)
    }

    /// The devices that must hold a tombstone before it may be cleared: every device that ever joined.
    ///
    /// Removed devices still count: a removed device may still hold the deleted entry and pass it to a device
    /// that has not heard of the removal, so a removal never releases a tombstone; the cost is a few bytes per
    /// deletion.
    #[must_use]
    pub fn required_for_cleanup(&self) -> BTreeSet<DeviceId> {
        self.members.keys().chain(&self.former).copied().collect()
    }

    /// Whether no more devices may be paired.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.members.len() >= MAX_GROUP_MEMBERS
    }
}

/// The result of merging a peer's membership events.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedEvents {
    /// The events the group keeps.
    pub events: Vec<MemberEvent>,
    /// Some valid events had to be left out to stay within [`MAX_GROUP_EVENTS`]: every removal was kept,
    /// but the group no longer syncs and its devices pair again.
    pub overflow: bool,
}

/// The union of a group's events and the ones a peer sent, as the group keeps them. Ours were checked when
/// they were stored; each of theirs that is new here is checked now and dropped when its signature, parents or
/// certificate are invalid.
///
/// In a causal group (`anchor` set) the result follows the rules of module `causal`; old-format events are
/// never accepted there. The result depends only on the union, so both sides of a session reach the same
/// one. In an old-format group (`anchor` unset) only old-format events are merged.
#[must_use]
pub fn merge_member_events(
    group_id: &[u8; 16],
    anchor: Option<EventId>,
    ours: &[MemberEvent],
    theirs: &[MemberEvent],
) -> MergedEvents {
    let Some(anchor) = anchor else {
        return MergedEvents {
            events: legacy::merge(group_id, ours, theirs),
            overflow: false,
        };
    };
    let known: BTreeSet<(EventId, [u8; 64])> = ours
        .iter()
        .map(|e| (event_id(group_id, e), e.signature))
        .collect();
    let new: Vec<MemberEvent> = theirs
        .iter()
        .filter(|e| is_causal(e))
        .filter(|e| !known.contains(&(event_id(group_id, e), e.signature)))
        .filter(|e| {
            let valid = verify_event(group_id, e);
            if !valid {
                tracing::warn!("dropped a membership event with an invalid signature");
            }
            valid
        })
        .cloned()
        .collect();
    let union: Vec<MemberEvent> = ours.iter().chain(&new).cloned().collect();
    let (events, overflow) = kept_events(group_id, anchor, &union, MAX_GROUP_EVENTS);
    if overflow {
        tracing::warn!(
            "the sync group has more membership events than allowed; it needs a new pairing"
        );
    }
    MergedEvents { events, overflow }
}

/// [`merge_member_events`], events only.
#[must_use]
pub fn merge_events(
    group_id: &[u8; 16],
    anchor: Option<EventId>,
    ours: &[MemberEvent],
    theirs: &[MemberEvent],
) -> Vec<MemberEvent> {
    merge_member_events(group_id, anchor, ours, theirs).events
}

fn kept_events(
    group_id: &[u8; 16],
    anchor: EventId,
    events: &[MemberEvent],
    limit: usize,
) -> (Vec<MemberEvent>, bool) {
    let graph = causal::Graph::build(group_id, anchor, events);
    let (kept, overflow) = graph.kept(limit);
    (kept.into_iter().cloned().collect(), overflow)
}

/// The events of a causal group as it keeps them (see [`merge_member_events`]).
#[must_use]
pub fn canonical_events(
    group_id: &[u8; 16],
    anchor: EventId,
    events: &[MemberEvent],
) -> Vec<MemberEvent> {
    kept_events(group_id, anchor, events, MAX_GROUP_EVENTS).0
}

/// Like [`canonical_events`] with another limit, for tests of the limit.
#[cfg(test)]
pub(crate) fn canonical_events_within(
    group_id: &[u8; 16],
    anchor: EventId,
    events: &[MemberEvent],
    limit: usize,
) -> (Vec<MemberEvent>, bool) {
    kept_events(group_id, anchor, events, limit)
}

/// The ids of the joins that count (for checks).
#[cfg(test)]
pub(crate) fn counting_joins(
    group_id: &[u8; 16],
    anchor: EventId,
    events: &[MemberEvent],
) -> BTreeSet<EventId> {
    causal::Graph::build(group_id, anchor, events).counting_ids()
}

/// Every valid event of a causal group, before pruning (for checks against a direct reading of the rules).
#[cfg(test)]
pub(crate) fn valid_events(
    group_id: &[u8; 16],
    anchor: EventId,
    events: &[MemberEvent],
) -> Vec<MemberEvent> {
    causal::Graph::build(group_id, anchor, events)
        .valid()
        .into_iter()
        .cloned()
        .collect()
}

/// Whether one more event besides a name fits in `group`.
#[must_use]
pub fn has_room(group: &SyncGroup) -> bool {
    group.anchor.is_none_or(|anchor| {
        causal::Graph::build(&group.group_id, anchor, &group.events).len_without_names()
            < MAX_GROUP_EVENTS
    })
}

/// The events a new event by `author` in `group` should name as its parents: those no other event follows,
/// plus the latest own event and the counting join of the author and of each device in `also` (a removal
/// names its target there), so the event always sees what it acts on. Empty for an old-format group. When
/// there are more than [`MAX_PARENTS`], the latest heads in canonical order fill the room left.
#[must_use]
pub fn parents_for(group: &SyncGroup, author: DeviceId, also: &[DeviceId]) -> Vec<EventId> {
    let Some(anchor) = group.anchor else {
        return Vec::new();
    };
    let graph = causal::Graph::build(&group.group_id, anchor, &group.events);
    let mut own: Vec<EventId> = std::iter::once(author)
        .chain(also.iter().copied())
        .flat_map(|d| graph.own_anchors(d))
        .collect();
    own.sort_unstable();
    own.dedup();
    let heads = graph.heads();
    let room = MAX_PARENTS.saturating_sub(own.len());
    let skip = heads.len().saturating_sub(room);
    let mut parents: Vec<EventId> = own
        .into_iter()
        .chain(heads.into_iter().skip(skip))
        .collect();
    parents.sort_unstable();
    parents.dedup();
    parents
}

/// Signs `kind` as `author`'s next event in `group`, after everything the group holds (see [`parents_for`]). Nothing is signed in an
/// old-format group; if it were, it would get an old-format event, so the group stays consistent.
#[must_use]
pub fn sign_next(
    group: &SyncGroup,
    author: &DeviceIdentity,
    kind: MemberKind,
    stamp: Hlc,
) -> MemberEvent {
    if group.anchor.is_none() {
        return sign_event(author, &group.group_id, kind, stamp);
    }
    let also: Vec<DeviceId> = match &kind {
        MemberKind::Remove { device } => vec![*device],
        _ => Vec::new(),
    };
    let parents = parents_for(group, author.device_id(), &also);
    sign_causal(author, &group.group_id, kind, stamp, &parents)
}

/// Each device's later last-sync time.
#[must_use]
pub fn merge_presence(
    ours: &BTreeMap<DeviceId, Hlc>,
    theirs: &BTreeMap<DeviceId, Hlc>,
) -> BTreeMap<DeviceId, Hlc> {
    let mut merged = ours.clone();
    for (device, seen) in theirs {
        merged
            .entry(*device)
            .and_modify(|current| *current = (*current).max(*seen))
            .or_insert(*seen);
    }
    merged
}

/// The members, computed from the group's events.
///
/// Stored events are trusted: every event enters a group either through [`merge_events`], which checks it,
/// or signed on this device, and the vault that holds them is authenticated.
#[must_use]
pub fn membership(group: &SyncGroup) -> Membership {
    match group.anchor {
        Some(anchor) => causal::Graph::build(&group.group_id, anchor, &group.events).membership(),
        None => legacy::membership(&group.events),
    }
}

#[cfg(test)]
mod tests;
