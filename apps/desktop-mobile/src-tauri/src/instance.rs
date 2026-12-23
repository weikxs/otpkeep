//! One OTPKeep per data folder on Windows. Starting the app from the Start menu while it already runs (in the
//! notification area, where Windows often hides its icon) brings up the running app's main window instead of
//! starting a second app that could only report the data as busy.
//!
//! The first app holds an operating-system lock on `instance.lock` in the data folder, released when it exits or
//! crashes, and listens on a loopback port it writes to `instance.port`. A later app finds the lock taken, sends
//! a short request to that port, and exits. Only plain standard-library calls are used: no unsafe code.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

/// The lock file's name in the data folder.
const LOCK_FILE: &str = "instance.lock";
/// The file naming the running app's loopback port.
const PORT_FILE: &str = "instance.port";
/// What a later app sends; anything else is ignored.
const SHOW: &[u8] = b"otpkeep-show\n";
/// How long a later app waits for the running one to answer, and how long a connection may take to say its
/// request, so nothing can hold the listener.
const TALK_TIMEOUT: Duration = Duration::from_secs(1);
/// The running app may have taken the lock but not written its port yet: tries and the pause between them.
const NOTIFY_TRIES: u32 = 10;
const NOTIFY_PAUSE: Duration = Duration::from_millis(100);

/// What [`claim`] found.
#[derive(Debug)]
pub enum Claim {
    /// This is the only app on this data folder.
    First(Instance),
    /// Another app runs on it; it was asked to show its main window when it could be reached.
    Running,
}

/// The right to be the only app on a data folder, held until the process ends.
#[derive(Debug)]
pub struct Instance {
    lock: File,
    listener: TcpListener,
}

/// Takes the data folder `dir` for this app, or asks the app that has it to show itself.
///
/// # Errors
///
/// Returns the I/O error when the lock or the port cannot be set up; the app then runs without this check.
pub fn claim(dir: &Path) -> io::Result<Claim> {
    std::fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            if notify(dir).is_err() {
                tracing::warn!("the running OTPKeep could not be asked to show itself");
            }
            return Ok(Claim::Running);
        }
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    std::fs::write(dir.join(PORT_FILE), port.to_string())?;
    Ok(Claim::First(Instance { lock, listener }))
}

impl Instance {
    /// Calls `show` on a thread of its own each time a later app asks; the lock is held as long as the process.
    pub fn on_show(self, show: impl Fn() + Send + 'static) {
        let Self { lock, listener } = self;
        let spawned = std::thread::Builder::new()
            .name("single-instance".to_owned())
            .spawn(move || {
                let _held = lock;
                for mut stream in listener.incoming().flatten() {
                    if asked_to_show(&mut stream) {
                        show();
                    }
                }
            });
        if spawned.is_err() {
            tracing::warn!("could not listen for OTPKeep started again");
        }
    }
}

/// Whether a connection made the request, read within [`TALK_TIMEOUT`].
fn asked_to_show(stream: &mut TcpStream) -> bool {
    if stream.set_read_timeout(Some(TALK_TIMEOUT)).is_err() {
        return false;
    }
    let mut request = [0_u8; SHOW.len()];
    stream.read_exact(&mut request).is_ok() && request == SHOW
}

/// Asks the running app to show itself, waiting briefly for it to write its port.
fn notify(dir: &Path) -> io::Result<()> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for _ in 0..NOTIFY_TRIES {
        match send_show(dir) {
            Ok(()) => return Ok(()),
            Err(error) => last = error,
        }
        std::thread::sleep(NOTIFY_PAUSE);
    }
    Err(last)
}

fn send_show(dir: &Path) -> io::Result<()> {
    let text = std::fs::read_to_string(dir.join(PORT_FILE))?;
    let port: u16 = text
        .trim()
        .parse()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, TALK_TIMEOUT)?;
    stream.set_write_timeout(Some(TALK_TIMEOUT))?;
    stream.write_all(SHOW)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{Claim, PORT_FILE, claim};

    fn temp_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("app-instance-")
            .tempdir()
            .unwrap()
    }

    #[test]
    fn a_second_app_asks_the_first_to_show_itself() {
        let dir = temp_dir();
        let Claim::First(first) = claim(dir.path()).unwrap() else {
            panic!("the folder was free");
        };
        let (shown, asked) = mpsc::channel();
        first.on_show(move || {
            let _ = shown.send(());
        });

        let second = claim(dir.path()).unwrap();

        assert!(matches!(second, Claim::Running));
        asked.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn another_data_folder_is_another_app() {
        let (one, two) = (temp_dir(), temp_dir());
        let first = claim(one.path()).unwrap();

        let second = claim(two.path()).unwrap();

        assert!(matches!(first, Claim::First(_)));
        assert!(matches!(second, Claim::First(_)));
    }

    #[test]
    fn the_folder_is_free_again_once_the_app_is_gone() {
        let dir = temp_dir();
        drop(claim(dir.path()).unwrap());

        assert!(matches!(claim(dir.path()).unwrap(), Claim::First(_)));
    }

    #[test]
    fn a_running_app_that_cannot_be_reached_still_counts_as_running() {
        let dir = temp_dir();
        let _first = claim(dir.path()).unwrap();
        std::fs::write(dir.path().join(PORT_FILE), "not a port").unwrap();

        assert!(matches!(claim(dir.path()).unwrap(), Claim::Running));
    }
}
