//! The data phase: steady traffic may last longer than `DATA_IDLE`, silence may not.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf, duplex};
use tokio::sync::mpsc;
use tokio::time::Sleep;
use zeroize::Zeroizing;

use super::{CODE, RANDOM, group, hello};
use crate::flow::sync_join::{JoinOutcome, Joiner, join_sync};
use crate::flow::sync_open::{OpenerEvent, SyncWindow, WindowOutcome, run_sync_window};
use crate::lan::announce::{Announcement, FoundWindow};
use crate::lan::window::{Timers, WindowKind};
use crate::testing::{MINUTE_MS, add, identity, member_doc};
use crate::transport::{Acceptor, BoxLink, Connecting, Connector, Incoming, Route, Via};

const DATA_IDLE_MS: u64 = 1_000;

fn timers() -> Timers {
    Timers {
        handshake_ms: 5_000,
        pair_confirm_ms: 2_000,
        sync_allow_ms: 2_000,
        data_idle_ms: DATA_IDLE_MS,
        session_max_ms: 20_000,
        keepalive_ms: 100,
    }
}

/// The joiner's end of the connection: once `armed`, every write waits `delay` first.
struct Slow {
    inner: DuplexStream,
    delay: Duration,
    armed: Arc<AtomicBool>,
    sleep: Option<Pin<Box<Sleep>>>,
}

impl AsyncRead for Slow {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Slow {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.armed.load(Ordering::SeqCst) {
            let delay = this.delay;
            let sleep = this
                .sleep
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(delay)));
            if sleep.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            this.sleep = None;
        }
        Pin::new(&mut this.inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// A direct transport whose joiner side turns slow once the data phase begins.
struct SlowRadio {
    window: mpsc::Sender<Incoming>,
    delay: Duration,
    armed: Arc<AtomicBool>,
}

impl Connector for SlowRadio {
    fn connect(&self) -> Connecting<'_> {
        Box::pin(async move {
            let (ours, theirs) = duplex(1 << 16);
            self.window
                .send(Incoming {
                    link: Box::new(theirs),
                    via: Via::Bluetooth,
                })
                .await
                .map_err(|_| io::Error::other("the window is gone"))?;
            Ok(Box::new(Slow {
                inner: ours,
                delay: self.delay,
                armed: Arc::clone(&self.armed),
                sleep: None,
            }) as BoxLink)
        })
    }
}

/// Device 1's sync window, allowing every request; device 2 syncs with it, writing `delay` apart from the
/// moment data starts to flow. Returns the window's outcome, how long the window took, and device 2's task.
async fn sync_with_writes_apart(
    delay: Duration,
) -> (
    WindowOutcome,
    Duration,
    tokio::task::JoinHandle<JoinOutcome>,
) {
    let started = tokio::time::Instant::now();
    let acceptor = Acceptor::new();
    let armed = Arc::new(AtomicBool::new(false));
    let radio = Route::Direct {
        via: Via::Bluetooth,
        connector: Arc::new(SlowRadio {
            window: acceptor.sender(),
            delay,
            armed: Arc::clone(&armed),
        }),
    };
    let host = identity(1);
    let window = SyncWindow {
        me: host.device_id(),
        exchange: host.exchange_secret().clone(),
        hello: hello(&host, "Study Mac"),
        code: Zeroizing::new(CODE.to_owned()),
        window_random: RANDOM,
        wait_ms: 60_000,
        timers: timers(),
    };
    let (events, mut asks) = mpsc::channel(4);
    tokio::spawn(async move {
        while let Some(event) = asks.recv().await {
            match event {
                OpenerEvent::Request { answer, .. } => {
                    let _ = answer.send(true);
                }
                OpenerEvent::Exchanging { .. } => armed.store(true, Ordering::SeqCst),
                OpenerEvent::CheckCode { answer, .. } => {
                    let _ = answer.send(false);
                }
            }
        }
    });
    let (a, _) = add(&member_doc(1, &group()), "On the Mac", 1, MINUTE_MS);
    let current = Arc::new(move || a.clone());
    let window_task = tokio::spawn(run_sync_window(
        window,
        acceptor,
        (),
        current,
        Arc::new(|| 5 * MINUTE_MS),
        events,
    ));
    let joiner_device = identity(2);
    let joining_side = Joiner {
        me: joiner_device.device_id(),
        exchange: joiner_device.exchange_secret().clone(),
        hello: hello(&joiner_device, "Phone"),
        timers: timers(),
    };
    let found = FoundWindow {
        announcement: Announcement {
            kind: WindowKind::Sync,
            lan_name: "Study Mac".to_owned(),
            short_fingerprint: "ABCD".to_owned(),
            remaining_s: 60,
            window_random: RANDOM,
            group_tag: Some([0; 6]),
        },
        route: radio,
    };
    let join_task = tokio::spawn(async move {
        join_sync(
            &joining_side,
            &found,
            Zeroizing::new(CODE.to_owned()),
            &member_doc(2, &group()),
            || 5 * MINUTE_MS,
        )
        .await
    });
    let limit = Duration::from_millis(timers().session_max_ms);
    let window_outcome = tokio::time::timeout(limit, window_task)
        .await
        .expect("the window outlived SESSION_MAX")
        .unwrap();
    (window_outcome, started.elapsed(), join_task)
}

#[tokio::test]
async fn an_exchange_longer_than_data_idle_with_steady_traffic_completes() {
    let (opened, took, join_task) = sync_with_writes_apart(Duration::from_millis(250)).await;
    let joined = tokio::time::timeout(Duration::from_secs(5), join_task)
        .await
        .expect("the joining side did not finish")
        .unwrap();

    assert!(
        took > Duration::from_millis(DATA_IDLE_MS),
        "the exchange must outlast DATA_IDLE for this test to mean anything: {took:?}"
    );
    assert!(matches!(opened, WindowOutcome::Synced { .. }), "{opened:?}");
    assert!(matches!(joined, JoinOutcome::Synced { .. }), "{joined:?}");
}

#[tokio::test]
async fn a_peer_that_goes_silent_in_the_data_phase_still_times_out() {
    let (opened, took, join_task) = sync_with_writes_apart(Duration::from_mins(1)).await;
    join_task.abort();

    assert!(matches!(opened, WindowOutcome::Stopped(_)), "{opened:?}");
    // DATA_IDLE, then at most LINGER to close the connection.
    assert!(
        took < Duration::from_millis(DATA_IDLE_MS * 4),
        "took {took:?}"
    );
}
