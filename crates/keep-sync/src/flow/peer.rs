//! Checking who is on the other end of a sync handshake (design/06-sync.md §5.4 ②).

use keep_vault::{DeviceId, Platform, VaultDoc};

use crate::channel::PROTOCOL_VERSION;
use crate::channel::hello::{Hello, common_version};
use crate::channel::message::ErrorCode;
use crate::identity::full_fingerprint;
use crate::membership::membership;

/// The other device, as shown to the person deciding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    /// Its identity.
    pub device: DeviceId,
    /// Its LAN name: the name it signed as a member, or else what it says in its introduction.
    pub lan_name: String,
    /// Whether `lan_name` is the name the device signed as a member. A device that is not a member yet (in
    /// pairing), or a member that never named itself, only says its name; show such a name as unconfirmed.
    pub name_verified: bool,
    /// Its platform.
    pub platform: Platform,
    /// Its full fingerprint, for the "allow" prompt.
    pub fingerprint: String,
}

/// The peer must speak a common version, be a member of our group by what this device knows, and have
/// proved the exchange key its join recorded. Neither failure counts as a wrong code.
///
/// # Errors
///
/// Returns the code to send: `VERSION_MISMATCH`, `REPAIR_NEEDED` (a group made by an earlier version) or
/// `NOT_IN_GROUP` (also to a removed device, which learns nothing more).
pub fn check_member(
    doc: &VaultDoc,
    hello: &Hello,
    remote_static: [u8; 32],
) -> Result<PeerInfo, ErrorCode> {
    if common_version(&[PROTOCOL_VERSION], &hello.versions).is_none() {
        return Err(ErrorCode::VersionMismatch);
    }
    let group = doc.group.as_ref().ok_or(ErrorCode::NotInGroup)?;
    if group.anchor.is_none() {
        return Err(ErrorCode::RepairNeeded);
    }
    let members = membership(group);
    let member = members
        .members
        .get(&hello.device)
        .ok_or(ErrorCode::NotInGroup)?;
    if member.dx_public != remote_static {
        return Err(ErrorCode::NotInGroup);
    }
    let (lan_name, name_verified) = member
        .lan_name
        .clone()
        .map_or_else(|| (hello.lan_name.clone(), false), |name| (name, true));
    Ok(PeerInfo {
        device: hello.device,
        lan_name,
        name_verified,
        platform: member.platform,
        fingerprint: full_fingerprint(hello.device),
    })
}
