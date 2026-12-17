# 0001 — Schedule by wall clock and claim occurrences before spawning

**Status:** Proposed
**Date:** 2026-09-15
**Supersedes:** —
**Superseded by:** 0041 in part: that a timer fired in a dark wake evaluates as on an awake Mac, and that the kqueue holds only the clock and time zone notifications

## Context

The runtime's scheduler must dispatch each schedule occurrence at most once and account for every occurrence it does not run (`ARCHITECTURE.md` §6). That has to hold across sleep, clock and time zone changes, restarts and crashes, without polling. It must also keep the commit order of `ARCHITECTURE.md` §4.4: the dispatch decision commits before anything spawns. This record answers four questions with the prototype in `spikes/scheduler-timing/`:

1. Which clock schedules occurrences, and how does the process notice sleep and changes?
2. How does SQLite claim and dispatch an occurrence?
3. How do missed occurrences behave?
4. Which instants do time zone rules produce?

**Built.**

- An occurrence generator on jiff 0.2.35.
- An SQLite store on rusqlite 0.40.2 with SQLite 3.53.2 compiled in.
- A scheduler that evaluates at an injected clock reading, and `scheduler-sim`, which runs it as a process.
- A fault harness that kills that process with SIGKILL at any of 35 named crash points and restarts it.
- A timer probe for the real OS, and a commit-latency bench.
- Fixtures: two JSON manifests, with 18 occurrence sequences and 21 timelines.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro, 48 GiB, internal APFS SSD), macOS 26.5.2 (25F84), Rust 1.98.0, tz database 2026c. Real sleep, clock and time zone changes, and launchd jobs are owner-only; the spike's runbook, `scripts/owner-real-os-check.sh`, covers them as five checks. The owner has run one of the five, `launchd`, on 2026-09-15. The other four, `sleep`, `dark-wake`, `clock` and `time-zone`, have not run, and nothing below demonstrates what they cover.

**Evidence.** Raw output is in `evidence/`, and `scripts/reproduce-evidence.sh` regenerates it. The one owner-run check is copied into `evidence/owner-launchd/`, which that script does not regenerate.

- **Clocks.** `CLOCK_MONOTONIC` counts sleep. It led `CLOCK_UPTIME_RAW` by 1,254,389 s (348 hours asleep since boot), and `CLOCK_REALTIME − CLOCK_MONOTONIC` equalled `kern.boottime` to the millisecond. `std::time::Instant` read exactly `CLOCK_UPTIME_RAW`, so `Instant`, `thread::sleep` and timers on mach absolute time stop while the Mac sleeps. The SDK documents kqueue's `NOTE_MACH_CONTINUOUS_TIME` as a timer that "continues to tick across sleep".
- **Notifications.** `com.apple.system.clock_set` and `com.apple.system.timezone` are public names in `notify_keys.h`. Registering file descriptors for both succeeded, and a private notification arrived through the same kqueue in 146 µs. Delivery for real clock and zone changes is unverified.
- **Idle cost.** These figures cover the wait itself, not the evaluation that follows a wake.
  - Waiting 600 s in one kqueue, on a continuous-time timer with both notification descriptors registered, returned once, at its own deadline. It used 20 µs of CPU and 1 interrupt wakeup.
  - The same wait at `PRIO_DARWIN_BG` used 81 µs.
  - A one-second polling loop over the same 600 s used 9.63 ms of CPU and 597 interrupt wakeups.
- **Timer lateness.** All probes ran at the same time.
  - With 5 s deadlines at normal priority, every kind of wait fired at most 10.0 ms late: continuous-time, uptime and absolute wall-clock timers, and a sleeping thread.
  - At `PRIO_DARWIN_BG`:
    - continuous-time timers fired at most 182 ms late (p95 44 ms);
    - 60 s continuous-time timers fired at most 200 ms late;
    - uptime timers, wall-clock timers and sleeping threads were 129–193 ms late at p50.
  - A 1 s leeway let continuous-time timers fire up to 896 ms late.
