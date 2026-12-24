use std::collections::BTreeMap;

use keep_vault::{DeviceId, DeviceTag, Hlc, MemberEvent, MemberKind, Platform, SyncGroup};

use crate::identity::DeviceIdentity;
use crate::membership::{
    AUTHOR_EVENTS_MAX, EventId, MAX_GROUP_MEMBERS, MAX_PARENTS, Membership, canonical_events,
    canonical_events_within, event_id, membership, merge_events, parents_for, root_marker,
    sign_causal, sign_event, sign_next, verify_event,
};

mod adversarial;

const GROUP: [u8; 16] = [0x42; 16];

fn device(n: u8) -> DeviceIdentity {
    DeviceIdentity::from_seeds(&[n; 32], &[n.wrapping_add(100); 32], &GROUP)
}

fn at(wall_ms: u64) -> Hlc {
    Hlc {
        wall_ms,
        logical: 0,
        device: DeviceTag([0; 8]),
    }
}

fn id(event: &MemberEvent) -> EventId {
    event_id(&GROUP, event)
}

fn join_kind(joined: &DeviceIdentity) -> MemberKind {
    MemberKind::Join {
        device: joined.device_id(),
        dx_public: joined.dx_public(),
        dx_cert: joined.dx_cert(),
        platform: Platform::Linux,
    }
}

/// `founder` founds the group: the root.
fn root(founder: &DeviceIdentity, wall_ms: u64) -> MemberEvent {
    sign_causal(
        founder,
        &GROUP,
        join_kind(founder),
        at(wall_ms),
        &[root_marker(&GROUP)],
    )
}

fn after(
    author: &DeviceIdentity,
    kind: MemberKind,
    wall_ms: u64,
    parents: &[&MemberEvent],
) -> MemberEvent {
    let parents: Vec<EventId> = parents.iter().map(|p| id(p)).collect();
    sign_causal(author, &GROUP, kind, at(wall_ms), &parents)
}

fn join(
    author: &DeviceIdentity,
    joined: &DeviceIdentity,
    wall_ms: u64,
    parents: &[&MemberEvent],
) -> MemberEvent {
    after(author, join_kind(joined), wall_ms, parents)
}

fn remove(
    author: &DeviceIdentity,
    removed: &DeviceIdentity,
    wall_ms: u64,
    parents: &[&MemberEvent],
) -> MemberEvent {
    let kind = MemberKind::Remove {
        device: removed.device_id(),
    };
    after(author, kind, wall_ms, parents)
}

fn rename(
    author: &DeviceIdentity,
    name: &str,
    wall_ms: u64,
    parents: &[&MemberEvent],
) -> MemberEvent {
    let kind = MemberKind::Rename {
        device: author.device_id(),
        lan_name: name.to_owned(),
    };
    after(author, kind, wall_ms, parents)
}

fn group(anchor: &MemberEvent, events: Vec<MemberEvent>) -> SyncGroup {
    SyncGroup {
        group_id: GROUP,
        tag_key: [9; 32],
        events,
        presence: BTreeMap::new(),
        anchor: Some(id(anchor)),
        needs_repair: false,
        extra: BTreeMap::new(),
    }
}

/// What a device holding `anchor`'s group keeps after receiving `events`.
fn merged(anchor: &MemberEvent, events: &[MemberEvent]) -> Vec<MemberEvent> {
    merge_events(&GROUP, Some(id(anchor)), &[], events)
}

/// The members after receiving `events` into `anchor`'s group.
fn received(anchor: &MemberEvent, events: &[MemberEvent]) -> Membership {
    membership(&group(anchor, merged(anchor, events)))
}

fn ids(devices: &[&DeviceIdentity]) -> Vec<DeviceId> {
    let mut ids: Vec<DeviceId> = devices.iter().map(|d| d.device_id()).collect();
    ids.sort();
    ids
}

fn members(state: &Membership) -> Vec<DeviceId> {
    state.members.keys().copied().collect()
}

/// The founder (1) adds devices 2, 3 and 4 in a chain; returns the root and the joins.
fn four() -> (MemberEvent, [MemberEvent; 3]) {
    let founder = device(1);
    let origin = root(&founder, 1);
    let j2 = join(&founder, &device(2), 2, &[&origin]);
    let j3 = join(&founder, &device(3), 3, &[&j2]);
    let j4 = join(&founder, &device(4), 4, &[&j3]);
    (origin, [j2, j3, j4])
}

