//! Membership in the causal format (design/06-sync.md §1.3).
//!
//! The events form a graph: each names the events its author had seen. Only events that descend from the
//! group's root through known parents count, and timestamps decide nothing. The rules fail closed: when in
//! doubt a device is removed or not admitted, never the reverse.
//!
//! - **Validity.** An event is kept only if its author was a member in the event's own causal past, by these
//!   rules applied to that past. Anything else (fresh keys, devices acting after seeing their removal,
//!   removals of devices that never joined, an author's events beyond [`AUTHOR_EVENTS_MAX`], joins when the
//!   past already has the most members allowed) is dropped when the graph is built, so it can neither count
//!   nor become anyone's parent. Names are never parents.
//! - **No forks.** An honest device always names its own latest event, so its events form a chain. Two of a
//!   device's events (names aside) that do not see each other prove a fork: the device counts as removed, and
//!   its joins count only if they are in the causal past of every one of its forked events. A device that
//!   forks by accident (an old backup restored, a lost save) loses only what it signed from the fork on;
//!   one that forks on purpose gains nothing. Only its own signatures can make a fork.
//! - **Removals always count.** A kept removal removes its target for good; nothing ever cancels it, so
//!   devices that remove each other concurrently are both removed.
//! - **Joins count only before every removal of their author.** A join by `a` counts only if it is in the
//!   causal past of every removal of `a`, and `a`'s own admitting join counts by the same rule, back to the
//!   root.
//! - A member is a device with a counting join, no removal and no fork. A device renames only itself; its
//!   causally latest valid name counts while it is a member.
//!
//! The group keeps what decides the result (see [`Graph::kept`]); what a removed or forked device signed
//! that decides nothing is not kept, so floods cost nothing.

use std::collections::{BTreeMap, BTreeSet};

use keep_vault::{DeviceId, MemberEvent, MemberKind};

use super::event::{EventId, event_id, is_causal, is_root};
use super::{MAX_GROUP_MEMBERS, Member, Membership};
use crate::channel::hello::is_valid_lan_name;

/// The most events besides names a group keeps (design/10-reference.md §2). Beyond it the group keeps every
/// removal with its ancestry and no longer syncs: its devices pair again.
pub const MAX_GROUP_EVENTS: usize = 4096;
/// The most events besides names one device may sign in a group's life; later ones are dropped. Honest use
/// (one event per device admitted or removed) stays far below.
pub const AUTHOR_EVENTS_MAX: usize = 128;

/// A set of event positions.
#[derive(Clone)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }

    fn set(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }

    fn has(&self, index: usize) -> bool {
        (self.0[index / 64] & (1 << (index % 64))) != 0
    }

    fn union(&mut self, other: &Self) {
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }
}

/// Answers cached for one scope.
#[derive(Default)]
struct Memo {
    counts: BTreeMap<usize, bool>,
    forked: BTreeMap<DeviceId, bool>,
    forks: BTreeMap<DeviceId, Vec<usize>>,
}

/// Where a question is asked: inside one event's causal past, or over the whole graph.
#[derive(Clone, Copy)]
enum Scope<'b> {
    Within(&'b Bits),
    Everything,
}

impl Scope<'_> {
    fn has(self, index: usize) -> bool {
        match self {
            Self::Within(past) => past.has(index),
            Self::Everything => true,
        }
    }
}

/// The kept events, in a canonical topological order (the root first), with what the rules need.
pub(crate) struct Graph<'a> {
    events: Vec<&'a MemberEvent>,
    ids: Vec<EventId>,
    /// Strict ancestors of each event.
    past: Vec<Bits>,
    /// Whether some event other than a name names it as a parent.
    has_child: Vec<bool>,
    /// Kept joins of each device, by position.
    joins: BTreeMap<DeviceId, Vec<usize>>,
    /// Kept removals of each device, by position.
    removes: BTreeMap<DeviceId, Vec<usize>>,
    /// Kept events besides names of each author, in canonical order.
    by_author: BTreeMap<DeviceId, Vec<usize>>,
    /// Kept parents of each event.
    parents: Vec<Vec<usize>>,
}

