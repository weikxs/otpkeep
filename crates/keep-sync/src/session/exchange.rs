//! The data phase over the channel (design/06-sync.md §5.4 ⑥).
//!
//! The joiner speaks first at every step and the opener answers, so neither side ever waits on a full buffer
//! while the other does the same:
//!
//! 1. membership events; both check that both devices are members (a removal stops the session, and both keep
//!    the merged events). A group made by an earlier version, or held under another root, stops the session
//!    (`REPAIR_NEEDED`);
//! 2. a hash of every entry;
//! 3. the entries the other side lacks or holds differently, and all tombstones, in batches;
//! 4. the opener merges and removes duplicate keys and sends what that changed; the joiner merges the same;
//! 5. both state digests; only equal digests let the caller commit.
//!
//! Timestamps from the other side more than a day ahead stop the session (`PEER_CLOCK`). Nothing is written
//! here: the caller commits the returned state.

use std::collections::BTreeMap;

use keep_vault::history::HistoryField;
use keep_vault::{
    DeviceId, Entry, EntryId, Hlc, MemberEvent, SyncGroup, Tombstone, VaultDoc, encode_sync_state,
};
use tokio::io::{AsyncRead, AsyncWrite};

use super::data::{Data, partial};
use super::{held_by_peer_only_if_seen, next_stamp, overwritten, share_membership, with_presence};
use crate::channel::MAX_MESSAGE;
use crate::channel::message::{ErrorCode, Message};
use crate::channel::noise::Channel;
use crate::digest::{check_peer_clock, state_digest};
use crate::housekeeping::dedupe;
use crate::lan::window::SESSION_MAX_MS;
use crate::membership::{MAX_GROUP_EVENTS, membership, merge_member_events};
use crate::merge::merge;

/// Aim for batches well under the message limit.
const BATCH_TARGET: usize = MAX_MESSAGE / 2;
/// Membership events go in smaller batches, since their size is only estimated.
const GROUP_BATCH_TARGET: usize = MAX_MESSAGE / 8;
/// A generous upper bound for the encoded size of an event besides its kind and parents.
const EVENT_OVERHEAD: usize = 256;
/// The most membership events taken from a peer in one session.
const MAX_RECEIVED_EVENTS: usize = 2 * MAX_GROUP_EVENTS;

/// Why the data phase stopped. Nothing is to be written, except `keep` after a removal.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// A device was removed (`REMOVED`), or the group could not keep all membership events and needs a new
    /// pairing (`REPAIR_NEEDED`): write `keep`, which adds only the membership events (and that mark).
    #[error("the sync stopped over membership: {}", .code.as_str())]
    Removed {
        /// This side's state with both sides' membership events.
        keep: Box<VaultDoc>,
        /// `REMOVED` or `REPAIR_NEEDED`.
        code: ErrorCode,
    },
    /// This side or the other stopped with this code.
    #[error("the sync stopped: {}", .0.as_str())]
    Stopped(ErrorCode),
    /// The connection failed.
    #[error("the connection was lost")]
    Lost,
}

/// What this side commits.
#[derive(Debug, Clone)]
pub struct Exchanged {
    /// The new state. It counts the other device as holding a tombstone only when that device sent it (or was
    /// already known to hold it): the other side may still fail to save this result.
    pub doc: VaultDoc,
    /// Entries moved to the trash as duplicates (opener only).
    pub deduped: Vec<EntryId>,
    /// The digest both sides agreed on: that of the merged state, before the other device was dropped from the
    /// holders of tombstones it has not been seen to hold (see `doc`).
    pub digest: [u8; 32],
    /// Names and notes the merge replaced, for this side's edit history.
    pub overwritten: Vec<(EntryId, HistoryField, String)>,
}

/// The opener's data phase.
///
/// # Errors
///
/// Returns [`SessionError`].
pub async fn exchange_as_opener<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    ours: &VaultDoc,
    me: DeviceId,
    peer: DeviceId,
    now_ms: u64,
) -> Result<Exchanged, SessionError> {
    let participants = [me, peer];
    precheck(channel, ours, peer).await?;
    let their_group = expect_group(channel, ours, now_ms).await?;
    send_group(channel, ours).await?;
    if let Err(error) = check_members(ours, &their_group, &participants) {
        return Err(tell(channel, error).await);
    }
    let their_summary = expect_summary(channel)
        .await
        .map_err(|error| keep_on_stop(error, ours, &their_group))?;
    send(channel, Data::Summary(summary(ours))).await?;
    let (entries, tombstones) = receive_entries(channel).await?;
    let received = partial(entries, tombstones, Some(their_group), ours.clock);
    refuse_far_future(channel, &received, now_ms).await?;
    send_entries(
        channel,
        missing_for(ours, &their_summary),
        ours.tombstones.clone(),
    )
    .await?;
    let merged = merge(ours, &received, &participants);
    let (cleaned, deduped) = dedupe(&merged, now_ms);
    send_entries(channel, changed(&merged, &cleaned), Vec::new()).await?;
    let doc = with_presence(cleaned, &participants, next_stamp(&merged, now_ms));
    let digest = state_digest(&doc);
    let theirs = expect_digest(channel).await?;
    send(channel, Data::Digest(digest)).await?;
    agree(theirs, digest)?;
    let doc = held_by_peer_only_if_seen(doc, peer, &ours.tombstones, &received.tombstones);
    Ok(Exchanged {
        overwritten: overwritten(ours, &doc),
        doc,
        deduped,
        digest,
    })
}

