#!/bin/sh
# OTPKeep installer for macOS (Apple silicon) and Linux (x86_64).
#
#   curl -fsSL https://raw.githubusercontent.com/weikxs/otpkeep/main/install.sh | sh
#
# It picks the package for this system, downloads it from the GitHub release,
# checks it against the release's checksums.txt and installs it:
#   macOS          OTPKeep.app into /Applications (or ~/Applications); Apple silicon only
#   Debian, Ubuntu the .deb, with apt (asks for sudo)
#   Fedora, SUSE   the .rpm, with dnf, zypper or yum (asks for sudo)
#   Arch Linux     the .pkg.tar.zst, with pacman (asks for sudo)
# Nothing else is changed. Your accounts are never touched: they stay in OTPKeep's
# data folder whatever you install, upgrade or remove. Windows has its own installer
# (otpkeep_<version>_windows_amd64-setup.exe on the release page).
#
# Options (or the environment variables in brackets):
#   --version <tag>     install this release, such as v0.1.0 [OTPKEEP_VERSION]; default: the latest
#   --format <format>   Linux only: deb, rpm or arch [OTPKEEP_FORMAT]; default: what this system uses
#   --dir <directory>   macOS only: where OTPKeep.app goes [OTPKEEP_INSTALL_DIR]
#   --help              show this help
#
# Run it again to upgrade.
set -eu

REPO="weikxs/otpkeep"
BASE_URL="${OTPKEEP_BASE_URL:-https://github.com/$REPO/releases}"
APP_BINARY="otpkeep-app"

say() { printf 'otpkeep-install: %s\n' "$*"; }
fail() {
	printf 'otpkeep-install: error: %s\n' "$*" >&2
	exit 1
}

usage() {
	cat <<'EOF'
OTPKeep installer for macOS (Apple silicon) and Linux (x86_64).

  curl -fsSL https://raw.githubusercontent.com/weikxs/otpkeep/main/install.sh | sh
  curl -fsSL https://raw.githubusercontent.com/weikxs/otpkeep/main/install.sh | sh -s -- [options]

Options (or environment variables):
  --version <tag>     install this release, such as v0.1.0 (OTPKEEP_VERSION); default: the latest
  --format <format>   Linux only: deb, rpm or arch (OTPKEEP_FORMAT); default: what this system uses
  --dir <directory>   macOS only: where OTPKeep.app goes (OTPKEEP_INSTALL_DIR)
  --help              show this help

Run it again to upgrade. Your accounts are never touched.
EOF
}

parse_args() {
	version="${OTPKEEP_VERSION:-}"
	format="${OTPKEEP_FORMAT:-}"
	install_dir=""
	while [ $# -gt 0 ]; do
		case "$1" in
		--version) [ $# -ge 2 ] || fail "--version needs a tag, such as v0.1.0"; version="$2"; shift 2 ;;
		--version=*) version="${1#*=}"; shift ;;
		--format) [ $# -ge 2 ] || fail "--format needs deb, rpm or arch"; format="$2"; shift 2 ;;
		--format=*) format="${1#*=}"; shift ;;
		--dir) [ $# -ge 2 ] || fail "--dir needs a directory"; install_dir="$2"; shift 2 ;;
		--dir=*) install_dir="${1#*=}"; shift ;;
		-h | --help) usage; exit 0 ;;
		*) fail "unknown option: $1 (see --help)" ;;
		esac
	done
	case "$version" in
	"" | v*) ;;
	*) version="v$version" ;;
	esac
	[ -z "$version" ] || check_tag "$version"
	case "$format" in
	"" | deb | rpm | arch) ;;
	pacman | pkg.tar.zst) format=arch ;;
	*) fail "unknown format: $format (expected deb, rpm or arch)" ;;
	esac
}

# check_tag stops unless $1 is a release tag: vX.Y.Z or vX.Y.Z-rc.N.
check_tag() {
	printf '%s\n' "$1" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$' ||
		fail "not a release tag: $1 (expected something like v0.1.0)"
}

# apple_silicon is true on an Apple silicon Mac, also when this shell runs under Rosetta (where uname -m
# says x86_64).
apple_silicon() {
	[ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]
}

