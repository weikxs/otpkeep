# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0] - 2026-12-26

OTPKeep now runs on Windows, ships exactly five installers that are each installed and started before a release
is published, and hardens sync, storage, imports, the desktop app and the command line. Sync groups made by
earlier versions must be paired again.

### Upgrading

- **Sync groups made by earlier versions must be paired again.** Membership now follows which events each
  device had seen, not timestamps, so a group made by 0.2.1 or earlier stops syncing and asks for a new
  pairing. Your accounts stay on each device; pair your devices again to sync.
- **Intel Macs and Linux arm64 are no longer supported**, and the AppImage is gone: on Linux x86_64 install
  the `.deb`, the `.rpm` or the new Arch package instead.

### Added

- Windows 10 and 11 (x86_64): the app runs on Windows, keeping its data key in Windows Credential Manager. It
  opens its main window when started, since Windows often hides a new notification-area icon. The
  notification-area icon is the coloured app icon, readable on dark and light taskbars. The installer installs
  for the current user, in English or Simplified Chinese. Pull requests now build and test it on Windows.

### Changed

- Each release has exactly five packages, plus `checksums.txt`: `otpkeep_<version>_darwin_arm64.dmg` (Apple
  silicon only; Intel Macs are no longer supported), `otpkeep_<version>_windows_amd64-setup.exe` (per-user
  install, not signed), and for Linux x86_64 the `.deb`, the `.rpm` and a new Arch Linux `.pkg.tar.zst` built
  from `packaging/arch/PKGBUILD`. The AppImage and the Linux arm64 packages are no longer built; `install.sh`
  installs the Arch package with `pacman` and no longer offers `--format appimage` or `--no-modify-path`. The
  Homebrew cask is for Apple silicon only.
- Every package is installed and started before a release is published (the `.rpm` on Fedora, the Arch package
  on Arch Linux, the Windows installer silently, then uninstalled), and the release workflow can be run by hand
  as a dry run that publishes nothing.
- Only one OTPKeep runs per user; starting it again brings the running app forward (a named pipe on Windows).
- Closing a pairing or sync window stops it at once, and the app closes an open window when it quits. Pairing
  in replace mode backs up every entry, trashed ones included, before it starts, and does not start if the
  backup fails.
- `otpkeep pair join --invite -` reads the invite at the terminal without echo; an invite given on the command
  line still works but is warned about. Pairing and sync progress, and that warning, go to standard error, so
  `--json` output stays one line of JSON.

### Security

- Dependencies updated to releases that fix RustSec advisories: `url` 2.5.9 (RUSTSEC-2026-0592), `cookie`
  0.18.4 (RUSTSEC-2026-0594) and `curve25519-dalek` 5.1.0 (RUSTSEC-2026-0620). None of them affected how
  OTPKeep runs: the app does not fork, does not take the origin of untrusted URLs, and is built on stable
  Rust without the AVX-512 backend.
- Imports are hardened against hostile files, pastes and pictures. A GoldenPassport `.secrets` file whose
  shared objects would expand without bound, or larger than 8 MiB, is refused. Links longer than 16 KiB, with
  more than 32 parameters or with names over 1 KiB (so every link OTPKeep writes can be read back), secrets
  over 256 bytes in links, typed secrets and Google transfer codes, text over 32 MiB and imports of more than
  10 000 accounts are refused with a reason; OTPKeep backups are not limited. Pictures are read up to
  40 megapixels; their decoded memory is checked before decoding, and very large ones are searched at a
  reduced size. A PNG with a malformed palette no longer crashes the app, nor do certain crafted pictures stop
  or stall the QR reader. Previewing a large import no longer compares every account with every other. Fewer
  copies of links and secrets are left in memory: lower-case copies, decoded transfer codes, plist and JSON
  trees, decoded picture pixels and growing buffers are wiped or avoided (the QR detector's own copy of the
  picture and some decoder buffers are not).
- Sync membership is causal and fails closed: only events a member made with what it had seen are kept,
  removals always count, a device that forks its own events is removed, and the pairing joiner checks every
  event. Prompts show the fingerprint first, so a device name cannot hide or reorder it.
