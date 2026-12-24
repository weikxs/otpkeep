//! Where each desktop platform keeps OTPKeep's data (design/02-data.md §3.1).

use std::path::PathBuf;

/// Environment variable that points OTPKeep at another data directory, for example on an external disk (tests
/// use one under `/tmp`). It must be an absolute path; OTPKeep makes the directory private to the user (0700 on
/// Unix) when it first writes there.
pub const DATA_DIR_OVERRIDE: &str = "OTPKEEP_DATA_DIR";

/// Environment variable that, set to `memory`, makes OTPKeep use an empty in-memory keystore instead of the
/// system one. Only honoured when [`TEST_SWITCHES`] is on.
pub const KEYSTORE_OVERRIDE: &str = "OTPKEEP_KEYSTORE";

/// Whether this build honours the test switch [`KEYSTORE_OVERRIDE`]: in debug builds (development,
/// `cargo test`), or with the `test-switches` feature. A release build ignores it, so nothing in the
/// environment can make an installed OTPKeep keep its data key in a keystore that forgets it.
pub const TEST_SWITCHES: bool = cfg!(any(debug_assertions, feature = "test-switches"));

/// A desktop operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// macOS.
    MacOs,
    /// Windows.
    Windows,
    /// Linux and other Unix desktops.
    Linux,
}

impl Os {
    /// The system this program runs on.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// The data directory on this system, from the process environment.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    data_dir_for(Os::current(), |name| std::env::var(name).ok())
}

/// Whether the in-memory keystore was asked for with [`KEYSTORE_OVERRIDE`] (and this build honours it).
#[must_use]
pub fn memory_keystore_requested() -> bool {
    memory_keystore_requested_by(|name| std::env::var(name).ok())
}

fn memory_keystore_requested_by(var: impl Fn(&str) -> Option<String>) -> bool {
    TEST_SWITCHES && var(KEYSTORE_OVERRIDE).as_deref() == Some("memory")
}

/// Whether `path` is absolute by `os`'s rules, whichever system runs this (so every system can be tested
/// anywhere): `/…` on macOS and Linux; a drive (`C:\…`) or a network path (`\\server\…`) on Windows.
fn is_absolute_on(os: Os, path: &str) -> bool {
    match os {
        Os::MacOs | Os::Linux => path.starts_with('/'),
        Os::Windows => {
            let bytes = path.as_bytes();
            let drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/');
            drive || path.starts_with(r"\\")
        }
    }
}

/// The data directory on `os`, reading the environment through `var`.
///
/// Windows uses the local, not the roaming, application data: the data key does not roam with the profile, so
/// a roamed vault could not be opened anyway. Every variable must hold an absolute path; others are ignored.
pub fn data_dir_for(os: Os, var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        var(name)
            .filter(|v| is_absolute_on(os, v))
            .map(PathBuf::from)
    };
    if let Some(dir) = absolute(DATA_DIR_OVERRIDE) {
        return Some(dir);
    }
    match os {
        Os::MacOs => absolute("HOME").map(|home| home.join("Library/Application Support/OTPKeep")),
        // A relative value would put the data wherever the app happens to start.
        Os::Windows => absolute("LOCALAPPDATA").map(|local| local.join("OTPKeep")),
        Os::Linux => absolute("XDG_DATA_HOME")
            .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
            .map(|data| data.join("otpkeep")),
    }
}

#[cfg(test)]
mod tests;