detect_platform() {
	case "$(uname -s)" in
	Darwin)
		os=darwin
		[ -n "$install_dir" ] || install_dir="${OTPKEEP_INSTALL_DIR:-}"
		apple_silicon || fail "OTPKeep for Mac needs Apple silicon (M1 or later); Intel Macs are not supported"
		[ -z "$format" ] || fail "--format is for Linux; macOS always gets OTPKeep.app"
		arch=arm64
		;;
	Linux)
		os=linux
		case "$(uname -m)" in
		x86_64 | amd64) arch=amd64 ;;
		*) fail "OTPKeep for Linux is built for x86_64 only, not $(uname -m)" ;;
		esac
		[ -z "$install_dir" ] || fail "--dir is for macOS; Linux packages install where the system puts them"
		if [ -n "${OTPKEEP_INSTALL_DIR:-}" ]; then
			say "ignoring OTPKEEP_INSTALL_DIR: it is for macOS; Linux packages install where the system puts them"
		fi
		;;
	*) fail "$(uname -s) is not supported by this script; on Windows, run the -setup.exe from the release page" ;;
	esac
}

detect_tools() {
	if command -v curl >/dev/null 2>&1; then
		downloader=curl
	elif command -v wget >/dev/null 2>&1; then
		downloader=wget
	else
		fail "curl or wget is needed to download OTPKeep"
	fi
	if command -v sha256sum >/dev/null 2>&1; then
		hasher="sha256sum"
	elif command -v shasum >/dev/null 2>&1; then
		hasher="shasum -a 256"
	else
		fail "sha256sum or shasum is needed to check the download"
	fi
}

# Releases are only fetched over HTTPS (TLS 1.2 or later). The only exception is a plain http://
# OTPKEEP_BASE_URL on this machine (127.0.0.1 or localhost), the test server of the release checks.
check_base_url() {
	case "$BASE_URL" in
	# No user info: "http://localhost:@other.host" would reach other.host.
	*@*) fail "OTPKEEP_BASE_URL must not contain '@'" ;;
	https://*) ;;
	http://127.0.0.1 | http://127.0.0.1[:/]* | http://localhost | http://localhost[:/]*) ;;
	*) fail "OTPKEEP_BASE_URL must use https:// (plain http:// is allowed only for 127.0.0.1 or localhost)" ;;
	esac
}

secure() {
	case "$BASE_URL" in https://*) return 0 ;; esac
	return 1
}

# download URL FILE
download() {
	if [ "$downloader" = curl ]; then
		if secure; then
			curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$2" "$1"
		else
			curl -fsSL --retry 3 -o "$2" "$1"
		fi
	elif secure; then
		wget --https-only --secure-protocol=TLSv1_2 -q -O "$2" "$1"
	else
		wget -q -O "$2" "$1"
	fi
}

# latest_version prints the tag of the newest release, read from where
# releases/latest redirects (no API call, so no rate limit).
latest_version() {
	if [ "$downloader" = curl ]; then
		if secure; then
			url=$(curl --proto '=https' --tlsv1.2 -fsSLI -o /dev/null -w '%{url_effective}' "$BASE_URL/latest")
		else
			url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$BASE_URL/latest")
		fi
	elif secure; then
		url=$(wget --https-only --secure-protocol=TLSv1_2 -S --spider "$BASE_URL/latest" 2>&1 |
			sed -n 's/^ *[Ll]ocation: *//p' | tail -n 1 | tr -d '\r')
	else
		url=$(wget -S --spider "$BASE_URL/latest" 2>&1 | sed -n 's/^ *[Ll]ocation: *//p' | tail -n 1 | tr -d '\r')
	fi
	tag="${url##*/}"
	case "$tag" in
	v[0-9]*.[0-9]*.[0-9]*) printf '%s\n' "$tag" ;;
	*) fail "could not find the latest release at $BASE_URL/latest" ;;
	esac
}

# arch_like is true on Arch Linux and distributions based on it, by /etc/os-release (other distributions
# can have a pacman package without being Arch).
arch_like() {
	grep -Eqs '^(ID|ID_LIKE)="?([^"]* )?arch( [^"]*)?"?$' /etc/os-release
}

