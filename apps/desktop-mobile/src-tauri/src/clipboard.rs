//! Copying a code: write it to the clipboard, keep it out of clipboard history apps, and clear it later if it
//! is still there (PRD FR-1.3; design/12 §6).
//!
//! One clear is pending at a time, for the code copied last: copying again moves its deadline, so copying
//! the same code twice keeps it for the full time after the second copy. When the app quits, the pending
//! code is cleared at once rather than left behind.
//!
//! One worker thread owns the system clipboard for the life of the app: it writes every code and clears it.
//! On X11 and Wayland the owner of a selection serves it to other apps; a clipboard handle dropped right
//! after writing would hand the code to the clipboard manager (and so into its history) or lose it, so the
//! handle stays open until the code is cleared.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

/// How long quitting waits for the worker to clear the pending code.
const QUIT_PATIENCE: Duration = Duration::from_secs(2);

/// The system clipboard, or a stand-in in tests.
pub trait Board {
    /// The text on the clipboard, when there is text.
    fn text(&mut self) -> Option<Zeroizing<String>>;
    /// Writes `code`, kept out of clipboard history where the system allows it.
    ///
    /// # Errors
    ///
    /// Returns the clipboard's error.
    fn put(&mut self, code: &str) -> Result<(), arboard::Error>;
    fn clear(&mut self);
}

/// Opens the clipboard; `None` when it cannot be opened. Called on the worker thread, which keeps the
/// board it returns.
pub type OpenBoard = Arc<dyn Fn() -> Option<Box<dyn Board>> + Send + Sync>;

/// The code to clear and when.
struct Pending {
    code: Zeroizing<String>,
    due: Instant,
}

#[derive(Default)]
struct Slot {
    pending: Option<Pending>,
}

impl Slot {
    /// Remembers `code` to clear at `due`, replacing any earlier one; `None` forgets it (clearing is off).
    fn arm(&mut self, code: Option<Zeroizing<String>>, due: Instant) {
        self.pending = code.map(|code| Pending { code, due });
    }

    /// The pending code when its time has come.
    fn take_due(&mut self, now: Instant) -> Option<Zeroizing<String>> {
        if self.pending.as_ref().is_some_and(|p| p.due <= now) {
            return self.pending.take().map(|p| p.code);
        }
        None
    }

    /// How long until the pending code is due; `None` with nothing pending.
    fn wait(&self, now: Instant) -> Option<Duration> {
        self.pending
            .as_ref()
            .map(|p| p.due.saturating_duration_since(now))
    }
}

/// Clears `code` unless something else was copied since.
fn clear_if_ours(board: &mut dyn Board, code: &str) {
    if board.text().is_some_and(|text| text.as_str() == code) {
        board.clear();
    }
}

/// What the worker is asked to do.
enum Job {
    Copy {
        code: Zeroizing<String>,
        after: Option<Duration>,
        done: mpsc::Sender<Result<(), arboard::Error>>,
    },
    ClearNow {
        done: mpsc::Sender<()>,
    },
}

/// Copies codes and clears them later.
pub struct Clipboard {
    /// The way to the worker, started on the first copy.
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    open: OpenBoard,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::with(Arc::new(|| {
            arboard::Clipboard::new()
                .ok()
                .map(|c| Box::new(SystemBoard(c)) as Box<dyn Board>)
        }))
    }
}

impl Clipboard {
    /// A clipboard opened by `open`.
    pub fn with(open: OpenBoard) -> Self {
        Self {
            jobs: Mutex::new(None),
            open,
        }
    }

    fn jobs(&self) -> MutexGuard<'_, Option<mpsc::Sender<Job>>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `code` on the clipboard and clears it after `after`, unless something else was copied meanwhile;
    /// with `None` it stays (the person turned clearing off).
    ///
    /// # Errors
    ///
    /// Returns the clipboard's error when the code could not be written.
    pub fn copy_then_clear(
        &self,
        code: Zeroizing<String>,
        after: Option<Duration>,
    ) -> Result<(), arboard::Error> {
        let (done, outcome) = mpsc::channel();
        self.send(Job::Copy { code, after, done })?;
        outcome
            .recv()
            .unwrap_or(Err(arboard::Error::ClipboardNotSupported))
    }

    /// Clears the pending code now if the clipboard still holds it; for when the app quits.
    pub fn clear_now(&self) {
        let Some(jobs) = self.jobs().clone() else {
            return; // Nothing was ever copied.
        };
        let (done, cleared) = mpsc::channel();
        if jobs.send(Job::ClearNow { done }).is_ok() {
            let _ = cleared.recv_timeout(QUIT_PATIENCE);
        }
    }