fn with(origin: &MemberEvent, joins: &[MemberEvent], more: &[&MemberEvent]) -> Vec<MemberEvent> {
    std::iter::once(origin.clone())
        .chain(joins.iter().cloned())
        .chain(more.iter().map(|e| (*e).clone()))
        .collect()
}

#[test]
fn the_founder_roots_the_group_and_members_add_members_after_what_they_saw() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let jc = join(&b, &c, 3, &[&jb]);

    let state = received(&origin, &[origin.clone(), jb, jc]);

    assert_eq!(state.founder, Some(a.device_id()));
    assert_eq!(members(&state), ids(&[&a, &b, &c]));
    assert_eq!(state.members[&c.device_id()].added_by, b.device_id());
    assert_eq!(state.members[&c.device_id()].dx_cert, c.dx_cert());
}

#[test]
fn timestamps_decide_nothing_and_authority_must_be_in_the_past() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 500);
    let jb = join(&a, &b, 400, &[&origin]);
    let jc = join(&b, &c, 1, &[&jb]);
    // A join signed without the admitter's own join in its past is dropped.
    let early = join(&c, &device(4), 2, &[&jb]);
    let events = vec![origin.clone(), jb, jc, early.clone()];

    assert_eq!(members(&received(&origin, &events)), ids(&[&a, &b, &c]));
    assert!(!merged(&origin, &events).contains(&early));
}

#[test]
fn a_removed_device_can_never_admit_anyone_after_its_removal() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    // Device 3, removed, admits a fresh key naming only what it saw before its removal...
    let puppet = device(9);
    let j_puppet = join(&device(3), &puppet, 6, &[&j4]);
    // ... and device 4, unaware, later builds on that join: it acknowledges it.
    let acknowledgement = join(&device(4), &device(5), 7, &[&j_puppet]);
    // The puppet admits another key.
    let second = device(10);
    let j_second = join(&puppet, &second, 8, &[&j_puppet]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &j_puppet, &acknowledgement, &j_second],
    );

    let state = received(&origin, &events);

    assert!(state.is_removed(device(3).device_id()));
    assert!(!state.is_member(puppet.device_id()));
    assert!(!state.is_member(second.device_id()));
    assert!(
        state.is_member(device(5).device_id()),
        "device 4's own join counts"
    );
}

#[test]
fn removals_always_count_even_those_of_a_removed_device_so_access_only_ever_shrinks() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    // Device 3 removes device 4 and dates it far back: that removal is valid in its own past and counts.
    let backdated = remove(&device(3), &device(4), 1, &[&j4]);
    // A removal signed after seeing its own removal is dropped.
    let after_removal = remove(&device(3), &device(1), 9, &[&removal]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &backdated, &after_removal],
    );

    let state = received(&origin, &events);

    assert_eq!(members(&state), ids(&[&device(1), &device(2)]));
    assert!(state.is_removed(device(3).device_id()) && state.is_removed(device(4).device_id()));
    assert!(!merged(&origin, &events).contains(&after_removal));
}

#[test]
fn a_counter_removal_acknowledged_by_a_third_device_never_undoes_the_first() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let counter = remove(&device(3), &device(2), 5, &[&j4]);
    // Device 4 saw only the counter-removal and signed after it.
    let acknowledgement = join(&device(4), &device(5), 6, &[&counter]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &counter, &acknowledgement],
    );

    let state = received(&origin, &events);

    assert!(state.is_removed(device(3).device_id()), "never undone");
    assert!(state.is_removed(device(2).device_id()), "both are out");
    assert!(!state.is_member(device(3).device_id()));
}

#[test]
fn a_puppet_admitted_behind_its_removers_back_never_counts_and_its_removals_only_remove() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let puppet = device(9);
    let j_puppet = join(&device(3), &puppet, 6, &[&j4]);
    let puppet_removes_remover = remove(&puppet, &device(2), 7, &[&j_puppet]);
    let second = device(10);
    let j_second = join(&puppet, &second, 8, &[&puppet_removes_remover]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &j_puppet, &puppet_removes_remover, &j_second],
    );

    let state = received(&origin, &events);

    assert!(state.is_removed(device(3).device_id()));
    assert!(state.is_removed(device(2).device_id()), "fail closed");
    assert!(!state.is_member(puppet.device_id()) && !state.is_member(second.device_id()));
    assert_eq!(members(&state), ids(&[&device(1), &device(4)]));
}

