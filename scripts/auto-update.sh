#!/bin/bash
# The updater's check (spec/scheduling/auto-update.md, decision 0046). The runtime ships it sealed
# in the bundle at Contents/Resources/update/auto-update.sh and starts it with macOS's /bin/bash,
# disclaimed, once a day: it looks for a release tag newer than the installed bundle that a
# trusted release key signed, downloads that release's notarized zip and its checksum, checks the
# zip against both the checksum and the hash the signed tag names, and unpacks the bundle into
# the staged folder for the runtime to verify and the app to install. It never installs anything
# and builds nothing.
#
#   auto-update.sh --app <installed Overcoil.app> --staged <folder> --tags <folder>
#                  --signers <allowed signers file> --outcome <file>
#                  [--skip <version>] [--repository <git url>] [--releases <download url>]
#
# It writes one JSON object to the outcome file, {"outcome": <code>, "version": <x.y.z or null>},
# and exits 0 once it has; the codes are spec/scheduling/auto-update.md's. Anything else is the
# runtime's script_failed. It runs under macOS's Bash 3.2, so it uses no arrays and nothing later
# Bash added.
set -u

REPOSITORY="https://github.com/GemovicNemanja/overcoil.git"
RELEASES="https://github.com/GemovicNemanja/overcoil/releases/download"
APP=""
STAGED=""
TAGS=""
SIGNERS=""
OUTCOME=""
SKIP=""
# A release's zip and the bundle unpacked from it, with room to spare.
MIN_FREE_KB=$((1024 * 1024))

usage() {
  echo "usage: auto-update.sh --app <Overcoil.app> --staged <folder> --tags <folder> --signers <file> --outcome <file> [--skip <version>] [--repository <url>] [--releases <url>]" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --app) [ $# -ge 2 ] || usage; APP="$2"; shift 2 ;;
    --staged) [ $# -ge 2 ] || usage; STAGED="$2"; shift 2 ;;
    --tags) [ $# -ge 2 ] || usage; TAGS="$2"; shift 2 ;;
    --signers) [ $# -ge 2 ] || usage; SIGNERS="$2"; shift 2 ;;
    --outcome) [ $# -ge 2 ] || usage; OUTCOME="$2"; shift 2 ;;
    --skip) [ $# -ge 2 ] || usage; SKIP="$2"; shift 2 ;;
    --repository) [ $# -ge 2 ] || usage; REPOSITORY="$2"; shift 2 ;;
    --releases) [ $# -ge 2 ] || usage; RELEASES="$2"; shift 2 ;;
    *) usage ;;
  esac
done
[ -n "$APP" ] && [ -n "$STAGED" ] && [ -n "$TAGS" ] && [ -n "$SIGNERS" ] && [ -n "$OUTCOME" ] || usage

# Writes the outcome and ends the check.
finish() {
  local version=null
  [ -z "${2:-}" ] || version="\"$2\""
  printf '{"outcome":"%s","version":%s}\n' "$1" "$version" >"$OUTCOME"
  exit 0
}

is_version() {
  printf '%s' "$1" | grep -Eq '^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'
}

# Whether the version $1 is later than $2.
later() {
  local IFS=.
  # shellcheck disable=SC2086
  set -- $1 $2
  [ "$1" -gt "$4" ] && return 0
  [ "$1" -lt "$4" ] && return 1
  [ "$2" -gt "$5" ] && return 0
  [ "$2" -lt "$5" ] && return 1
  [ "$3" -gt "$6" ]
}

# 1. The release keys the bundle carries: without one, no tag can be trusted.
grep -v '^[[:space:]]*#' "$SIGNERS" 2>/dev/null | grep -q '[^[:space:]]' || finish release_key_missing

INSTALLED="$(plutil -extract CFBundleShortVersionString raw -o - "$APP/Contents/Info.plist" 2>/dev/null)"
is_version "$INSTALLED" || finish script_failed

free_kb="$(df -k "$HOME" 2>/dev/null | awk 'NR == 2 { print $4 }')"
case "$free_kb" in '' | *[!0-9]*) free_kb=0 ;; esac
[ "$free_kb" -ge "$MIN_FREE_KB" ] || finish disk_full

# 2. The newest release tag, from the tags alone.
tags="$(git ls-remote --tags --refs "$REPOSITORY" 'v*' 2>/dev/null)" || finish network_unreachable
newest=""
for ref in $(printf '%s\n' "$tags" | awk '{ print $2 }'); do
  candidate="${ref#refs/tags/v}"
  is_version "$candidate" || continue
  if [ -z "$newest" ] || later "$candidate" "$newest"; then
    newest="$candidate"
  fi