/// The joiner's data phase.
///
/// # Errors
///
/// Returns [`SessionError`].
pub async fn exchange_as_joiner<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    ours: &VaultDoc,
    me: DeviceId,
    peer: DeviceId,
    now_ms: u64,
) -> Result<Exchanged, SessionError> {
    let participants = [peer, me];
    // The opener's window bounds its side by `SESSION_MAX`; this bounds the joiner's, unless the caller set a
    // shorter limit already.
    if channel.deadline().is_none() {
        channel.set_deadline(Some(
            tokio::time::Instant::now() + std::time::Duration::from_millis(SESSION_MAX_MS),
        ));
    }
    precheck(channel, ours, peer).await?;
    send_group(channel, ours).await?;
    let their_group = expect_group(channel, ours, now_ms).await?;
    if let Err(error) = check_members(ours, &their_group, &participants) {
        return Err(tell(channel, error).await);
    }
    send(channel, Data::Summary(summary(ours))).await?;
    let their_summary = expect_summary(channel)
        .await
        .map_err(|error| keep_on_stop(error, ours, &their_group))?;
    send_entries(
        channel,
        missing_for(ours, &their_summary),
        ours.tombstones.clone(),
    )
    .await?;
    let (entries, tombstones) = receive_entries(channel).await?;
    let received = partial(entries, tombstones, Some(their_group), ours.clock);
    refuse_far_future(channel, &received, now_ms).await?;
    let merged = merge(ours, &received, &participants);
    let (changes, _) = receive_entries(channel).await?;
    let merged = merge(
        &merged,
        &partial(changes, Vec::new(), None, merged.clock),
        &participants,
    );
    let doc = with_presence(merged.clone(), &participants, next_stamp(&merged, now_ms));
    let digest = state_digest(&doc);
    send(channel, Data::Digest(digest)).await?;
    let theirs = expect_digest(channel).await?;
    agree(theirs, digest)?;
    let doc = held_by_peer_only_if_seen(doc, peer, &ours.tombstones, &received.tombstones);
    Ok(Exchanged {
        overwritten: overwritten(ours, &doc),
        doc,
        deduped: Vec::new(),
        digest,
    })
}

/// The peer's group, refused when its timestamps are far ahead.
async fn expect_group<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    ours: &VaultDoc,
    now_ms: u64,
) -> Result<SyncGroup, SessionError> {
    let group = receive_group(channel).await?;
    refuse_far_future(
        channel,
        &partial(vec![], vec![], Some(group.clone()), ours.clock),
        now_ms,
    )
    .await?;
    Ok(group)
}

/// Before anything about the group is sent: the peer must be a member by what this side knows. A device this
/// side knows to be removed is told only that it is not in the group.
async fn precheck<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    ours: &VaultDoc,
    peer: DeviceId,
) -> Result<(), SessionError> {
    let code = match ours.group.as_ref() {
        None => Some(ErrorCode::NotInGroup),
        Some(group) if group.anchor.is_none() => Some(ErrorCode::RepairNeeded),
        Some(group) => (!membership(group).is_member(peer)).then_some(ErrorCode::NotInGroup),
    };
    match code {
        None => Ok(()),
        Some(code) => Err(stop(channel, code).await),
    }
}

/// Sends this side's group in batches that each fit a message, then `Done`.
pub(crate) async fn send_group<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    doc: &VaultDoc,
) -> Result<(), SessionError> {
    let group = doc
        .group
        .clone()
        .ok_or(SessionError::Stopped(ErrorCode::NotInGroup))?;
    let mut batches: Vec<Vec<MemberEvent>> = vec![Vec::new()];
    let mut size = 0;
    for event in &group.events {
        let event_size = EVENT_OVERHEAD + event.parents.len() * 32 + member_kind_size(event);
        if size + event_size > GROUP_BATCH_TARGET && batches.last().is_some_and(|b| !b.is_empty()) {
            batches.push(Vec::new());
            size = 0;
        }
        size += event_size;
        if let Some(batch) = batches.last_mut() {
            batch.push(event.clone());
        }
    }
    for events in batches {
        let part = SyncGroup {
            events,
            ..group.clone()
        };
        send(
            channel,
            Data::Events(partial(Vec::new(), Vec::new(), Some(part), doc.clock)),
        )
        .await?;
    }
    send(channel, Data::Done).await
}

