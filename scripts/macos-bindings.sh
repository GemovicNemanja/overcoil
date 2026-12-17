#!/usr/bin/env bash
# Builds the app crate as a static library, generates the Swift bindings from it and wraps the
# library and its C header in the XCFramework the shell's package links (decision 0007). The
# generated Swift is produced here on every build and never committed.
#
#   scripts/macos-bindings.sh
#
# Writes target/<debug or release>/libovercoil_app.a, the generated files under apps/macos/build/bindings,
# the XCFramework at apps/macos/OvercoilShell/OvercoilCoreFFI.xcframework and the Swift file at
# apps/macos/OvercoilShell/Sources/OvercoilCore/OvercoilCore.swift.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

# OC_PROFILE=release builds the library the Release bundle links; the default is the debug one.
PROFILE="${OC_PROFILE:-debug}"
case "$PROFILE" in
  debug) PROFILE_FLAG="" ;;
  release) PROFILE_FLAG="--release" ;;
  *) echo "macos-bindings: OC_PROFILE is debug or release, not $PROFILE" >&2; exit 2 ;;
esac
LIBRARY="target/$PROFILE/libovercoil_app.a"
BINDINGS="apps/macos/build/bindings"
HEADERS="apps/macos/build/headers"
PACKAGE="apps/macos/OvercoilShell"
FRAMEWORK="$PACKAGE/OvercoilCoreFFI.xcframework"
GENERATED="$PACKAGE/Sources/OvercoilCore"

# The static library carries the scaffolding's metadata, which the generator reads back, so the
# Swift types always match the library the shell links.
# Unquoted on purpose: empty for the debug profile, one word otherwise.
cargo rustc -p overcoil-app --lib --locked $PROFILE_FLAG --crate-type staticlib
rm -rf "$BINDINGS"
cargo run -p overcoil-app --locked --features bindgen --bin uniffi-bindgen -- \
  generate "$LIBRARY" --language swift --out-dir "$BINDINGS"

# An XCFramework wants the module map under the name `module.modulemap`.
rm -rf "$HEADERS" "$FRAMEWORK"
mkdir -p "$HEADERS"
cp "$BINDINGS/OvercoilCoreFFI.h" "$HEADERS/OvercoilCoreFFI.h"
cp "$BINDINGS/OvercoilCoreFFI.modulemap" "$HEADERS/module.modulemap"
xcodebuild -create-xcframework -library "$LIBRARY" -headers "$HEADERS" -output "$FRAMEWORK" >/dev/null

mkdir -p "$GENERATED"
cp "$BINDINGS/OvercoilCore.swift" "$GENERATED/OvercoilCore.swift"
printf 'generated %s and %s\n' "$GENERATED/OvercoilCore.swift" "$FRAMEWORK"