# choose_format picks deb, rpm or arch for this Linux, unless --format chose one.
choose_format() {
	if ldd --version 2>&1 | grep -qi musl; then
		fail "this Linux uses musl (such as Alpine); OTPKeep needs a glibc-based distribution"
	fi
	if [ -n "$format" ]; then return 0; fi
	if command -v apt-get >/dev/null 2>&1 && command -v dpkg >/dev/null 2>&1; then
		format=deb
	elif arch_like && command -v pacman >/dev/null 2>&1; then
		format=arch
	elif command -v rpm >/dev/null 2>&1 &&
		{ command -v dnf >/dev/null 2>&1 || command -v zypper >/dev/null 2>&1 || command -v yum >/dev/null 2>&1; }; then
		format=rpm
	else
		fail "no package manager OTPKeep has a package for (apt, dnf, zypper, yum or pacman) was found"
	fi
}

# asset_name prints the package's file name for this system, or several, best first.
asset_name() {
	v="${version#v}"
	if [ "$os" = darwin ]; then
		# Releases up to 0.2.1 had one disk image for Apple silicon and Intel instead.
		printf 'otpkeep_%s_darwin_arm64.dmg\n' "$v"
		printf 'otpkeep_%s_darwin_universal.dmg\n' "$v"
		return
	fi
	case "$format" in
	deb) printf 'otpkeep_%s_linux_%s.deb\n' "$v" "$arch" ;;
	rpm) printf 'otpkeep_%s_linux_%s.rpm\n' "$v" "$arch" ;;
	arch) printf 'otpkeep_%s_linux_%s.pkg.tar.zst\n' "$v" "$arch" ;;
	esac
}

# fetch_and_verify downloads the package and checksums.txt into $tmp and
# stops unless the package's SHA-256 matches its line in checksums.txt.
fetch_and_verify() {
	download "$BASE_URL/download/$version/checksums.txt" "$tmp/checksums.txt" ||
		fail "could not download checksums.txt for $version; is it an OTPKeep release?"
	# The first package for this system that the release lists.
	file=""
	expected=""
	for candidate in $(asset_name); do
		expected=$(awk -v f="$candidate" '$2 == f || $2 == "*" f { print $1 }' "$tmp/checksums.txt")
		if [ -n "$expected" ]; then
			file=$candidate
			break
		fi
	done
	if [ -z "$file" ]; then
		[ "$format" != arch ] || fail "OTPKeep $version has no Arch package (they start after 0.2.1); choose a later --version"
		fail "OTPKeep $version has no package for this system ($(asset_name | head -n 1))"
	fi
	say "downloading $file ($version)"
	download "$BASE_URL/download/$version/$file" "$tmp/$file" || fail "could not download $file"
	actual=$(cd "$tmp" && $hasher "$file" | awk '{ print $1 }')
	[ "$expected" = "$actual" ] || fail "checksum mismatch for $file (expected $expected, got $actual); nothing was installed"
	say "checksum OK"
}

# as_root runs a command as root: directly when already root, otherwise with sudo.
as_root() {
	if [ "$(id -u)" = 0 ]; then
		"$@"
	elif command -v sudo >/dev/null 2>&1; then
		sudo "$@"
	else
		fail "installing a system package needs root; run as root or install sudo"
	fi
}

install_deb() {
	command -v apt-get >/dev/null 2>&1 || fail "apt-get is needed for the .deb"
	[ "$(id -u)" = 0 ] || say "installing the .deb with apt; sudo may ask for your password"
	as_root apt-get install -y "$tmp/$file" || fail "apt could not install $file"
}

install_rpm() {
	[ "$(id -u)" = 0 ] || say "installing the .rpm; sudo may ask for your password"
	if command -v dnf >/dev/null 2>&1; then
		as_root dnf install -y "$tmp/$file" || fail "dnf could not install $file"
	elif command -v zypper >/dev/null 2>&1; then
		as_root zypper --non-interactive install --allow-unsigned-rpm "$tmp/$file" || fail "zypper could not install $file"
	elif command -v yum >/dev/null 2>&1; then
		as_root yum install -y "$tmp/$file" || fail "yum could not install $file"
	else
		fail "dnf, zypper or yum is needed for the .rpm"
	fi
}

