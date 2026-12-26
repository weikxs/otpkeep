//! Random adversarial event graphs: removed devices that keep signing, fresh keys, forks with stale parents,
//! many parents, concurrent removals, joins up to the member limit and junk. The result is checked against a
//! direct reading of the rules computed from the raw input, for any input order; removals only ever grow as
//! events arrive; and devices that merge each other's events in any order converge.

use std::collections::{BTreeMap, BTreeSet};

use keep_vault::{DeviceId, MemberEvent, MemberKind};

use super::{GROUP, at, device, group, id, join_kind, root};
use crate::channel::hello::is_valid_lan_name;
use crate::identity::DeviceIdentity;
use crate::membership::{
    AUTHOR_EVENTS_MAX, EventId, MAX_GROUP_MEMBERS, canonical_events, counting_joins, is_root,
    membership, root_marker, sign_causal, valid_events,
};

const SEEDS: u64 = 60;
const STEPS: usize = 70;
const POOL: u8 = 20;

/// `SplitMix64`, so a failing seed replays exactly.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
    }
}

struct Pool {
    devices: Vec<DeviceIdentity>,
}

impl Pool {
    fn new() -> Self {
        Self {
            devices: (1..=POOL + 8).map(device).collect(),
        }
    }

    /// A device of the group's pool, or now and then one of a few fresh keys.
    fn pick(&self, rng: &mut Rng) -> &DeviceIdentity {
        if rng.below(10) == 0 {
            return &self.devices[usize::from(POOL) + rng.below(8)];
        }
        &self.devices[rng.below(usize::from(POOL))]
    }
}

#[allow(clippy::too_many_lines, reason = "one generator, shape by shape")]
fn random_graph(seed: u64, pool: &Pool) -> (MemberEvent, Vec<MemberEvent>) {
    let mut rng = Rng(seed);
    let origin = root(&pool.devices[0], 1);
    let mut events = vec![origin.clone()];
    let mut latest: BTreeMap<DeviceId, EventId> =
        BTreeMap::from([(pool.devices[0].device_id(), id(&origin))]);
    // Early on, the founder admits devices so that the member limit is reached in some graphs.
    let admissions = rng.below(usize::from(POOL));
    for n in 1..=admissions {
        let last = id(events.last().unwrap());
        let joined = &pool.devices[n];
        let event = sign_causal(&pool.devices[0], &GROUP, join_kind(joined), at(2), &[last]);
        latest.insert(pool.devices[0].device_id(), id(&event));
        events.push(event);
    }
    for step in 0..STEPS {
        let author = pool.pick(&mut rng);
        let target = pool.pick(&mut rng);
        let kind = match rng.below(10) {
            0..=3 => join_kind(target),
            4..=8 => MemberKind::Remove {
                device: target.device_id(),
            },
            _ => MemberKind::Rename {
                device: author.device_id(),
                lan_name: "Demo-Phone".to_owned(),
            },
        };
        let candidates: Vec<EventId> = events
            .iter()
            .filter(|e| !matches!(e.kind, MemberKind::Rename { .. }))
            .map(id)
            .collect();
        let mut parents: Vec<EventId> = (0..=rng.below(5))
            .map(|_| candidates[rng.below(candidates.len())])
            .collect();
        // Mostly an honest device that names its own latest event; otherwise a stale fork.
        if rng.below(3) > 0
            && let Some(own) = latest.get(&author.device_id())
        {
            parents.push(*own);
        }
        parents.sort_unstable();
        parents.dedup();
        let stamp = at(u64::try_from(step).unwrap() + 3);
        let event = sign_causal(author, &GROUP, kind.clone(), stamp, &parents);
        if !matches!(event.kind, MemberKind::Rename { .. }) {
            latest.insert(author.device_id(), id(&event));
        }
        events.push(event);
        // Now and then a device admits and removes another, while a third device admits it concurrently.
        if rng.below(10) == 0 {
            let other = pool.pick(&mut rng);
            let j = sign_causal(author, &GROUP, join_kind(target), stamp, &parents);
            let r = sign_causal(
                author,
                &GROUP,
                MemberKind::Remove {
                    device: target.device_id(),
                },
                stamp,
                &[id(&j)],
            );
            let concurrent = latest
                .get(&other.device_id())
                .copied()
                .unwrap_or(id(&origin));
            let elsewhere = sign_causal(other, &GROUP, join_kind(target), stamp, &[concurrent]);
            latest.insert(author.device_id(), id(&r));
            latest.insert(other.device_id(), id(&elsewhere));
            events.extend([j, r, elsewhere]);
        }
        // Now and then a device is admitted twice, one admitter is removed concurrently, and the device signs on
        // both branches.
        if rng.below(12) == 0 {
            let (first, second, twice) = (
                pool.pick(&mut rng),
                pool.pick(&mut rng),
                pool.pick(&mut rng),
            );
            let founder = &pool.devices[0];
            let after = |device: &DeviceIdentity| {
                latest
                    .get(&device.device_id())
                    .copied()
                    .unwrap_or(id(&origin))
            };
            let by_first = sign_causal(first, &GROUP, join_kind(twice), stamp, &[after(first)]);
            let removal = sign_causal(
                founder,
                &GROUP,
                MemberKind::Remove {
                    device: first.device_id(),
                },
                stamp,
                &[after(founder)],
            );
            let by_second = sign_causal(second, &GROUP, join_kind(twice), stamp, &[after(second)]);
            let on_first = sign_causal(
                twice,
                &GROUP,
                join_kind(pool.pick(&mut rng)),
                stamp,
                &[id(&by_first)],
            );
            let on_second = sign_causal(
                twice,
                &GROUP,
                join_kind(pool.pick(&mut rng)),
                stamp,
                &[id(&by_second)],
            );
            events.extend([by_first, removal, by_second, on_first, on_second]);
        }
        // Now and then the same device forks into several branches at once, off the same parents.
        if rng.below(8) == 0 {
            for branch in 1..=rng.below(3) + 1 {
                let mut stamp = stamp;
                stamp.logical = u32::try_from(branch).unwrap();
                events.push(sign_causal(author, &GROUP, kind.clone(), stamp, &parents));
            }
        }
    }
    (origin, events)
}

