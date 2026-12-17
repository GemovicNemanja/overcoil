# 0015 — Host the menu bar extra in the app, opened at login as its own login item

**Status:** Proposed
**Date:** 2026-10-14
**Supersedes:** —
**Superseded by:** 0024, in part: the setting that shows the menu bar extra and opens the app at login; 0040, in part: the order of the seventh point, which unregistered the app's own login item before the drain

## Context

`ARCHITECTURE.md` §9.7 adds a menu bar extra: what needs the person, the runs they started, Run again
through the normal gates, and a way into the window. It is opt-in, and with it off nothing else
changes. §2.4 already says the app owns it and the helper stays background-only, and asks for this
record. Three facts constrain where it lives:

- **The helper is background-only.** It is the `SMAppService` login item of record 0004, nested at
  `Contents/Library/LoginItems`, and `scripts/embed-executables.sh` marks it `LSBackgroundOnly`.
  Record 0009 made it the notification client and noted that a helper showing a status item could
  not stay background-only.
- **Only the app may decide.** The app's native backend is the one client of the approval channel
  (§4.5), and the menu bar extra must decide nothing itself: it makes only the ordinary requests
  the app already makes, and opens the window where a decision is needed.
- **The window is not always open.** A menu bar extra that exists only while the window is open
  adds little; one that is there after login needs a process running at login that can draw a
  status item.

Four places were weighed.

- **The helper draws the status item.** Rejected. The helper would lose `LSBackgroundOnly` and take
  on AppKit, its status item and its popover would run inside the process that holds the store and
  dispatches runs, and its reads would need a second copy of the view models the `app` crate builds
  for the window (decision 0007). Anything the popover opened would have to cross to the app anyway.
- **A third bundle, a menu bar agent, registered as another login item.** Rejected. It is another
  signed executable for `scripts/sign-app.sh`, another peer the approval endpoint would have to
  accept or refuse (decision 0005), another Login Items entry, and it would still have to hand every
  action to the app.
- **A property list in `~/Library/LaunchAgents` that starts the app.** Rejected for the reasons
  record 0004 gives: Overcoil writes no launchd property lists, and `SMAppService` reports a
  registration's state where a property list's lags.
- **The app itself, registered as its own login item with `SMAppService.mainApp`, opened windowless
  at login.** Chosen.

No spike was run for this record. Record 0004 observed that a personal-team-signed app registers a
login item with `SMAppService` without an approval step and that the registration survives a
rename-swap update; `mainApp` is the same framework's service for the app's own bundle, available
from macOS 13.0, and Overcoil requires 15.0.

## Decision

1. **The app owns the menu bar extra.** `Overcoil.app` draws it with SwiftUI's `MenuBarExtra` in
   its window style, from a view model the `app` crate builds as it builds the window's, and reads
   through the same connections as the app principal. The helper is unchanged: background-only,
   registered as record 0004 says, and still the only notification client (record 0009).
2. **One setting turns both on.** "Show Overcoil in the menu bar", in Settings, General, is off until
   the person turns it on. On, the app calls `SMAppService.mainApp` `register` and shows the status
   item at once; off, it calls `unregister` and removes the status item, and the app stays open with
   its window. Only the app changes it, and no flag, environment variable, command-line tool or MCP
   tool reaches it.
3. **macOS's registration is the setting.** The app stores no copy of it. The status item shows
   while `SMAppService.mainApp` reports `enabled`, which the app reads at launch and each time
   General opens. Any other status shows the setting as off. When the status is `requiresApproval`,
   which is what macOS is expected to report after the person switches Overcoil off under Login
   Items in System Settings, General says so and offers a way to open Login Items. A refused
   `register` leaves the setting off with a sentence of Overcoil's own.
