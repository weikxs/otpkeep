//! One OTPKeep per user (design/08-security.md T15): starting it again brings the running one's main window to
//! the front instead of opening a second app beside it.
//!
//! No network listener is involved. On macOS and Linux it is a private Unix socket in the data directory
//! (`instance.sock`, `0600` in a `0700` folder, each connection's peer user checked); on Windows a named pipe
//! that refuses remote clients and that, by Windows' default rules for pipes, only this user can write to.
//! Merely connecting is the request: nothing is read or written, so nothing can be asked but "come forward".

use std::path::Path;

use tauri::AppHandle;

/// The running app's claim to be the only one.
pub struct Instance {
    listener: Option<imp::Listener>,
    /// Why it could not be claimed (logged once logging runs); the app then starts without it.
    problem: Option<String>,
}

/// Claims the single instance for the data directory `data_dir`. `None` when another OTPKeep of this user
/// runs and was asked to show its main window: this start should end.
pub fn claim(data_dir: Option<&Path>) -> Option<Instance> {
    let Some(data_dir) = data_dir else {
        return Some(Instance {
            listener: None,
            problem: Some("no data directory".to_owned()),
        });
    };
    match imp::claim(data_dir) {
        Claim::First(listener) => Some(Instance {
            listener: Some(listener),
            problem: None,
        }),
        Claim::Another => None,
        Claim::Unavailable(problem) => Some(Instance {
            listener: None,
            problem: Some(problem),
        }),
    }
}

impl Instance {
    /// Answers later starts by showing the main window, for the life of the app.
    pub fn serve(self, app: &AppHandle) {
        if let Some(problem) = self.problem {
            tracing::warn!(%problem, "a second start cannot be redirected to this app");
        }
        if let Some(listener) = self.listener {
            imp::serve(listener, app);
        }
    }
}

/// What claiming found.
enum Claim {
    /// This is the first: it listens for later starts.
    First(imp::Listener),
    /// Another app of this user answered and was asked to come forward.
    Another,
    /// Neither could be told; start anyway (the data's file lock still keeps a second app from writing).
    Unavailable(String),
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
    use std::io;
    use std::os::unix::net::UnixListener;
    use std::path::Path;

    use keep_platform::app_socket;
    use tauri::AppHandle;

    use super::{Claim, bring_forward};

    /// The socket's file name in the data directory.
    pub const INSTANCE_FILE: &str = "instance.sock";
    /// The listening thread's stack: it only accepts connections.
    const STACK_BYTES: usize = 64 * 1024;

    pub type Listener = UnixListener;

    pub fn claim(data_dir: &Path) -> Claim {
        match app_socket::listen_on(data_dir, INSTANCE_FILE) {
            Ok(listener) => Claim::First(listener),
            // `listen_on` found the socket live by connecting to it, which is the request to come forward.
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => Claim::Another,
            Err(error) => Claim::Unavailable(error.to_string()),
        }
    }

    pub fn serve(listener: UnixListener, app: &AppHandle) {
        let app = app.clone();
        let spawned = std::thread::Builder::new()
            .name("otpkeep-instance".to_owned())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if app_socket::from_own_user(&stream) {
                        bring_forward(&app);
                    } else {
                        tracing::warn!(
                            "a process of another user connected to the instance socket; ignored"
                        );
                    }
                }
            });
        if spawned.is_err() {
            tracing::warn!("a second start cannot be redirected to this app: no thread");
        }
    }

    /// Removes the socket when the app quits.
    pub fn remove(data_dir: &Path) {
        let _ = std::fs::remove_file(data_dir.join(INSTANCE_FILE));
    }
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use tauri::AppHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{Claim, bring_forward};

    /// FNV-1a, to turn the data directory into a pipe name (which cannot hold `\`). Not a secret: it only keeps
    /// different users' and data directories' pipes apart.
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    pub struct Listener {
        name: String,
        first: NamedPipeServer,
    }

    fn pipe_name(data_dir: &Path) -> String {
        let hash = data_dir
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(FNV_OFFSET, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
            });
        format!(r"\\.\pipe\otpkeep-instance-{hash:016x}")
    }

    pub fn claim(data_dir: &Path) -> Claim {
        let name = pipe_name(data_dir);
        // Pipes are registered with the async runtime, so they are made inside it.
        let created = tauri::async_runtime::block_on(async {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&name)
        });
        let error = match created {
            Ok(first) => return Claim::First(Listener { name, first }),
            Err(error) => error,
        };
        // The name is taken. Only when this user can open it is it another OTPKeep of this user (opening is
        // the request to come forward); a pipe another user made cannot keep this app from starting.
        let opened =
            tauri::async_runtime::block_on(async { ClientOptions::new().open(&name).map(drop) });
        match opened {
            Ok(()) => Claim::Another,
            Err(_) => Claim::Unavailable(error.to_string()),
        }
    }

    pub fn serve(listener: Listener, app: &AppHandle) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Listener { name, first } = listener;
            let mut server = first;
            loop {
                if server.connect().await.is_ok() {
                    bring_forward(&app);
                }
                server = match ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&name)
                {
                    Ok(next) => next,
                    Err(error) => {
                        tracing::warn!(%error, "a second start cannot be redirected to this app any more");
                        return;
                    }
                };
            }
        });
    }

    /// Nothing to remove: the pipe goes with the app.
    pub fn remove(_data_dir: &Path) {}
}

/// Removes what claiming made, when the app quits.
pub fn release(data_dir: Option<&Path>) {
    if let Some(data_dir) = data_dir {
        imp::remove(data_dir);
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::{Claim, imp};

    fn temp_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("inst-")
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn the_first_start_listens_and_a_second_asks_it_to_come_forward() {
        let dir = temp_dir();

        let Claim::First(first) = imp::claim(dir.path()) else {
            panic!("the first start must claim the instance");
        };
        assert!(matches!(imp::claim(dir.path()), Claim::Another));
        // The second start's request reached the first.
        assert!(first.accept().is_ok());
    }

    #[test]
    fn a_socket_left_by_an_app_that_ended_does_not_block_the_next_start() {
        let dir = temp_dir();
        let Claim::First(first) = imp::claim(dir.path()) else {
            panic!("the first start must claim the instance");
        };
        drop(first);

        assert!(matches!(imp::claim(dir.path()), Claim::First(_)));
        imp::remove(dir.path());
        assert!(!dir.path().join(imp::INSTANCE_FILE).exists());
    }
}
