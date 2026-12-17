# 0010 — Grant a schedule's saved inputs and enable it in one decision

**Status:** Proposed
**Date:** 2026-10-01
**Supersedes:** —
**Superseded by:** 0024, in part: how a schedule's saved inputs come to run unprompted

## Context

A schedule runs only under `allow_scoped`, because a scheduled run gets no confirmation
(`ARCHITECTURE.md` §6, `spec/scheduling/occurrences.md`). Most commands are approved with `confirm`, the
policy the app proposes for every `risk` but `destructive` (`spec/policy/policies.json`). Turning a
proposed schedule on therefore takes two human-presence decisions on two screens:

1. a review that approves the command again with `allow_scoped`;
2. the enabling of the schedule.

The app can only send an `any_valid` scope, so the first decision grants more than the schedule
needs. And nothing tells the person, before they act, why Enable is refused.

The owner agreed on 2026-10-01 that one sheet and one Touch ID should do both. The sheet grants
`allow_scoped` with an `exact` scope over the schedule's saved inputs, and turns the schedule on.
Three shapes were weighed:

- **A presence-carrying `run_policy` that widens inside the current generation.** It would leave
  the command's other schedules connected. But it reverses the rule that a `run_policy` record only
  narrows (`spec/policy/admission.md`, `spec/policy/records.json`). That rule is what lets the chain
  say "a widening is always a new generation". A widening inside a generation would also leave
  pending confirmations and scope uses valid across a change of what runs unprompted.
- **`decision.admit` that also enables proposed schedules.** The app would rebuild and re-send the
  whole admission in force: profiles, grants, target and root. It has no read for that today.
  Nothing would stop the re-sent admission from differing from the one the person approved, while
  the sheet shows only two things.
- **An enable that also allows the saved inputs.** The runtime derives the new admission from the
  one in force and changes only the policy and the scope.

A second question was what happens when a command has two schedules with different saved inputs.
An `exact` scope holds one set of inputs (`spec/policy/invocation.schema.json`), and no policy
format supports several. Replacing the scope for a second schedule would leave the first one's runs
uncovered. Falling back to `any_valid` would grant every valid input while the sheet says "these
inputs only".

## Decision

**`decision.schedule` `enable` gains `allow_saved_inputs`.** When it is true, the decision is an
admission and an enablement under one assertion
(`spec/policy/decisions.md`, allowing the saved inputs):

- **Only from `proposed`,** against the approval in force.
- **Only when the policy in force isn't `allow_scoped`** (`allow_scoped_in_force` otherwise).
- **Only when `risk` is `low`** (`risk_forbids_allow_scoped` otherwise). A command whose `risk` is
  `confirm` or `destructive` can never be scheduled.
- **Only when the admission gate would pass for the current file** (`not_approved` with the gate's
  reason otherwise).
- **Only when its examples didn't last fail** (`examples_failing` otherwise). An override belongs
  to a review.

**What it appends,** in one transaction, consuming one challenge:

- an `admission` at the next generation, copying every member of the admission in force except
  `generation`, `policy` (`allow_scoped`), `target` (null), `scope` (`exact` over the saved inputs
  with declared defaults materialized) and `examples` (recorded as now, with no override);
- the schedule's `schedule_enablement` naming the new generation;
- one `schedule_enablement` for each other schedule whose current enablement names the superseded
  generation with `enabled` true, so none is silently left under review. Each must be covered by the
  new scope; one that isn't refuses the whole decision with `scope_does_not_cover`.

**Presence.** The challenge answers with the admission as `payload` and the enablements in
`reconnections`. The fingerprint is taken over the array, as for an admission that reconnects
schedules (`spec/policy/presence.md`).

**Several input sets: refuse and say why.** Once a command is `allow_scoped`, a second schedule is
enabled as any schedule, and an `exact` scope over other inputs refuses it with
`scope_does_not_cover`. The app says that one approval allows one set of saved inputs, and offers the
two honest ways on:

- have the agent propose the schedule with the same inputs;
- approve the command again for every valid input, in a review.

Schedules that are proposed, paused by the person or under review keep their state.

**No new record kind, no `run_policy` widening, no new operation.** `ARCHITECTURE.md` §6, the policy,
presence, scheduling and storage specs, and the design deliverable say so in the same pull request.
The new manifest `spec/scheduling/fixtures/allow-and-enable.json` pins the rules.

## Consequences

- **The person makes one decision that states everything it grants.** The runtime, not the app,
  guarantees that the new generation differs from the approval in force only in policy and scope.
  So the sheet's two items are the whole decision.
- **`run_policy` stays narrowing-only,** and every widening remains a new generation with presence.
  The cost: the new generation supersedes the old one, which invalidates the command's pending
  confirmations and puts under review any schedule the decision doesn't carry. The carry rule and
  its refusal keep the second effect from happening silently.
- **A person who wants two schedules with different inputs has to choose `any_valid` in a review.**
  That widening is explicit and visible, rather than a scope that silently grows. A multi-set
  `exact` scope would remove the step, but it would change a signed format. It is not done here.
- **There is no one-step undo.** Withdrawing means pausing or removing the schedule, and revoking or
  re-approving the command. None of these restores the superseded generation, since superseded
  generations never authorize again (`spec/policy/admission.md`).
- **The app needs no new read** for this decision: the challenge returns the payloads the sheet
  shows. The Schedules screen can only say up front whether a schedule's inputs are covered once it
  knows the scope in force. That read is a separate contract change.
