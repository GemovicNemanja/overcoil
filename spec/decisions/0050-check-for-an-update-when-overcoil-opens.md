# 0050 — Check for an update when Overcoil opens

**Status:** Proposed
**Date:** 2026-12-17
**Supersedes:** 0046 in part: the daily 03:00 check and the person's `--check-for-update` were the
only checks
**Superseded by:** —

## Context

Decision 0046 gave the updater one timer: a check due at 03:00 each day, one catch-up within 20
hours, and a check the person asks for with `Overcoil --check-for-update`. A check that fails keeps
its failure, which the app shows as one Needs you row, "Overcoil couldn’t update", until a later
check ends well. The app keeps a dismissal in memory only, so the row shows again each time the app
opens.

When a check fails for a reason that passes, such as `network_unreachable` while the repository
didn't answer, the row stays for up to a day, shown again at every opening, although a check made
then would find the cause gone and clear it. Opening the app is also the moment a person expects it
to be current.

## Decision

- **The app's opening asks for a check.** Each launch of the app, at login too, sends
  `decision.check_for_update` once with the new parameter `opened`. It starts a check as the
  person's does and moves no cursor, so the next 03:00 still checks. It is refused for the person's
  reasons, `auto_update` off included, so with updates off the opening checks nothing, and for two
  of its own:
  - `install_failure`, while the failure kept is `install_failed` or `install_rolled_back`: those
    come from an install, not a check, and the check an opening asks for would clear the row,
    since after a rollback the app opens again at once and a check would find nothing newer;
  - `checked_recently`, within the minimum gap.
- **The runtime's start checks again while a check's failure is kept**, at its first evaluation at
  which the setting is on and it doesn't drain, unless the minimum gap holds. It moves no cursor.
- **A minimum gap of 10 minutes.** Neither of these starts less than 10 minutes after the last
  check ended or after a check this runtime started began. An app, or a runtime, started again and
  again in a loop asks the repository at most once in 10 minutes. The daily check and the person's
  own aren't held by it.
- **What a check finds is handled as before.** A staged release is judged by the release verifier,
  installs only once nothing runs or waits and no window is open, and the app judges it again just
  before the swap ([auto-update.md](../scheduling/auto-update.md)).
- **Asking is not a human decision.** The opening's check is sent by the app on the approval
  endpoint with no presence, as the person's is. It reads no secret, grants nothing and appends no
  record, and no client, `doctor` report or settings value can start one.

The app asks rather than the runtime checking at the app's connection: the runtime can't tell a
launch from a reconnect, and the app's launch is one event the shell already reports.

## Consequences

- A failure from a cause that passed clears within seconds of the next opening, or at the next
  start of the runtime, instead of at the next 03:00.
- A newer release is found at an opening as well as each night, and installs by the same rules.
- An opening sends at most one request to the repository, and openings in a loop at most one in
  10 minutes. A runtime stopped in the middle of a check it started records no end, so a runtime
  that starts again checks again once the gap from the last recorded end has passed.
- An install's failure stays for the person until the daily check, Done or a successful install
  clears it, as before.
- The `updater.json` the runtime keeps doesn't change shape, so an earlier version reads it after a
  rollback.
