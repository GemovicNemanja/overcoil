# 0035 — Touch the background item only from the installed copy

**Status:** Proposed
**Date:** 2026-12-08
**Supersedes:** —
**Superseded by:** 0048 in part: the menu's note naming `~/Applications/Overcoil.app`; 0051 in part: that a copy at either installed location is the installed copy

## Context

[Decision 0004](0004-register-the-helper-with-smappservice.md) registers the runtime helper,
nested in the app's bundle, as an `SMAppService` login item, and has the app read the item's
status whenever the runtime can't be reached, to say why and to register or start it.
[Decision 0015](0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md) adds the app's own
login item, read once each time the app opens. Both treated a status read as inert.

On the owner's Mac on 2026-12-08, with 0.8.0 installed at `~/Applications/Overcoil.app`, the
unified log showed otherwise:

1. Overcoil was opened from Spotlight, and Launch Services opened a build copy at
   `~/overcoil-work/release-080/dist/build/Overcoil.app` instead of the installed app.
2. That copy's status read made `backgroundtaskmanagementd` move the item:
   `_bundleURLForAuditToken: updating item … identifier=2.dev.overcoil.app,
   url=~/Applications/Overcoil.app/ URL to: …/release-080/dist/build/Overcoil.app/`.
3. A clean-up job deleted that `dist/` folder.
4. During the 0.8.1 update, `xpcproxy` resolved the helper to the missing bundle (`bundle …
   missing from disk`, `Resolved … to program: (null)`), launchd logged `service inactive:
   dev.overcoil.runtime` every 10 seconds, every `launchctl kickstart` failed, and the rollback
   could not help.
5. The owner then opened `~/Applications/Overcoil.app`; its status read moved the item back
   (`… URL to: ~/Applications/Overcoil.app/`), and launchd's next retry started the runtime.

Nothing registered, re-enabled or bootstrapped the item, and its disposition stayed `[enabled,
allowed, not notified]`. The item follows whichever copy last asked about it, and every build
leaves copies that Launch Services knows: `xcodebuild` registers each bundle it builds, and
Spotlight registers the copies it finds.

## Decision

- **One installed location.** A copy is installed when its bundle's folder is
  `~/Applications/Overcoil.app` in the login home or `/Applications/Overcoil.app`, compared as
  written (`overcoil_app::core::placement`). `scripts/install.sh` installs only there, refusing
  any other `--to`.
- **Only the installed copy touches the items.** A copy anywhere else never reads, registers,
  starts or unregisters the helper's item or the app's own login item: the core asks for no step
  on them, the macOS items refuse in such a process before ServiceManagement, and the launch steps
  `--unregister-background` and `--claim-background` refuse from it with nothing drained or read.
  Its menu says, under the runtime's chip, that it isn't the installed copy and names
  `~/Applications/Overcoil.app`.
- **The update claims the item.** After every swap, the rollback's included, and before every
  start, `scripts/update.sh` runs the installed bundle's `--claim-background`, which only reads
  the helper's status, the read seen moving the item, and exits. A previous version up to 0.8.1
  has no such step and would open its window for an option it does not know, so a rollback to it
  starts without a claim, from the item the swap's claim pointed at the same path. A claim that
  fails is said, and the update goes on.
- **A start that spawns nothing is said as that.** When launchd starts no process for any of an
  update's requests, the update says launchd started nothing and names the installed app to open,
  rather than saying the runtime did not answer.
- **Builds leave no record.** `scripts/forget-builds.sh` runs `lsregister -u` on the bundles
  `make app` and `scripts/build-release.sh` make, the release's packaged copy included, and
  refuses an installed location.

Were a status read ever to stop moving the item on some macOS release, the fallback is a
registration from the installed copy, which succeeds on a registered item and records the
registering bundle, at the cost of the system's notice that a background item was added. Only the
status read has been seen moving an existing item, so only it is used.

## Consequences

- A build copy can no longer take the runtime away from the installed app, and an update puts the
  item back on the installed bundle before it starts the runtime.
- `make app-signed`'s bundle, which the owner launches, never registers or starts a helper of its
  own: it reaches the runtime the installed release runs, and with no release installed it has no
  runtime. Walks of the login items run from a release `install.sh` put in place
  (`spec/testing/owner-account.md`, opening Overcoil; `spec/testing/matrix.md`,
  `background-stray-copy`).
- An installation anywhere but the two Applications folders is no longer possible, and
  `uninstall.sh --app` naming a copy elsewhere removes nothing.
- Spotlight may still find and register a build copy after `forget-builds.sh` ran; that copy
  then only says it isn't the installed one.
- A move of the item by something other than a copy of Overcoil, or by an older copy without this
  rule, is set right only by the next update's claim or the installed app's next opening.