#[test]
fn a_join_whose_validity_hangs_on_a_contested_removal_fails_closed() {
    // Device 3 is removed by device 2; concurrently device 3 admits B, B removes the founder, and the
    // founder, concurrently with that, admits A, who removes device 3.
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let (b, a) = (device(11), device(12));
    let j_b = join(&device(3), &b, 5, &[&j4]);
    let b_removes_founder = remove(&b, &device(1), 6, &[&j_b]);
    let j_a = join(&device(1), &a, 6, &[&j4]);
    let a_removes_3 = remove(&a, &device(3), 7, &[&j_a]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &j_b, &b_removes_founder, &j_a, &a_removes_3],
    );

    let state = received(&origin, &events);

    assert!(state.is_removed(device(3).device_id()));
    assert!(state.is_removed(device(1).device_id()));
    assert!(!state.is_member(b.device_id()));
    assert!(
        !state.is_member(a.device_id()),
        "the founder's join is concurrent with its removal"
    );
}

#[test]
fn a_malicious_member_removing_another_cannot_keep_the_group_to_itself() {
    let (origin, [j2, j3, j4]) = four();
    // Device 2 admits device 5; device 4, naming only its own join, removes device 2.
    let j5 = join(&device(2), &device(5), 5, &[&j4]);
    let m_removes_2 = remove(&device(4), &device(2), 6, &[&j4]);
    // Device 5 removes device 4 in turn.
    let five_removes_m = remove(&device(5), &device(4), 7, &[&j5]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&j5, &m_removes_2, &five_removes_m],
    );

    let state = received(&origin, &events);

    assert!(state.is_removed(device(2).device_id()));
    assert!(
        state.is_removed(device(4).device_id()),
        "its own removal stands"
    );
    assert!(
        !state.is_member(device(5).device_id()),
        "admitted concurrently with its admitter's removal"
    );
}

#[test]
fn junk_from_fresh_keys_and_removals_of_unknown_devices_are_dropped() {
    let (origin, [j2, j3, j4]) = four();
    let mut junk = Vec::new();
    for n in 100..140u8 {
        let stranger = device(n);
        junk.push(join(&stranger, &stranger, 2, &[&origin]));
        junk.push(remove(&stranger, &device(2), 2, &[&origin]));
    }
    let unknown = remove(&device(2), &device(77), 5, &[&j4]);
    let mut events = with(&origin, &[j2, j3, j4], &[&unknown]);
    events.extend(junk);

    let kept = merged(&origin, &events);
    let state = received(&origin, &events);

    assert_eq!(kept.len(), 4, "root and the three joins");
    assert_eq!(members(&state).len(), 4);
    assert!(!state.is_removed(device(77).device_id()));
}

#[test]
fn parents_always_include_the_authors_own_authority_however_many_heads_there_are() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let mut events = with(&origin, &[j2, j3, j4.clone()], &[&removal]);
    // Device 3, removed, forks many valid removals naming only device 4's join: many heads with small ids.
    for n in 0..=MAX_PARENTS {
        let mut stamp = at(6);
        stamp.logical = u32::try_from(n).unwrap();
        events.push(sign_causal(
            &device(3),
            &GROUP,
            MemberKind::Remove {
                device: device(4).device_id(),
            },
            stamp,
            &[id(&j4)],
        ));
    }
    let events = merged(&origin, &events);
    let held = group(&origin, events.clone());

    let parents = parents_for(&held, device(1).device_id(), &[]);
    assert!(parents.len() <= MAX_PARENTS);
    let next = sign_causal(&device(1), &GROUP, join_kind(&device(6)), at(7), &parents);
    let mut more = events;
    more.push(next.clone());

    assert!(
        merged(&origin, &more).contains(&next),
        "the founder's own root is in its past"
    );
    assert!(received(&origin, &more).is_member(device(6).device_id()));
}

#[test]
fn devices_that_remove_each_other_concurrently_are_both_removed() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let jc = join(&a, &c, 3, &[&jb]);
    let a_removes_b = remove(&a, &b, 4, &[&jc]);
    let b_removes_a = remove(&b, &a, 4, &[&jc]);
    let events = vec![origin.clone(), jb, jc, a_removes_b, b_removes_a];
    let mut reversed = events.clone();
    reversed.reverse();

    let state = received(&origin, &events);

    assert_eq!(members(&state), ids(&[&c]));
    assert_eq!(state, received(&origin, &reversed));
}