impl<'a> Graph<'a> {
    /// Builds the graph of `events` rooted at `anchor`, keeping only valid events (see the module comment).
    pub(crate) fn build(group_id: &[u8; 16], anchor: EventId, events: &'a [MemberEvent]) -> Self {
        let mut by_id: BTreeMap<EventId, &'a MemberEvent> = BTreeMap::new();
        for event in events.iter().filter(|e| is_causal(e)) {
            by_id
                .entry(event_id(group_id, event))
                .and_modify(|kept| {
                    if event.signature < kept.signature {
                        *kept = event;
                    }
                })
                .or_insert(event);
        }
        let mut graph = Self {
            events: Vec::new(),
            ids: Vec::new(),
            past: Vec::new(),
            has_child: Vec::new(),
            joins: BTreeMap::new(),
            removes: BTreeMap::new(),
            by_author: BTreeMap::new(),
            parents: Vec::new(),
        };
        let Some(root) = by_id.get(&anchor).copied().filter(|r| is_root(group_id, r)) else {
            return graph;
        };
        let capacity = by_id.len();
        let mut children: BTreeMap<EventId, Vec<EventId>> = BTreeMap::new();
        let mut waiting: BTreeMap<EventId, usize> = BTreeMap::new();
        for (id, event) in &by_id {
            if *id == anchor || is_root(group_id, event) {
                continue;
            }
            let parents: BTreeSet<&EventId> = event.parents.iter().collect();
            waiting.insert(*id, parents.len());
            for parent in parents {
                children.entry(*parent).or_default().push(*id);
            }
        }
        let mut position: BTreeMap<EventId, usize> = BTreeMap::new();
        let mut ready: BTreeSet<EventId> = BTreeSet::from([anchor]);
        while let Some(id) = ready.pop_first() {
            let event = if id == anchor { root } else { by_id[&id] };
            let mut past = Bits::new(capacity);
            let mut parents = Vec::new();
            for parent in &event.parents {
                if let Some(&p) = position.get(parent) {
                    past.set(p);
                    past.union(&graph.past[p]);
                    parents.push(p);
                }
            }
            if id != anchor && !graph.admits(event, &past) {
                continue;
            }
            let here = graph.push(id, event, past, &parents);
            position.insert(id, here);
            if matches!(event.kind, MemberKind::Rename { .. }) {
                continue;
            }
            for child in children.get(&id).into_iter().flatten() {
                if let Some(left) = waiting.get_mut(child) {
                    *left -= 1;
                    if *left == 0 {
                        ready.insert(*child);
                    }
                }
            }
        }
        graph
    }

    /// Whether `event`, whose causal past is `past`, is valid.
    fn admits(&self, event: &MemberEvent, past: &Bits) -> bool {
        let within = Scope::Within(past);
        let memo = &mut Memo::default();
        if let MemberKind::Rename { device, lan_name } = &event.kind {
            return *device == event.author && is_valid_lan_name(lan_name);
        }
        let signed_before = self
            .by_author
            .get(&event.author)
            .into_iter()
            .flatten()
            .filter(|&&e| past.has(e))
            .count();
        if signed_before >= AUTHOR_EVENTS_MAX || !self.is_member(event.author, within, memo) {
            return false;
        }
        match &event.kind {
            MemberKind::Join { .. } => self.member_count(within, memo) < MAX_GROUP_MEMBERS,
            MemberKind::Remove { device } => self
                .joins
                .get(device)
                .into_iter()
                .flatten()
                .any(|&j| past.has(j)),
            MemberKind::Rename { .. } | MemberKind::Other { .. } => false,
        }
    }

    fn push(
        &mut self,
        id: EventId,
        event: &'a MemberEvent,
        past: Bits,
        parents: &[usize],
    ) -> usize {
        let here = self.events.len();
        if !matches!(event.kind, MemberKind::Rename { .. }) {
            for &p in parents {
                self.has_child[p] = true;
            }
        }
        match &event.kind {
            MemberKind::Join { device, .. } => self.joins.entry(*device).or_default().push(here),
            MemberKind::Remove { device } => self.removes.entry(*device).or_default().push(here),
            _ => {}
        }
        if !matches!(event.kind, MemberKind::Rename { .. }) {
            self.by_author.entry(event.author).or_default().push(here);
        }
        self.events.push(event);
        self.ids.push(id);
        self.past.push(past);
        self.has_child.push(false);
        self.parents.push(parents.to_vec());
        here
    }