- **Occurrences.** All 18 sequences match both the Rust generator and an independent Python `zoneinfo` check. They cover:
  - gaps and folds in Europe/Belgrade and America/New_York;
  - 30-minute shifts in Australia/Lord_Howe;
  - midnight transitions in America/Sao_Paulo;
  - the skipped date in Pacific/Apia;
  - rules in 2040.

  Both implementations read the same tz database; `zdump` confirmed the transitions they rely on.
- **Crash sweeps.**
  - Crash-free runs of all 21 timelines match their expected settlements.
  - One kill at every crash-point hit of the crash-free runs, which pass through 31 of the 35 points: 940 cases, 940 kills, 0 violations. 478 cases left a run `interrupted_unknown`, and in 354 of those the command had already run. 336 dropped a queued run.
  - A second kill at every hit of the recovery that follows, which covers the 4 points that run only during recovery: 7,530 cases, 15,060 kills, 0 violations. 5,697 runs were left `interrupted_unknown`, 4,359 of them after the command had run, and 6,001 queued runs were dropped.
  - Kills at random moments: 630 cases, 1,193 kills, 0 violations. They left no run interrupted and dropped one queued run, so most landed between transactions. The named crash points are the primary evidence.
- **Commit latency.** A claim-shaped transaction, 300 commits per setting. The first two columns come from a quiet machine; the last two come from the same run started just after the crash sweeps, while the disk was still busy.

  | Setting | Quiet p50 | Quiet p99 | Busy p99 | Busy max |
  |---|---|---|---|---|
  | WAL, `synchronous=FULL`, `fullfsync=ON` | 4.62 ms | 9.55 ms | 132.99 ms | 1,893 ms |
  | WAL, `synchronous=FULL`, `fullfsync=OFF` | 0.10 ms | 3.49 ms | 4.20 ms | 17.7 ms |
  | WAL, `synchronous=NORMAL` | 0.04 ms | 2.34 ms | 0.22 ms | 1.3 ms |
  | Rollback journal, `fullfsync=ON` | 15.28 ms | 36.00 ms | 284.13 ms | 1,461 ms |

- **Under launchd, measured by the owner.** Two temporary user agents ran the probe, one with `ProcessType` `Background` and one with `Standard`, on the reference Mac.
  - A 900 s continuous-time timer returned once, after 900.101 s (`Background`) and 900.056 s (`Standard`), never hitting the one-hour cap.
  - That wait cost 115 µs of CPU with 1 idle wakeup (`Background`) and 82 µs with 0 (`Standard`).
  - Over 20 repetitions of a 30 s continuous-time timer, lateness was p50 54.7 ms, p95 74.3 ms, max 74.7 ms for both types; the minimum differed (3.0 ms against 22.6 ms).
  - `ProcessType` made no difference worth acting on. Lateness under launchd sits between a foreground terminal (at most 10 ms) and `PRIO_DARWIN_BG` (up to 200 ms), and far inside the 60 s grace period.
- **A consent dialog blocks a launchd job instead of failing it.** Both jobs stalled 826.4 s *before* arming any timer, from 11:28:37Z to 11:42:23Z. `tccd` raised `AUTHREQ_PROMPTING` for `kTCCServiceSystemPolicyDocumentsFolder` against the probe binary, which sits under the owner's `Documents` folder, and published the matching `Create` event when a person answered the dialog; both jobs resumed in that second. The Mac was awake throughout: `kern.sleeptime` and `kern.waketime` were identical before and after, the probes reported `asleep_s` 0.015, and powerd logged no sleep transition. Nothing timed the request out, and nothing failed. The evidence is in `evidence/owner-launchd/tccd-log.txt`, captured from the unified log after the check.

## Decision

**Go, pending the owner's verification** of two facts only the real OS shows:

- continuous-time kqueue timers fire promptly after a real wake, and whether they fire during dark wakes (the `sleep` and `dark-wake` checks);
- `com.apple.system.clock_set` and `com.apple.system.timezone` arrive for manual changes (the `clock` and `time-zone` checks).

