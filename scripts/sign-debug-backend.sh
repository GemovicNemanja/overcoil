#!/usr/bin/env bash
# Signs a debug runtime and the debug-only trusted backend with the owner's identity and the
# explicit designated requirement of decision 0047, so the runtime's peer check accepts
# the backend as the app. Each artifact is signed exactly once.
#
#   OC_SIGN_IDENTITY="Apple Development: <name> (<id>)" \
#     scripts/sign-debug-backend.sh <runtime executable> <approve executable>
set -euo pipefail

RUNTIME="${1:?usage: sign-debug-backend.sh <runtime executable> <approve executable>}"
APPROVE="${2:?usage: sign-debug-backend.sh <runtime executable> <approve executable>}"
. "$(dirname "${BASH_SOURCE[0]}")/sign-lib.sh"

# The identifiers the runtime's platform module fixes: the app's is what the peer check
# expects of the backend.
sign_one "$RUNTIME" "dev.overcoil.runtime"
sign_one "$APPROVE" "dev.overcoil.app"
