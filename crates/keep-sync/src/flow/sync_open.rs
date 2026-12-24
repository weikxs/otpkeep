//! The opener's side of a sync window (design/06-sync.md §5.3–5.4).
//!
//! The window runs on a monotonic clock. One connection is handled at a time in its own task; others get
//! `BUSY`. A connection goes through the handshake, the member check, the sync code and the person's "allow",
//! then the data phase. When the code is right the window stops listening and announcing; when a timer runs
//! out or the person closes the window, the connection is dropped and nothing is written.

use std::sync::Arc;
use std::time::Duration;

use keep_vault::{DeviceId, VaultDoc};
use tokio::sync::{mpsc, oneshot};
use tokio::time::interval;
use x25519_dalek::StaticSecret;
use zeroize::Zeroizing;

use super::pair_open::LINGER;
use super::peer::{PeerInfo, check_member};
use super::window_loop::{Progress, run_window};
use crate::channel::code::{CodeCheck, CodeError, Secret, confirm_code};
use crate::channel::hello::Hello;
use crate::channel::message::{ErrorCode, Message};
use crate::channel::noise::{Channel, Purpose, accept_noise};
use crate::lan::window::{CloseReason, Timers, WindowKind};
use crate::session::exchange::{Exchanged, SessionError, exchange_as_opener};
use crate::transport::{Acceptor, BoxLink};

/// Reads the vault as it is now; called when a connection needs it.
pub type CurrentDoc = Arc<dyn Fn() -> VaultDoc + Send + Sync>;
/// The wall clock in Unix milliseconds.
pub type WallClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// What the opener's person is asked or told.
#[derive(Debug)]
pub enum OpenerEvent {
    /// A member entered the right code: allow (`true`) or decline. No answer within `SYNC_ALLOW` declines.
    Request {
        /// Who asks.
        peer: PeerInfo,
        /// The answer.
        answer: oneshot::Sender<bool>,
    },
    /// Pairing: the code was right; the person compares the check code with the other screen and confirms
    /// (`true`) or reports a mismatch. No answer within `PAIR_CONFIRM` cancels.
    CheckCode {
        /// The device being added.
        peer: PeerInfo,
        /// The six-digit check code.
        sas: String,
        /// The answer.
        answer: oneshot::Sender<bool>,
    },
    /// Data is being exchanged.
    Exchanging {
        /// With whom.
        peer: PeerInfo,
    },
}

/// How a sync window ended.
#[derive(Debug)]
pub enum WindowOutcome {
    /// Synced: the caller commits `result.doc`.
    Synced {
        /// The other device.
        peer: PeerInfo,
        /// What to commit.
        result: Box<Exchanged>,
    },
    /// A device turned out to be removed (`REMOVED`), or the group needs a new pairing (`REPAIR_NEEDED`):
    /// commit `keep`, which only adds membership events.
    Removed {
        /// What to commit.
        keep: Box<VaultDoc>,
        /// `REMOVED` or `REPAIR_NEEDED`.
        code: ErrorCode,
    },
    /// The window closed without a sync.
    Closed(CloseReason),
    /// The session stopped with this code.
    Stopped(ErrorCode),
}

/// What the window needs.
pub struct SyncWindow {
    /// This device.
    pub me: DeviceId,
    /// Its X25519 secret.
    pub exchange: StaticSecret,
    /// Its introduction.
    pub hello: Hello,
    /// The code shown on screen.
    pub code: Zeroizing<String>,
    /// The window's random value, also announced.
    pub window_random: [u8; 16],
    /// `WINDOW_WAIT`.
    pub wait_ms: u64,
    /// The session timers.
    pub timers: Timers,
}

/// Runs a sync window until it closes. `announcing` is dropped as soon as no more connections are taken.
pub async fn run_sync_window<A: Send>(
    window: SyncWindow,
    acceptor: Acceptor,
    announcing: A,
    current: CurrentDoc,
    wall: WallClock,
    events: mpsc::Sender<OpenerEvent>,
) -> WindowOutcome {
    let (kind, wait_ms, timers) = (WindowKind::Sync, window.wait_ms, window.timers);
    let shared = Arc::new(window);
    let serve_one = |stream: BoxLink, progress: mpsc::Sender<Progress<WindowOutcome>>| {
        tokio::spawn(serve(
            stream,
            Arc::clone(&shared),
            Arc::clone(&current),
            Arc::clone(&wall),
            events.clone(),
            progress,
        ))
    };
    run_window(kind, wait_ms, timers, acceptor, announcing, serve_one)
        .await
        .unwrap_or_else(WindowOutcome::Closed)
}

