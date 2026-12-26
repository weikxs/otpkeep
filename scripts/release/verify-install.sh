#!/bin/sh
# Installs freshly built packages with the real install.sh, from a local stand-in for the GitHub release,
# then starts the installed app and checks it keeps running. Used by the release workflow on each build
# machine or container before anything is published. The app runs on a throwaway data folder. A release build
# ignores the in-memory keystore switch, so the app may store a data key in the system keystore: this script
# runs only on a throwaway GitHub Actions machine, never on a computer someone uses (it also installs system
# packages). The Windows installer is checked by verify-install-windows.ps1.
#
# usage: scripts/release/verify-install.sh <tag> <folder with the release files> macos|deb|rpm|arch
set -eu

if [ "${GITHUB_ACTIONS:-}" != true ]; then
	echo "verify-install: runs only on a throwaway GitHub Actions machine: it installs system packages and" >&2
	echo "verify-install: the installed app may write to this computer's keystore" >&2
	exit 2
fi

tag=${1:?usage: verify-install.sh <tag> <dist> <mode>}
dist=${2:?dist}
mode=${3:?mode}
version=${tag#v}
RUN_SECONDS=15
PORT=8765

work=$(mktemp -d)
server=""
cleanup() {
	[ -z "$server" ] || kill "$server" 2>/dev/null || true
	rm -rf "$work"
}
trap cleanup EXIT INT TERM
say() { echo "verify-install: $*"; }
fail() {
	echo "verify-install: FAILED: $*" >&2
	exit 1
}

# The release as install.sh sees it: <base>/download/<tag>/<file> and checksums.txt.
mkdir -p "$work/release/download/$tag"
cp "$dist"/otpkeep_* "$work/release/download/$tag/"
(cd "$work/release/download/$tag" && { sha256sum otpkeep_* 2>/dev/null || shasum -a 256 otpkeep_*; } >checksums.txt)
python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$work/release" >/dev/null 2>&1 &
server=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
	curl -fs -o /dev/null "http://127.0.0.1:$PORT/download/$tag/checksums.txt" && break
	sleep 1
done
export OTPKEEP_BASE_URL="http://127.0.0.1:$PORT"

# runs keeps the app running for RUN_SECONDS; it must not exit before.
runs() {
	export OTPKEEP_DATA_DIR="$work/data"
	mkdir -p "$OTPKEEP_DATA_DIR"
	"$@" >"$work/app.log" 2>&1 &
	app=$!
	sleep "$RUN_SECONDS"
	if kill -0 "$app" 2>/dev/null; then
		kill "$app" 2>/dev/null || true
		say "the app started and kept running for ${RUN_SECONDS}s"
	else
		cat "$work/app.log" >&2
		fail "the app exited within ${RUN_SECONDS}s"
	fi
}

# linux_app checks the installed program finds every library it links, then runs it on a virtual display.
linux_app() {
	program=$(command -v otpkeep-app) || fail "otpkeep-app is not on PATH"
	missing=$(ldd "$program" | grep "not found" || true)
	[ -z "$missing" ] || fail "missing libraries: $missing"
	grep -qs "^Exec=otpkeep-app" /usr/share/applications/*.desktop || fail "the menu entry was not installed"
	runs dbus-run-session -- xvfb-run -a "$program"
}

case "$mode" in
macos)
	apps="$work/Applications"
	sh ./install.sh --version "$tag" --dir "$apps"
	app="$apps/OTPKeep.app"
	archs=$(lipo -archs "$app/Contents/MacOS/otpkeep-app")
	[ "$archs" = arm64 ] || fail "expected an Apple silicon (arm64) app, found: $archs"
	minos=$(/usr/libexec/PlistBuddy -c "Print :LSMinimumSystemVersion" "$app/Contents/Info.plist")
	[ "$minos" = 11.0 ] || fail "LSMinimumSystemVersion is $minos, expected 11.0"
	[ -z "$(xattr -p com.apple.quarantine "$app" 2>/dev/null || true)" ] || fail "the quarantine flag is still set"
	say "OTPKeep.app is for Apple silicon ($archs), needs macOS $minos, no quarantine flag"
	runs "$app/Contents/MacOS/otpkeep-app"
	;;
deb)
	sh ./install.sh --version "$tag" --format deb
	dpkg -s otp-keep | grep -q "^Version: ${version%%-*}" || fail "dpkg does not list otp-keep ${version%%-*}"
	linux_app
	;;
rpm)
	sh ./install.sh --version "$tag" --format rpm
	rpm -q otp-keep | grep -q "^otp-keep-${version%%-*}" || fail "rpm does not list otp-keep ${version%%-*}"
	linux_app
	;;
arch)
	sh ./install.sh --version "$tag" --format arch
	pacman -Q otpkeep | grep -q "^otpkeep ${version%%-*}" || fail "pacman does not list otpkeep ${version%%-*}"
	linux_app
	;;
*) fail "unknown mode $mode (macos, deb, rpm or arch)" ;;
esac
say "$mode OK for $tag"
