#!/bin/sh
# Drafts the release notes of one version from its section of CHANGELOG.md,
# in the layout of .github/release-notes/TEMPLATE.md:
#
#   scripts/release-notes.sh v0.2.0 > .github/release-notes/v0.2.0.md
#
# Short on purpose: GitHub's release list shows only the top of the notes,
# so the download table comes right after one sentence. The draft fills in
# the date, the summary, the downloads, the upgrading steps and the links,
# and leaves TODO comments for the theme and a few one-line bullets of
# what is new; the changelog keeps the details.
# The release workflow publishes the edited file, not this draft. A
# pre-release (v0.2.0-rc.1) is drafted from its version's section (0.2.0).
# Fails when the changelog has no section for the version.
#
# usage: scripts/release-notes.sh <tag> [CHANGELOG.md]
set -eu

tag=${1:?usage: release-notes.sh <tag> [changelog]}
changelog=${2:-CHANGELOG.md}
version=${tag#v}
repo=https://github.com/weikxs/otpkeep
dl="$repo/releases/download/$tag"

# trim drops leading and trailing blank lines.
trim() { sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}'; }

# A pre-release without a section of its own uses its version's section.
if ! grep -q "^## \[$version\]" "$changelog"; then version=${version%%-*}; fi

# section prints the lines under "### $1" in this version's section.
section() {
	awk -v version="$version" -v want="$1" '
		/^## \[/ { inside = index($0, "## [" version "]") == 1; next }
		!inside { next }
		/^### / { current = substr($0, 5); next }
		current == want { print }
	' "$changelog" | trim
}

# block prints a heading and the CHANGELOG category, unless it is empty.
block() {
	body=$(section "$2")
	if [ -n "$body" ]; then printf '%s\n%s\n\n' "$1" "$body"; fi
}

heading=$(grep -m1 "^## \[$version\]" "$changelog" || true)
if [ -z "$heading" ]; then
	echo "release-notes: CHANGELOG has no section for $version" >&2
	exit 1
fi
date=${heading##* - }
case "$date" in [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]) ;; *) date=TODO ;; esac
summary=$(awk -v version="$version" '
	/^## \[/ { inside = index($0, "## [" version "]") == 1; next }
	inside && /^### / { exit }
	inside { print }
' "$changelog" | trim)
# The version released before this one: the next section below it.
previous=$(awk -v version="$version" '
	/^## \[/ { if (found) { sub(/^## \[/, ""); sub(/\].*/, ""); print; exit } if (index($0, "## [" version "]") == 1) found = 1 }
' "$changelog")
files=${tag#v}
upgrading=$(section Upgrading)
removed=$(section Removed)
deprecated=$(section Deprecated)

cat <<EOF
# OTPKeep $tag — <!-- TODO: one-line theme -->

Released on \`$date\`. ${summary:-<!-- TODO: one sentence: what this release changes for you. -->}

## Download

| Package | For | Install it by hand |
|---|---|---|
| [\`otpkeep_${files}_darwin_arm64.dmg\`]($dl/otpkeep_${files}_darwin_arm64.dmg) | **macOS** 11+ on Apple silicon | open it, drag OTPKeep to Applications |
| [\`otpkeep_${files}_windows_amd64-setup.exe\`]($dl/otpkeep_${files}_windows_amd64-setup.exe) | **Windows** 10 and 11, x86_64 | run it (per-user, not signed: SmartScreen → **More info** → **Run anyway**) |
| [\`otpkeep_${files}_linux_amd64.deb\`]($dl/otpkeep_${files}_linux_amd64.deb) | **Linux** x86_64: Debian, Ubuntu | \`sudo apt install ./otpkeep_${files}_linux_amd64.deb\` |
| [\`otpkeep_${files}_linux_amd64.rpm\`]($dl/otpkeep_${files}_linux_amd64.rpm) | **Linux** x86_64: Fedora, RHEL, openSUSE | \`sudo dnf install ./otpkeep_${files}_linux_amd64.rpm\` |
| [\`otpkeep_${files}_linux_amd64.pkg.tar.zst\`]($dl/otpkeep_${files}_linux_amd64.pkg.tar.zst) | **Linux** x86_64: Arch Linux, kept up to date | \`sudo pacman -U ./otpkeep_${files}_linux_amd64.pkg.tar.zst\` |
| [\`checksums.txt\`]($dl/checksums.txt) | SHA-256 of each package | \`sha256sum --ignore-missing -c checksums.txt\` |

Or let the script pick (macOS, Linux): \`curl -fsSL https://raw.githubusercontent.com/weikxs/otpkeep/main/install.sh | sh\`.
Homebrew: \`brew install --cask weikxs/tap/otpkeep\`.

EOF
if [ -n "$upgrading$removed$deprecated" ]; then
	printf '## Before you upgrade\n\n'
	if [ -n "$upgrading" ]; then printf '%s\n\n' "$upgrading"; fi
	block "### Removed" Removed
	block "### Deprecated" Deprecated
fi
cat <<EOF
## What's new

<!-- TODO: 3–6 one-line bullets, security included; the changelog has the details. -->

## Notes

- The macOS app is not signed by Apple; Homebrew and the script remove the quarantine flag, or choose **Open Anyway**
  in System Settings → Privacy & Security ([details]($repo/blob/$tag/SECURITY.md#release-packages-and-macos)).
EOF
if [ -n "$previous" ]; then
	printf -- '- **Full changelog:** [v%s...%s](%s/compare/v%s...%s) · [CHANGELOG.md](%s/blob/%s/CHANGELOG.md)\n' \
		"$previous" "$tag" "$repo" "$previous" "$tag" "$repo" "$tag"
else
	printf -- '- **Full changelog:** [CHANGELOG.md](%s/blob/%s/CHANGELOG.md)\n' "$repo" "$tag"
fi
cat <<EOF
- [README]($repo#readme) · [简体中文]($repo/blob/main/README.zh-CN.md) · [issues]($repo/issues)
EOF
