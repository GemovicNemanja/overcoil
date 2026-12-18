#!/usr/bin/env bash
# Builds the Overcoil release a person installs: the release executables, the pinned Bash and the
# Stream Deck plugin's installer in the Release bundle, signed once each with the identity
# OC_SIGN_IDENTITY names, a secure timestamp and the designated requirement of decision 0047,
# notarized, stapled and verified, and packaged beside the install, update and uninstall scripts,
# Overcoil's license, its notice and the third-party notices, which the bundle carries too, in
# dist/Overcoil-<commit>/, with the archive a release publishes,
# Overcoil-<version>.zip, and its SHA-256 beside it there and in dist/ (ARCHITECTURE.md sections 2.3 and
# 2.4).
#
#   OC_SIGN_IDENTITY="Developer ID Application: <name> (<team>)" OC_NOTARY_PROFILE=<profile> \
#     scripts/build-release.sh
#   OC_SIGN_IDENTITY="Apple Development: <name> (<id>)" scripts/build-release.sh --no-notarize
#   scripts/build-release.sh --unsigned
#
# Notarizing takes a Developer ID Application identity and the name of the keychain profile
# `xcrun notarytool store-credentials` saved, in OC_NOTARY_PROFILE; this script handles no
# credential. The signed bundle is zipped and submitted with `notarytool submit --wait`, which
# must end Accepted within NOTARY_WAIT; the ticket is stapled to the bundle, and `stapler
# validate` and Gatekeeper's `spctl --assess --type execute` must accept the stapled bundle,
# from a notarized Developer ID, before anything is packaged. --no-notarize signs with either
# kind of identity and skips those steps, for the owner's own installation before a Developer ID
# exists; its BUILD record says `notarized no`, which publishing refuses, and Gatekeeper rejects
# such a build once it carries the quarantine attribute.
#
# The archive is made with `ditto -c -k --keepParent` from the packaged bundle and holds only
# Overcoil.app; Overcoil-<version>.zip.sha256 is its SHA-256 in `shasum -a 256`'s form, and the
# BUILD record gives the same hash on its `zip` line, after `notarized`. Both files are in the
# package, which a release publishes beside its BUILD record, and linked as
# dist/Overcoil-<version>.zip and its .sha256.
#
# --unsigned builds and assembles the Release bundle in dist/build/ without signing or
# packaging it, to check the build; the runtime refuses to serve such a bundle and install.sh
# refuses to install it. Nothing here installs, registers or opens anything: once the bundle,
# and the packaged copy when there is one, are made, scripts/forget-builds.sh removes the
# records Launch Services keeps of them, so Spotlight never offers a build copy to open.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO"

SIGN=1
NOTARIZE=1
case "${1:-}" in
  "") ;;
  --unsigned) SIGN=0; NOTARIZE=0 ;;
  --no-notarize) NOTARIZE=0 ;;
  *) echo "usage: build-release.sh [--no-notarize | --unsigned]" >&2; exit 2 ;;
