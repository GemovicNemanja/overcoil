# 0042 — Read a wake the system has not recorded as sleep

**Status:** Proposed
**Date:** 2026-12-12
**Supersedes:** 0041 in part: that a reading with no capability bits says nothing and is not a dark wake, and that the scheduler asks `Waiter::fully_awake`
**Superseded by:** —

## Context

[Decision 0041](0041-count-a-dark-wake-as-sleep.md) made a dark wake sleep to the scheduler. An
evaluation reads `IOPMConnectionGetSystemCapabilities` and settles nothing when the processor
capability is set and the graphics capability isn't. It took a reading with no bits for one that
says nothing, and let such an evaluation settle as on an awake Mac, so that a failed reading never
stops schedules.

It doesn't work. On the owner's MacBook on 2026-12-12, release 0.8.10, lid closed on battery,
`pmset -g log` recorded `DarkWake from Deep Idle [CDNP] : due to … rtc/Maintenance` at 09:56:51
and `… due to … wifibt` at 10:00:54, and the full wake `Wake from Deep Idle [CDNVA] : due to … lid`
at 10:12:12. A `run_latest` schedule ran at 09:56:51.047, and the 10:00 occurrences of three
interval schedules were dispatched and ran at 10:00:54.103. The full wake behaved as 0041 says.

Apple's published sources show why:

- **What the call reads.** `IOPMConnectionGetSystemCapabilities` (IOKitUser,
  `pwr_mgt.subproj/IOPMLibPrivate.c`) asks powerd over its Mach port for
  `gCurrentCapabilityBits` (PowerManagement, `pmconfigd/PMConnection.m`,
  `_io_pm_get_capability_bits`). When powerd can't be reached or the call fails, it answers the
  full wake's bits. A failed reading is a full wake, never no bits.
- **What powerd records.** When a sleep begins, powerd sets the bits to `_kSleepStateBits`, 0. It
  sets them again only when it handles the kernel's message that the system did wake: it logs the
  `DarkWake` line `pmset -g log` shows, writes `State:/IOKit/SystemPowerCapabilities`, posts
  `com.apple.powermanagement.systempowerstate`, then records the new bits. Until then the
  reading is 0.
- **When the timer fires.** The kernel resumes the processes as the system wakes, so the
  continuous-time timer of an occurrence that came due in the sleep fires before powerd has handled
  the wake. 0041's own walk shows it: its evaluations ran at 16:33:34 and 16:49:08, a second before
  powerd logged the dark wakes at 16:33:35 and 16:49:09. Such an evaluation read 0, which 0041
  counts as no dark wake, and settled.
- **Where no bits come from.** powerd's record starts as the full wake's bits when powerd starts,
  at boot or after a restart, and becomes 0 only when a sleep begins. A Mac that never sleeps,
  as a CI runner, never reads 0.
- **Order.** powerd handles the kernel's messages and answers the call on one serial queue, "Power
  Management main queue", so a reading asked after the notification arrives is answered after the
  handler that posted it has recorded the bits.

The other readings were checked against the same sources and this Mac:

- **`System Capabilities` on `IOPMrootDomain`** (xnu, `IOPMrootDomain.cpp`) is set when a wake's
  transition finishes, and not when a sleep does, so as the timer fires it still holds the state
  before the sleep: a full wake after the person closed the lid.
- **`State:/IOKit/SystemPowerCapabilities`** in the dynamic store is 0 through the same window, and
  powerd doesn't write it when a full wake becomes a dark wake without sleeping.
- **`notify_get_state`** on the notification reads 0 on an awake Mac: powerd posts it without a
  state.
- **The display's power state** is asleep whenever the display sleeps on its own timer in a full
  wake, so it would hold schedules while the person is only away.

## Decision

- **Only the person's wake is awake.** The macOS adapter reads the call afresh at every evaluation
  and names the state as `IOPMLibPrivate.h` does: asleep without the processor bit
  (`IOPMIsASleep`), a dark wake with it and without the graphics bit (`IOPMIsADarkWake`), and
  otherwise a full wake. An evaluation that reads anything but a full wake settles nothing, claims
  nothing and keeps the previous evaluation's clock readings, as 0041 does for a dark wake.
- **The wake.** powerd posts the notification 0041 registered once it has recorded the wake, so the
  wait ends and the next evaluation reads the dark or the full wake. A full wake runs what came due
  then, under the missed-run policy. 0041's bound stays: after a held evaluation the scheduler
  waits at most the grace period, 60 seconds.
- **Failure.** A failed reading is IOKit's full wake, so it never stops schedules, as 0041 wanted.
- **The bound.** A reading of sleep holds the evaluations in a row that read it for at most 2
  minutes of awake time, on the clock that stops while the Mac sleeps, within one boot session.
  powerd leaves that state seconds after a wake, so a reading that outlasts it is stuck: the first
  evaluation past the bound settles as on a full wake and logs `power_state_stuck` at `warning`,
  and the rest of the row settles as awake with no further entry. Any other reading starts the row
  again. A dark wake has no such bound: it ends on its own, and the 60-second look again stays.
- **Behind the interface.** The scheduler asks `Waiter::power`, which answers `Power::FullyAwake`,
  `Power::DarkWake` or `Power::Asleep`, always the first on a platform with no such state and on
  the timed waiter; the timelines test drives each `dark_wake` event first as asleep, then as a
  dark wake.
- **Evidence in the runtime log.** A held evaluation with at least one schedule's occurrence due
  writes `schedules_held` at `info` ([runtime-log.md](../storage/runtime-log.md)), with no code
  and no IDs, its message counting the schedules and naming the state that held them, built only
  from that closed state and the count as decision 0039 requires.

## Consequences

- **Buys.** A timer that fires as the Mac wakes in the dark runs nothing, and the runtime log shows
  each held evaluation, so a walk proves it from `~/Library/Logs/Overcoil/runtime.log` beside
  `pmset -g log`.
- **Costs.**
  - At a full wake from sleep, the evaluation the timer starts is held until powerd records the
    wake, about a second in 0041's walk, and at most the grace period when the notification isn't
    registered.
  - powerd posts the notification as a sleep begins too, and that evaluation reads asleep and is
    held: harmless, since nothing should start as the Mac goes to sleep.
  - A powerd that kept no bits through a full wake would hold schedules for 2 minutes, then run
    them late under the missed-run policy. The sources restore the bits: a sleep that is cancelled
    is reported to powerd as a wake from no capabilities.
  - The bound counts awake time across dark wakes: if every dark wake's evaluations read only
    sleep, as when the power state notification isn't registered, a dozen or more short dark wakes
    add up to the bound, and the next evaluation runs in a dark wake.
  - The log gains about two entries for each dark wake while an occurrence waits for the full wake.
  - 0041's costs stand: the call and the notification are private and undocumented, and flows keep
    their own wake.
- **Verified** by the walk's `pmset -g log` and run records above, and by Apple's sources named
  above. On an awake Mac, `make test-macos` reads the processor and graphics bits. A dark wake can't
  be produced on demand, so the held evaluations are checked on the owner's Mac by
  `spec/testing/physical-mac.md` S7 and the release walk.
