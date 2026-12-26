//! The opener's window loop, shared by pairing and sync: one connection at a time in its own task, `BUSY` for
//! the rest, the window's timers, and no more listening or announcing once a code is verified. The loop owns
//! every task it starts (the connection, connections finishing their last message, `BUSY` replies): dropping it
//! (the window was closed) stops them all, so nothing holding the window's code or keys outlives it.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, interval, timeout};

use crate::channel::noise::refuse_busy;
use crate::lan::window::{
    Accept, CloseReason, ConnectionId, LanWindow, Timers, WindowKind, WindowStatus,
};
use crate::transport::{Acceptor, BoxLink, Incoming};

const TICK: Duration = Duration::from_millis(100);
/// How long a refused connection may take to hear `BUSY`.
const BUSY_REPLY: Duration = Duration::from_secs(2);
/// At most this many connections are being answered `BUSY` or ending at once. A busy window does not count
/// connections, so without a bound many at once would each hold a socket and a buffer.
const MAX_LINGERING: usize = 8;

/// What a connection's task reports to the loop.
pub(crate) enum Progress<O> {
    /// The code was right.
    CodePassed,
    /// The code was wrong; the window counts it.
    CodeFailed,
    /// The connection ended before its code was verified, for another reason.
    Dropped,
    /// The people agreed; data flows.
    Agreed,
    /// The session ended.
    Finished(O),
}

/// The connection's task, stopped when this is dropped: a closed window leaves nothing running.
struct Serving(Option<JoinHandle<()>>);

impl Serving {
    fn is_finished(&self) -> bool {
        self.0.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

type Current<O> = Option<(ConnectionId, Serving, mpsc::Receiver<Progress<O>>)>;

/// Runs a window until a session finishes (`Ok`) or the window closes (`Err`).
pub(crate) async fn run_window<O: Send + 'static, A>(
    kind: WindowKind,
    wait_ms: u64,
    timers: Timers,
    acceptor: Acceptor,
    announcing: A,
    serve: impl Fn(BoxLink, mpsc::Sender<Progress<O>>) -> JoinHandle<()>,
) -> Result<O, CloseReason> {
    let started = Instant::now();
    let now = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut state = LanWindow::with_timers(kind, wait_ms, now(), timers);
    let mut acceptor = Some(acceptor);
    let mut announcing = Some(announcing);
    let mut current: Current<O> = None;
    // Tasks that no longer hold the window but may still be ending their connection: a final error message
    // (bounded by `LINGER`) or a `BUSY` reply (bounded by `BUSY_REPLY`).
    let mut lingering: Vec<Serving> = Vec::new();
    let mut ticker = interval(TICK);
    loop {
        tokio::select! {
            // Reports first: a connection that just ended must free the window before the next one is judged.
            biased;
            report = next_report(&mut current) => {
                let Some((id, progress)) = report else {
                    // The task ended without a report: treat it as dropped.
                    if let Some((id, _, _)) = current.take() {
                        state.dropped(id, now());
                    }
                    continue;
                };
                match progress {
                    Progress::CodePassed => {
                        state.code_passed(id, now());
                        acceptor = None;
                        announcing = None;
                    }
                    Progress::CodeFailed => {
                        release(&mut current, &mut lingering);
                        if let Some(reason) = state.code_failed(id, now()) {
                            return Err(reason);
                        }
                    }
                    Progress::Dropped => {
                        release(&mut current, &mut lingering);
                        state.dropped(id, now());
                    }
                    Progress::Agreed => state.person_agreed(now()),
                    Progress::Finished(outcome) => {
                        state.finish(now());
                        drop(announcing);
                        return Ok(outcome);
                    }
                }
            }
            _ = ticker.tick() => {
                lingering.retain(|task| !task.is_finished());
                if let Some(reason) = state.tick(now()) {
                    return Err(reason);
                }
                if state.status() == WindowStatus::Waiting && current.is_some() {
                    current = None;
                }
            }
            incoming = next_incoming(&mut acceptor) => {
                let Some(Incoming { link, .. }) = incoming else { continue };
                match state.accept(now()) {
                    Accept::Handle(id) => {
                        let (progress, reports) = mpsc::channel(8);
                        current = Some((id, Serving(Some(serve(link, progress))), reports));
                    }
                    Accept::Busy => {
                        lingering.retain(|task| !task.is_finished());
                        if lingering.len() < MAX_LINGERING {
                            lingering.push(Serving(Some(tokio::spawn(async move {
                                let _ = timeout(BUSY_REPLY, refuse_busy(link)).await;
                            }))));
                        }
                        // Otherwise `link` is dropped here, which closes it without a reply.
                    }
                    Accept::Closed => {
                        return Err(match state.status() {
                            WindowStatus::Closed(reason) => reason,
                            _ => CloseReason::Cancelled,
                        });
                    }
                }
            }
        }
    }
}

/// Frees the window from a connection that ended before its code was verified. Its task may finish its final
/// message (bounded by `LINGER`), but the loop keeps it, so a closed window stops it too.
fn release<O>(current: &mut Current<O>, lingering: &mut Vec<Serving>) {
    if let Some((_, serving, _)) = current.take() {
        lingering.push(serving);
    }
}

async fn next_incoming(acceptor: &mut Option<Acceptor>) -> Option<Incoming> {
    match acceptor {
        Some(acceptor) => acceptor.next().await,
        None => std::future::pending().await,
    }
}

/// The next report; `None` when the task ended without one.
async fn next_report<O>(current: &mut Current<O>) -> Option<(ConnectionId, Progress<O>)> {
    match current {
        Some((id, _, reports)) => {
            let id = *id;
            reports.recv().await.map(|p| (id, p))
        }
        None => std::future::pending().await,
    }
}