#[test]
fn what_a_member_did_before_its_removal_still_counts_and_is_marked() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let jc = join(&b, &c, 3, &[&jb]);
    let out_b = remove(&a, &b, 4, &[&jc]);

    let state = received(&origin, &[origin.clone(), jb, jc, out_b]);

    assert_eq!(members(&state), ids(&[&a, &c]));
    assert!(state.members[&c.device_id()].added_by_removed);
    assert_eq!(
        state.required_for_cleanup().into_iter().collect::<Vec<_>>(),
        ids(&[&a, &b, &c])
    );
}

#[test]
fn removal_is_permanent() {
    let (a, b) = (device(1), device(2));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let out_b = remove(&a, &b, 3, &[&jb]);
    let again = join(&a, &b, 4, &[&out_b]);

    let state = received(&origin, &[origin.clone(), jb, out_b, again]);

    assert_eq!(members(&state), ids(&[&a]));
    assert!(state.is_removed(b.device_id()));
}

#[test]
fn a_backdated_self_join_by_another_device_never_founds_the_group() {
    let (a, b) = (device(1), device(2));
    let origin = root(&a, 10);
    let jb = join(&a, &b, 20, &[&origin]);
    let fake_root = root(&b, 1);
    let out_a = remove(&b, &a, 2, &[&fake_root]);
    let events = vec![origin.clone(), jb, fake_root.clone(), out_a.clone()];

    let state = received(&origin, &events);

    assert_eq!(state.founder, Some(a.device_id()));
    assert_eq!(members(&state), ids(&[&a, &b]));
    let kept = merged(&origin, &events);
    assert!(!kept.contains(&fake_root) && !kept.contains(&out_a));
}

#[test]
fn forged_or_unknown_parents_and_bad_signatures_are_dropped() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let orphan = sign_causal(&a, &GROUP, join_kind(&c), at(3), &[[0x77; 32]]);
    let after_orphan = join(&a, &device(4), 4, &[&orphan]);
    // A name is never a parent.
    let name = rename(&b, "Phone", 5, &[&jb]);
    let after_name = join(&b, &device(5), 6, &[&name]);
    let mut unordered = join(&a, &c, 5, &[&origin, &jb]);
    unordered.parents.reverse();
    let crowded = {
        let mut parents: Vec<EventId> = (0..=MAX_PARENTS)
            .map(|n| {
                let mut p = [0u8; 32];
                p[..8].copy_from_slice(&u64::try_from(n).unwrap().to_be_bytes());
                p
            })
            .collect();
        parents.push(id(&jb));
        let mut event = sign_causal(&a, &GROUP, join_kind(&c), at(6), &[id(&jb)]);
        parents.sort_unstable();
        event.parents = parents;
        event
    };
    let mut bad_signature = join(&a, &c, 7, &[&jb]);
    bad_signature.signature[0] ^= 1;
    let mut swapped = join(&b, &c, 8, &[&jb]);
    swapped.parents = vec![id(&origin)];
    let legacy = sign_event(&a, &GROUP, join_kind(&c), at(9));

    let events = vec![
        origin.clone(),
        jb.clone(),
        orphan,
        after_orphan,
        name.clone(),
        after_name,
        unordered.clone(),
        crowded.clone(),
        bad_signature.clone(),
        swapped.clone(),
        legacy,
    ];

    assert_eq!(merged(&origin, &events), vec![origin.clone(), jb, name]);
    assert!(!verify_event(&GROUP, &unordered));
    assert!(!verify_event(&GROUP, &crowded));
    assert!(!verify_event(&GROUP, &bad_signature));
    assert!(!verify_event(&GROUP, &swapped));
}

#[test]
fn merging_is_a_set_union_in_canonical_order() {
    let (a, b, c) = (device(1), device(2), device(3));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let jc = join(&b, &c, 3, &[&jb]);
    let name = rename(&c, "Tablet", 4, &[&jc]);
    let anchor = Some(id(&origin));
    let ours = vec![origin.clone(), jb.clone()];
    let theirs = vec![origin.clone(), jb, jc, name];

    let one = merge_events(&GROUP, anchor, &ours, &theirs);

    assert_eq!(one.len(), 4);
    assert_eq!(one, merge_events(&GROUP, anchor, &theirs, &ours));
    assert_eq!(one, merge_events(&GROUP, anchor, &one, &one));
    assert_eq!(one, canonical_events(&GROUP, id(&origin), &one));
}

