#!/bin/sh
# Copies the packages a build made into a folder under the release's file names:
#   otpkeep_<version>_darwin_arm64.dmg
#   otpkeep_<version>_linux_amd64.deb | .rpm | .pkg.tar.zst
#   otpkeep_<version>_windows_amd64-setup.exe
# The .dmg, .deb, .rpm and -setup.exe come from `tauri build` (target/**/bundle/<kind>/); the Arch package from
# makepkg, copied to target/release/bundle/arch/ first. Fails when an expected package is missing.
#
# usage: scripts/release/rename-bundles.sh <version> darwin|linux|windows <amd64|arm64> <out> <expected kinds...>
#   e.g. rename-bundles.sh 0.1.0 linux amd64 dist deb rpm
set -eu

version=${1:?usage: rename-bundles.sh <version> <os> <arch> <out> <kinds...>}
os=${2:?os}
arch=${3:?arch}
out=${4:?out}
shift 4
[ $# -gt 0 ] || {
	echo "rename-bundles: name at least one kind (dmg, deb, rpm, arch, nsis)" >&2
	exit 1
}
mkdir -p "$out"

# one finds exactly one file under target/**/bundle/<dir> whose name ends in this suffix.
one() {
	found=$(find target -path "*/bundle/$1/*" -name "*$2" -type f 2>/dev/null)
	count=$(printf '%s\n' "$found" | grep -c . || true)
	[ "$count" = 1 ] || {
		echo "rename-bundles: expected one *$2 under target/**/bundle/$1, found $count" >&2
		[ -z "$found" ] || printf '%s\n' "$found" >&2
		exit 1
	}
	printf '%s\n' "$found"
}

for kind in "$@"; do
	case "$kind" in
	dmg) src=$(one dmg .dmg) suffix=.dmg ;;
	deb) src=$(one deb .deb) suffix=.deb ;;
	rpm) src=$(one rpm .rpm) suffix=.rpm ;;
	arch) src=$(one arch .pkg.tar.zst) suffix=.pkg.tar.zst ;;
	nsis) src=$(one nsis -setup.exe) suffix=-setup.exe ;;
	*)
		echo "rename-bundles: unknown kind $kind" >&2
		exit 1
		;;
	esac
	name="otpkeep_${version}_${os}_${arch}${suffix}"
	cp "$src" "$out/$name"
	echo "rename-bundles: $src -> $out/$name"
done
