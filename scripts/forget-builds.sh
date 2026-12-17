#!/usr/bin/env bash
# Removes the Launch Services records of Overcoil.app bundles a build just made, so Spotlight and
# Launch Services offer only the installed copy and open it for overcoil: links. A build copy that
# is opened takes the runtime helper's background item over (core::placement in the app crate),
# and once its folder is gone launchd finds nothing to start. xcodebuild registers every bundle it
# builds, and a copy made with ditto is registered when Spotlight finds it, so scripts/build-
# release.sh runs this on its bundle and its packaged copy, and `make app` on its bundle.
#
#   forget-builds.sh <Overcoil.app>...
#
# It refuses, with nothing done, a bundle at an installed location, ~/Applications/Overcoil.app
# or /Applications/Overcoil.app, whichever path names it, and skips one that is not there. A
# record Launch Services keeps is said and changes nothing else, since the build itself is done;
# a copy Spotlight finds again later is registered again. Exit status: 0 done, 1 refused,
# 2 usage.
set -euo pipefail

# lsregister lives inside the LaunchServices framework, not on PATH; it is looked up after
# everything on PATH.
PATH="$PATH:/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support"

[ $# -gt 0 ] || { echo "usage: forget-builds.sh <Overcoil.app>..." >&2; exit 2; }

# The folder a path names with every link resolved, or nothing when it is not there.
physical() {
  (cd "$1" 2>/dev/null && pwd -P) || true
}

INSTALLED=()
for location in "$HOME/Applications/Overcoil.app" /Applications/Overcoil.app; do
  INSTALLED+=("$location")
  resolved="$(physical "$location")"
  [ -z "$resolved" ] || INSTALLED+=("$resolved")
done

BUNDLES=()
for bundle in "$@"; do
  [ -d "$bundle" ] || continue
  resolved="$(physical "$bundle")"
  for location in "${INSTALLED[@]}"; do
    if [ "${bundle%/}" = "$location" ] || [ "$resolved" = "$location" ]; then
      echo "forget-builds: $bundle is the installed Overcoil, which keeps its record; nothing was changed" >&2
      exit 1
    fi
  done
  BUNDLES+=("$resolved")
done

for bundle in ${BUNDLES[@]+"${BUNDLES[@]}"}; do
  if lsregister -u "$bundle" >/dev/null 2>&1; then
    printf 'removed the Launch Services record of %s\n' "$bundle"
  else
    echo "forget-builds: Launch Services kept its record of $bundle" >&2
  fi
done