#[test]
fn the_causally_latest_valid_name_wins_and_only_it_is_kept() {
    let (a, b) = (device(1), device(2));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let first = rename(&b, "Phone", 9, &[&jb]);
    let second = rename(&b, "Old phone", 3, &[&jb]);
    let hidden = rename(&b, "Phone\u{202E}1234", 10, &[&jb]);
    let forged = after(
        &a,
        MemberKind::Rename {
            device: b.device_id(),
            lan_name: "Hacked".to_owned(),
        },
        11,
        &[&jb],
    );
    let events = vec![origin.clone(), jb, first, second, hidden, forged];

    let state = received(&origin, &events);

    assert_eq!(
        state.members[&b.device_id()].lan_name.as_deref(),
        Some("Phone")
    );
    let names = merged(&origin, &events)
        .iter()
        .filter(|e| matches!(e.kind, MemberKind::Rename { .. }))
        .count();
    assert_eq!(names, 1, "only each member's latest valid name is kept");
}

#[test]
fn a_new_member_may_name_itself_before_it_sees_its_own_join() {
    let (a, b) = (device(1), device(2));
    let origin = root(&a, 1);
    let name = rename(&b, "Phone", 2, &[&origin]);
    let jb = join(&a, &b, 3, &[&origin]);

    let state = received(&origin, &[origin.clone(), name.clone(), jb]);
    assert_eq!(
        state.members[&b.device_id()].lan_name.as_deref(),
        Some("Phone")
    );
    assert_eq!(merged(&origin, &[origin.clone(), name]).len(), 1);
}

#[test]
fn a_member_spamming_names_cannot_crowd_out_a_removal() {
    let (a, b) = (device(1), device(2));
    let origin = root(&a, 1);
    let jb = join(&a, &b, 2, &[&origin]);
    let mut events = vec![origin.clone(), jb.clone()];
    for n in 0..300 {
        events.push(rename(&b, "Spam", n + 3, &[&jb]));
    }
    let out_b = remove(&a, &b, 1_000, &[&jb]);
    events.push(out_b.clone());

    let kept = merged(&origin, &events);

    assert_eq!(
        kept.len(),
        3,
        "root, join, removal; the removed device's names go"
    );
    assert!(received(&origin, &events).is_removed(b.device_id()));
}

#[test]
fn a_join_beyond_the_member_limit_in_its_own_past_is_dropped() {
    let a = device(1);
    let origin = root(&a, 1);
    let mut events = vec![origin.clone()];
    for n in 2..=20u8 {
        let last = events.last().unwrap().clone();
        events.push(join(&a, &device(n), u64::from(n), &[&last]));
    }
    let n_limit = u8::try_from(MAX_GROUP_MEMBERS).unwrap();

    let state = received(&origin, &events);

    assert_eq!(state.members.len(), MAX_GROUP_MEMBERS);
    assert!(state.is_member(device(n_limit).device_id()));
    assert!(!state.is_member(device(n_limit + 1).device_id()));
}

#[test]
fn a_device_that_forks_is_removed_and_loses_what_it_signed_from_the_fork_on() {
    let (origin, [j2, j3, j4]) = four();
    // Device 2 admits device 5, then signs two events that do not see each other.
    let j5 = join(&device(2), &device(5), 5, &[&j4]);
    let left = remove(&device(2), &device(4), 6, &[&j5]);
    let right = join(&device(2), &device(6), 6, &[&j5]);
    let events = with(&origin, &[j2, j3, j4], &[&j5, &left, &right]);

    let state = received(&origin, &events);

    assert!(state.is_removed(device(2).device_id()));
    assert!(
        state.is_member(device(5).device_id()),
        "admitted before the fork"
    );
    assert!(
        !state.is_member(device(6).device_id()),
        "admitted on a fork"
    );
    assert!(
        state.is_removed(device(4).device_id()),
        "its removals still count"
    );
    assert!(state.is_member(device(3).device_id()));
}