- Storage: a save that drops entries also rewrites the previous copy, so a deleted secret does not stay in it;
  pre-pairing backups are sealed as backups, only the newest is kept and it goes after 30 days; the vault opens
  only from a vault file; Argon2id settings read before authentication are capped; an HOTP counter stops at its
  maximum instead of repeating a code. Release builds ignore `OTPKEEP_KEYSTORE=memory`.
- Keys are wiped from memory in more places: the Argon2 work memory, the cipher's copy of the data key and the
  HMAC state that stands for a TOTP secret, secrets compared while merging, typed secrets in the forms and the
  command line's new passwords.
- Desktop: on Linux copied codes are marked as passwords for clipboard managers; browser page links last
  20 seconds and a reused link ends the session; the scripts' socket refuses other users; each window may call
  only the commands its page uses.
- Sync: a flood of connections to a busy window is answered at most eight at a time and a failed accept no
  longer spins; the pairing joiner bounds silence and the whole session once the check code is agreed.
- A backup holding a secret longer than OTPKeep keeps is refused as damaged.
- The command line replaces control characters and bidirectional overrides in what it prints, so an imported
  name cannot rewrite the terminal, set the clipboard or reorder a confirmation.
- Supply chain: CI actions are pinned to commit SHAs and keep no credentials after checkout; the UI's
  dependencies, the fuzz lockfile and the vendored QR decoder are audited; `install.sh` requires TLS 1.2 or
  newer and allows plain HTTP only on loopback.

## [0.2.1] - 2026-10-28

The changes below were first tagged as 0.2.0, which was never published: its release checks found building
the search index too slow on slower machines. 0.2.1 builds it in about half the time.

### Added

- `otpkeep code` works while the app runs (macOS, Linux): the app answers through a private local socket in the
  data folder instead of the command line waiting 5 seconds and failing with `BUSY`. A new setting, **Allow
  scripts to get codes from the running app**, is on by default without a master password and off (opt-in)
  with one; when off, the command line answers `DISABLED` (exit code 12). Codes given to scripts do not count
  as recently used. See [Using OTPKeep from scripts](docs/scripting.md).
- Warnings and errors are kept in a small log file (at most 1 MB plus one older file) to help with problem
  reports; it never holds secrets, codes or account names.
- When the data cannot be opened because another OTPKeep, the keychain or the disk is busy, the panels and the
  main window offer **Try again**; a damaged vault file can be put back to its previous version from the main
  window after a confirmation (the damaged file is kept).

### Changed

- Open windows use far less CPU: countdowns update once a second, on the second, and the rings empty by
  themselves instead of being redrawn on every tick; the main window and the panels draw only the accounts on
  screen, so a long list stays light.
- The menu bar / tray icon now opens the system's own menu instead of the quick panel: **Search…** (with the
  search panel's shortcut), then 30 accounts (10–50, a new setting), the most recently used first (the last 10
  accounts whose codes you copied, remembered as ids in this device's settings and never synced) and the rest in
  the main window's order, then **More accounts (N)** with every other account, then **Open OTPKeep**,
  **Manage in the browser…**, **Sync…**, **Settings…** and **Quit OTPKeep**. Each account shows its current code first (so
  the codes line up), its name and its note or account name, without repeating what the name already says,
  and its own shortcut; choosing one copies the code, and
  counter-based accounts make a new code when chosen. The codes are brought up to date when they change, when the
  accounts change and when the pointer reaches the icon.
- With a master password, the menu offers **Unlock…**. On macOS it asks with the system's own password dialog, so
  unlocking starts no web page (no WebKit or AutoFill helper); on Windows and Linux a small password window
  asks and closes once the data is open. A shortcut pressed before the password was entered asks the same way.
- OTPKeep resting in the menu bar runs no web page: the search panel and the main window are made when asked
  for and closed for good 30 seconds after they are closed; OTPKeep keeps running in the menu bar with no
  window open.
- OTPKeep costs almost nothing while its windows are hidden: countdowns run only in a window on screen, which
  catches up when shown.
