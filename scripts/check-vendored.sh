#!/usr/bin/env bash
# Checks the crates vendored under vendor/ and wired in with [patch.crates-io].
# cargo audit and cargo deny skip path dependencies, so an advisory or a fixed upstream release for a
# vendored crate would never reach CI on its own. This script fails when:
#   - crates.io has a newer release than the vendored copy (review it: the patch may be obsolete, or the
#     copy may need the upstream fixes), or
#   - the RustSec advisory database (fetched by `cargo audit`) lists an advisory for the crate.
# When a newer release has been reviewed and the copy is kept on purpose, record that version in
# vendor/<crate>/REVIEWED-UPSTREAM (one line) so the check passes until the next release.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

readonly ADVISORY_DB="${CARGO_HOME:-$HOME/.cargo}/advisory-db/crates"
readonly USER_AGENT="otpkeep-ci (https://github.com/weikxs/otpkeep)"

failed=0

# Prints the first `version = "..."` of a crate manifest's [package] section.
manifest_version() {
  awk -F'"' '/^\[package\]/ { in_pkg = 1; next } /^\[/ { in_pkg = 0 } in_pkg && /^version *=/ { print $2; exit }' "$1"
}

latest_on_crates_io() {
  curl --proto '=https' --tlsv1.2 -fsSL -A "$USER_AGENT" "https://crates.io/api/v1/crates/$1" |
    sed -n 's/.*"max_stable_version":"\([^"]*\)".*/\1/p'
}

for dir in vendor/*/; do
  crate=$(basename "$dir")
  vendored=$(manifest_version "$dir/Cargo.toml")
  latest=$(latest_on_crates_io "$crate")
  if [ -z "$vendored" ] || [ -z "$latest" ]; then
    echo "error: could not read the vendored or the crates.io version of $crate" >&2
    failed=1
    continue
  fi
  reviewed=""
  if [ -f "$dir/REVIEWED-UPSTREAM" ]; then reviewed=$(tr -d '[:space:]' <"$dir/REVIEWED-UPSTREAM"); fi
  echo "$crate: vendored $vendored, crates.io $latest${reviewed:+, reviewed $reviewed}"
  if [ "$latest" != "$vendored" ] && [ "$latest" != "$reviewed" ]; then
    echo "error: $crate $latest is on crates.io; review it against vendor/$crate (see its OTPKEEP-PATCH.md)" >&2
    failed=1
  fi
  if [ -d "$ADVISORY_DB/$crate" ]; then
    echo "error: the RustSec advisory database lists advisories for $crate:" >&2
    ls "$ADVISORY_DB/$crate" >&2
    failed=1
  elif [ ! -d "$ADVISORY_DB" ]; then
    echo "note: no advisory database at $ADVISORY_DB (run cargo audit first); skipped the advisory lookup"
  fi
done

exit "$failed"
