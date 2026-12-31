# 0072 — Relaunch the helper that lost the notification service

**Status:** Proposed
**Date:** 2026-12-31
**Supersedes:** 0004 in part: the helper exits 0 only when asked to stop
**Superseded by:** —

## Context

The runtime helper posts every notification ([0009](0009-post-from-the-helper-and-open-items-by-url.md)). macOS's notification service, `usernoted`, can restart while the helper runs, as after a crash. From then on the service doesn't know the helper's process, and nothing Overcoil does in that process brings the notifications back.

**Observed on a Mac with macOS 27.2.** An update ended `usernoted` with `killall` while the helper ran. The new one logged that it failed to find or validate the helper's identifier. The helper then read its authorization as not determined. `requestAuthorization` came back in about 1 ms with `granted` false and an error, and no prompt showed. Starting the helper again brought back `authorized`, with no prompt. Since then an update restarts the service only before it starts the helper ([auto-update.md](../scheduling/auto-update.md)), and the authorization outlived that update.

**Read in the SDK's headers.** `UNUserNotificationCenter` gives no notice that the service restarted and no way to connect again. The one instance `currentNotificationCenter` gives lasts as long as the process.

## Decision

**The helper stops by itself and launchd starts it again.** The stop is the one every stop makes ([transport.md](../protocol/transport.md#relaunching)). The process ends with status 75, and launchd relaunches a helper that ends with any status but 0, as record 0004 found.

**Two things count as a loss,** each judged within one process:

1. The settings read `authorized` before and read unanswered now.
2. A request the person sent came back `refused`, and the process had run for at least 10 minutes when it did.

**It waits until nothing would be lost with the process.** Nothing runs, serves, is queued or waits for a confirmation, no Touch ID challenge is open, no typed secret is held, no managed write or updater check is under way, and no schedule is due within 60 seconds. The runtime judges this in the hold on the store that begins the stop, so no run can start in between. It looks again every 5 seconds while the loss stands.

**No process relaunches twice for one loss, and none passes the loss on.** The new process never read `authorized` unless the relaunch helped. After a permission that was really reset, the first loss therefore costs one needless relaunch and no second. A refusal in a process younger than 10 minutes is kept: that process shows `refused` and doesn't relaunch for a refusal, however often the person asks again, until the settings read answered. A process also waits until it has run for 10 minutes before a relaunch, so a service that keeps restarting causes at most six an hour.

**A stop someone asked for stays a stop.** Drained, or asked to stop by `SIGTERM`, `SIGINT` or a logout, even while it already stops for a relaunch, the runtime ends with 0. A runtime launchd didn't start never relaunches.

## Alternatives

- **Replace the process with `execv`.** It keeps the process ID, which an update waits to see end. Launch Services and `usernoted` know a process by more than its executable, so it might not even help.
- **Post from a short-lived child.** A click needs a delegate that lives on, which would still be the process the service doesn't know.
- **Ask a short-lived child whether the authorization still stands before relaunching.** It would save the needless relaunch after a real reset. It rests on a child reading the settings right while its parent can't, which nothing has shown.
- **Remember the relaunch in a file.** It would close the first gap below, at the price of state outside the person's files. The process's age does nearly as well with none.
- **Watch for `usernoted` to end.** The name is Apple's to change, and its end alone doesn't say that the helper was cut off.

## Consequences

- Clients find no runtime for about 1 to 10 seconds. The app keeps its windows open, and its own request to launchd can shorten that. An occurrence that comes due meanwhile follows the missed-run rules.
- The helper notices a loss when it reads the settings: before each post, and when a status asks for it. The notification whose read found the loss isn't shown. What still waits for the person is posted again at the start, and a run's end isn't.
- **Gap: a press after 10 minutes.** When a relaunch didn't help and the person asks again only once the new process has run for 10 minutes, it relaunches once more.
- **Gap: cut off when young.** A helper that never read `authorized` and gets its first refusal within 10 minutes stays as it is until it starts again some other way, as at the next login.
- **Gap: an update in the same seconds.** An update that begins after the runtime stopped for a relaunch and before launchd started it finds none to drain. launchd may then start the previous version during the swap. The update would find no answer from the new version and roll back.

## What is inferred

These aren't measured, and need a Mac:

- launchd relaunches a helper that ran for longer than its 10-second minimum within about a second. Record 0004 measured about 10 seconds after status 3, in helpers younger than that.
- A status other than 0 shows no dialog and no Login Items notice. Record 0004 saw a dialog after `SIGABRT`, and none after `SIGKILL`.
- A crash of `usernoted` leaves the helper as ending it with `killall` did.
