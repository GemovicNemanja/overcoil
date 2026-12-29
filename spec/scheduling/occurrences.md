# Occurrences

An occurrence is one instant at which a schedule revision is due. The scheduler's job is to settle every occurrence exactly once, run the ones that may run, and account for the rest, whatever timers, sleep, clock changes, restarts and crashes do around it (`ARCHITECTURE.md` §6). [Decision 0001](../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md) chose the mechanism; this document states the contract the code is checked against. [schedule.schema.json](schedule.schema.json) defines the occurrence record, and [reasons.json](reasons.json) is the registry of outcomes, reasons and causes.

## Time rules

A due instant is a UTC instant derived from the schedule's timing by the rules of its own time zone. It is a fact about the schedule, not about any timer: a timer decides when the scheduler evaluates, never what is due.

- **Calendar times resolve in the schedule's zone.** The Mac's zone, and any change to it, plays no part.
- **A local time that does not exist**, because the zone's clocks jumped over it, has no occurrence and no record. A daily 02:30 in a zone that moves from 02:00 to 03:00 has no occurrence that day.
- **A local time that happens twice**, because the zone's clocks went back over it, is due once, at the earlier instant.
- **An interval counts elapsed seconds** from its anchor, so its instants stay evenly spaced on the timeline whatever local clocks do.
- **The tz database in force at evaluation decides.** Due instants are derived when the scheduler evaluates, never precomputed and stored, so a rule change in the tz database changes future occurrences and nothing settled.

The fixtures in `fixtures/occurrences.json` state these rules as data: every due instant, nonexistent local time and fold in each case's window, for gaps and folds of one hour and of thirty minutes, transitions at midnight, a skipped calendar date, a zone without daylight saving time, weekly schedules across a transition, one-time schedules in a gap and in a fold, an interval across a transition, and rules beyond the transitions a 32-bit zone file lists.

## Identity

- **An occurrence is identified by the schedule ID, the schedule revision and the due instant**, and that identity is settled at most once. Two evaluations, two timer fires, a restart or a clock set back never give the same identity a second run, a second skip or a second block.
- **Every schedule keeps a cursor**: an instant such that every due instant of the current revision at or before it is settled or was never eligible. The cursor only moves forward, it moves in the same transaction as the settlement it covers, and history retention never removes it. When a schedule is turned on or revised by admission or by independent eligibility, or resumed, the cursor is set to that decision's instant, so what came due before it is never eligible.
- **A revision's occurrences begin after the edit that created it.** The old revision's identities stay settled as they were, and no identity of the old revision is due after the edit.

## Evaluation

The scheduler evaluates when it starts, when a timer fires, when the clock or the time zone changes, when the Mac wakes, and after every schedule decision. An evaluation while the Mac is in a dark wake, awake for macOS's own work without its display, settles nothing: the scheduler counts it as sleep and looks again within the grace period ([missed-runs.md](missed-runs.md#events)). An evaluation reads the wall clock once and, for each schedule in a state the registry marks evaluated ([states.json](states.json)), settles the due instants of the current revision after the cursor and at or before that reading:

1. **All but the latest are missed**, and are recorded as one skipped group with reason `missed` ([missed-runs.md](missed-runs.md)).
2. **The latest is claimed** when it is on time, or when the missed-run policy allows its lateness. Otherwise it joins the group.