done
if [ -z "$newest" ] || ! later "$newest" "$INSTALLED" || [ "$newest" = "$SKIP" ]; then
  finish up_to_date
fi
if [ -d "$STAGED/$newest/Overcoil.app" ]; then
  finish staged "$newest"
fi
tag="v$newest"

# 3. The tag: its object, fetched with its commit and no tree into a bare repository the updater
# keeps, signed by a trusted release key and naming itself, so a signed tag of another version can't
# stand in for it.
if [ ! -d "$TAGS" ]; then
  git init --quiet --bare "$TAGS" >/dev/null 2>&1 || finish script_failed "$newest"
fi
git -C "$TAGS" fetch --quiet --force --no-tags --depth=1 --filter=tree:0 "$REPOSITORY" \
  "refs/tags/$tag:refs/tags/$tag" >/dev/null 2>&1 || finish network_unreachable "$newest"
git -C "$TAGS" -c gpg.ssh.allowedSignersFile="$SIGNERS" verify-tag "$tag" >/dev/null 2>&1 ||
  finish tag_not_signed "$newest"
[ "$(git -C "$TAGS" cat-file -t "$tag" 2>/dev/null)" = tag ] || finish tag_not_signed "$newest"
named="$(git -C "$TAGS" cat-file tag "$tag" 2>/dev/null | sed -n 's/^tag //p' | head -n 1)"
[ "$named" = "$tag" ] || finish tag_inconsistent "$newest"
# The tag message's trailers, read from the signed tag itself and never from its commit: the
# release it names, and the zip's hash, which binds the download to the tag.
trailer() {
  git -C "$TAGS" for-each-ref --format="%(contents:trailers:key=$1,valueonly)" "refs/tags/$tag" |
    sed '/^[[:space:]]*$/d'
}
[ "$(trailer Overcoil-Release)" = "$newest" ] || finish tag_inconsistent "$newest"
signed_hash="$(trailer Overcoil-Zip-SHA256)"
case "$signed_hash" in '' | *[!0-9a-f]*) finish tag_missing_hash "$newest" ;; esac
[ "${#signed_hash}" -eq 64 ] || finish tag_missing_hash "$newest"

# 4. The release's zip and its checksum, into a folder of the check's own.
work="${TMPDIR:-/tmp}/release"
rm -rf "$work"
mkdir -p "$work" || finish stage_failed "$newest"
zip="Overcoil-$newest.zip"
curl --fail --silent --show-error --location --proto '=https' --max-time 1200 \
  --output "$work/$zip" "$RELEASES/$tag/$zip" >/dev/null 2>&1 || finish download_failed "$newest"
curl --fail --silent --show-error --location --proto '=https' --max-time 60 \
  --output "$work/$zip.sha256" "$RELEASES/$tag/$zip.sha256" >/dev/null 2>&1 ||
  finish download_failed "$newest"
expected="$(awk 'NR == 1 { print tolower($1) }' "$work/$zip.sha256")"
actual="$(shasum -a 256 "$work/$zip" 2>/dev/null | awk '{ print tolower($1) }')"
printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$' || finish hash_mismatch "$newest"
[ "$expected" = "$actual" ] || finish hash_mismatch "$newest"
[ "$signed_hash" = "$actual" ] || finish hash_mismatch "$newest"

# 5. The bundle, unpacked beside its staged place and renamed into it once it names the tag's
# version; earlier staged releases go.
mkdir -p "$STAGED" || finish stage_failed "$newest"
unpacked="$STAGED/.$newest.staging"
rm -rf "$unpacked"
mkdir -p "$unpacked" || finish stage_failed "$newest"
ditto -x -k "$work/$zip" "$unpacked" >/dev/null 2>&1 || finish stage_failed "$newest"
[ -d "$unpacked/Overcoil.app" ] || finish stage_failed "$newest"
bundled="$(plutil -extract CFBundleShortVersionString raw -o - "$unpacked/Overcoil.app/Contents/Info.plist" 2>/dev/null)"
[ "$bundled" = "$newest" ] || finish tag_inconsistent "$newest"
rm -rf "$STAGED/$newest"
mv "$unpacked" "$STAGED/$newest" || finish stage_failed "$newest"
rm -rf "$work"
for old in "$STAGED"/* "$STAGED"/.*.staging; do
  [ -e "$old" ] || continue
  [ "$old" = "$STAGED/$newest" ] || rm -rf "$old"
done
finish staged "$newest"
