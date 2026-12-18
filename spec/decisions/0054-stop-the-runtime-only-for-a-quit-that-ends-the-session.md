# 0054 — Stop the runtime only for a quit that ends the session

**Status:** Proposed
**Date:** 2026-12-18
**Supersedes:** 0045 in part: that the helper's application delegate stops the runtime for every quit event, and that `willPowerOffNotification` is not used
**Superseded by:** none

## Context

[Decision 0045](0045-stop-the-runtime-at-logout-through-a-quit-event.md) keeps loginwindow from
killing the runtime helper at logout. The helper holds off sudden termination for its whole life,
so loginwindow sends it a quit Apple event instead of `SIGKILL`. Its application delegate answers
`applicationShouldTerminate:` by asking the runtime to stop and returning `NSTerminateLater`. That
delegate never asks who sent the quit, or why, so every quit event stops the runtime.

The helper isn't only reached at logout. Its localized name is Overcoil, the name a person reads
in the notification permission prompt ([decision 0009](0009-post-from-the-helper-and-open-items-by-url.md),
`scripts/embed-executables.sh`). AppleScript finds an application by that name among the running
processes. On the owner's Mac on 2026-12-18, with no app running after a test build crashed,
`osascript -e 'quit app "Overcoil"'` reached the helper. The unified log, in local time:

```text
12:14:24.350 osascript     AESendMessage(aevt,quit {aevt,quit target='psn '[Overcoil] ...})
12:14:24.410 appleeventsd  releasing app App:"Overcoil"/"overcoilruntime"/"dev.overcoil.runtime" 50232
12:14:24.416 launchd       service inactive: dev.overcoil.runtime
```

The runtime logged `runtime_stopping` 50 ms after the event was sent and exited 0. The
`SMAppService` login item's job keeps a process alive only after an unsuccessful exit, so the
runtime stayed down until the app was opened again. The five times the same command ran earlier
that day, the app was running, and the quit reached it. The same stop follows from
`tell application id "dev.overcoil.runtime" to quit`, Shortcuts' Quit App, or any program that
quits running applications through `NSRunningApplication.terminate()`. A person who quits the menu
bar app and then runs any of them loses their schedules until they open Overcoil again.

A quit event can say why it was sent. Its `kAEQuitReason` (`'why?'`) attribute names a logout
(`kAELogOut`, `kAEReallyLogOut`), a restart (`kAEShowRestartDialog`, `kAERestart`) or a shut down
(`kAEShowShutdownDialog`, `kAEShutDown`). While AppKit handles the event, the Apple Event Manager
holds it as `currentAppleEvent`, so the delegate can read the reason. No log kept on this Mac
records the attributes of the quit event loginwindow sends a background-only process at logout,
so it can't be confirmed here that the reason is there. NSWorkspace posts
`NSWorkspaceWillPowerOffNotification` when the person asks to log out, restart or shut down,
before the quit events. Decision 0045 declined to stop *on* that notification, because a logout an
app cancels would leave the runtime stopped.

## Decision

- **A quit that ends the session stops the runtime.** The delegate reads the reason of the quit
  event being handled, `kAEQuitReason` as an attribute or else a parameter, as a four-character
  code. For a logout, restart or shut down reason it asks the runtime to stop and returns
  `NSTerminateLater`, as before
  (`overcoil_platform_macos::termination::{answer, SESSION_ENDS}`).
- **Or any quit once the session is powering off.** The delegate observes
  `NSWorkspaceWillPowerOffNotification` and, once it has seen it, stops for any quit event, with or
  without a reason. That covers a logout whose quit event gives no reason. The notification only
  allows a later quit to stop the runtime; it never stops it by itself, so a cancelled logout
  still leaves the runtime serving.
- **Every other quit is refused.** The delegate returns `NSTerminateCancel`, the runtime goes on
  serving, and the runtime log gets `runtime_quit_refused` at `warning`, with no code
  ([runtime-log.md](../storage/runtime-log.md)). The sender of the quit sees it cancelled:
  osascript reports a cancellation.
- **Signals are unchanged.** `SIGTERM` and `SIGINT` stop the runtime as before, and so do the
  update and uninstall steps, which drain the runtime and stop the job through launchd.
- **The helper keeps its name.** Renaming it would undo decision 0009's prompt, and a quit sent
  by bundle identifier would still reach it.

## Consequences

- **Buys.** A quit by name, by bundle identifier or from a tool that quits applications no longer
  stops a person's runtime. A refusal is visible in the runtime log, which names neither the
  sender nor the reason.
- **Costs.** Whether loginwindow's quit event at logout gives a reason the delegate accepts is
  unproven until the matrix's `logout` scenario runs on a signed build. If it gives none and the
  power-off notification doesn't reach the background-only helper either, the delegate refuses
  the logout's quit. Since 0045, loginwindow sends that quit and goes on after 5 seconds, so a
  refusal there would be a regression: the runtime would be killed as before 0045, and its runs
  settled `interrupted_unknown` at the next start. The scenario checks for `runtime_stopping` and
  no `runtime_quit_refused` at the logout. After a logout that is cancelled once the notification
  was posted, any later quit stops the runtime, as every quit did before this record.
- **Proof.** Unit tests cover the answer for every session-ending reason, no reason, another
  reason and the power-off notification, and what the delegate calls and replies for each. The
  `macos` test `termination::tests::macos::the_event_being_handled_gives_its_quit_reason`
  dispatches quit events through the Apple Event Manager and reads the reason as the delegate
  does ([integration-tests.md](../testing/integration-tests.md)). The matrix's `logout` scenario
  and its `quit-by-name` scenario cover the real senders, both on a signed build.
- **Specs.** [transport.md](../protocol/transport.md#singleton-startup), Shutdown;
  [runtime-log.md](../storage/runtime-log.md) and `operations.schema.json`'s `log_event`;
  `spec/testing/matrix.md`.
