#!/usr/bin/env bash
# Shared by the signing scripts. Sourced, never run.
#
# Signs with the identity `OC_SIGN_IDENTITY` names, which is the name `security find-identity
# -v -p codesigning` prints, and the explicit designated requirement of decision 0047, which
# bundle-checks.sh's requirement_for writes. The identity is the team's Developer ID Application
# certificate, which a release is signed with, or its Apple Development certificate, which a
# local build is; IDENTITY_KIND says which, `developer-id` or `development`. The team comes from
# the certificate, never from a typed constant. There is no ad-hoc default: an ad-hoc signature
# carries no team, and the runtime refuses to serve without one.
#
# SIGN_TIMESTAMP=1 before sign_one asks Apple's timestamp server for a secure timestamp, which
# notarization requires; without it nothing is asked, so a local build signs offline.

IDENTITY="${OC_SIGN_IDENTITY:?set OC_SIGN_IDENTITY to the Developer ID Application or Apple Development identity name}"
# shellcheck source=bundle-checks.sh
. "$(dirname "${BASH_SOURCE[0]}")/bundle-checks.sh"

SUBJECT="$(security find-certificate -c "$IDENTITY" -p 2>/dev/null |
  openssl x509 -noout -subject 2>/dev/null)" || SUBJECT=""

TEAM="$(printf '%s\n' "$SUBJECT" | sed -n 's/.*OU *= *\([A-Z0-9]\{10\}\).*/\1/p' | head -1)"
[ -n "$TEAM" ] || { echo "sign: no team identifier in the certificate for $IDENTITY" >&2; exit 1; }

# The two kinds of certificate one requirement accepts (decision 0047), told by the common name
# Apple gives each.
case "$SUBJECT" in
  *"CN=Developer ID Application: "* | *"CN = Developer ID Application: "*) IDENTITY_KIND=developer-id ;;
  *"CN=Apple Development: "* | *"CN = Apple Development: "*) IDENTITY_KIND=development ;;
  *)
    echo "sign: the certificate for $IDENTITY is neither a Developer ID Application nor an Apple Development certificate, the two kinds Overcoil's designated requirement accepts" >&2
    exit 1 ;;
esac

# The certificate's team must be the frozen one (decision 0003): another team would make every
# signed build a different application to the privacy database and the keychain.
FROZEN_TEAM="$(grep -v '^#' "$(dirname "${BASH_SOURCE[0]}")/signing-team" | head -1)"
if [ "$TEAM" != "$FROZEN_TEAM" ]; then
  echo "sign: the certificate for $IDENTITY is team $TEAM, not the frozen team $FROZEN_TEAM in scripts/signing-team" >&2
  exit 1
fi

SIGN_TIMESTAMP="${SIGN_TIMESTAMP:-0}"

# codesign is bounded: if it stops to ask for the keychain password, the run fails instead of
# waiting for somebody to type it. The watchdog runs detached from this script's standard
# streams, so a caller reading them is not kept waiting for its sleep. Each path is signed once.
sign_one() {
  local path="$1" identifier="$2" pid killer status timestamp=--timestamp=none
  [ "$SIGN_TIMESTAMP" != 1 ] || timestamp=--timestamp
  codesign --force --options runtime "$timestamp" --sign "$IDENTITY" \
    --identifier "$identifier" --requirements "=designated => $(requirement_for "$identifier" "$TEAM")" "$path" &
  pid=$!
  ( sleep 60; kill -9 "$pid" 2>/dev/null ) >/dev/null 2>&1 </dev/null &
  killer=$!
  set +e
  wait "$pid"
  status=$?
  set -e
  pkill -P "$killer" sleep 2>/dev/null || true
  kill "$killer" 2>/dev/null || true
  wait "$killer" 2>/dev/null || true
  if [ "$status" -ne 0 ]; then
    echo "sign: codesign failed or did not finish for $path (status $status)" >&2
    exit 1
  fi
  printf 'signed %s as %s (team %s)\n' "$path" "$identifier" "$TEAM"
}