/// The rules read directly from the raw events.
struct Oracle<'a> {
    events: BTreeMap<EventId, &'a MemberEvent>,
    valid: BTreeSet<EventId>,
    ancestors: BTreeMap<EventId, BTreeSet<EventId>>,
    root: EventId,
}

impl<'a> Oracle<'a> {
    fn new(raw: &'a [MemberEvent], root: EventId) -> Self {
        let mut oracle = Self {
            events: raw.iter().map(|e| (id(e), e)).collect(),
            valid: BTreeSet::from([root]),
            ancestors: BTreeMap::from([(root, BTreeSet::new())]),
            root,
        };
        // Validity depends only on an event's past, so adding events in any order until nothing changes
        // gives the valid set.
        loop {
            let ready: Vec<EventId> = oracle
                .events
                .iter()
                .filter(|(i, _)| !oracle.valid.contains(*i))
                .filter(|(_, e)| !is_root(&GROUP, e) && !e.parents.contains(&root_marker(&GROUP)))
                .filter(|(_, e)| {
                    e.parents.iter().all(|p| {
                        oracle.valid.contains(p)
                            && !matches!(oracle.events[p].kind, MemberKind::Rename { .. })
                    })
                })
                .map(|(i, _)| *i)
                .collect();
            let mut added = false;
            for i in ready {
                let event = oracle.events[&i];
                let mut past = BTreeSet::new();
                for p in &event.parents {
                    past.insert(*p);
                    past.extend(oracle.ancestors[p].iter().copied());
                }
                if oracle.is_valid(event, &past) {
                    oracle.valid.insert(i);
                    oracle.ancestors.insert(i, past);
                    added = true;
                }
            }
            if !added {
                return oracle;
            }
        }
    }

    fn in_scope(
        &self,
        scope: &BTreeSet<EventId>,
    ) -> impl Iterator<Item = (EventId, &'a MemberEvent)> {
        let events = &self.events;
        scope.iter().map(move |i| (*i, events[i]))
    }

    /// The device's events in `scope` that do not see another of its events there.
    fn forks(&self, device: DeviceId, scope: &BTreeSet<EventId>) -> Vec<EventId> {
        let own: Vec<EventId> = self
            .in_scope(scope)
            .filter(|(_, e)| e.author == device && !matches!(e.kind, MemberKind::Rename { .. }))
            .map(|(i, _)| i)
            .collect();
        own.iter()
            .copied()
            .filter(|a| {
                own.iter().any(|b| {
                    a != b && !self.ancestors[a].contains(b) && !self.ancestors[b].contains(a)
                })
            })
            .collect()
    }

