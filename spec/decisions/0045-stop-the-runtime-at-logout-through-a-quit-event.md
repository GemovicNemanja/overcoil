# 0045 — Stop the runtime at logout through a quit event

**Status:** Proposed
**Date:** 2026-12-15
**Supersedes:** none
**Superseded by:** 0054 in part: that the helper's application delegate stops the runtime for every quit event, and that `willPowerOffNotification` is not used

## Context

`ARCHITECTURE.md` §5.6 says that when the person logs out the runtime shuts down within bounds and the
outcomes are reconciled at the next login. The owner's logout test on 0.8.21, on macOS 27.2.1,
logged out while a run's `sleep 600` ran. The unified log showed loginwindow listing the helper
among the session's private processes and ending it at once:

```text
loginwindow  -[SessionLogoutManager allPrivateProcesses]  adding Overcoil (66138), to quit list
loginwindow  -[LogoutUtilities appIsKillable:]  from proc_get_dirty, dirty_flags: 1
loginwindow  -[LogoutUtilities appIsKillable:]  dirty_flags are correct, setting appIsKillable to YES
loginwindow  -[LogoutUtilities tryToKillApp:]  Overcoil (66138) is running and IS killable
launchd      gui/501/dev.overcoil.runtime [66138]: exited due to SIGKILL | sent by loginwindow[460]
```

Nothing reached the runtime before the kill, its log has no `runtime_stopping` at the logout,
and the run's process group, in a session of its own, outlived the logout: the next start stopped it and
logged `processes_left_running`, and settled the run `interrupted_unknown`.

How loginwindow decides, as its log shows it for every process it ends:

- It reads each process's sudden termination state with `proc_get_dirty`. The flags are
  `PROC_DIRTY_TRACKED` (1), `PROC_DIRTY_ALLOWS_IDLE_EXIT` (2) and `PROC_DIRTY_IS_DIRTY` (4), in
  the SDK's `sys/proc_info.h`. A process tracked and clean, 1 or 3, is killed with `SIGKILL`. Any
  other, untracked (0) or dirty (5 or 7), is "not killable": loginwindow sends it a quit Apple
  event and watches for it to exit.
- launchd tracks the helper, a login item `SMAppService` registered: the running helper reads
  `dirty_flags: 1`, while the app, which LaunchServices opens, reads 0 and is sent a quit event.
  launchd.plist(5) describes the same rule for its own stops under `EnableTransactions`: a process
  with no transaction open gets `SIGKILL` at once, an active one `SIGTERM` and then `SIGKILL`.
- The helper never marks itself dirty. `NSProcessInfo` documents a sudden termination counter
  that starts at 1, which would keep a process dirty, but it reaches the kernel's mark only when
  the XPC runtime tracks transactions for the process; the helper runs `NSApplication` and still
  reads clean.
- For the private processes it sent a quit event, loginwindow waits for them to exit, and goes on
  after 5 seconds: its binary's own messages are "All private apps enumerated, waiting for all to
  quit", "5 seconds elapsed, continuing logout" and "Apps quit before timeout, continuing
  logout". Apple documents no such bound; this one is what loginwindow on this release says of
  itself.

Two more facts shaped the choice. A runtime that stopped on `SIGTERM` did stop its runs, but only
by accident: the exiting process dropped what supervised each run, which kills the group with
`SIGKILL`, with no request to end first and no output drained. And NSWorkspace posts
`willPowerOffNotification` when the person asks to log out, before any app has agreed, so an app
that cancels the logout would leave the runtime stopped for a session that goes on.

## Decision

- **Not killable.** When the helper serves its application on the main thread, it first holds off
  sudden termination for the rest of its life: `NSProcessInfo.disableSuddenTermination`, and the
  kernel's dirty mark set directly with `proc_set_dirty`, which libproc exports and the SDK's
  `libproc.h` declares. With the mark set, loginwindow reads the helper as dirty and sends it a
  quit event instead of `SIGKILL`. A helper launchd did not start has no mark to set, and says so
  on standard error.
- **The quit event stops the runtime.** The helper's application delegate answers
  `applicationShouldTerminate:` by asking the runtime to stop and returning `NSTerminateLater`, so
  AppKit neither exits at once nor reports the logout cancelled; the process exits once the stop
  is done. The request goes to the same stop `SIGTERM` and `SIGINT` start
  (`overcoil_runtime::serve::Running::serve_until_stopped`), through `serve::StopRequest`, which
  the platform calls and a test fakes.
- **The stop stops the runs.** A stopping runtime asks every run's process group to end before
  it closes its endpoints and forces each 2 seconds later, a service's included and a
  cancellation already under way too, waiting for them at most 4 seconds; the run itself records
  nothing more and the next start settles it `interrupted_unknown`, as after a kill
  ([baseline.md](../environment/baseline.md#stopping-a-run),
  [transport.md](../protocol/transport.md#singleton-startup)). So the whole stop ends within the
  5 seconds loginwindow gives the helper.
- **Always dirty.** The mark is held for the helper's whole life, not only while a run is in
  flight: every logout then stops the runtime as an explicit stop does, logging it, removing the
  endpoints and releasing the lock, and an idle runtime's stop ends well inside the bound.
- **Not at the request to log out.** The runtime doesn't stop on `willPowerOffNotification`, since
  a logout an app cancels would leave it stopped.

## Consequences

- **Buys.** A logout asks a run's processes to end, forces them 2 seconds later and leaves none
  behind; the runtime log shows `runtime_stopping` and `runtime_stopped` at the logout, and the
  next start finds no process group to stop. A restart and a shutdown log the person out first,
  so they stop the runtime the same way.
- **Costs.** A logout waits for the runtime's stop, at most about 4 seconds with a run in flight
  and well under a second without one. A service gets 2 seconds to end at logout, not its declared
  stop grace. The dirty mark is a kernel flag libproc exports without documentation beyond its
  declaration, kept beside the documented call because the documented one alone leaves the helper
  clean.
- **Proof.** The tests fake the request and send `SIGTERM` to a child runtime; that a real
  logout sends the quit event, and not `SIGKILL`, is the matrix's `logout` scenario on a signed
  build, whose loginwindow log reads `dirty_flags: 5` and "not killable, attempting quit event"
  for the helper.