#[test]
fn an_authors_events_beyond_its_lifetime_limit_are_dropped() {
    let (origin, [j2, j3, j4]) = four();
    let out_4 = remove(&device(2), &device(4), 5, &[&j4]);
    let mut events = with(&origin, &[j2, j3, j4], &[&out_4]);
    // Device 2 keeps removing device 4 again, each after the last.
    let mut last = out_4;
    for n in 0..AUTHOR_EVENTS_MAX + 10 {
        let next = remove(
            &device(2),
            &device(4),
            6 + u64::try_from(n).unwrap(),
            &[&last],
        );
        events.push(next.clone());
        last = next;
    }

    let kept = merged(&origin, &events);

    let by_2 = kept
        .iter()
        .filter(|e| e.author == device(2).device_id())
        .count();
    assert_eq!(by_2, AUTHOR_EVENTS_MAX);
}

#[test]
fn a_flood_from_one_device_cannot_keep_its_removal_out() {
    let (origin, [j2, j3, j4]) = four();
    let mut events = with(&origin, &[j2, j3, j4.clone()], &[]);
    // Device 3 floods: many events that do not see each other (a fork), and a long chain.
    for n in 0..300u32 {
        let mut stamp = at(6);
        stamp.logical = n;
        let fresh = device(u8::try_from(100 + n % 100).unwrap());
        events.push(sign_causal(
            &device(3),
            &GROUP,
            join_kind(&fresh),
            stamp,
            &[id(&j4)],
        ));
    }
    let flooded = merged(&origin, &events);
    let held = group(&origin, flooded.clone());
    let removal = sign_next(
        &held,
        &device(2),
        MemberKind::Remove {
            device: device(3).device_id(),
        },
        at(9),
    );
    let mut with_removal = flooded;
    with_removal.push(removal.clone());

    let kept = merged(&origin, &with_removal);

    assert!(kept.contains(&removal));
    assert!(received(&origin, &with_removal).is_removed(device(3).device_id()));
}

#[test]
fn a_removal_always_names_its_target_however_many_heads_hide_it() {
    let (origin, [j2, j3, j4]) = four();
    let j5 = join(&device(1), &device(5), 5, &[&j4]);
    let mut events = with(&origin, &[j2.clone(), j3, j4], &[&j5]);
    // Device 2 makes many heads that do not include device 5's join.
    for n in 0..=MAX_PARENTS {
        let mut stamp = at(6);
        stamp.logical = u32::try_from(n).unwrap();
        events.push(sign_causal(
            &device(2),
            &GROUP,
            MemberKind::Remove {
                device: device(2).device_id(),
            },
            stamp,
            &[id(&j2)],
        ));
    }
    let held = group(&origin, merged(&origin, &events));
    let removal = sign_next(
        &held,
        &device(3),
        MemberKind::Remove {
            device: device(5).device_id(),
        },
        at(9),
    );
    assert!(removal.parents.len() <= MAX_PARENTS);
    let mut more = held.events.clone();
    more.push(removal);

    assert!(received(&origin, &more).is_removed(device(5).device_id()));
}

#[test]
fn over_the_limit_what_keeps_devices_out_is_kept_and_the_group_is_marked() {
    let (origin, [j2, j3, j4]) = four();
    let out_4 = remove(&device(3), &device(4), 5, &[&j4]);
    // Device 2 forks: two events that do not see each other.
    let left = join(&device(2), &device(5), 5, &[&j4]);
    let right = join(&device(2), &device(6), 5, &[&j4]);
    let mut events = with(&origin, &[j2, j3, j4], &[&out_4, &left, &right]);
    let mut last = out_4.clone();
    for n in 0..10 {
        let next = remove(&device(3), &device(4), 6 + n, &[&last]);
        events.push(next.clone());
        last = next;
    }

    let (kept, overflow) = canonical_events_within(&GROUP, id(&origin), &events, 6);

    assert!(overflow);
    assert!(kept.contains(&out_4));
    let state = membership(&group(&origin, kept));
    assert!(state.is_removed(device(4).device_id()), "the removal stays");
    assert!(
        state.is_removed(device(2).device_id()),
        "the fork stays visible"
    );
    let (_, over_at_64) = canonical_events_within(&GROUP, id(&origin), &events, 64);
    assert!(!over_at_64);
}