Before it settles anything, the evaluation compares each schedule with the present file of a command that qualifies without approval ([schedules.md](schedules.md#schedules-in-the-command-file)). When the version, or what lets it run, changed since the schedule last ran on it, what is due at this reading is settled first and never run: all but the latest as above, and the latest `blocked` at the claim with `needs_review` and cause `eligibility_changed`, with no run. Only then does the change take effect, from this reading on.

Then the scheduler dispatches queued runs as slots allow and arms its next wait. An evaluation with nothing due writes nothing, so repeated timer fires at the same instant are harmless. Decision 0001 fixes how the scheduler waits without polling: a continuous-time timer for the next due instant, capped at one hour, plus the system's clock and time zone notifications, any of which triggers a full evaluation. [Decision 0041](../decisions/0041-count-a-dark-wake-as-sleep.md) adds the system's power state notification, which ends the wait when a dark wake becomes a full wake.

## From occurrence to run

A scheduled occurrence becomes a run through the same steps and gates as a run anyone requests ([dispatch.md](../policy/dispatch.md), [gates.md](../policy/gates.md)). Nothing about a schedule bypasses admission, and nothing spawns before the dispatch decision commits.

**The claim** is one write transaction, and it is where the occurrence gets its identity and its run gets a record before any effect (`ARCHITECTURE.md` §5.5):

1. The scheduler prepares the invocation from the schedule's saved inputs and the command's current source, the way `run.request` does. A binding failure blocks the occurrence with that input code (`missing_input`, `unknown_input` or `invalid_input`) and creates no run, and so does a command no present file holds, with `command_unavailable` (one whose file is gone is skipped with it before any claim, [schedules.md](schedules.md#pausing-resuming-and-removing)), and a command whose present file declares `lifetime: service`, with `service_only` ([schedules.md](schedules.md#services)). As for `run.request`, availability is checked first, then the service, then the inputs.
2. Under `skip_quietly`, when a run of the command is ahead of the occurrence, it skips the occurrence with reason `overlap` and creates no run ([below](#overlap)). Otherwise it inserts the occurrence and a run request whose `requested_by.kind` is `schedule`, in state `queued`. A scheduled run needs no confirmation: enabling required `allow_scoped`, and the invocation gate checks the scope at the boundary. When the queue has no room, the occurrence is blocked with `queue_full` and the run is recorded `rejected` with that code, the same record a client's request gets.
3. It advances the cursor to the due instant.

**The dispatch boundary** is the policy area's dispatch transaction. Inside it, before the gates, the scheduler checks its own facts, and a failure cancels the run with `before_dispatch` true and blocks the occurrence with the reason named:

| Fact | Reason when it fails |
|---|---|
| The schedule still exists | `removed` |
| The run's revision is the schedule's current revision | `revised` |
| The schedule is not `paused` | `paused`, with the schedule's cause |
| An admitted schedule’s present file is the version the approval admits, while that approval stands | `needs_review`, with cause `file_changed` |
| The captured basis still holds and every required script classification is current | `needs_review` with `eligibility_changed` or `script_review` |
| A schedule kept from before schedules moved into the files has an enablement naming the current admission generation, while that generation admits the present file | `needs_review`, with cause `admission_superseded` |
| While the approval in force stands and admits the present file, every pin a flow's approval records holds ([flows.md](../policy/flows.md#when-a-pin-holds)) | `needs_review`, with cause `child_changed` |
| The run's lateness is still within what the missed-run policy allows ([missed-runs.md](missed-runs.md#lateness-is-re-checked-at-the-boundary)) | `missed`, with the cause of its lateness |
| Under `skip_quietly`, no run of the command is ahead of this one ([below](#overlap)) | `overlap` |

Then every gate and boundary check runs in the registry's order ([gates.json](../policy/gates.json)). A refusal leaves the run `rejected` with its code, and the occurrence blocked with that code as its reason. Two gates read differently for a schedule than for a person. The caller gate holds unless the schedule's latest enablement pauses it or names another command; when it does not hold, the run is cancelled rather than rejected ([gates.md](../policy/gates.md#order-and-outcome)), and the occurrence is blocked with reason `needs_review`. The invocation gate holds when the scope in force covers the bound inputs or a run without approval qualifies automatically with those exact inputs, since no confirmation exists. When everything holds, the transaction marks the run `starting` and the occurrence `dispatched`, and only after it commits does anything spawn. The occurrence's record does not change again; the run record carries the process and task outcomes, including a granted secret that did not resolve after the commit ([dispatch.md](../policy/dispatch.md#the-dispatch-transaction)).

**On restart** the runtime replays nothing ([dispatch.md](../policy/dispatch.md#recovery-from-an-interrupted-dispatch)). In the same recovery transaction, a scheduled run found `queued` is cancelled and its occurrence blocked with reason `runtime_restarted`, and a run found `starting` or `running` becomes `interrupted_unknown` and pauses its schedule with cause `interrupted_run`. The evaluation that follows settles what came due while the runtime was down.

## Overlap

An occurrence **overlaps** when a run of the schedule's command is ahead of it, as the conflict check reads it ([gates.json](../policy/gates.json)): another run of the command past its boundary, or waiting and recorded before it, while the command doesn't allow parallel runs. A flow's run is ahead of the next occurrence for as long as it runs, parked included, so an hourly flow that takes longer than an hour overlaps its next occurrence. The schedule's `overlap` choice decides what that costs ([schedules.md](schedules.md#what-a-schedule-states)):

| `overlap` | At the claim | At the boundary |
|---|---|---|
| `block`, the default | Claimed as any occurrence | The conflict check refuses the run with `already_running`, and the occurrence is blocked with that reason |
| `skip_quietly` | Skipped with reason `overlap`, with no run, grouped with the skips before it like any skipped occurrences | The scheduler's own check cancels the run before the gates, and the occurrence is blocked with reason `overlap` |

**Quiet means no attention.** An occurrence skipped or blocked with `overlap` is recorded like any other, and raises no attention item and no notification: it is neither a failure nor a refusal the person must look at (`ARCHITECTURE.md` §6, §9.5). Under `block`, a refused occurrence is a refusal like any other, and its schedule's command raises its failures item.

## Records

Every occurrence that was ever eligible ends in exactly one record, shaped by [schedule.schema.json](schedule.schema.json) and read through `schedule.show` and `history.list`.

- **Dispatched** occurrences and **blocked** ones are recorded one by one, each with its run when the claim created one. Between the claim and its run's boundary an occurrence is `queued`: `history.list` shows it so, and `schedule.show` leaves it out until it is settled, since the occurrence object has no outcome for it.
- **Skipped** occurrences are grouped: consecutive due instants of one revision, settled together with the same reason and cause, form one record with the first and last due instant and the count. There is no record per skipped instant, however long the gap. The record for a pause is written by the decision that ends it, and covers the due instants between the pause and the resume.
- **A reason is one of two things**: a reason this area owns, listed in [reasons.json](reasons.json) with the outcomes and causes it may carry, or the rejection code of the occurrence's run. Repeated blocked reasons are grouped where they are shown, never in the record (`ARCHITECTURE.md` §6, §9.5).
- **Retention.** Occurrence records are history and follow the run retention rules of the storage area (`ARCHITECTURE.md` §8.5). The cursor is not history: it is kept separately and never pruned, so a pruned occurrence whose due instant the wall clock passes again is still settled.

## What the scheduler never does

- It never replays a backlog: at most one run per schedule per evaluation, and nothing runs for an instant that was settled.
- It never spawns before the dispatch commit, and never dispatches in lockdown.
- It never retries a failed run; a failure is recorded and, when the outcome is unknown, the schedule pauses. A flow's own steps retry only as its file declares ([schedules.md](schedules.md#flows)).
- It never labels a run safe, verified or on time because it dispatched: the run's outcome is the run record's, and a dispatched occurrence says only that the decision committed.
