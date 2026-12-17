#!/usr/bin/env bash
# Signs the app bundle `make app` or `make release` built: the bundled Bash when the bundle
# carries one, the CLI, the runtime helper and then the app, nested code before its container,
# each once, with the identity OC_SIGN_IDENTITY names and the explicit designated requirement of
# decision 0047. The identifiers are the ones `runtime::platform` fixes for the app and the
# runtime, so the runtime's peer check accepts the app, plus the CLI's and the Bash's under
# decision 0002's prefix. --timestamp asks for the secure timestamp notarization requires, as a
# release does; a local build signs without one, offline.
#
#   OC_SIGN_IDENTITY="Apple Development: <name> (<id>)" scripts/sign-app.sh <Overcoil.app>
#   OC_SIGN_IDENTITY="Developer ID Application: <name> (<team>)" scripts/sign-app.sh --timestamp <Overcoil.app>
set -euo pipefail

SIGN_TIMESTAMP=0
if [ "${1:-}" = --timestamp ]; then
  SIGN_TIMESTAMP=1
  shift
fi
APP="${1:?usage: sign-app.sh [--timestamp] <Overcoil.app>}"
. "$(dirname "${BASH_SOURCE[0]}")/sign-lib.sh"

# The bundled Bash, when the bundle carries one, is its own code and signed as such (decision 0006).
if [ -f "$APP/Contents/Resources/bash/bash" ]; then
  sign_one "$APP/Contents/Resources/bash/bash" "dev.overcoil.bash"
fi
sign_one "$APP/Contents/Helpers/overcoil" "dev.overcoil.cli"
sign_one "$APP/Contents/Library/LoginItems/OvercoilRuntime.app" "dev.overcoil.runtime"
sign_one "$APP" "dev.overcoil.app"

# The seal covers the nested code; a strict verification reads every part back.
codesign --verify --deep --strict "$APP"
printf 'verified %s\n' "$APP"