/// Receives the peer's group as [`send_group`] sends it.
pub(crate) async fn receive_group<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
) -> Result<SyncGroup, SessionError> {
    let mut group: Option<SyncGroup> = None;
    loop {
        match receive(channel).await? {
            Data::Events(doc) => {
                let Some(part) = doc.group else {
                    return Err(protocol(channel).await);
                };
                match group.as_mut() {
                    None => group = Some(part),
                    Some(group) if group.group_id == part.group_id => {
                        group.events.extend(part.events);
                        if group.events.len() > MAX_RECEIVED_EVENTS {
                            return Err(stop(channel, ErrorCode::TooLarge).await);
                        }
                    }
                    Some(_) => return Err(protocol(channel).await),
                }
            }
            Data::Done => match group {
                Some(group) => return Ok(group),
                None => return Err(protocol(channel).await),
            },
            _ => return Err(protocol(channel).await),
        }
    }
}

fn member_kind_size(event: &MemberEvent) -> usize {
    keep_vault::encode_member_kind(&event.kind).len()
}

/// Both must be members by everything both know; a removal keeps the merged events.
fn check_members(
    ours: &VaultDoc,
    theirs: &SyncGroup,
    participants: &[DeviceId; 2],
) -> Result<(), SessionError> {
    let group = ours
        .group
        .as_ref()
        .ok_or(SessionError::Stopped(ErrorCode::NotInGroup))?;
    if group.group_id != theirs.group_id {
        return Err(SessionError::Stopped(ErrorCode::NotInGroup));
    }
    if group.anchor.is_none() || theirs.anchor != group.anchor {
        return Err(SessionError::Stopped(ErrorCode::RepairNeeded));
    }
    let merged = merge_member_events(&group.group_id, group.anchor, &group.events, &theirs.events);
    // A group that needs a new pairing still passes its membership events on (its removals above all), then
    // stops. Only this side's own mark or the merge's own overflow counts: the other side's mark is its claim.
    let overflow = merged.overflow || group.needs_repair;
    let members = membership(&SyncGroup {
        events: merged.events,
        ..group.clone()
    });
    let removed = participants.iter().any(|d| members.is_removed(*d));
    if overflow || removed {
        let their_doc = partial(Vec::new(), Vec::new(), Some(theirs.clone()), ours.clock);
        let (keep, _) = share_membership(ours, &their_doc);
        let code = if overflow {
            ErrorCode::RepairNeeded
        } else {
            ErrorCode::Removed
        };
        return Err(SessionError::Removed {
            keep: Box::new(keep),
            code,
        });
    }
    if !participants.iter().all(|d| members.is_member(*d)) {
        return Err(SessionError::Stopped(ErrorCode::NotInGroup));
    }
    Ok(())
}

async fn refuse_far_future<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    received: &VaultDoc,
    now_ms: u64,
) -> Result<(), SessionError> {
    if check_peer_clock(received, now_ms).is_ok() {
        return Ok(());
    }
    let _ = channel
        .send(&Message::Error(ErrorCode::PeerClock).encode())
        .await;
    Err(SessionError::Stopped(ErrorCode::PeerClock))
}

/// A hash of each entry's complete state.
fn summary(doc: &VaultDoc) -> Vec<(EntryId, [u8; 32])> {
    doc.entries.iter().map(|e| (e.id, entry_hash(e))).collect()
}

fn entry_hash(entry: &Entry) -> [u8; 32] {
    *blake3::hash(&encode_sync_state(&[entry], &[], &[])).as_bytes()
}

/// Our entries the other side lacks or holds differently.
fn missing_for(ours: &VaultDoc, their_summary: &[(EntryId, [u8; 32])]) -> Vec<Entry> {
    let theirs: BTreeMap<EntryId, [u8; 32]> = their_summary.iter().copied().collect();
    ours.entries
        .iter()
        .filter(|e| theirs.get(&e.id) != Some(&entry_hash(e)))
        .cloned()
        .collect()
}

/// Entries of `after` that differ from `before`.
fn changed(before: &VaultDoc, after: &VaultDoc) -> Vec<Entry> {
    let before: BTreeMap<EntryId, &Entry> = before.entries.iter().map(|e| (e.id, e)).collect();
    after
        .entries
        .iter()
        .filter(|e| before.get(&e.id) != Some(e))
        .cloned()
        .collect()
}

