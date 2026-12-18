#!/usr/bin/env bash
# Places the Rust executables inside the app bundle Xcode is building: the runtime helper as a
# background-only app at Contents/Library/LoginItems (decision 0004) and the CLI at
# Contents/Helpers. When `make bash` has built the bundled Bash, its directory goes to
# Contents/Resources/bash with the license and source beside the executable (decision 0006);
# without it the bundle carries no Bash. The Stream Deck plugin's installer, which
# scripts/pack-stream-deck.sh packs into target/stream-deck, goes to
# Contents/Resources/Overcoil.streamDeckPlugin, refused unless its manifest's Version is the
# workspace version followed by .0 (spec/export/stream-deck.md, the plugin). The repository's
# THIRD_PARTY_NOTICES.md goes to Contents/Resources/THIRD_PARTY_NOTICES.md, since the licenses of
# the work the app carries ask for their notices in every copy, and the repository's LICENSE.md
# and NOTICE go beside it as Contents/Resources/LICENSE.md and Contents/Resources/NOTICE, the
# license Overcoil is under and its notice, which Apache 2.0 asks every copy to carry; a missing
# file refuses the build. The updater's scripts go to Contents/Resources/update, sealed by the bundle's signature,
# with the release key and the team they check (decision 0046), and scripts/uninstall.sh goes to
# Contents/Resources/uninstall.sh, sealed the same way, so a copy installed from a download or a
# Homebrew cask carries its own uninstall. It stamps the workspace version and build number of
# scripts/version.sh into the app's and the helper's property lists as CFBundleShortVersionString
# and CFBundleVersion, and refuses executables that report another version, so a bundle never
# mixes releases. The helper carries the app's icon, which the app's AppIcon.icon compiled into
# Contents/Resources before this phase, so Login Items and Activity Monitor show the app's icon
# for it. The Overcoil target's last build phase runs it with the bundle's Contents
# directory; the signing script signs what it placed, innermost first. The executables come from
# target/release for Xcode's Release configuration and target/debug otherwise.
#
#   scripts/embed-executables.sh <Contents directory> [cargo target directory] [installer] [notices]
#     [license] [notice]
set -euo pipefail

CONTENTS="${1:?usage: embed-executables.sh <Contents directory> [cargo target directory] [installer] [notices] [license] [notice]}"
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Xcode names the configuration it builds; a Release bundle carries the release executables,
# which leave out every debug-only option.
case "${CONFIGURATION:-Debug}" in
  Release) PROFILE_DIR="release" ;;
  *) PROFILE_DIR="debug" ;;
esac
TARGET="${2:-$REPO/target/$PROFILE_DIR}"
BASH_DIST="$REPO/target/bash/dist"
STREAM_DECK_INSTALLER="${3:-$REPO/target/stream-deck/Overcoil.streamDeckPlugin}"
NOTICES="${4:-$REPO/THIRD_PARTY_NOTICES.md}"
LICENSE_TEXT="${5:-$REPO/LICENSE.md}"
NOTICE="${6:-$REPO/NOTICE}"
# shellcheck source=version.sh
. "$REPO/scripts/version.sh"

# The identifiers `runtime::platform` fixes; the CLI's identifier follows decision 0002's
# `dev.overcoil.` prefix.
HELPER_ID="dev.overcoil.runtime"
HELPER_NAME="OvercoilRuntime"
# The name a person reads: macOS names the helper by it in the notification permission prompt and
# under Notifications in System Settings (decision 0009). The folder, the executable and the
# identifier keep the helper's own name, which the scripts and launchd's registration find it by.
# LaunchServices shows a bundle's localized display name only while the folder's name matches the
# unlocalized CFBundleDisplayName, so the property list names the folder and the English strings
# file carries the name a person reads.
HELPER_DISPLAY_NAME="Overcoil"
MIN_MACOS="15.0"
# The icon file the app's AppIcon.icon compiles into its Resources: the light icon, which every
# macOS shows where it shows no appearance's own icon.
ICON_NAME="AppIcon"
ICON="$CONTENTS/Resources/$ICON_NAME.icns"

HELPER="$CONTENTS/Library/LoginItems/$HELPER_NAME.app"
for executable in overcoil-runtime overcoil; do
  [ -x "$TARGET/$executable" ] || { echo "embed-executables: $TARGET/$executable is not built; run cargo build first" >&2; exit 1; }
  reported="$("$TARGET/$executable" --version 2>/dev/null | head -1 | awk '{print $2}')"
  [ "$reported" = "$PRODUCT_VERSION" ] ||
    { echo "embed-executables: $TARGET/$executable reports version '$reported', not the workspace's $PRODUCT_VERSION; run cargo build first" >&2; exit 1; }
done
[ -f "$ICON" ] || { echo "embed-executables: $ICON is missing; the app's AppIcon.icon compiles it before this phase" >&2; exit 1; }
[ -f "$STREAM_DECK_INSTALLER" ] ||
  { echo "embed-executables: $STREAM_DECK_INSTALLER is missing; run scripts/pack-stream-deck.sh first" >&2; exit 1; }
