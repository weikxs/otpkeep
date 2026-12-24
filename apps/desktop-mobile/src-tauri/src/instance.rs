//! One OTPKeep per user (design/08-security.md T15): starting it again brings the running one's main window to
//! the front instead of opening a second app beside it.
//!
//! The authority is an exclusive lock on `instance.lock` in the user's private data directory: whoever holds
//! it is the running app, for as long as it lives (the system drops the lock when the process ends, even after
//! a crash). Only a start that finds the lock held asks the running app to come forward, by connecting to it
//! and writing one byte:
//!
//! - macOS and Linux: a Unix socket `instance.sock` in the same directory (`0600` in a `0700` folder), taken
//!   over without asking by the lock holder; each connection's peer user ID is checked.
//! - Windows: a named pipe that refuses remote clients. Pipes share one namespace with every user, and the
//!   workspace forbids the `unsafe` code an owner-only access list would need, so the pipe is not trusted for
//!   anything but the request: another user who takes its name first cannot keep the app from starting (the
//!   lock decides), and Windows' default rules for a pipe let other users at most read, so they cannot write
//!   the request byte that brings the window forward.
//!
//! No network listener is involved.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

/// The lock's file name in the data directory.
const LOCK_FILE: &str = "instance.lock";
/// What a later start writes to ask the running app to come forward.
const REQUEST: &[u8; 1] = b"\n";

/// The running app's claim to be the only one.
pub struct Instance {
    dir: PathBuf,
    /// Held for the life of the app.
    lock: Option<File>,
    listener: Option<imp::Listener>,
    /// Why later starts cannot be redirected here (logged once logging runs); the app runs anyway.
    problem: Option<String>,
}

/// The instance lock and what this app owns because it holds it, kept until the app quits.
struct Held {
    _lock: File,
    dir: PathBuf,
    owns_listener: bool,
}

/// What trying the lock found.
enum Lock {
    /// This process holds it now.
    Ours(File),
    /// Another process holds it: another OTPKeep of this user runs.
    Held,
    /// It could not be tried.
    Failed(String),
}