    /// Hands `job` to the worker, starting it when needed.
    fn send(&self, job: Job) -> Result<(), arboard::Error> {
        let mut jobs = self.jobs();
        if jobs.is_none() {
            *jobs = Some(self.start_worker()?);
        }
        let Some(sender) = jobs.as_ref() else {
            return Err(arboard::Error::ClipboardNotSupported);
        };
        if sender.send(job).is_err() {
            // The worker is gone; the next copy starts a new one.
            *jobs = None;
            return Err(arboard::Error::ClipboardNotSupported);
        }
        Ok(())
    }

    /// Starts the one thread that owns the clipboard.
    fn start_worker(&self) -> Result<mpsc::Sender<Job>, arboard::Error> {
        let (sender, jobs) = mpsc::channel();
        let open = Arc::clone(&self.open);
        std::thread::Builder::new()
            .name("clipboard".to_owned())
            .spawn(move || serve(&jobs, &open))
            .map_err(|_| arboard::Error::ClipboardNotSupported)?;
        Ok(sender)
    }
}

/// Writes codes, and clears each when it is due; runs until the app drops its `Clipboard`.
fn serve(jobs: &mpsc::Receiver<Job>, open: &OpenBoard) {
    let mut board: Option<Box<dyn Board>> = None;
    let mut slot = Slot::default();
    loop {
        if let Some(code) = slot.take_due(Instant::now()) {
            if let Some(board) = board.as_deref_mut() {
                clear_if_ours(board, &code);
            }
            continue;
        }
        let next = match slot.wait(Instant::now()) {
            Some(wait) => jobs.recv_timeout(wait),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let job = match next {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match job {
            Job::Copy { code, after, done } => {
                let outcome = copy(&mut board, open, &code);
                if outcome.is_ok() {
                    slot.arm(
                        after.map(|_| code),
                        Instant::now() + after.unwrap_or_default(),
                    );
                }
                let _ = done.send(outcome);
            }
            Job::ClearNow { done } => {
                if let (Some(pending), Some(board)) = (slot.pending.take(), board.as_deref_mut()) {
                    clear_if_ours(board, &pending.code);
                }
                let _ = done.send(());
            }
        }
    }
}

/// Writes `code` with the kept board, opening it first when needed.
fn copy(
    board: &mut Option<Box<dyn Board>>,
    open: &OpenBoard,
    code: &str,
) -> Result<(), arboard::Error> {
    if board.is_none() {
        *board = open();
    }
    let Some(opened) = board.as_deref_mut() else {
        return Err(arboard::Error::ClipboardNotSupported);
    };
    let outcome = opened.put(code);
    if outcome.is_err() {
        // A broken connection (the display server restarted, say) is opened afresh next time.
        *board = None;
    }
    outcome
}

struct SystemBoard(arboard::Clipboard);

impl Board for SystemBoard {
    fn text(&mut self) -> Option<Zeroizing<String>> {
        self.0.get_text().ok().map(Zeroizing::new)
    }

    fn put(&mut self, code: &str) -> Result<(), arboard::Error> {
        write_hidden(&mut self.0, code)
    }

    fn clear(&mut self) {
        clear_board(&mut self.0);
    }
}

/// Empties the clipboard. On X11 and Wayland the code is first replaced with an empty text, so the copy
/// kept to serve other apps is gone too, not just the selection's owner.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn clear_board(clipboard: &mut arboard::Clipboard) {
    let _ = write_hidden(clipboard, "");
    let _ = clipboard.clear();
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn clear_board(clipboard: &mut arboard::Clipboard) {
    let _ = clipboard.clear();
}

#[cfg(target_os = "macos")]
fn write_hidden(clipboard: &mut arboard::Clipboard, code: &str) -> Result<(), arboard::Error> {
    use arboard::SetExtApple;
    clipboard.set().exclude_from_history().text(code)
}

#[cfg(target_os = "windows")]
fn write_hidden(clipboard: &mut arboard::Clipboard, code: &str) -> Result<(), arboard::Error> {
    use arboard::SetExtWindows;
    clipboard
        .set()
        .exclude_from_monitoring()
        .exclude_from_cloud()
        .exclude_from_history()
        .text(code)
}

/// Marks the text as a password (`x-kde-passwordManagerHint`), which clipboard managers skip.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn write_hidden(clipboard: &mut arboard::Clipboard, code: &str) -> Result<(), arboard::Error> {
    use arboard::SetExtLinux;
    clipboard.set().exclude_from_history().text(code)
}

#[cfg(test)]
mod tests;