plugin_version="$(unzip -p "$STREAM_DECK_INSTALLER" dev.overcoil.streamdeck.sdPlugin/manifest.json 2>/dev/null |
  sed -n 's/^[[:space:]]*"Version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1 || true)"
[ "$plugin_version" = "$PRODUCT_VERSION.0" ] ||
  { echo "embed-executables: $STREAM_DECK_INSTALLER is version '$plugin_version', not $PRODUCT_VERSION.0; run scripts/pack-stream-deck.sh again" >&2; exit 1; }
[ -f "$NOTICES" ] ||
  { echo "embed-executables: $NOTICES is missing; the bundle carries the third-party notices" >&2; exit 1; }
[ -f "$LICENSE_TEXT" ] ||
  { echo "embed-executables: $LICENSE_TEXT is missing; the bundle carries Overcoil's license" >&2; exit 1; }
[ -f "$NOTICE" ] ||
  { echo "embed-executables: $NOTICE is missing; the bundle carries the notice of Overcoil's license" >&2; exit 1; }

rm -rf "$HELPER"
mkdir -p "$HELPER/Contents/MacOS" "$HELPER/Contents/Resources" "$CONTENTS/Helpers"
cp "$TARGET/overcoil-runtime" "$HELPER/Contents/MacOS/$HELPER_NAME"
cp "$TARGET/overcoil" "$CONTENTS/Helpers/overcoil"
cp "$ICON" "$HELPER/Contents/Resources/$ICON_NAME.icns"

# The helper is a login item: no dock icon and no window.
cat >"$HELPER/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$HELPER_ID</string>
  <key>CFBundleName</key><string>$HELPER_NAME</string>
  <key>CFBundleDisplayName</key><string>$HELPER_NAME</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>$HELPER_NAME</string>
  <key>CFBundleIconFile</key><string>$ICON_NAME</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$PRODUCT_VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD_NUMBER</string>
  <key>LSMinimumSystemVersion</key><string>$MIN_MACOS</string>
  <key>LSBackgroundOnly</key><true/>
</dict>
</plist>
PLIST
mkdir -p "$HELPER/Contents/Resources/en.lproj"
cat >"$HELPER/Contents/Resources/en.lproj/InfoPlist.strings" <<STRINGS
"CFBundleDisplayName" = "$HELPER_DISPLAY_NAME";
"CFBundleName" = "$HELPER_DISPLAY_NAME";
STRINGS
printf 'embedded %s with the app icon, and Helpers/overcoil\n' "Library/LoginItems/$HELPER_NAME.app"

mkdir -p "$CONTENTS/Resources"
cp "$STREAM_DECK_INSTALLER" "$CONTENTS/Resources/Overcoil.streamDeckPlugin"
printf 'embedded Resources/Overcoil.streamDeckPlugin, version %s\n' "$plugin_version"
cp "$NOTICES" "$CONTENTS/Resources/THIRD_PARTY_NOTICES.md"
printf 'embedded Resources/THIRD_PARTY_NOTICES.md\n'
cp "$LICENSE_TEXT" "$CONTENTS/Resources/LICENSE.md"
cp "$NOTICE" "$CONTENTS/Resources/NOTICE"
printf 'embedded Resources/LICENSE.md and Resources/NOTICE\n'

# The updater's scripts, sealed by the bundle's signature (decision 0046): the check the runtime
# starts, the update the app starts with the checks it shares and the team they check, and the
# release key.
UPDATE="$CONTENTS/Resources/update"
rm -rf "$UPDATE"
mkdir -p "$UPDATE"
cp "$REPO/scripts/auto-update.sh" "$REPO/scripts/update.sh" "$REPO/scripts/bundle-checks.sh" \
  "$REPO/scripts/signing-team" "$REPO/scripts/release-signers" "$UPDATE/"
printf 'embedded Resources/update\n'

# The uninstall, which every copy carries for the person who installed it without a release
# folder (spec/storage/layout.md, uninstalling).
cp "$REPO/scripts/uninstall.sh" "$CONTENTS/Resources/uninstall.sh"
chmod 755 "$CONTENTS/Resources/uninstall.sh"
printf 'embedded Resources/uninstall.sh\n'

# The app's property list comes from Xcode without a version; the build stamps the same one.
plutil -replace CFBundleShortVersionString -string "$PRODUCT_VERSION" "$CONTENTS/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD_NUMBER" "$CONTENTS/Info.plist"
printf 'stamped version %s, build %s\n' "$PRODUCT_VERSION" "$BUILD_NUMBER"

# A bundle never keeps a Bash from an earlier build: it carries the current build's or none.
rm -rf "$CONTENTS/Resources/bash"
if [ -x "$BASH_DIST/bash" ] && [ -f "$BASH_DIST/COPYING" ] && [ -d "$BASH_DIST/source" ]; then
  mkdir -p "$CONTENTS/Resources/bash"
  cp -R "$BASH_DIST/." "$CONTENTS/Resources/bash/"
  printf 'embedded Resources/bash from %s\n' "$BASH_DIST"
else
  printf 'embed-executables: %s holds no built Bash, so the bundle carries none; run make bash first\n' "$BASH_DIST" >&2
fi