/// The founder admits device 4; the joiner keeps that join, but the founder's save is lost (or it restores an
/// old backup) and it admits device 5 without it.
fn lost_save() -> Membership {
    let founder = device(1);
    let origin = root(&founder, 1);
    let j2 = join(&founder, &device(2), 2, &[&origin]);
    let j3 = join(&founder, &device(3), 3, &[&j2]);
    let kept_by_joiner = join(&founder, &device(4), 4, &[&j3]);
    let after_restore = join(&founder, &device(5), 4, &[&j3]);
    received(
        &origin,
        &[origin.clone(), j2, j3, kept_by_joiner, after_restore],
    )
}

#[test]
fn a_lost_save_or_restored_backup_forks_only_that_device_and_keeps_earlier_admissions() {
    let state = lost_save();

    assert!(
        state.is_removed(device(1).device_id()),
        "the device that forked pairs again"
    );
    assert!(state.is_member(device(2).device_id()) && state.is_member(device(3).device_id()));
    assert!(!state.is_member(device(4).device_id()) && !state.is_member(device(5).device_id()));
}

#[test]
fn a_copy_of_an_event_with_another_signature_is_dropped_unless_valid() {
    let (origin, [j2, j3, j4]) = four();
    let mut forged = j4.clone();
    forged.signature[1] ^= 1;
    let ours = with(&origin, &[j2, j3, j4], &[]);

    assert_eq!(
        merge_events(&GROUP, Some(id(&origin)), &ours, &[forged]),
        ours
    );
}

#[test]
fn keeping_the_kept_events_again_keeps_all_of_them() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let j_puppet = join(&device(3), &device(9), 6, &[&j4]);
    let left = join(&device(4), &device(10), 6, &[&j4]);
    let right = join(&device(4), &device(11), 6, &[&j4]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&removal, &j_puppet, &left, &right],
    );

    let once = merged(&origin, &events);

    assert_eq!(merged(&origin, &once), once);
    assert_eq!(received(&origin, &once), received(&origin, &events));
}

#[test]
fn a_flood_of_puppets_a_removed_device_admits_and_removes_admits_no_one() {
    let (origin, [j2, j3, j4]) = four();
    let removal = remove(&device(2), &device(3), 5, &[&j4]);
    let mut events = with(&origin, &[j2, j3, j4.clone()], &[&removal]);
    // Device 3, removed (but its peer does not know), admits puppets that remove themselves and each other.
    let mut previous: Option<MemberEvent> = None;
    for n in 0..120u8 {
        let puppet = device(100 + n);
        let j_puppet = join(&device(3), &puppet, 6 + u64::from(n), &[&j4]);
        events.push(remove(&puppet, &puppet, 7, &[&j_puppet]));
        if let Some(earlier) = &previous {
            events.push(remove(&puppet, &device(99 + n), 8, &[&j_puppet, earlier]));
        }
        previous = Some(j_puppet.clone());
        events.push(j_puppet);
    }

    let kept = merged(&origin, &events);

    // Every removal is kept (that costs space, which a new pairing recovers), and no puppet counts.
    assert!(kept.contains(&removal));
    let state = received(&origin, &events);
    assert!(state.is_removed(device(3).device_id()));
    assert_eq!(members(&state), ids(&[&device(1), &device(2), &device(4)]));
}

#[test]
fn a_join_stopped_by_a_branch_the_kept_witnesses_do_not_show_stays_stopped() {
    let (origin, [j2, j3, j4]) = four();
    let removed = device(7);
    // Device 4 signs e1, then admits device 6 (after e1); then it forks into three branches: two that see
    // that join and one off e1 that does not. The ids are ground so that the two branches seeing the join
    // are the lowest, the pair a careless choice would keep.
    let e1 = join(&device(4), &device(5), 5, &[&j4]);
    let j_d = join(&device(4), &device(6), 6, &[&e1]);
    let (f2a, f2b, f3) = (0u32..10_000)
        .map(|n| {
            let branch = |kind: MemberKind, logical: u32, parent: &MemberEvent| {
                let mut stamp = at(7);
                stamp.logical = logical;
                sign_causal(&device(4), &GROUP, kind, stamp, &[id(parent)])
            };
            let removal_of = |n: u8| MemberKind::Remove {
                device: device(n).device_id(),
            };
            (
                branch(removal_of(2), 3 * n, &j_d),
                branch(removal_of(3), 3 * n + 1, &j_d),
                branch(join_kind(&device(8)), 3 * n + 2, &e1),
            )
        })
        .find(|(a, b, c)| {
            let lowest = id(a).min(id(b));
            lowest < id(c) && lowest < id(&j_d) && id(a).max(id(b)) < id(c)
        })
        .unwrap();
    // Device 6 admits device 7, and device 1 removes device 7.
    let j_x = join(&device(6), &removed, 8, &[&j_d]);
    let r_x = remove(&device(1), &removed, 9, &[&j_x, &j4]);
    let events = with(
        &origin,
        &[j2, j3, j4],
        &[&e1, &j_d, &f2a, &f2b, &f3, &j_x, &r_x],
    );

    let kept = merged(&origin, &events);
    let state = received(&origin, &events);

    assert!(
        !state.is_member(device(6).device_id()),
        "admitted on a fork"
    );
    assert!(!state.is_member(removed.device_id()));
    // A device that receives only the kept events comes to the same answer.
    let only_kept = membership(&group(&origin, kept.clone()));
    assert!(!only_kept.is_member(device(6).device_id()));
    assert!(!only_kept.is_member(removed.device_id()));
}

