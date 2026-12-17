# 0041 — Count a dark wake as sleep

**Status:** Proposed
**Date:** 2026-12-11
**Supersedes:** 0001 in part: that a timer fired in a dark wake evaluates as on an awake Mac, and that the kqueue holds only the clock and time zone notifications
**Superseded by:** 0042 in part: that a reading with no capability bits says nothing and is not a dark wake, and that the scheduler asks `Waiter::fully_awake`

## Context

[Decision 0001](0001-schedule-by-wall-clock-and-claim-before-spawn.md) waits for the next due
instant on a kqueue timer with `NOTE_MACH_CONTINUOUS_TIME`, which keeps counting while the Mac
sleeps, and left one fact unverified: whether that timer fires during a dark wake, the
maintenance wake in which macOS runs for its own work, Power Nap's included, with no display or
sound, and sleeps again after a few seconds.

It does. On the owner's MacBook on 2026-12-11, with the lid closed on battery, `pmset -g log`
recorded the Mac asleep from 16:23:40 and two dark wakes, `DarkWake from Deep Idle [CDNP] : due
to … rtc/Maintenance` at 16:33:35 and `… rtc/SleepService` at 16:49:09, about 20 seconds each.
In each, the timer fired, the scheduler evaluated as on an awake Mac, and a schedule whose missed
occurrence was within its `run_latest` lateness ran, at 16:33:34 and 16:49:08. `ARCHITECTURE.md` §6 runs
schedules only while the Mac is awake, and `spec/scheduling/missed-runs.md` says nothing runs
while it sleeps.

The capabilities in brackets are the system's power capabilities: C the processor, D the disk,
N the network, V the graphics system, A the sound, P push services. A full wake, the person's,
carries V and A (`Wake from Deep Idle [CDNVA]`); a dark wake doesn't, until it becomes a full
wake (`DarkWake to FullWake … [CDNVAP]`). The graphics capability belongs to the system's power
state, not to a display: it stays on while the display sleeps on its own timer, and on a Mac with
no display attached.

## Decision

- **A dark wake is sleep to the scheduler.** An evaluation reads whether the Mac is fully awake
  first. In a dark wake it settles nothing, claims nothing and keeps the previous evaluation's
  clock readings, so the evaluation at the full wake settles what came due under the missed-run
  policy, with cause `asleep`, exactly as after an uninterrupted sleep. Under `run_latest`,
  lateness is judged at that full wake.
- **The reading.** The macOS adapter reads `IOPMConnectionGetSystemCapabilities`, which the IOKit
  framework exports and `IOPMLibPrivate.h` declares, and calls the Mac in a dark wake when the
  processor capability is set and the graphics capability isn't, as that header's
  `IOPMIsADarkWake` does. A reading with no bits set says nothing and is not a dark wake, so a
  failed reading never stops schedules. It needs no permission and shows nothing.
- **The wake.** The scheduler's kqueue also holds a notify(3) descriptor for
  `com.apple.powermanagement.systempowerstate` (`kIOPMSystemPowerStateNotify`), which powerd
  posts on every change of the power state, so a dark wake becoming a full wake ends the wait.
  The clock and time zone notifications stay both-or-neither; the power state one is added when
  it registers.
- **The bound.** After an evaluation in a dark wake the scheduler waits at most the grace period,
  60 seconds, so a full wake the notification doesn't announce is noticed in time to run an
  occurrence due at that wake. The Mac sleeps again within seconds of a dark wake, and the
  continuous-time timer counts on through that sleep without firing, so the bound costs at most
  one extra evaluation per dark wake.
- **Behind the interface.** The scheduler asks `Waiter::fully_awake`, which is always true on a
  platform with no such state and on the timed waiter; tests use a fake that reports a dark wake,
  and the timelines fixture gains the `dark_wake` event.

## Consequences

- **Buys.** Closing the lid stops scheduled runs until the person opens it, as the plan says, and
  the first evaluation after opening it applies the missed-run policy once.
- **Costs.**
  - The reading is a symbol from a private header. The SDK's IOKit stub exports it, but Apple
    documents neither it nor the notification name: an SDK that drops the symbol fails to link,
    and a release that answers no bits makes every wake look full, which is 0001's behavior.
  - Flows keep their own wake on the same timer (decision 0017): a poll's next attempt or a
    deadline that falls due in a dark wake is not held back by this decision.
  - A scheduled run claimed before the Mac slept and still queued for a running slot can reach its
    dispatch boundary in a dark wake when a slot frees there; its lateness is re-checked at the
    boundary as before.
- **Forecloses.** Using a dark wake for scheduled work.
- **Verified** by the walk's `pmset -g log` and run records above for the firing; on a fully
  awake Mac, `make test-macos` reads the processor bit and no dark wake. A dark wake
  itself can't be produced on demand, so the dark-wake answer rests on the capabilities powerd
  logs, and `spec/testing/physical-mac.md` S4 and S7 check it on the owner's Mac.