    /// Whether join `j` counts in `scope`: it is in the past of every removal of its author there, and so is
    /// a join admitting the author, back to the root. `memo` caches answers for this scope.
    fn counts(&self, j: usize, scope: Scope<'_>, memo: &mut Memo) -> bool {
        if j == 0 {
            return true;
        }
        if let Some(known) = memo.counts.get(&j) {
            return *known;
        }
        let author = self.events[j].author;
        let removed_before = !self.before_fork(j, author, scope, memo)
            || self
                .removes
                .get(&author)
                .into_iter()
                .flatten()
                .any(|&r| scope.has(r) && !self.past[r].has(j));
        // Admitting joins are strictly earlier, so this recursion ends.
        let answer = !removed_before
            && self
                .joins
                .get(&author)
                .into_iter()
                .flatten()
                .any(|&admitting| {
                    self.past[j].has(admitting) && self.counts(admitting, scope, memo)
                });
        memo.counts.insert(j, answer);
        answer
    }

    /// Whether `device`'s events besides names in `scope` fail to form a chain.
    fn is_forked(&self, device: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> bool {
        if let Some(known) = memo.forked.get(&device) {
            return *known;
        }
        let mut previous: Option<usize> = None;
        let mut forked = false;
        for &e in self.by_author.get(&device).into_iter().flatten() {
            if !scope.has(e) {
                continue;
            }
            // In canonical order, a chain has each event seeing the one before.
            if previous.is_some_and(|p| !self.past[e].has(p)) {
                forked = true;
                break;
            }
            previous = Some(e);
        }
        memo.forked.insert(device, forked);
        forked
    }

    /// The device's events besides names in `scope` that do not see another of its events there: its forks.
    fn fork_events(&self, device: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> Vec<usize> {
        if !self.is_forked(device, scope, memo) {
            return Vec::new();
        }
        if let Some(known) = memo.forks.get(&device) {
            return known.clone();
        }
        let own: Vec<usize> = self
            .by_author
            .get(&device)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&e| scope.has(e))
            .collect();
        let forks: Vec<usize> = own
            .iter()
            .copied()
            .filter(|&e| own.iter().any(|&f| self.conflict(e, f)))
            .collect();
        memo.forks.insert(device, forks.clone());
        forks
    }

    /// Two events, neither of which sees the other.
    fn conflict(&self, e: usize, f: usize) -> bool {
        e != f && !self.past[e].has(f) && !self.past[f].has(e)
    }

    /// Whether `j`, by `author`, is in the causal past of every fork of `author` in `scope` (true when there is
    /// none). A device that forks loses only what it signed from the fork on.
    fn before_fork(&self, j: usize, author: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> bool {
        self.fork_events(author, scope, memo)
            .iter()
            .all(|&f| self.past[f].has(j))
    }

    fn is_removed(&self, device: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> bool {
        self.removes
            .get(&device)
            .into_iter()
            .flatten()
            .any(|&r| scope.has(r))
            || self.is_forked(device, scope, memo)
    }

    fn is_member(&self, device: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> bool {
        !self.is_removed(device, scope, memo) && self.counting_join(device, scope, memo).is_some()
    }

    /// The device's first counting join in `scope`.
    fn counting_join(&self, device: DeviceId, scope: Scope<'_>, memo: &mut Memo) -> Option<usize> {
        self.joins
            .get(&device)
            .into_iter()
            .flatten()
            .copied()
            .find(|&j| scope.has(j) && self.counts(j, scope, memo))
    }

    fn member_count(&self, scope: Scope<'_>, memo: &mut Memo) -> usize {
        self.joins
            .keys()
            .filter(|d| self.is_member(**d, scope, memo))
            .count()
    }

    /// How many events besides names the graph keeps.
    pub(crate) fn len_without_names(&self) -> usize {
        self.events
            .iter()
            .filter(|e| !matches!(e.kind, MemberKind::Rename { .. }))
            .count()
    }

    /// The events a new event should follow: those no event other than a name follows, names excluded, in
    /// canonical order.
    pub(crate) fn heads(&self) -> Vec<EventId> {
        (0..self.events.len())
            .filter(|i| {
                !self.has_child[*i] && !matches!(self.events[*i].kind, MemberKind::Rename { .. })
            })
            .map(|i| self.ids[i])
            .collect()
    }

    /// The id of `device`'s latest own event other than a name, and of its counting join.
    pub(crate) fn own_anchors(&self, device: DeviceId) -> Vec<EventId> {
        let latest = (0..self.events.len()).rev().find(|i| {
            self.events[*i].author == device
                && !matches!(self.events[*i].kind, MemberKind::Rename { .. })
        });
        latest
            .into_iter()
            .chain(self.counting_join(device, Scope::Everything, &mut Memo::default()))
            .map(|i| self.ids[i])
            .collect()
    }

    /// The ids of the joins that count over the whole graph (for checks).
    #[cfg(test)]
    pub(crate) fn counting_ids(&self) -> BTreeSet<EventId> {
        let memo = &mut Memo::default();
        (0..self.events.len())
            .filter(|&j| matches!(self.events[j].kind, MemberKind::Join { .. }))
            .filter(|&j| self.counts(j, Scope::Everything, memo))
            .map(|j| self.ids[j])
            .collect()
    }

    /// Every valid event, in canonical order (for checks against a direct reading of the rules).
    #[cfg(test)]
    pub(crate) fn valid(&self) -> Vec<&'a MemberEvent> {
        self.events.clone()
    }

    /// The events the group keeps, in canonical order, and whether some had to be left out to stay within
    /// `limit` events besides names.
    ///
    /// Kept, with all their ancestors: the root; every event of a current member; the counting joins on each
    /// member's admission chain; the first removal of each removed device that ever had a counting join; each
    /// member's latest name; for each forked device the lowest-id pair of its events that do not see each
    /// other; and, for every kept join that does not count, the lowest-id removal or fork that stops it.
    /// Dropping the rest changes no member (only removals of devices that were never members can go), and
    /// keeping the kept set again keeps all of it. Over the limit, every kept removal with its
    /// ancestry is still kept and the rest follows in canonical order while it fits.
    pub(crate) fn kept(&self, limit: usize) -> (Vec<&'a MemberEvent>, bool) {
        let len = self.events.len();
        let state = self.membership();
        let memo = &mut Memo::default();
        let mut keep = Bits::new(len);
        let add = |keep: &mut Bits, i: usize| {
            keep.set(i);
            keep.union(&self.past[i]);
        };
        if len > 0 {
            add(&mut keep, 0);
        }
        let names = self.latest_names();
        for (i, event) in self.events.iter().enumerate() {
            let wanted = match &event.kind {
                MemberKind::Rename { .. } => {
                    state.is_member(event.author) && names.get(&event.author) == Some(&i)
                }
                _ => state.is_member(event.author),
            };
            if wanted {
                add(&mut keep, i);
            }
        }
        for device in state.members.keys() {
            let mut next = self.counting_join(*device, Scope::Everything, memo);
            while let Some(j) = next.filter(|&j| j != 0) {
                add(&mut keep, j);
                next = self.counting_join(self.events[j].author, Scope::Everything, memo);
            }
        }
        // A removal matters only for a device that has a counting join: one without can never become a
        // member, since joins only stop counting as events arrive.
        let mut pinned = Bits::new(len);
        for (target, removals) in &self.removes {
            let ever_admitted = self
                .joins
                .get(target)
                .into_iter()
                .flatten()
                .any(|&j| self.counts(j, Scope::Everything, memo));
            if let (true, Some(&first)) = (ever_admitted, removals.first()) {
                add(&mut keep, first);
                add(&mut pinned, first);
            }
        }
        for (a, b) in self.fork_witnesses(memo) {
            add(&mut keep, a);
            add(&mut keep, b);
            add(&mut pinned, a);
            add(&mut pinned, b);
        }
        loop {
            let mut grew = false;
            for j in 0..len {
                if !keep.has(j) || !matches!(self.events[j].kind, MemberKind::Join { .. }) {
                    continue;
                }
                if let Some(stop) = self.stopper(j, &keep, memo) {
                    add(&mut keep, stop);
                    add(&mut pinned, stop);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        self.within_limit(&keep, &pinned, limit)
    }

    /// For a join that does not count, the lowest-id removal or conflicting event of its author that stops it,
    /// when none that does is kept yet: with it, the kept events alone keep the join from counting.
    fn stopper(&self, j: usize, keep: &Bits, memo: &mut Memo) -> Option<usize> {
        if j == 0 || self.counts(j, Scope::Everything, memo) {
            return None;
        }
        let author = self.events[j].author;
        // A removal of the author that does not see the join stops it; so does one of the author's own events
        // that neither sees nor is seen by the join (with it, the join itself is a fork). Whenever a fork
        // stops the join, such an event exists: a fork event in the join's past has a partner the join does
        // not see either.
        let removals = self
            .removes
            .get(&author)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&r| !self.past[r].has(j));
        let forks = self
            .by_author
            .get(&author)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&f| self.conflict(f, j));
        let stoppers: Vec<usize> = removals.chain(forks).collect();
        if stoppers.iter().any(|&r| keep.has(r)) {
            return None;
        }
        stoppers.into_iter().min_by_key(|&r| self.ids[r])
    }

    /// The kept events, or over `limit` the `pinned` ones (removals, fork evidence and stoppers, with their
    /// ancestry: what keeps devices out) and then the rest in canonical order while it fits.
    fn within_limit(
        &self,
        keep: &Bits,
        pinned: &Bits,
        limit: usize,
    ) -> (Vec<&'a MemberEvent>, bool) {
        let len = self.events.len();
        let is_name = |i: usize| matches!(self.events[i].kind, MemberKind::Rename { .. });
        let without_names = (0..len).filter(|&i| keep.has(i) && !is_name(i)).count();
        if without_names <= limit {
            let kept = (0..len)
                .filter(|&i| keep.has(i))
                .map(|i| self.events[i])
                .collect();
            return (kept, false);
        }
        let mut chosen = pinned.clone();
        if len > 0 {
            chosen.set(0);
        }
        let mut count = (0..len).filter(|&i| chosen.has(i)).count();
        for i in 0..len {
            if chosen.has(i) || !keep.has(i) {
                continue;
            }
            if (!is_name(i) && count >= limit) || !self.parents[i].iter().all(|&p| chosen.has(p)) {
                continue;
            }
            chosen.set(i);
            if !is_name(i) {
                count += 1;
            }
        }
        let kept = (0..len)
            .filter(|&i| chosen.has(i))
            .map(|i| self.events[i])
            .collect();
        (kept, true)
    }

    /// For each forked device, the event with the lowest id among its events that do not see another of its
    /// events, and the lowest-id event it does not see: the same pair in any set that holds them.
    fn fork_witnesses(&self, memo: &mut Memo) -> Vec<(usize, usize)> {
        let authors: Vec<DeviceId> = self.by_author.keys().copied().collect();
        authors
            .into_iter()
            .filter_map(|device| {
                let forks = self.fork_events(device, Scope::Everything, memo);
                let first = forks.iter().copied().min_by_key(|&e| self.ids[e])?;
                let second = forks
                    .iter()
                    .copied()
                    .filter(|&f| self.conflict(first, f))
                    .min_by_key(|&f| self.ids[f])?;
                Some((first, second))
            })
            .collect()
    }

    /// Each author's causally latest name; between names neither had seen, the later timestamp, then the
    /// higher id.
    fn latest_names(&self) -> BTreeMap<DeviceId, usize> {
        let mut names: BTreeMap<DeviceId, Vec<usize>> = BTreeMap::new();
        for (i, event) in self.events.iter().enumerate() {
            if matches!(event.kind, MemberKind::Rename { .. }) {
                names.entry(event.author).or_default().push(i);
            }
        }
        names
            .into_iter()
            .filter_map(|(device, renames)| {
                renames
                    .iter()
                    .copied()
                    .filter(|&r| !renames.iter().any(|&o| self.past[o].has(r)))
                    .max_by_key(|&r| (self.events[r].stamp, self.ids[r]))
                    .map(|r| (device, r))
            })
            .collect()
    }

    /// The members by every kept event.
    pub(crate) fn membership(&self) -> Membership {
        let mut state = Membership {
            founder: self.events.first().map(|root| root.author),
            ..Membership::default()
        };
        let memo = &mut Memo::default();
        let authors: Vec<DeviceId> = self.by_author.keys().copied().collect();
        state.removed = self
            .removes
            .keys()
            .copied()
            .chain(
                authors
                    .into_iter()
                    .filter(|a| self.is_forked(*a, Scope::Everything, memo)),
            )
            .collect();
        state.former.clone_from(&state.removed);
        for device in self.joins.keys() {
            if state.removed.contains(device) {
                continue;
            }
            if let Some(j) = self.counting_join(*device, Scope::Everything, memo)
                && let Some(member) = self.member_from(j)
            {
                state.members.insert(*device, member);
            }
        }
        for (device, r) in self.latest_names() {
            if let (Some(member), MemberKind::Rename { lan_name, .. }) =
                (state.members.get_mut(&device), &self.events[r].kind)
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

    fn member_from(&self, j: usize) -> Option<Member> {
        let event = self.events[j];
        let MemberKind::Join {
            device,
            dx_public,
            dx_cert,
            platform,
        } = &event.kind
        else {
            return None;
        };
        Some(Member {
            device: *device,
            dx_public: *dx_public,
            dx_cert: *dx_cert,
            platform: *platform,
            lan_name: None,
            added_by: event.author,
            added_by_removed: false,
            joined_at: event.stamp,
        })
    }
}