/// Tries the instance lock in `dir`.
fn lock(dir: &Path) -> Lock {
    if let Err(error) = std::fs::create_dir_all(dir) {
        return Lock::Failed(error.to_string());
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = match options.open(dir.join(LOCK_FILE)) {
        Ok(file) => file,
        Err(error) => return Lock::Failed(error.to_string()),
    };
    match file.try_lock() {
        Ok(()) => Lock::Ours(file),
        Err(TryLockError::WouldBlock) => Lock::Held,
        Err(TryLockError::Error(error)) => Lock::Failed(error.to_string()),
    }
}

/// Claims the single instance for the data directory `data_dir`. `None` when another OTPKeep of this user
/// holds it (it was asked to show its main window): this start should end.
pub fn claim(data_dir: Option<&Path>) -> Option<Instance> {
    let Some(dir) = data_dir else {
        return Some(Instance {
            dir: PathBuf::new(),
            lock: None,
            listener: None,
            problem: Some("no data directory".to_owned()),
        });
    };
    match lock(dir) {
        Lock::Ours(file) => {
            let (listener, problem) = match imp::listen(dir) {
                Ok(listener) => (Some(listener), None),
                Err(error) => (None, Some(error.to_string())),
            };
            Some(Instance {
                dir: dir.to_owned(),
                lock: Some(file),
                listener,
                problem,
            })
        }
        Lock::Held => {
            // The running app decides whether to come forward; this start ends either way.
            let _ = imp::ask(dir);
            None
        }
        Lock::Failed(problem) => Some(Instance {
            dir: dir.to_owned(),
            lock: None,
            listener: None,
            problem: Some(problem),
        }),
    }
}

impl Instance {
    /// Keeps the lock and answers later starts by showing the main window, for the life of the app.
    pub fn serve(self, app: &AppHandle) {
        if let Some(problem) = self.problem {
            tracing::warn!(%problem, "a second start cannot be redirected to this app");
        }
        let owns_listener = self.listener.is_some();
        if let Some(listener) = self.listener {
            imp::serve(listener, app);
        }
        if let Some(lock) = self.lock {
            app.manage(Held {
                _lock: lock,
                dir: self.dir,
                owns_listener,
            });
        }
    }
}

/// Removes what this app made, when it quits; nothing when it never held the lock and listened.
pub fn release(app: &AppHandle) {
    if let Some(held) = app.try_state::<Held>()
        && held.owns_listener
    {
        imp::remove(&held.dir);
    }
}

/// Shows the main window, on the thread that owns the windows.
fn bring_forward(app: &AppHandle) {
    let handle = app.clone();
    if app
        .run_on_main_thread(move || crate::desktop::show_main(&handle, None))
        .is_err()
    {
        tracing::warn!("the main window could not be shown for a second start");
    }
}

#[cfg(unix)]
mod imp {
    use std::io::{self, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::time::Duration;

    use keep_platform::app_socket;
    use tauri::AppHandle;

    use super::{REQUEST, bring_forward};

    /// The socket's file name in the data directory.
    pub const INSTANCE_FILE: &str = "instance.sock";
    /// How long either side waits for the request byte.
    const WAIT: Duration = Duration::from_secs(2);
    /// The listening thread's stack: it only accepts connections and reads one byte.
    const STACK_BYTES: usize = 64 * 1024;

    pub type Listener = UnixListener;

    /// Listens for later starts; only the lock holder calls it, so a socket left behind is simply replaced.
    pub fn listen(dir: &Path) -> io::Result<UnixListener> {
        app_socket::listen_owned(dir, INSTANCE_FILE)
    }

    /// Asks the running app to come forward; whether the request was sent.
    pub fn ask(dir: &Path) -> bool {
        UnixStream::connect(dir.join(INSTANCE_FILE))
            .and_then(|mut stream| {
                stream.set_write_timeout(Some(WAIT))?;
                stream.write_all(REQUEST)?;
                // Stay connected until the app has read the request and hung up (or a short while), so it
                // does not meet a connection that is already closed.
                stream.set_read_timeout(Some(WAIT))?;
                let _ = stream.read(&mut [0u8; 1]);
                Ok(())
            })
            .is_ok()
    }

    /// Whether `stream` carries the request.
    pub fn asked(mut stream: &UnixStream) -> bool {
        // A later start writes its byte and closes at once. macOS refuses socket options on a connection its
        // peer has already closed (`EINVAL`), so the timeout is best effort: without it the read cannot block
        // anyway, since the byte and the end of the stream are already there.
        let _ = stream.set_read_timeout(Some(WAIT));
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte).is_ok() && &byte == REQUEST
    }

    pub fn serve(listener: UnixListener, app: &AppHandle) {
        let app = app.clone();
        let spawned = std::thread::Builder::new()
            .name("otpkeep-instance".to_owned())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if !app_socket::from_own_user(&stream) {
                        tracing::warn!(
                            "a process of another user connected to the instance socket; ignored"
                        );
                    } else if asked(&stream) {
                        bring_forward(&app);
                    }
                }
            });
        if spawned.is_err() {
            tracing::warn!("a second start cannot be redirected to this app: no thread");
        }
    }

    /// Removes the socket when the app that listened on it quits.
    pub fn remove(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(INSTANCE_FILE));
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    use tauri::AppHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{REQUEST, bring_forward};

    /// FNV-1a, to turn the data directory into a pipe name (which cannot hold `\`). Not a secret: the lock,
    /// not the name, decides which app runs.
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    /// `ERROR_PIPE_BUSY`: every instance of the pipe is connected (the app is between two requests).
    const ERROR_PIPE_BUSY: i32 = 231;
    /// How often, and how far apart, a later start tries a busy pipe.
    const BUSY_TRIES: u32 = 20;
    const BUSY_WAIT: Duration = Duration::from_millis(50);
    /// How long the app waits for the request byte.
    const WAIT: Duration = Duration::from_secs(2);

    pub struct Listener {
        name: String,
        first: NamedPipeServer,
    }

    fn pipe_name(dir: &Path) -> String {
        let hash = dir
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(FNV_OFFSET, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
            });
        format!(r"\\.\pipe\otpkeep-instance-{hash:016x}")
    }

    /// Listens for later starts. Pipes are registered with the async runtime, so they are made inside it.
    pub fn listen(dir: &Path) -> io::Result<Listener> {
        let name = pipe_name(dir);
        let first = tauri::async_runtime::block_on(async {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
        })?;
        Ok(Listener { name, first })
    }

    /// Asks the running app to come forward, trying a busy pipe again for a moment; whether it was sent.
    pub fn ask(dir: &Path) -> bool {
        let name = pipe_name(dir);
        tauri::async_runtime::block_on(async move {
            for _ in 0..BUSY_TRIES {
                match ClientOptions::new().open(&name) {
                    Ok(client) => {
                        return client.writable().await.is_ok()
                            && client.try_write(REQUEST).is_ok();
                    }
                    Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        tokio::time::sleep(BUSY_WAIT).await;
                    }
                    Err(_) => return false,
                }
            }
            false
        })
    }

    /// Whether the connected `server` receives the request byte in time.
    async fn asked(server: &NamedPipeServer) -> bool {
        let read = async {
            let mut byte = [0u8; 1];
            loop {
                server.readable().await?;
                match server.try_read(&mut byte) {
                    Ok(read) => return Ok::<bool, io::Error>(read == 1 && &byte == REQUEST),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
        };
        matches!(tokio::time::timeout(WAIT, read).await, Ok(Ok(true)))
    }

    pub fn serve(listener: Listener, app: &AppHandle) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Listener { name, first } = listener;
            let mut server = first;
            loop {
                let connected = server.connect().await.is_ok();
                // The next instance first, so a start meanwhile finds the pipe instead of a busy one.
                let next = match ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&name)
                {
                    Ok(next) => next,
                    Err(error) => {
                        tracing::warn!(%error, "a second start cannot be redirected to this app any more");
                        return;
                    }
                };
                if connected && asked(&server).await {
                    bring_forward(&app);
                }
                server = next;
            }
        });
    }

    /// Nothing to remove: the pipe goes with the app.
    pub fn remove(_dir: &Path) {}
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::{Lock, claim, imp, lock};

    fn temp_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("inst-")
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn the_lock_is_held_by_one_holder_at_a_time() {
        let dir = temp_dir();

        let Lock::Ours(first) = lock(dir.path()) else {
            panic!("the first try must get the lock");
        };
        assert!(matches!(lock(dir.path()), Lock::Held));
        drop(first);

        assert!(matches!(lock(dir.path()), Lock::Ours(_)));
    }

    #[test]
    fn the_first_start_listens_and_a_second_asks_it_to_come_forward() {
        let dir = temp_dir();
        let first = claim(Some(dir.path())).unwrap();
        let listener = first.listener.as_ref().unwrap();

        assert!(claim(Some(dir.path())).is_none(), "the second start ends");

        let (stream, _) = listener.accept().unwrap();
        assert!(imp::asked(&stream), "it asked the first to come forward");
    }

    #[test]
    fn the_lock_decides_not_a_socket_left_behind() {
        let dir = temp_dir();
        drop(claim(Some(dir.path())).unwrap());
        assert!(dir.path().join(imp::INSTANCE_FILE).exists());

        let again = claim(Some(dir.path())).unwrap();

        assert!(again.listener.is_some() && again.problem.is_none());
    }

    #[test]
    fn a_connection_without_the_request_brings_nothing_forward() {
        let dir = temp_dir();
        let first = claim(Some(dir.path())).unwrap();
        let listener = first.listener.as_ref().unwrap();

        let client =
            std::os::unix::net::UnixStream::connect(dir.path().join(imp::INSTANCE_FILE)).unwrap();
        drop(client);

        let (stream, _) = listener.accept().unwrap();
        assert!(!imp::asked(&stream));
    }
}