esac
[ $# -le 1 ] || { echo "usage: build-release.sh [--no-notarize | --unsigned]" >&2; exit 2; }

# How long notarytool waits for Apple's answer.
NOTARY_WAIT=1h

[ "$(uname -s)" = Darwin ] || { echo "build-release: runs only on macOS" >&2; exit 1; }

# The bundled Bash is part of every release (decision 0006); `make bash` builds it once.
BASH_DIST="$REPO/target/bash/dist"
if [ ! -x "$BASH_DIST/bash" ] || [ ! -f "$BASH_DIST/COPYING" ] || [ ! -d "$BASH_DIST/source" ]; then
  echo "build-release: $BASH_DIST holds no built Bash; run make bash first" >&2
  exit 1
fi

# The signing library reads the identity and checks its kind and its team against
# scripts/signing-team before anything is built, so a wrong certificate fails in seconds, and so
# does notarizing without a Developer ID or a notary profile.
if [ "$SIGN" = 1 ]; then
  . "$REPO/scripts/sign-lib.sh"
fi
if [ "$NOTARIZE" = 1 ]; then
  [ "$IDENTITY_KIND" = developer-id ] || {
    echo "build-release: notarization takes a Developer ID Application identity, and $IDENTITY is an Apple Development one; use --no-notarize to build without notarizing" >&2
    exit 1
  }
  [ -n "${OC_NOTARY_PROFILE:-}" ] || {
    echo "build-release: set OC_NOTARY_PROFILE to the keychain profile xcrun notarytool store-credentials saved, or use --no-notarize" >&2
    exit 1
  }
fi

# shellcheck source=version.sh
. "$REPO/scripts/version.sh"

BUILD="$REPO/dist/build"
# Xcode's incremental state outlives the emptied bundle folder: with it kept, a second release
# build skips writing the bundle's Info.plist and the version stamp finds no file. A release
# builds from nothing.
rm -rf "$BUILD" "$REPO/dist/DerivedData"
cargo build --workspace --locked --release
"$REPO/scripts/pack-stream-deck.sh"
OC_PROFILE=release "$REPO/scripts/macos-bindings.sh"
xcodebuild -quiet -derivedDataPath "$REPO/dist/DerivedData" \
  -project apps/macos/Overcoil.xcodeproj -scheme Overcoil -configuration Release \
  CONFIGURATION_BUILD_DIR="$BUILD" build
APP="$BUILD/Overcoil.app"
[ -d "$APP" ] || { echo "build-release: xcodebuild produced no $APP" >&2; exit 1; }
[ -x "$APP/Contents/Resources/bash/bash" ] || { echo "build-release: the bundle carries no Bash" >&2; exit 1; }
[ -f "$APP/Contents/Resources/Overcoil.streamDeckPlugin" ] ||
  { echo "build-release: the bundle carries no Stream Deck plugin" >&2; exit 1; }
[ -f "$APP/Contents/Resources/THIRD_PARTY_NOTICES.md" ] ||
  { echo "build-release: the bundle carries no third-party notices" >&2; exit 1; }
for legal in LICENSE.md NOTICE; do
  [ -f "$APP/Contents/Resources/$legal" ] ||
    { echo "build-release: the bundle carries no $legal" >&2; exit 1; }
done
STAMPED="$(plutil -extract CFBundleShortVersionString raw -o - "$APP/Contents/Info.plist")"
[ "$STAMPED" = "$PRODUCT_VERSION" ] ||
  { echo "build-release: the bundle names version '$STAMPED', not $PRODUCT_VERSION" >&2; exit 1; }
printf 'built %s, version %s build %s\n' "$APP" "$PRODUCT_VERSION" "$BUILD_NUMBER"
if [ "$SIGN" = 0 ]; then
  "$REPO/scripts/forget-builds.sh" "$APP"
  exit 0
fi

"$REPO/scripts/sign-app.sh" --timestamp "$APP"

# Every executable carries the frozen team and the explicit requirement, never the default one.
while IFS= read -r code; do
  team_of "$code" | grep -qx "$TEAM" ||
    { echo "build-release: $code is not signed by team $TEAM" >&2; exit 1; }
  same_requirement "$(designated_requirement "$code")" "$(requirement_for "$(identifier_of "$code")" "$TEAM")" ||
    { echo "build-release: $code lacks the explicit designated requirement" >&2; exit 1; }
done < <(executables "$APP")

if [ "$NOTARIZE" = 1 ]; then
  # notarytool takes an archive; its answer names the submission and its status.
  SUBMISSION="$REPO/dist/notarization/Overcoil.zip"
  rm -rf "$REPO/dist/notarization"
  mkdir -p "$REPO/dist/notarization"
  ditto -c -k --keepParent "$APP" "$SUBMISSION"
  ANSWER="$(xcrun notarytool submit "$SUBMISSION" --wait --timeout "$NOTARY_WAIT" \
    --keychain-profile "$OC_NOTARY_PROFILE" --output-format json)" || {
    echo "build-release: notarytool did not complete the submission: $ANSWER" >&2
    exit 1
  }
  SUBMISSION_ID="$(printf '%s\n' "$ANSWER" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' | head -1)"
  printf '%s\n' "$ANSWER" | grep -Eq '"status" *: *"Accepted"' || {
    echo "build-release: Apple did not accept the submission $SUBMISSION_ID: $ANSWER" >&2
    echo "build-release: xcrun notarytool log $SUBMISSION_ID --keychain-profile \"\$OC_NOTARY_PROFILE\" says why" >&2
    exit 1
  }
  rm -rf "$REPO/dist/notarization"
  printf 'notarized %s as submission %s\n' "$APP" "$SUBMISSION_ID"
  xcrun stapler staple "$APP" >/dev/null ||
    { echo "build-release: the ticket could not be stapled to $APP" >&2; exit 1; }
  xcrun stapler validate "$APP" >/dev/null ||
    { echo "build-release: the ticket stapled to $APP does not validate" >&2; exit 1; }
  ASSESSMENT="$(spctl --assess --type execute -vv "$APP" 2>&1)" ||
    { echo "build-release: Gatekeeper rejects the stapled $APP: $ASSESSMENT" >&2; exit 1; }
  printf '%s\n' "$ASSESSMENT" | grep -qx 'source=Notarized Developer ID' ||
    { echo "build-release: Gatekeeper accepts $APP, but not as a notarized Developer ID: $ASSESSMENT" >&2; exit 1; }
  printf 'stapled and validated %s, which Gatekeeper accepts\n' "$APP"
fi

COMMIT="$(git rev-parse --short=12 HEAD)"
DIRTY=""
git diff --quiet HEAD -- || DIRTY="-dirty"
PACKAGE="$REPO/dist/Overcoil-$COMMIT$DIRTY"
rm -rf "$PACKAGE"
mkdir -p "$PACKAGE"
# ditto keeps the signatures and extended attributes the bundle carries.
ditto "$APP" "$PACKAGE/Overcoil.app"
cp "$REPO/scripts/install.sh" "$REPO/scripts/update.sh" "$REPO/scripts/uninstall.sh" \
  "$REPO/scripts/bundle-checks.sh" "$REPO/scripts/signing-team" "$REPO/THIRD_PARTY_NOTICES.md" \
  "$REPO/LICENSE.md" "$REPO/NOTICE" "$PACKAGE/"
# The archive a release publishes, from the packaged bundle, and its SHA-256, which the BUILD
# record repeats. Both are written into the package, which publishing reads beside BUILD, and
# linked into dist/, where the release's archive is looked for by its version.
ZIP_NAME="Overcoil-$PRODUCT_VERSION.zip"
ZIP="$PACKAGE/$ZIP_NAME"
rm -f "$REPO/dist/$ZIP_NAME" "$REPO/dist/$ZIP_NAME.sha256"
ditto -c -k --keepParent "$PACKAGE/Overcoil.app" "$ZIP"
TOP="$(zipinfo -1 "$ZIP" | cut -d/ -f1 | sort -u)"
[ "$TOP" = Overcoil.app ] || {
  rm -f "$ZIP"
  echo "build-release: $ZIP holds more than Overcoil.app at its top: $TOP" >&2
  exit 1
}
(cd "$PACKAGE" && shasum -a 256 "$ZIP_NAME" >"$ZIP_NAME.sha256")
ZIP_SHA256="$(awk '{print $1; exit}' "$ZIP.sha256")"
printf '%s' "$ZIP_SHA256" | grep -Eq '^[0-9a-f]{64}$' ||
  { echo "build-release: shasum gave no SHA-256 for $ZIP" >&2; exit 1; }
ln -f "$ZIP" "$REPO/dist/$ZIP_NAME"
ln -f "$ZIP.sha256" "$REPO/dist/$ZIP_NAME.sha256"
NOTARIZED=no
[ "$NOTARIZE" = 0 ] || NOTARIZED=yes
{
  printf 'version %s\n' "$PRODUCT_VERSION"
  printf 'build %s\n' "$BUILD_NUMBER"
  printf 'commit %s%s\n' "$(git rev-parse HEAD)" "$DIRTY"
  printf 'team %s\n' "$TEAM"
  printf 'notarized %s\n' "$NOTARIZED"
  printf 'zip %s %s\n' "$ZIP_NAME" "$ZIP_SHA256"
  printf 'built %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  printf 'macos %s\n' "$(sw_vers -productVersion)"
  printf 'xcode %s\n' "$(xcodebuild -version | head -1)"
  printf 'rust %s\n' "$(rustc --version)"
} >"$PACKAGE/BUILD"
codesign --verify --deep --strict "$PACKAGE/Overcoil.app"
"$REPO/scripts/forget-builds.sh" "$APP" "$PACKAGE/Overcoil.app"
printf 'packaged %s\n' "$PACKAGE"
printf 'archived %s, SHA-256 %s, notarized %s\n' "$ZIP" "$ZIP_SHA256" "$NOTARIZED"