install_arch() {
	command -v pacman >/dev/null 2>&1 || fail "pacman is needed for the Arch package"
	[ "$(id -u)" = 0 ] || say "installing the package with pacman; sudo may ask for your password"
	as_root pacman -U --noconfirm --needed "$tmp/$file" || fail "pacman could not install $file"
}

# expand_dir makes a --dir value absolute.
expand_dir() {
	case "$1" in
	"~"/*) printf '%s\n' "$HOME/${1#"~/"}" ;;
	/*) printf '%s\n' "$1" ;;
	*) printf '%s\n' "$(pwd)/$1" ;;
	esac
}

install_mac() {
	command -v hdiutil >/dev/null 2>&1 || fail "hdiutil is needed to open the disk image"
	if pgrep -x "$APP_BINARY" >/dev/null 2>&1; then
		fail "OTPKeep is running; quit it (menu bar icon → Quit OTPKeep), then run the installer again"
	fi
	if [ -z "$install_dir" ]; then
		if [ -w /Applications ]; then install_dir=/Applications; else install_dir="$HOME/Applications"; fi
	fi
	install_dir=$(expand_dir "$install_dir")
	mkdir -p "$install_dir" || fail "cannot create $install_dir"
	[ -w "$install_dir" ] || fail "$install_dir is not writable; choose another with --dir"
	mount="$tmp/mount"
	mkdir -p "$mount"
	hdiutil attach -nobrowse -readonly -quiet -mountpoint "$mount" "$tmp/$file" || fail "could not open $file"
	mounted=1
	[ -d "$mount/OTPKeep.app" ] || fail "$file has no OTPKeep.app"
	# Copy next to the target, then swap, so an interrupted install never leaves half an app.
	rm -rf "$install_dir/.OTPKeep.app.new"
	ditto "$mount/OTPKeep.app" "$install_dir/.OTPKeep.app.new" || fail "cannot write to $install_dir"
	hdiutil detach -quiet "$mount" && mounted=0
	# Downloaded by this script, not a browser: no "downloaded from the internet" prompt.
	xattr -dr com.apple.quarantine "$install_dir/.OTPKeep.app.new" 2>/dev/null || true
	rm -rf "$install_dir/OTPKeep.app"
	mv "$install_dir/.OTPKeep.app.new" "$install_dir/OTPKeep.app"
	app="$install_dir/OTPKeep.app"
}

# check_installed confirms the app is where it should be.
check_installed() {
	if [ "$os" = darwin ]; then
		[ -x "$app/Contents/MacOS/$APP_BINARY" ] || fail "OTPKeep.app was copied but its program is missing"
		say "installed OTPKeep ${version#v} to $app"
		say "done. Start it from Launchpad or with: open \"$app\"; it lives in the menu bar"
		return
	fi
	installed="/usr/bin/$APP_BINARY"
	[ -x "$installed" ] || fail "the package was installed but $installed is missing"
	say "installed OTPKeep ${version#v} ($format) as $installed"
	found=$(command -v "$APP_BINARY" 2>/dev/null || true)
	if [ -n "$found" ] && [ "$found" != "$installed" ]; then
		say "note: $APP_BINARY on your PATH is $found, not the package; an AppImage from an older installer may be"
		say "left there: remove it, its menu entry (~/.local/share/applications/otpkeep.desktop) and the PATH line"
		say "marked \"Added by the OTPKeep installer\" in your shell's startup file"
	fi
	say "done. Start it from your applications menu or with: $APP_BINARY; it lives in the system tray"
}

cleanup() {
	if [ "${mounted:-0}" = 1 ]; then hdiutil detach -quiet -force "$mount" 2>/dev/null || true; fi
	rm -rf "$tmp"
}

main() {
	parse_args "$@"
	check_base_url
	detect_platform
	detect_tools
	[ "$os" = linux ] && choose_format
	[ -n "$version" ] || version=$(latest_version)
	check_tag "$version"
	tmp=$(mktemp -d 2>/dev/null || mktemp -d -t otpkeep)
	mounted=0
	trap cleanup EXIT INT TERM
	fetch_and_verify
	if [ "$os" = darwin ]; then
		install_mac
	else
		case "$format" in
		deb) install_deb ;;
		rpm) install_rpm ;;
		arch) install_arch ;;
		esac
	fi
	check_installed
}

main "$@"