Neither has been demonstrated: the four checks that cover them have not run. The owner has decided to proceed on the assumption that they pass, and the decision below still rests on them. A third fact, that the idle cost and timer lateness hold for a launchd-started process, has been measured: the owner ran the `launchd` check, and it held.

1. **Due instants are wall-clock instants.** A due instant is UTC Unix time, derived from the schedule's own time zone rules. Every evaluation reads `CLOCK_REALTIME` and settles what is due. A timer decides only when to evaluate, never what is due.
2. **Waiting.** Each scheduler owns one kqueue holding:
   - a one-shot `EVFILT_TIMER` with `NOTE_MACH_CONTINUOUS_TIME`, armed for the next due instant and capped at one hour;
   - `EVFILT_READ` on notify(3) file descriptors for `com.apple.system.clock_set` and `com.apple.system.timezone`.

   Any event triggers a full evaluation. Rust `Instant`, `thread::sleep` and timers on mach absolute time are never used for due instants. The cap bounds lateness if a clock notification is missed.

   **Idle budget.** Between due instants, the scheduler wakes only for a clock or time zone notification, or for the cap: at most 24 cap wakes a day. The wait itself costs about 20 µs of CPU per 10 minutes on the reference Mac.
3. **Sleep and clock changes are derived from clocks.** `CLOCK_MONOTONIC − CLOCK_UPTIME_RAW` grows by the time spent asleep. `CLOCK_REALTIME − CLOCK_MONOTONIC` changes when the wall clock is set. These label why an occurrence was missed; they never change what is settled.
4. **Identity and cursor.** The occurrence primary key is (schedule ID, schedule revision, due instant). Each schedule stores a cursor: every due instant of the current revision at or before it is settled or was never eligible. The cursor only moves forward, moves in the same transaction as the settlement it covers, and is never pruned with history.
5. **Transactions.** One connection writes, in WAL mode with `synchronous=FULL`, `fullfsync=ON` and `checkpoint_fullfsync=ON`, and every write starts with `BEGIN IMMEDIATE`. For each occurrence:
   1. **Claim.** Insert the occurrence and its queued run request, and advance the cursor. Claiming separately gives an occurrence that must wait for a running slot a recorded identity and run ID before any effect (`ARCHITECTURE.md` §5.5).
   2. **Dispatch boundary.** Re-check the gate facts held in the database inside this transaction, record the grant use, and mark the run `starting` and the occurrence `dispatched`.
   3. **Spawn**, only after that commit returns.
   4. **Record progress.** Record `running` with the process ID, then the exit.

   A restart replays nothing:
   - queued runs are cancelled, and their occurrences are blocked with reason `runtime_restarted`;
   - `starting` and `running` runs become `interrupted_unknown`, which pauses their schedules.
6. **Missed occurrences.** An occurrence more than 60 s late is missed. That grace period is about 300 times the worst timer lateness measured at background priority. By default, missed occurrences are skipped and recorded as one group, with its count and first and last due instants. Other policies and events:
   - With "run the latest missed occurrence once", the latest runs if its lateness is within the maximum, re-checked at the dispatch boundary; the rest form one skipped group.
   - Setting the clock forward makes the occurrences it jumps over missed.
   - Setting the clock back never re-runs a settled identity.
   - Occurrences due while a schedule is paused are recorded on resume as one group with reason `paused`, and never run.
   - An edit starts the new revision's occurrences after the edit.
7. **Time zones.**
   - Calendar times resolve in the schedule's own zone; the Mac's zone plays no part.
   - A local time in a gap has no occurrence and no record.
   - A local time in a fold is due once, at its earlier instant.
   - An interval counts elapsed seconds from its anchor.
8. **Spike code.** The prototype stays in `spikes/scheduler-timing/` only to reproduce this record's evidence. No crate depends on it or copies its code.

## Consequences