4. **At login the app opens without a window.** Launched as a login item, the app sets its
   activation policy to accessory, so it has no Dock icon and no app menu, opens no window and
   shows only the status item. Opening the window, from the popover, a notification, the URL
   scheme of record 0009, or the reopen event macOS sends when the person opens Overcoil from the
   Finder, Spotlight or the Dock while it runs as an accessory, switches it to the regular policy; closing the last window while the
   setting is on switches it back to accessory and leaves the status item. While the setting is
   off, the app behaves as it did before this record. The launch is told apart from one the person
   made by the login-item marker of the launch Apple event (`keyAELaunchedAsLogInItem`); a launch
   without it opens the window as before.
5. **The extra decides nothing.** Its actions are `run.request` as the app, the request the
   inspector's Run now already makes; `run.cancel` after one confirmation in the popover; opening
   the window at an item, through the same navigation as an `overcoil://item/<item>` link, where the
   person decides; opening a routine's link in the default browser through the operating system;
   and quitting the app. None of them is an approval channel decision.
6. **Platform code stays in `platform-macos`.** Reading, registering and unregistering the app's
   own login item join the helper's under the `background` interface, with the same guard: a process
   whose main bundle isn't Overcoil's is refused before anything reaches ServiceManagement. No test
   registers or unregisters a login item; the owner's walks do.
7. **Uninstalling removes it.** The app's `--unregister-background` step, which `scripts/uninstall.sh`
   runs, unregisters the app's own login item when `SMAppService.mainApp` reports it registered,
   before it drains the runtime and unregisters the helper, and fails the uninstall like the helper's
   step when macOS refuses.

## Consequences

- **The approval channel is unchanged.** The popover is drawn by the process that already holds it,
  so no new process gains a path to a human decision, and the endpoint accepts no new peer.
- **A resident app.** With the setting on, `Overcoil.app` runs from login to logout as well as the
  helper, holding its protocol connections and the attention subscription it already uses. Its idle
  cost was not measured; the matrix scenario that walks the login item measures it.
- **Two Login Items entries.** With the setting on, System Settings lists the app under Login Items
  beside the helper's background item, and the person can switch either off there. Switching the
  app off removes only the menu bar extra; switching the helper off stops the runtime, as before.
- **Quitting is explicit.** In accessory mode the app has no app menu, so the popover's ⋯ menu holds
  Quit Overcoil. Quitting stops the app and its status item, not the runtime. `scripts/update.sh`
  and `scripts/uninstall.sh` already refuse while the app is open, so with the setting on the person
  quits it from that menu first, and their refusal is to say where Quit is.
- **Uninstall leaves the same kind of trace.** Like record 0004's override for the helper,
  `SMAppService` may leave an inert entry for the app after `unregister`; uninstall documentation
  says so rather than promising a clean domain.
- **The design deliverables change.** `spec/design/visual-system.md` gains the menu bar extra and
  its dark appearance, `spec/design/core-screens.md` gains the extra, General's Runtime rows and the
  rules behind Run again, and `spec/design/flows.md` gains the flow that uses it. `ARCHITECTURE.md` §2.4 and
  §9.7 already state the ownership and the opt-in.
- **What the implementing pull request adds.** The login item's scenario in `spec/testing/matrix.md`,
  its row in `spec/testing/owner-account.md`, the `platform-macos` and `app` crate rules for the
  second login item, the uninstall step's change, and the update and uninstall refusals naming
  Quit, each with the code it describes.
- **Unverified.** That a login launch of an `SMAppService.mainApp` item carries
  `keyAELaunchedAsLogInItem` on macOS 15 and later; what `status` reports after the person switches
  the app off in System Settings; whether `unregister` leaves an override entry; whether the
  `mainApp` registration survives `scripts/update.sh`'s rename-swap, which record 0004 observed only
  for the helper; the status item's behavior with the menu bar hidden or crowded; any macOS release
  but the development Mac's, a second account and a virtual machine. If the launch marker is
  absent, the fallback is that a launch with the setting on opens no window, and the person opens
  one from the status item or by opening Overcoil again.