    fn forked(&self, device: DeviceId, scope: &BTreeSet<EventId>) -> bool {
        !self.forks(device, scope).is_empty()
    }

    fn removed(&self, device: DeviceId, scope: &BTreeSet<EventId>) -> bool {
        self.in_scope(scope)
            .any(|(_, e)| matches!(&e.kind, MemberKind::Remove { device: d } if *d == device))
            || self.forked(device, scope)
    }

    fn counts(&self, j: EventId, scope: &BTreeSet<EventId>) -> bool {
        if j == self.root {
            return true;
        }
        let author = self.events[&j].author;
        let forks = self.forks(author, scope);
        if !forks.iter().all(|f| self.ancestors[f].contains(&j)) {
            return false;
        }
        let removed_before = self.in_scope(scope).any(|(r, e)| {
            matches!(&e.kind, MemberKind::Remove { device } if *device == author)
                && !self.ancestors[&r].contains(&j)
        });
        !removed_before
            && self.ancestors[&j].iter().any(|a| {
                matches!(&self.events[a].kind, MemberKind::Join { device, .. } if *device == author)
                    && self.counts(*a, scope)
            })
    }

    fn is_member(&self, device: DeviceId, scope: &BTreeSet<EventId>) -> bool {
        !self.removed(device, scope)
            && self.in_scope(scope).any(|(j, e)| {
                matches!(&e.kind, MemberKind::Join { device: d, .. } if *d == device)
                    && self.counts(j, scope)
            })
    }

    /// Devices with a removal or a fork in `scope`.
    fn removed_set(&self, scope: &BTreeSet<EventId>) -> BTreeSet<DeviceId> {
        self.in_scope(scope)
            .flat_map(|(_, e)| match &e.kind {
                MemberKind::Remove { device } => vec![*device, e.author],
                _ => vec![e.author],
            })
            .filter(|d| self.removed(*d, scope))
            .collect()
    }

    /// The joins that count over the valid set.
    fn counting(&self) -> BTreeSet<EventId> {
        self.in_scope(&self.valid)
            .filter(|(_, e)| matches!(e.kind, MemberKind::Join { .. }))
            .filter(|(j, _)| self.counts(*j, &self.valid))
            .map(|(j, _)| j)
            .collect()
    }

    fn members(&self, scope: &BTreeSet<EventId>) -> BTreeSet<DeviceId> {
        self.in_scope(scope)
            .filter_map(|(_, e)| match &e.kind {
                MemberKind::Join { device, .. } => Some(*device),
                _ => None,
            })
            .filter(|d| self.is_member(*d, scope))
            .collect()
    }

    fn is_valid(&self, event: &MemberEvent, past: &BTreeSet<EventId>) -> bool {
        if let MemberKind::Rename { device, lan_name } = &event.kind {
            return *device == event.author && is_valid_lan_name(lan_name);
        }
        let signed_before = self
            .in_scope(past)
            .filter(|(_, e)| {
                e.author == event.author && !matches!(e.kind, MemberKind::Rename { .. })
            })
            .count();
        if signed_before >= AUTHOR_EVENTS_MAX || !self.is_member(event.author, past) {
            return false;
        }
        match &event.kind {
            MemberKind::Join { .. } => self.members(past).len() < MAX_GROUP_MEMBERS,
            MemberKind::Remove { device } => self
                .in_scope(past)
                .any(|(_, e)| matches!(&e.kind, MemberKind::Join { device: d, .. } if d == device)),
            _ => false,
        }
    }
}

fn ids_of(events: &[MemberEvent]) -> BTreeSet<EventId> {
    events.iter().map(id).collect()
}