- **Buys.**
  - Each occurrence identity dispatches at most once, even when the process is killed at any step or history is pruned.
  - Every due occurrence is accounted for.
  - Waiting needs no polling and costs almost nothing.
  - Time zone behavior is stated as data that two implementations agree on.
- **Costs.**
  - A dispatched occurrence takes four commits, each about 5 ms at the median with `fullfsync`, and one commit took 1.9 s while the disk was busy. That fits well inside the grace period at scheduling rates; any high-rate write path needs its own measurement before sharing this setting.
  - A crash after the dispatch commit always ends `interrupted_unknown` and pauses the schedule, even when the command finished. In the single-kill sweep, 354 of 478 interrupted runs had run.
  - A clock set wrongly into the future and then corrected leaves the schedule quiet until real time passes the last occurrence settled while the clock was wrong (the `clock-far-ahead-then-corrected` timeline). Re-enabling the schedule, a human decision, starts a new revision.
  - The one-hour cap wakes the scheduler up to 24 extra times a day. If the owner's clock check shows the notifications are reliable, the cap can go.
  - The grace period counts a run up to 60 s late as on time, and requires intervals longer than the grace period.
  - Timing alone does not make a scheduled run arrive. A run that touches a protected folder without a grant waits on a consent dialog for as long as it takes a person to answer it, which for a scheduled run may be never. The grace period, the timer and the transactions above are all unaffected and all useless in that state.
- **Forecloses.** Backlog replay, and any path that spawns before the dispatch commit.
- **Unverified.** The `sleep`, `dark-wake`, `clock` and `time-zone` checks have not run, so the first two entries are assumptions, not results.
  - How continuous timers behave on a real wake, and during dark wakes. Power Nap is on on the reference Mac.
  - Notification delivery for real clock and time zone changes.
  - Whether a process blocked on a consent dialog can be made to fail instead of waiting, and what happens when no one is logged in to see the dialog. The stall measured here ended because a person answered it.
  - App Nap for the helper's app bundle.
  - The CPU and I/O cost of an evaluation against a real store.
  - Durability across power loss, which rests on SQLite's documented `synchronous=FULL` with `F_FULLFSYNC`, not on a test.
- **Plan and specs.** `ARCHITECTURE.md` needs no change: every rule above falls within §4.4, §5.5 and §6. These gated follow-ups remain:
  - The scheduling spec should adopt cases from the manifests `fixtures/occurrences.json` and `fixtures/timelines.json` as its conformance fixtures, and settle:
    - the grace period;
    - the gap and fold rules;
    - whether paused ranges are recorded;
    - reason and cause names;
    - whether a one-time schedule at a nonexistent local time is rejected when proposed.
  - The storage spec should adopt the pragmas, transaction boundaries, cursor and pruning rule, and use the 35 crash points as its recovery checklist.
  - The policy spec should require that the dispatch boundary's gate reads happen inside the dispatch transaction.
  - The protocol spec owns the names `runtime_restarted`, `already_running` and `queue_full`.
  - The job lifecycle work decides whether overlap is also checked for pending runs; the prototype checks it only at the dispatch boundary.
  - The Full Disk Access spike should establish how the runtime reads its own grant before a scheduled run starts, and how a run is kept from raising a consent dialog at all. A launchd-started process that touches a protected folder without permission blocks on the dialog rather than failing, so a missing grant is not a fast error.
  - The scheduling spec should say that a scheduled dispatch checks the grants a run needs before it starts, and records the occurrence as blocked, with a reason, rather than starting a run that cannot proceed.
  - The job lifecycle work should make a run's timeout cover a run stuck on a consent dialog: a run that produces nothing must still reach its deadline and be recorded, and a background run must never be able to raise a prompt.
- **Dependencies, spike only.**
  - rusqlite's `bundled` feature compiles SQLite from C source in a build script, so the measured SQLite version is pinned rather than taken from macOS.
  - jiff reads the system tz database.
  - libc provides the kqueue, clock and rusage bindings.
  - serde and serde_json read the fixtures.
  - None of them brings network access or cryptography.
