#!/usr/bin/env bash
# Installs Overcoil for the current user from the release directory this script ships in
# (scripts/build-release.sh): the signed Overcoil.app into /Applications, or ~/Applications when
# the person can't write to /Applications, and a link to its command-line tool in ~/.local/bin.
# It needs no administrator password and changes nothing outside those two places but the
# records Launch Services keeps of the installed bundle. It does not open the app: the app
# registers its background item the first time the person opens it (decision 0004).
#
#   install.sh [--to <applications folder>] [--bin <folder for the overcoil link> | --no-link]
#
# The bundle is checked before it is copied by bundle-checks.sh's verify_release_bundle
# (decision 0047), and again once copied: a bundle carrying the download quarantine attribute
# only when Gatekeeper accepts it, asked before anything in it starts; its signature; the team
# with the explicit requirement of decision 0047 on every executable; and every executable
# reporting the version the bundle names. The team is the release's signing-team.
#
# The default folder is the one a Homebrew cask and the app's own move to Applications take
# (spec/storage/layout.md, installing): /Applications when the person can write to it, and
# otherwise ~/Applications. --to takes either of them: only a copy at one of those two places
# reads, registers or unregisters the background item, and a copy anywhere else leaves it alone
# and says so, so an installation elsewhere would never start its runtime.
#
# Once the bundle is in place, it and its runtime helper are registered with Launch Services
# (bundle-checks.sh), so the Dock, Finder and notifications take the icon this version carries:
# after an uninstall, Launch Services and the notification service keep the icon they read from
# the earlier bundle under the same identifier. There is no runtime to wait for here, since
# nothing starts it. It only registers, within REGISTER_WAIT seconds; a registration that fails,
# finds no lsregister or does not finish is said, and the installation still succeeds.
#
# An Overcoil already installed in either folder is left untouched and the installation refused,
# so the Mac never holds a second copy beside it (spec/storage/layout.md, one installed copy);
# update.sh replaces one, and uninstall.sh removes one. Exit status: 0 installed, 1 refused or
# failed, 2 usage.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SOURCE="$HERE/Overcoil.app"
TO=""
BIN="$HOME/.local/bin"
LINK=1

usage() {
  echo "usage: install.sh [--to <applications folder>] [--bin <folder for the overcoil link> | --no-link]" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --to) [ $# -ge 2 ] || usage; TO="$2"; shift 2 ;;
    --bin) [ $# -ge 2 ] || usage; BIN="$2"; shift 2 ;;
    --no-link) LINK=0; shift ;;
    *) usage ;;
  esac
done

fail() {
  echo "install: $*" >&2
  exit 1
}

[ "$(uname -s)" = Darwin ] || fail "Overcoil installs only on macOS"
[ -d "$SOURCE" ] || fail "no Overcoil.app beside this script in $HERE"
TEAM="$(grep -v '^#' "$HERE/signing-team" 2>/dev/null | head -1)"
[ -n "$TEAM" ] || fail "no signing-team beside this script in $HERE"

[ -f "$HERE/bundle-checks.sh" ] || fail "no bundle-checks.sh beside this script in $HERE"
# shellcheck source=bundle-checks.sh
. "$HERE/bundle-checks.sh"

if [ -z "$TO" ]; then
  if [ -d "$SHARED_APPLICATIONS" ] && [ -w "$SHARED_APPLICATIONS" ]; then
    TO="$SHARED_APPLICATIONS"
  else
    TO="$HOME/Applications"
  fi
fi
TO="${TO%/}"
case "$TO" in
  "$HOME/Applications" | "$SHARED_APPLICATIONS") ;;
  *) fail "$TO is not ~/Applications or /Applications, the two places Overcoil runs its background item from; a copy anywhere else leaves it alone" ;;
esac

# A copy already installed at either place stays the only one: a second beside it would act on
# the same background item, login item and link.
for existing in "$HOME/Applications/Overcoil.app" "$SHARED_APPLICATIONS/Overcoil.app"; do
  if [ -e "$existing" ] || [ -L "$existing" ]; then
    fail "$existing already exists; update it with update.sh, or run uninstall.sh first"
  fi
done
verify_release_bundle "$SOURCE" ""

TARGET="$TO/Overcoil.app"
if [ "$LINK" = 1 ]; then
  LINK_PATH="$BIN/overcoil"
  if [ -e "$LINK_PATH" ] || [ -L "$LINK_PATH" ]; then
    fail "$LINK_PATH already exists; remove it, or install with --no-link or another --bin"
  fi
fi

# The copy lands beside its final name and is renamed into place, so a failed copy never leaves
# a partial Overcoil.app behind.
mkdir -p "$TO"
STAGING="$TO/.Overcoil.app.installing.$$"
rm -rf "$STAGING"
trap 'rm -rf "$STAGING"' EXIT
ditto "$SOURCE" "$STAGING" || fail "copying $SOURCE to $TO failed"
check_bundle "$STAGING"
mv "$STAGING" "$TARGET"
trap - EXIT
printf 'installed %s\n' "$TARGET"

if [ "$LINK" = 1 ]; then
  mkdir -p "$BIN"
  ln -s "$TARGET/Contents/Helpers/overcoil" "$LINK_PATH"
  printf 'linked %s to the command-line tool\n' "$LINK_PATH"
  case ":$PATH:" in
    *":$BIN:"*) ;;
    *) printf '%s is not on PATH; add it, or call the tool by its full path\n' "$BIN" ;;
  esac
fi
register_with_launch_services "$TARGET" || true
printf 'Open %s to finish: the app adds its background item, and macOS says so.\n' "$TARGET"
