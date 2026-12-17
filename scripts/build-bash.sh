#!/usr/bin/env bash
# Builds the Bash Overcoil bundles (decision 0006): GNU Bash 5.3 at patch level 20 from a clean
# extraction of the release tarball and the official patches, each checked against
# scripts/bash-sources.sha256 before anything is extracted. The result is the directory the app
# bundle carries at Contents/Resources/bash: the executable, the release's own COPYING, and
# source/ with the tarball, the patches, their GnuPG signatures, the manifest and this script,
# which together are the license's Corresponding Source.
#
#   scripts/build-bash.sh
#
# Everything is written under target/bash/: sources/ keeps the downloads between builds, work/ is
# the extraction, rebuilt from nothing every time, dist/ is the bundle's directory and report.txt
# records the toolchain with the executable's hash. `make bash` runs it on the owner's Mac; `make
# app` copies dist/ into the bundle when it is there. Neither `make check` nor CI runs it.
#
# It runs under whatever `bash` is first on PATH, which on a stock Mac is /bin/bash 3.2, so it uses
# nothing newer than that shell understands. The signatures are downloaded and kept, not verified:
# the reference Mac has no gpg, and the manifest's hashes were compared with a second publisher's
# instead (decision 0006).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$REPO/scripts/bash-sources.sha256"
OUT="$REPO/target/bash"
SOURCES="$OUT/sources"
WORK="$OUT/work"
DIST="$OUT/dist"
REPORT="$OUT/report.txt"

# The pinned release: the tarball is the base release, and the official patches applied on top of
# it take it to the patch level. Moving the pin is a change to the manifest and to these two lines.
RELEASE=5.3
PATCHLEVEL=20
TARBALL="bash-$RELEASE.tar.gz"
PATCH_PREFIX="bash${RELEASE//./}-"
GNU_BASH_URL="https://ftp.gnu.org/gnu/bash"

# The configured host is pinned so the build Mac's kernel version stays out of MACHTYPE and the
# `--version` line. The minimum macOS is the bundle's (decision 0004); unset, the linker would
# take the build Mac's own version.
HOST="aarch64-apple-darwin"
ARCH="arm64"
MACOS_MIN="15.0"

die() { printf 'build-bash: %s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || die "the bundled Bash is built on macOS only"

patch_names() {
  local i
  for i in $(seq -f '%03g' 1 "$PATCHLEVEL"); do
    printf '%s%s\n' "$PATCH_PREFIX" "$i"
  done
}

# Each file is downloaded once and kept; a partial download never takes the final name.
fetch_one() {
  local path="$1" url="$2"
  if [ ! -f "$path" ]; then
    curl -fsS --max-time 600 -o "$path.part" "$url" || die "could not download $url"
    mv "$path.part" "$path"
  fi
}

fetch() {
  fetch_one "$SOURCES/$1" "$2"
  fetch_one "$SOURCES/$1.sig" "$2.sig"
}

STARTED=$(date +%s)
mkdir -p "$SOURCES"
fetch "$TARBALL" "$GNU_BASH_URL/$TARBALL"
for patch in $(patch_names); do
  fetch "$patch" "$GNU_BASH_URL/bash-$RELEASE-patches/$patch"
done
# A mismatch ends the build: nothing is extracted from bytes the manifest does not name.
(cd "$SOURCES" && shasum -a 256 -c "$MANIFEST" >/dev/null) || die "a source file does not match $MANIFEST"

# A fresh extraction every time, so nothing from an earlier build leaks into this one, and the
# build counter starts at 1 because the tarball carries no .build file.
rm -rf "$WORK" "$DIST"
mkdir -p "$WORK"
tar xzf "$SOURCES/$TARBALL" -C "$WORK"
SRC="$WORK/bash-$RELEASE"
cd "$SRC"
# Each patch's header says to apply it from the source directory with -p0; a reject ends the build.
for patch in $(patch_names); do
  patch -p0 -s <"$SOURCES/$patch"
done
grep -q "^#define PATCHLEVEL $PATCHLEVEL\$" patchlevel.h || die "patchlevel.h does not say $PATCHLEVEL after patching"

SDK="$(xcrun --show-sdk-path)"
# -O2 without -g: debug information would embed the build path. The SDK and the version floor are
# explicit so the bytes do not depend on what the build Mac runs. A zeroed archive date keeps the
# intermediate products comparable too.
export CC=cc
export CFLAGS="-O2 -arch $ARCH -isysroot $SDK -mmacosx-version-min=$MACOS_MIN"
export LDFLAGS="-arch $ARCH -isysroot $SDK -mmacosx-version-min=$MACOS_MIN"
export MACOSX_DEPLOYMENT_TARGET="$MACOS_MIN"
export ZERO_AR_DATE=1
# --prefix reaches the binary only as the loadable-builtin search path and the debugger's start
# file, neither of which a run uses; --disable-nls leaves out message catalogs. Readline and
# history are compiled in from the copies inside the tarball.
CONFIGURE_ARGS=(--build="$HOST" --host="$HOST" --prefix=/usr --disable-nls)
./configure "${CONFIGURE_ARGS[@]}" >"$WORK/build.log" 2>&1 || die "configure failed; see $WORK/build.log"
make -j"$(sysctl -n hw.ncpu)" >>"$WORK/build.log" 2>&1 || die "make failed; see $WORK/build.log"

mkdir -p "$DIST/source/build"
cp bash "$DIST/bash"
# The license text is the copy inside the release, not one fetched separately.
cp COPYING "$DIST/COPYING"
cp "$SOURCES/$TARBALL" "$SOURCES/$TARBALL.sig" "$DIST/source/"
for patch in $(patch_names); do
  cp "$SOURCES/$patch" "$SOURCES/$patch.sig" "$DIST/source/"
done
cp "$MANIFEST" "$DIST/source/sources.sha256"
cp "$REPO/scripts/build-bash.sh" "$DIST/source/build/"

VERSION="$(env -i "$DIST/bash" --noprofile --norc -c 'printf %s "$BASH_VERSION"')"
case "$VERSION" in
  "$RELEASE.$PATCHLEVEL("*) ;;
  *) die "the built executable reports $VERSION, not $RELEASE.$PATCHLEVEL" ;;
esac

{
  printf 'version: %s\n' "$VERSION"
  printf 'sha256: %s\n' "$(shasum -a 256 "$DIST/bash" | cut -d' ' -f1)"
  printf 'size: %s bytes\n' "$(stat -f %z "$DIST/bash")"
  printf 'build counter: %s\n' "$(cat .build)"
  printf 'elapsed: %ss\n' "$(($(date +%s) - STARTED))"
  printf 'configure: %s\n' "${CONFIGURE_ARGS[*]}"
  printf 'minimum macOS: %s\n' "$MACOS_MIN"
  printf 'macOS: %s (%s) %s\n' "$(sw_vers -productVersion)" "$(sw_vers -buildVersion)" "$(uname -m)"
  printf 'xcode: %s\n' "$(xcodebuild -version | tr '\n' ' ')"
  printf 'compiler: %s\n' "$(cc --version | head -1)"
  printf 'sdk: %s\n' "$(xcrun --show-sdk-version)"
  printf 'linked libraries:\n'
  otool -L "$DIST/bash" | tail -n +2
} >"$REPORT"
cat "$REPORT"
printf 'built %s\n' "$DIST"
