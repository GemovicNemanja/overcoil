# Missed runs

An occurrence is missed when the scheduler reaches it too late to call it on time. This document states how late is too late, what each missed-run policy does with a missed occurrence, and how sleep, restarts, clock changes, pausing and resuming look through those rules (`ARCHITECTURE.md` §6). `fixtures/timelines.json` states every case below as a timeline of events with the settlements it must produce.

## Lateness and the grace period

- **Lateness** is the wall-clock instant of the evaluation minus the due instant.
- **The grace period is 60 seconds.** An occurrence at most 60 seconds late is on time and is claimed like one evaluated at its due instant. One more than 60 seconds late is missed. The period is about 300 times the worst timer lateness measured for a background process (decision 0001), so a timer firing late never makes an occurrence missed on an awake Mac with the runtime up; only sleep, an absent runtime, a clock change or a stalled scheduler does.
- **Intervals and maximum lateness are longer than the grace period** ([schedule.schema.json](schedule.schema.json)), so at most one due instant of a schedule can be on time in one evaluation.

## Policies

| Policy | A missed occurrence |
|---|---|
| `skip` | Is skipped. This is the default |
| `run_latest` | Runs once when it is the latest due instant of the evaluation and its lateness is at most `max_lateness_seconds`; otherwise it is skipped |

- **Several missed occurrences coalesce.** However many due instants an evaluation finds, all but the latest are skipped as one group with reason `missed`. Under `run_latest` the latest runs if its lateness allows and the rest form the group; under `skip`, or when the latest is too late, the whole set is one group. There is no backlog replay, and a schedule never gets more than one run per evaluation.
- **The latest is judged alone.** Whether the earlier ones would have been on time plays no part; they were superseded by a later due instant before they could run.

### Lateness is re-checked at the boundary

A claimed run may wait for a running slot. At its dispatch boundary the scheduler measures the lateness again, against the grace period under `skip` and against `max_lateness_seconds` under `run_latest`, and a run that is now too late is cancelled with its occurrence blocked with reason `missed` ([occurrences.md](occurrences.md#from-occurrence-to-run)) and the cause the rules [below](#causes) give between the scheduler's last evaluation and the boundary. A person who chose to run a missed occurrence within three hours gets one within three hours or none.

## Events

| Event | What the rules give |
|---|---|
| The Mac sleeps | Nothing runs while it sleeps. The evaluation on wake settles what came due: on time when the wake is within the grace period, missed otherwise, with cause `asleep` |
| The Mac makes a maintenance wake while asleep: macOS runs for its own work without its display or sound, a dark wake, and sleeps again | It is sleep to the scheduler. The timer fires, but nothing is settled or run, nor while macOS still reads the Mac as asleep as it wakes, for at most 2 minutes of awake time; the scheduler looks again within the grace period, and the evaluation at the next full wake settles what came due as after any sleep. Under `run_latest`, lateness is judged at that full wake (decisions [0041](../decisions/0041-count-a-dark-wake-as-sleep.md) and [0042](../decisions/0042-read-a-wake-the-system-has-not-recorded-as-sleep.md)) |
| The runtime is not running: logout, switched off, a reboot, or drained for an uninstall or update ([decisions.md](../policy/decisions.md#draining)) | The evaluation at the next start settles what came due, with cause `runtime_not_running`. An occurrence due within the grace period before the start runs on time |
| The clock is set forward | The due instants it jumped over are missed, with cause `clock_moved_forward`, unless the jump left one within the grace period |
| The clock is set back | Nothing runs again: every identity the clock passes a second time is already settled, and the cursor holds. The schedule is quiet until the clock passes its cursor, which is the cost decision 0001 accepted for a clock set wrongly ahead and then corrected |
| The Mac's time zone changes | Nothing. Due instants come from the schedule's zone |
| A person pauses, then resumes | The due instants in between are one skipped group with reason `paused` and cause `person`, whatever the policy; `run_latest` never catches up a paused occurrence |
| The runtime pauses after `interrupted_unknown` or lockdown, then a person resumes | The same group, with cause `interrupted_run` or `lockdown` |
| The command's file changes or its approval is revoked, then a person approves the version | Nothing is missed. Every occurrence in between is claimed and blocked at its boundary, with `needs_review` or `not_approved` ([occurrences.md](occurrences.md#from-occurrence-to-run)) |
| A flow's pin stops holding, because a child it runs that needs approval was approved again, revoked or changed, then a person approves the flow again or re-acknowledges it | The same. Every occurrence in between is claimed and blocked at its boundary with `needs_review` and cause `child_changed`, and none of them runs later ([schedules.md](schedules.md#flows)). The missed-run policy applies as on any evaluated schedule: one the scheduler reaches too late is skipped with `missed` |
| A person approves a version that changes the entry | Nothing is missed. The new revision's first occurrence is its first due instant after the approval; the old revision has none after it |
| A person approves a version that adds the entry | Nothing before the approval is missed or recorded |
| A run fails | Nothing retries. The next occurrence runs on its own instant, and the failure is an attention item (`ARCHITECTURE.md` §9.5) |
| A run ends `interrupted_unknown` | The schedule pauses until a person inspects it, and what comes due meanwhile is recorded on resume as paused |

## Causes

A missed occurrence's cause labels why the scheduler saw it late. It comes from the clock readings of this evaluation and the previous one in the same process (decision 0001): the difference between the continuous clock and the uptime clock grows by the time spent asleep, and the difference between the wall clock and the continuous clock changes when the wall clock is set. The first rule that applies gives the cause:

| Cause | When |
|---|---|
| `runtime_not_running` | This is the first evaluation since the runtime started, or the Mac rebooted since the previous one |
| `clock_moved_forward` | The wall clock stepped forward by more than 2 seconds since the previous evaluation, and the due instant lies inside the step |
| `asleep` | The Mac slept for more than 2 seconds since the previous evaluation |
| `late` | None of the above |

A cause is information for the person, and nothing else reads it. It never changes what is settled.
