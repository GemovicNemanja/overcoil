# 0009 — Post notifications from the helper and open items through a URL scheme

**Status:** Accepted
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** —

## Context

`ARCHITECTURE.md` §9.5 wants the runtime helper to post macOS notifications and a click on one to open the
app at the item; §2.4 says the helper can post because it is an app bundle; §9.1 lists attention
items, among them "runtime switched off", that the app shows. The plan leaves open which process
may post, what the authorization request costs, how a click carries an item into an app that may not
be running, and how the runtime learns that notifications are off. The prototype in
`spikes/notifications/` answers with evidence.

**What was built.** One Rust executable installed twice: as the main executable of
`OvercoilSpike.app`, which claims the `overcoil-spike:` URL scheme and shows no Dock icon, and as
the helper nested at `Contents/Library/LoginItems`, which is background-only. It reaches
`UNUserNotificationCenter`, `NSApplication` and `NSAppleEventManager` through the Objective-C
runtime, refuses to run outside a bundle, and does one thing per invocation: read settings, request
authorization, post for an item, list what is delivered, clear, or wait as the notification delegate
and the URL handler. Both bundles are signed with the owner's Apple Development identity and the
explicit team requirement of record 0003, and installed under `~/Applications` by rename swap.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.0 (26A428), arm64, Xcode 27.0
(27A266a) with SDK 27.0, Rust 1.98.0, team `8XXACAU7T2`, deployment target 15.0. Only this release
and this architecture were exercised, with both processes started from a shell or by
LaunchServices, never by launchd.

**Observed.** The transcripts are the files under `evidence/` named in the spike's README.

1. **Each bundle is its own notification client.** Both the helper and the app read
   `UNAuthorizationStatusNotDetermined` before anything was requested. The helper's request changed
   the helper's state and left the app's `NotDetermined`; each bundle's delivered list held only its
   own notifications. A process without a main bundle identifier never reached the framework, by the
   spike's own check, so what the framework wants of a bundle beyond an identifier was not tested.
2. **The one full request ended `Denied`.** The helper asked for alert, sound and badge once. The
   completion handler ran 68 s later with `granted=false` and `UNErrorDomain` code 1,
   "Notifications are not allowed for this application", and the settings read
   `UNAuthorizationStatusDenied` with the alert, sound and badge settings `Enabled`. Nothing in the
   transcript says what the dialog showed or which button was pressed; the `Authorized` state was
   never observed.
3. **A provisional request is granted at once.** The app asked with `UNAuthorizationOptionProvisional`
   alone; the handler ran after 54 ms with `granted=true`, and the settings read
   `UNAuthorizationStatusProvisional` with alert style `None` and the alert, sound and badge settings
   `NotSupported`.
4. **Posting reports nothing about permission.** In the `Denied` state the helper's
   `addNotificationRequest:` completed after 54 ms without an error, and
   `getDeliveredNotifications` listed the notification two seconds later. Only
   `getNotificationSettingsWithCompletionHandler:` reveals the state, and no settings read showed a
   dialog in the `NotDetermined`, `Denied` or `Provisional` state.
5. **The same request identifier replaces the delivered notification.** The app's second post for
   item `beta` left one delivered entry with the new body.
6. **A URL opens the app at the item whether or not it runs.** With the app waiting,
   `open overcoil-spike://item/<item>` reached its `kAEGetURL` handler 106 ms after the call. With
   nothing running, `open` returned after 110 ms, LaunchServices started the app 116 ms after the
   call, and the handler logged the item 225 ms after the call.
7. **Authorization outlives the bundle.** After the bundle was removed, unregistered from
   LaunchServices and installed again, the helper still read `Denied` and the app `Provisional`.
   The database behind System Settings, in `~/Library/Group Containers/group.com.apple.usernoted`,
   refuses the user's own processes, so the spike cannot remove those entries.
8. **Not observed.** A click on a notification and the delegate's
   `didReceiveNotificationResponse:` delivery, because a click is the owner's; whether anything
   appeared on the screen for the `Denied` post or the provisional posts; the dialog's wording.

## Decision

**Go**, pending the owner's runbook in the spike: a click on the helper's notification with nothing
running and with the app running, a click on the app's own, and the switch-off case.

1. **The helper posts.** The runtime helper is the notification client: it holds the authorization,
   posts every notification `ARCHITECTURE.md` §9.5 lists, and is what System Settings shows under
   Notifications, so its display name is the product name the person expects. The app posts
   nothing.
2. **One request, at onboarding, for alert, sound and badge.** The app's onboarding asks the helper,
   over the local protocol, to request authorization; the helper requests only while its status is
   `NotDetermined`, so the dialog appears once. Provisional authorization is not used: Overcoil's
   notifications are failure notices and its provisional state reads alert style `None`.
3. **The helper reads the settings before every post and never prompts again.** It posts only in
   the `Authorized` state. In every other state it posts nothing and records a "notifications are
   off" attention item for the app, which shows how to turn them on in System Settings. A completed
   post proves nothing about whether the person saw it.
4. **A click reaches the app through a URL scheme.** The helper is its own
   `UNUserNotificationCenterDelegate`; on the default action it opens `overcoil://item/<id>` through
   LaunchServices, and the app handles the open-URL Apple Event, whether it was running or launched
   for it. The URL carries a navigation target only: the app treats it as untrusted input that
   selects an item and never triggers an approval, a run, a grant or any other change.
5. **The request identifier is the attention item's identity.** A repeat for the same routine and
   reason posts under the same identifier, so Notification Center holds one entry with the latest
   body, which is §9.5's grouping.
6. **The spike is kept** until the runbook has run, and is deleted in the pull request that records
   it.

## Consequences

- **`ARCHITECTURE.md` §9.5 changes.** "Clicking one opens the app at the item" gains the mechanism: the
  helper receives the click and opens the app's URL scheme. The section gains the one-time request
  at onboarding, the settings read before each post, the attention item that replaces posting in
  every state but `Authorized`, and the identifier rule for repeats. §9.1's onboarding gains the
  notification permission step, and §2.4's sentence that the helper can post gains that it is the
  client the person sees under Notifications, which puts the helper's display name in the design
  ticket's scope.
- **The app claims a URL scheme.** It is a new surface any local process can open, so the app's
  URL handling is specified with the protocol work as navigation only, and its tests include a URL
  that names an item the person has not approved and a malformed one.
- **Two hops per click.** A click starts the helper if it is not running, then the app; the URL half
  measured about a quarter of a second. Whether the delegate half adds more is the runbook's
  measurement.
- **A denied person sees no banner.** Only the app's attention list tells them, and only when they
  open the app. No dialog is repeated, because the framework answers a repeated request without one
  in the documented states and because a second dialog is what this spike was told to avoid.
- **The menu bar decision is not settled here.** Nothing about notifications needs a status item.
  One constraint for the design ticket: the spike's helper is `LSBackgroundOnly`, and a helper that
  shows a status item cannot be, so a menu bar icon changes the helper's bundle configuration.
- **Uninstall leaves a trace.** The Notifications entries for the helper survive removing the
  bundle, and removing them needs root or System Settings; uninstall documentation says so, as
  record 0004 says of the launchd override.
- **Unverified.** The click and delegate delivery; a full request answered with Allow; a helper
  launchd started; a plain `CFRunLoop` in place of `NSApplication`; what the `Denied` and
  provisional posts showed on the screen; whether the persisted authorization is keyed to the
  identifier, the path or the signature; any other macOS release, an Intel Mac, a second account or
  a virtual machine.
