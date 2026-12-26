<!--
  Release notes template. Keep them short: GitHub's release list shows only
  the top of the notes, so the download table comes right after one sentence,
  and nothing is said twice. The changelog keeps the details.

  One file per release: .github/release-notes/vX.Y.Z.md (a pre-release such as
  vX.Y.Z-rc.1 has its own file too). The release workflow publishes it, word
  for word, as the GitHub release page, and stops when the file is missing or
  still contains TODO. Draft one from the changelog:

      scripts/release-notes.sh vX.Y.Z > .github/release-notes/vX.Y.Z.md

  Never commit messages, hashes, emails or names of other projects.
-->

# OTPKeep vX.Y.Z — <!-- TODO: one-line theme -->

Released on `YYYY-MM-DD`. <!-- One sentence: what this release changes for you. -->

## Download

| Package | For | Install it by hand |
|---|---|---|
| [`otpkeep_X.Y.Z_darwin_arm64.dmg`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/otpkeep_X.Y.Z_darwin_arm64.dmg) | **macOS** 11+ on Apple silicon | open it, drag OTPKeep to Applications |
| [`otpkeep_X.Y.Z_windows_amd64-setup.exe`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/otpkeep_X.Y.Z_windows_amd64-setup.exe) | **Windows** 10 and 11, x86_64 | run it (per-user, not signed: SmartScreen → **More info** → **Run anyway**) |
| [`otpkeep_X.Y.Z_linux_amd64.deb`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/otpkeep_X.Y.Z_linux_amd64.deb) | **Linux** x86_64: Debian, Ubuntu | `sudo apt install ./otpkeep_X.Y.Z_linux_amd64.deb` |
| [`otpkeep_X.Y.Z_linux_amd64.rpm`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/otpkeep_X.Y.Z_linux_amd64.rpm) | **Linux** x86_64: Fedora, RHEL, openSUSE | `sudo dnf install ./otpkeep_X.Y.Z_linux_amd64.rpm` |
| [`otpkeep_X.Y.Z_linux_amd64.pkg.tar.zst`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/otpkeep_X.Y.Z_linux_amd64.pkg.tar.zst) | **Linux** x86_64: Arch Linux, kept up to date | `sudo pacman -U ./otpkeep_X.Y.Z_linux_amd64.pkg.tar.zst` |
| [`checksums.txt`](https://github.com/weikxs/otpkeep/releases/download/vX.Y.Z/checksums.txt) | SHA-256 of each package | `sha256sum --ignore-missing -c checksums.txt` |

Or let the script pick (macOS, Linux): `curl -fsSL https://raw.githubusercontent.com/weikxs/otpkeep/main/install.sh | sh`.
Homebrew: `brew install --cask weikxs/tap/otpkeep`.

## Before you upgrade

<!-- Only when something needs doing; one line each. -->

## What's new

<!-- 3–6 one-line bullets, security included. -->

## Notes

- The macOS app is not signed by Apple; Homebrew and the script remove the quarantine flag, or choose **Open Anyway**
  in System Settings → Privacy & Security ([details](https://github.com/weikxs/otpkeep/blob/vX.Y.Z/SECURITY.md#release-packages-and-macos)).
- **Full changelog:** [vA.B.C...vX.Y.Z](https://github.com/weikxs/otpkeep/compare/vA.B.C...vX.Y.Z) · [CHANGELOG.md](https://github.com/weikxs/otpkeep/blob/vX.Y.Z/CHANGELOG.md)
- [README](https://github.com/weikxs/otpkeep#readme) · [简体中文](https://github.com/weikxs/otpkeep/blob/main/README.zh-CN.md) · [issues](https://github.com/weikxs/otpkeep/issues)