/// One connection, from the handshake to the end of the data phase.
async fn serve(
    stream: BoxLink,
    window: Arc<SyncWindow>,
    current: CurrentDoc,
    wall: WallClock,
    events: mpsc::Sender<OpenerEvent>,
    progress: mpsc::Sender<Progress<WindowOutcome>>,
) {
    let report = |p: Progress<WindowOutcome>| {
        let progress = progress.clone();
        async move {
            let _ = progress.send(p).await;
        }
    };
    let Ok((mut channel, hello)) = accept_noise(
        stream,
        Purpose::Sync,
        &window.window_random,
        &window.exchange,
        &window.hello,
    )
    .await
    else {
        return report(Progress::Dropped).await;
    };
    let peer = match check_member(&current(), &hello, channel.remote_static()) {
        Ok(peer) => peer,
        Err(code) => {
            let _ = channel.send(&Message::Error(code).encode()).await;
            // Free the window first; finishing the close may take a moment.
            report(Progress::Dropped).await;
            channel.close(LINGER).await;
            return;
        }
    };
    let secret = Secret::SyncCode(window.code.clone());
    match confirm_code(&mut channel, CodeCheck::Opener(&secret)).await {
        Ok(_) => report(Progress::CodePassed).await,
        Err(CodeError::Wrong) => return report(Progress::CodeFailed).await,
        Err(_) => return report(Progress::Dropped).await,
    }
    let request = |answer| OpenerEvent::Request {
        peer: peer.clone(),
        answer,
    };
    if !ask_person(&mut channel, request, &events, window.timers.keepalive_ms).await {
        let _ = channel
            .send(&Message::Error(ErrorCode::Rejected).encode())
            .await;
        channel.close(LINGER).await;
        return report(Progress::Finished(WindowOutcome::Stopped(
            ErrorCode::Rejected,
        )))
        .await;
    }
    if channel.send(&Message::Agreed.encode()).await.is_err() {
        return report(Progress::Finished(WindowOutcome::Stopped(
            ErrorCode::Cancelled,
        )))
        .await;
    }
    report(Progress::Agreed).await;
    let _ = events
        .send(OpenerEvent::Exchanging { peer: peer.clone() })
        .await;
    channel.set_idle_timeout(Some(Duration::from_millis(window.timers.data_idle_ms)));
    let outcome =
        match exchange_as_opener(&mut channel, &current(), window.me, peer.device, wall()).await {
            Ok(result) => WindowOutcome::Synced {
                peer,
                result: Box::new(result),
            },
            Err(SessionError::Removed { keep, code }) => WindowOutcome::Removed { keep, code },
            Err(SessionError::Stopped(code)) => WindowOutcome::Stopped(code),
            Err(SessionError::Lost) => WindowOutcome::Stopped(ErrorCode::Cancelled),
        };
    channel.close(LINGER).await;
    report(Progress::Finished(outcome)).await;
}

/// Asks the person, sending keepalives meanwhile. The window's timer ends the wait.
pub(crate) async fn ask_person(
    channel: &mut Channel<BoxLink>,
    event: impl FnOnce(oneshot::Sender<bool>) -> OpenerEvent,
    events: &mpsc::Sender<OpenerEvent>,
    keepalive_ms: u64,
) -> bool {
    let (answer, mut decision) = oneshot::channel();
    if events.send(event(answer)).await.is_err() {
        return false;
    }
    let mut keepalive = interval(Duration::from_millis(keepalive_ms));
    keepalive.tick().await;
    loop {
        tokio::select! {
            decided = &mut decision => return decided.unwrap_or(false),
            _ = keepalive.tick() => {
                if channel.send(&Message::Keepalive.encode()).await.is_err() {
                    return false;
                }
            }
        }
    }
}