#[test]
fn random_adversarial_graphs_follow_the_rules_in_any_order() {
    let pool = Pool::new();
    for seed in 0..SEEDS {
        let (origin, raw) = random_graph(seed, &pool);
        let anchor = id(&origin);
        let oracle = Oracle::new(&raw, anchor);

        // Soundness and completeness of validity, from the raw input.
        let valid = valid_events(&GROUP, anchor, &raw);
        assert_eq!(ids_of(&valid), oracle.valid, "seed {seed}");

        // I1, I2: exactly the devices whose admission chain precedes every removal on it are members.
        let kept = canonical_events(&GROUP, anchor, &raw);
        let state = membership(&group(&origin, kept.clone()));
        let expected = oracle.members(&oracle.valid);
        assert_eq!(
            state.members.keys().copied().collect::<BTreeSet<_>>(),
            expected,
            "seed {seed}"
        );
        for removed in &state.removed {
            assert!(!state.is_member(*removed), "seed {seed}");
        }
        // Pruning changes nothing: the kept events give the oracle's removed devices, and decide every kept
        // join as the oracle does over everything.
        assert_eq!(
            state.removed,
            oracle.removed_set(&oracle.valid),
            "seed {seed}"
        );
        let kept_ids = ids_of(&kept);
        let counting_kept = counting_joins(&GROUP, anchor, &kept);
        let oracle_counting = oracle.counting();
        assert_eq!(
            counting_kept,
            oracle_counting.intersection(&kept_ids).copied().collect(),
            "seed {seed}"
        );
        assert_eq!(
            counting_joins(&GROUP, anchor, &raw),
            oracle_counting,
            "seed {seed}"
        );
        let unpruned = membership(&group(&origin, valid.clone()));
        assert_eq!(state, unpruned, "seed {seed}");
        assert_eq!(canonical_events(&GROUP, anchor, &kept), kept, "seed {seed}");

        // I3: removals only grow as events arrive (every prefix of the canonical order is a causal past).
        for cut in 1..valid.len() {
            let earlier = membership(&group(&origin, valid[..cut].to_vec()));
            assert!(
                earlier.removed.is_subset(&unpruned.removed),
                "seed {seed} cut {cut}"
            );
        }

        // I4: the order events arrive in changes nothing.
        let mut reversed = raw.clone();
        reversed.reverse();
        let mut rotated = raw.clone();
        rotated.rotate_left(raw.len() / 3);
        for other in [reversed, rotated] {
            assert_eq!(
                canonical_events(&GROUP, anchor, &other),
                kept,
                "seed {seed}"
            );
        }

        converge(seed, &origin, &raw);
    }
}

/// Three devices each hold a causally closed part of the events; after merging with each other in turn,
/// they hold the same events and agree with the members of all their parts together.
fn converge(seed: u64, origin: &MemberEvent, raw: &[MemberEvent]) {
    let anchor = id(origin);
    let by_id: BTreeMap<EventId, &MemberEvent> = raw.iter().map(|e| (id(e), e)).collect();
    let mut rng = Rng(seed ^ 0xC0FF_EE00);
    let parts: Vec<Vec<MemberEvent>> = (0..3)
        .map(|_| {
            let mut picked: BTreeSet<EventId> = BTreeSet::from([anchor]);
            let mut stack: Vec<EventId> =
                raw.iter().filter(|_| rng.below(3) == 0).map(id).collect();
            while let Some(e) = stack.pop() {
                if let Some(event) = by_id.get(&e)
                    && picked.insert(e)
                {
                    stack.extend(event.parents.iter().copied());
                }
            }
            picked
                .iter()
                .filter_map(|i| by_id.get(i).map(|e| (*e).clone()))
                .collect()
        })
        .collect();
    let mut stores: Vec<Vec<MemberEvent>> = parts
        .iter()
        .map(|part| canonical_events(&GROUP, anchor, part))
        .collect();
    for _ in 0..2 {
        for (a, b) in [(0, 1), (1, 2), (2, 0), (0, 2)] {
            let union: Vec<MemberEvent> = stores[a].iter().chain(&stores[b]).cloned().collect();
            let merged = canonical_events(&GROUP, anchor, &union);
            stores[a].clone_from(&merged);
            stores[b] = merged;
        }
    }
    assert_eq!(stores[0], stores[1], "seed {seed}");
    assert_eq!(stores[1], stores[2], "seed {seed}");
    let together: Vec<MemberEvent> = parts.concat();
    let oracle = Oracle::new(&together, anchor);
    let state = membership(&group(origin, stores[0].clone()));
    assert_eq!(
        state.members.keys().copied().collect::<BTreeSet<_>>(),
        oracle.members(&oracle.valid),
        "seed {seed}"
    );
    assert_eq!(
        state.removed,
        oracle.removed_set(&oracle.valid),
        "seed {seed}"
    );
    let store_ids = ids_of(&stores[0]);
    assert_eq!(
        counting_joins(&GROUP, anchor, &stores[0]),
        oracle
            .counting()
            .intersection(&store_ids)
            .copied()
            .collect(),
        "seed {seed}"
    );
}