- Saving an encrypted backup no longer holds up the panels, shortcuts and sync while its key is derived.
- Entering the master password, saving, and importing pictures or backups no longer freeze the windows while
  they work; searching and changing many accounts at once are faster with large vaults.
- The main window saves an edited account in one write, and redraws only the rows whose countdown changed.

### Fixed

- macOS: unlocking with a master password no longer leaves the app holding about 64 MB more memory for minutes:
  the memory used to derive the key is given back to the system at once.
- An imported name like `Example Cloud:ops@example.com` whose part after the colon is the account is saved as
  `Example Cloud` (and as the service when it had none), so the account is no longer shown twice. Accounts
  already in the vault are not changed, but the menu, the main window and the search panel show them the same
  short way.
- Linux: the search panel opens in the middle of the screen instead of with its corner there, and opens again
  after it was closed through the window manager.
- When the computer's clock is set back, the main window and panels fetch fresh codes instead of showing
  countdowns that never end.
- The menu bar icon's menu follows the language setting (it was always in Chinese) and changes with it.
- An account shortcut pressed before the master password was entered now asks for it, instead of doing
  nothing.
- A shortcut the system refused (usually because another app holds it) is no longer shown as if it worked;
  the account editor says it is not active.
- Typing a code from the search panel no longer hides an open main window on macOS (the code is copied
  instead), and when no key could be typed the panel comes back to say the code was copied instead.
- An import preview you leave open is forgotten, with its secrets, after 10 minutes or when the main window
  closes; accounts kept in the trash for 30 days are deleted even when OTPKeep runs for weeks without a
  restart.
- Entering the master password in one window, or generating a counter code, now updates the other open
  windows straight away.
- Copying the same code twice keeps it on the clipboard for the full time after the second copy, and a code
  still waiting to be cleared is cleared when OTPKeep quits.
- An export saved over an existing file is written completely before it replaces that file, and is readable
  only by you even when the old file was readable by others.
- A rename, edit or counter code made while a sync was running is no longer lost when the sync finishes, and an
  HOTP counter never goes back.

### Removed

- The quick panel and its **Menu bar panel opacity** setting, replaced by the menu bar menu. OTPKeep no longer
  needs macOS private API.

## [0.1.0] - 2026-10-25

The first public release, for macOS and Linux.

### Added

- Menu bar / tray quick panel: codes with countdown rings, the next code in the last five seconds, pinned and
  all accounts, a translucent window with adjustable opacity.
- Global shortcuts: the first ten accounts (`⌃⌥⌘1` … `⌃⌥⌘0` on macOS) and a shortcut per account, kept on
  this device only.
- Search panel (`⌃⌥⌘Space`): Enter copies, `⇧Enter` types the code into the focused field (macOS
  Accessibility, Linux X11), `⌘E` edits.
- Main window: list in one or two columns, search with pinyin, tags, pins, drag-to-reorder, 30-day trash, edit
  history, code settings, per-account shortcuts, batch actions and settings.
- Adding accounts: `otpauth://` links (forgiving of common mistakes), QR code images and pasted screenshots,
  Google Authenticator transfer codes, OTPKeep backups and GoldenPassport exports, with a preview of the
  current codes; Microsoft and Oracle proprietary codes are recognised and explained.
- Steam Guard codes alongside TOTP and HOTP.
- Export: encrypted backup, `otpauth://` links, Google Authenticator transfer QR codes, GoldenPassport files.
- Browser management page on `127.0.0.1` with a one-time link: names, notes, shortcuts, codes and copying.
- Pairing and sync between your own devices over the local network or Bluetooth, inside a window you open,
  with a one-time code and approval on the other device.
- The `otpkeep` command line: codes, lists, import, export, pairing and sync, with `--json`.
- English and Simplified Chinese on every page, light and dark themes, an app icon.
- Installers: a universal macOS disk image; `.deb`, `.rpm` and AppImage for Linux; an install script and a
  Homebrew cask.

[Unreleased]: https://github.com/weikxs/otpkeep/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/weikxs/otpkeep/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/weikxs/otpkeep/compare/v0.1.0...v0.2.1
[0.1.0]: https://github.com/weikxs/otpkeep/releases/tag/v0.1.0
