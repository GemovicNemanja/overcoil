#!/usr/bin/env bash
# Leaves only third-party dependencies in target/debug, for the CI cargo cache.
#
# A fresh checkout gives every workspace file a new modification time, so cargo compiles each
# workspace crate and test binary again whatever the cache holds. Keeping their artifacts made the
# cache about 7.5 GB, almost all of it test executables, and restoring and saving it cost minutes
# for nothing. Dependencies are what a cache saves compiling.
#
# usage: scripts/prune-cargo-cache.sh [target-dir]
set -euo pipefail

debug="${1:-target}/debug"
[ -d "$debug" ] || exit 0

# The workspace's packages are all named overcoil-<crate> and its library crates overcoil_<crate>.
rm -rf "$debug"/.fingerprint/overcoil-* "$debug"/build/overcoil-* "$debug"/incremental
find "$debug"/deps -maxdepth 1 -type f \( -name 'overcoil_*' -o -name 'libovercoil_*' \) -delete
# Test and binary executables are named after their targets, not their packages, and only the
# workspace has any: dependencies' build scripts live under build/.
find "$debug"/deps -maxdepth 1 -type f -perm -u+x ! -name '*.so' -print0 |
  while IFS= read -r -d '' executable; do
    rm -f "$executable" "$executable.d"
  done
# The binaries and their dependency files cargo copies to the top of the profile directory.
find "$debug" -maxdepth 1 -type f -delete