async fn send_entries<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    entries: Vec<Entry>,
    tombstones: Vec<Tombstone>,
) -> Result<(), SessionError> {
    let clock = Hlc {
        wall_ms: 0,
        logical: 0,
        device: keep_vault::DeviceTag([0; 8]),
    };
    let mut batch: Vec<Entry> = Vec::new();
    let mut size = 0;
    let mut tombstones = Some(tombstones);
    for entry in entries {
        let entry_size = encode_sync_state(&[&entry], &[], &[]).len();
        if !batch.is_empty() && size + entry_size > BATCH_TARGET {
            let full = std::mem::take(&mut batch);
            send(
                channel,
                Data::Entries(partial(
                    full,
                    tombstones.take().unwrap_or_default(),
                    None,
                    clock,
                )),
            )
            .await?;
            size = 0;
        }
        size += entry_size;
        batch.push(entry);
    }
    if !batch.is_empty() || tombstones.as_ref().is_some_and(|t| !t.is_empty()) {
        send(
            channel,
            Data::Entries(partial(
                batch,
                tombstones.take().unwrap_or_default(),
                None,
                clock,
            )),
        )
        .await?;
    }
    send(channel, Data::Done).await
}

async fn receive_entries<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
) -> Result<(Vec<Entry>, Vec<Tombstone>), SessionError> {
    let (mut entries, mut tombstones) = (Vec::new(), Vec::new());
    loop {
        match receive(channel).await? {
            Data::Entries(batch) => {
                entries.extend(batch.entries);
                tombstones.extend(batch.tombstones);
            }
            Data::Done => return Ok((entries, tombstones)),
            _ => return Err(protocol(channel).await),
        }
    }
}

async fn expect_summary<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
) -> Result<Vec<(EntryId, [u8; 32])>, SessionError> {
    match receive(channel).await? {
        Data::Summary(items) => Ok(items),
        _ => Err(protocol(channel).await),
    }
}

async fn expect_digest<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
) -> Result<[u8; 32], SessionError> {
    match receive(channel).await? {
        Data::Digest(digest) => Ok(digest),
        _ => Err(protocol(channel).await),
    }
}

fn agree(theirs: [u8; 32], ours: [u8; 32]) -> Result<(), SessionError> {
    if theirs == ours {
        return Ok(());
    }
    tracing::error!("state digests differ after the sync");
    Err(SessionError::Stopped(ErrorCode::DigestMismatch))
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    data: Data,
) -> Result<(), SessionError> {
    let message = Message::Data(data.encode());
    channel
        .send(&message.encode())
        .await
        .map_err(|error| match error {
            crate::channel::noise::ChannelError::TooLarge => {
                SessionError::Stopped(ErrorCode::TooLarge)
            }
            _ => SessionError::Lost,
        })
}

async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
) -> Result<Data, SessionError> {
    loop {
        let bytes = channel.recv().await.map_err(|error| match error {
            crate::channel::noise::ChannelError::TooLarge => {
                SessionError::Stopped(ErrorCode::TooLarge)
            }
            _ => SessionError::Lost,
        })?;
        match Message::decode(&bytes) {
            Some(Message::Data(inner)) => {
                return Data::decode(&inner).ok_or(SessionError::Stopped(ErrorCode::Protocol));
            }
            Some(Message::Keepalive) => {}
            Some(Message::Error(code)) => return Err(SessionError::Stopped(code)),
            _ => return Err(SessionError::Stopped(ErrorCode::Protocol)),
        }
    }
}

async fn protocol<S: AsyncRead + AsyncWrite + Unpin>(channel: &mut Channel<S>) -> SessionError {
    stop(channel, ErrorCode::Protocol).await
}

/// Tells the peer why this side stops over membership, so it can keep the membership events too.
async fn tell<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    error: SessionError,
) -> SessionError {
    if let SessionError::Removed { code, .. } = &error {
        let _ = channel.send(&Message::Error(*code).encode()).await;
    }
    error
}

/// The peer stopped over membership right after the membership events were exchanged: keep them too.
fn keep_on_stop(error: SessionError, ours: &VaultDoc, theirs: &SyncGroup) -> SessionError {
    match error {
        SessionError::Stopped(code @ (ErrorCode::RepairNeeded | ErrorCode::Removed)) => {
            let their_doc = partial(Vec::new(), Vec::new(), Some(theirs.clone()), ours.clock);
            let (keep, _) = share_membership(ours, &their_doc);
            SessionError::Removed {
                keep: Box::new(keep),
                code,
            }
        }
        other => other,
    }
}

/// Tells the peer why this side stops.
async fn stop<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut Channel<S>,
    code: ErrorCode,
) -> SessionError {
    let _ = channel.send(&Message::Error(code).encode()).await;
    SessionError::Stopped(code)
}

#[cfg(test)]
mod tests;