#[test]
fn a_removal_of_a_device_that_never_counted_here_is_kept_for_a_join_that_counts_elsewhere() {
    let founder = device(1);
    let (d, e, a) = (device(2), device(3), device(4));
    let origin = root(&founder, 1);
    let j_d = join(&founder, &d, 2, &[&origin]);
    let j_e = join(&founder, &e, 3, &[&j_d]);
    let j_a2 = join(&d, &a, 4, &[&j_d]);
    let r_a = remove(&d, &a, 5, &[&j_a2]);
    let r_d = remove(&founder, &d, 6, &[&j_e]);
    let j_a1 = join(&e, &a, 7, &[&j_e]);
    let anchor = Some(id(&origin));

    // One device holds everything but the second join of A; another holds that join.
    let second = merged(
        &origin,
        &[origin.clone(), j_d.clone(), j_e.clone(), j_a2, r_a, r_d],
    );
    let first = merged(&origin, &[origin.clone(), j_d, j_e, j_a1]);
    let together = merge_events(&GROUP, anchor, &first, &second);

    let state = membership(&group(&origin, together));
    assert!(
        state.is_removed(a.device_id()),
        "A was removed before its other join"
    );
    assert!(!state.is_member(a.device_id()));
    assert!(state.is_removed(d.device_id()));
}

/// Device 1 founds the group and admits devices 2 and 3; both admit device 4. Device 1 removes device 2
/// without seeing device 2's join of device 4. Device 4 then signs on both branches: after its join by device
/// 2 it admits device 5, after its join by device 3 it admits device 6.
fn admitted_twice() -> (MemberEvent, Vec<MemberEvent>, Vec<MemberEvent>) {
    let founder = device(1);
    let origin = root(&founder, 1);
    let j_b = join(&founder, &device(2), 2, &[&origin]);
    let j_c = join(&founder, &device(3), 3, &[&j_b]);
    let ja1 = join(&device(2), &device(4), 4, &[&j_b]);
    let s = join(&device(4), &device(5), 5, &[&ja1]);
    let r_b = remove(&founder, &device(2), 6, &[&j_c]);
    let ja2 = join(&device(3), &device(4), 7, &[&j_c]);
    let k = join(&device(4), &device(6), 8, &[&ja2]);
    let first = vec![origin.clone(), j_b.clone(), j_c.clone(), ja1, s, r_b];
    let second = vec![origin.clone(), j_b, j_c, ja2, k];
    (origin, first, second)
}

#[test]
fn a_device_admitted_twice_that_signs_on_both_branches_is_forked_after_any_merge() {
    let (origin, first, second) = admitted_twice();
    let anchor = Some(id(&origin));
    let whole: Vec<MemberEvent> = first.iter().chain(&second).cloned().collect();

    let by_stores = merge_events(
        &GROUP,
        anchor,
        &merged(&origin, &first),
        &merged(&origin, &second),
    );
    let by_raw = merged(&origin, &whole);

    for events in [by_stores, by_raw] {
        let state = membership(&group(&origin, events));
        assert!(state.is_removed(device(4).device_id()), "device 4 forked");
        assert!(!state.is_member(device(5).device_id()));
        assert!(!state.is_member(device(6).device_id()));
        assert!(state.is_removed(device(2).device_id()));
        assert!(state.is_member(device(3).device_id()));
    }
}
