# 0018 — Settle an offering step when its offer is made

**Status:** Proposed
**Date:** 2026-10-14
**Supersedes:** 0013 and 0017, in part: what a flow does while its offers are open
**Superseded by:** 0022, in part: every offer's lifetime of 24 hours

## Context

Decision 0013 runs composed commands as flows, and puts a person in front of a step's child with
`person: wait`, `offer` or `skip`. An offer records the step, its child and its bound inputs, and
authorizes nothing: taking it in the app is an ordinary run request with a fresh preparation and
the child's own confirmation. Decision 0013 chose offers over waiting steps for scheduled flows,
because a scheduled flow parked on a person holds its command's place for up to a day and blocks
the next occurrence.

Two sentences of the merged records treat an offer as something a flow waits on:

- Decision 0013: "Polls and offers hold no process, and a flow parked on them resumes after a
  restart".
- Decision 0017, in its Context and its point 4: a flow "parked on a poll, a waiting step or an
  offer" resumes after a restart.

`ARCHITECTURE.md` §5.5 said the same, and `spec/format/flows.md` listed "an offer was never taken" among
the reasons a later step's input isn't available, which reads as if a taken offer gave the step
that made it its outputs.

Writing the policy contract for flows (`spec/policy/flows.md`) needed one answer for what an open
offer does to its flow. Two were weighed.

- **The flow waits on its offers.** The step that made an offer stays open, the flow stays live
  until each offer is taken, dismissed or expires, and a taken offer's run settles the step.
  Rejected:
  - an offer lives 24 hours, so a scheduled flow whose last step is an offer holds its command's
    place, and blocks its next occurrence, for up to a day: the cost decision 0013 rejected
    waiting steps in scheduled flows for;
  - taking an offer is an ordinary run under the child's own approval, never under the flow's
    pin or step grant, so it can't also be a step run of the flow without the flow's approval
    covering a run its gates never judged;
  - the flow's deadline, at most 86,400 s, would have to end an offer early or be ignored for it.
- **The offer settles its step.** Chosen.

## Decision

**An offer settles the step that made it, at once.** A step with `person: offer`, and a detached
hand-off over its caps, records the offer and settles; nothing waits on it.

- **A flow whose remaining work is only offers ends.** No flow is ever parked on an offer, so the
  flows a restart resumes are the ones parked on a poll or a waiting step, or with nothing past
  the dispatch boundary (decision 0017, point 4).
- **An offer outlives its flow.** It keeps its own lifetime of 24 hours, ends sooner when its
  child changes, and survives a restart, sleep and the end of its flow, its deadline included,
  as decision 0017's points 4, 6 and 7 already keep it.
- **An offering step has no outputs.** A taken offer is a run of the child of its own and reports
  nothing to the flow, so a step that reads the offering step's outputs is skipped with
  `input_unavailable`, and a step that only follows it runs.

Every other part of decisions 0013 and 0017 stands.

## Consequences

- **A scheduled flow never holds its place for an offer.** The next occurrence of a flow that
  offers its destructive step can start while the offer is open, which is what decision 0013
  wanted offers for.
- **A flow can't continue on what a person decided about an offer.** Work that must follow the
  person's choice inside the flow needs a waiting step, so the flow is started by hand, or an
  offered child that is itself a flow doing that work.
- **How a taken offer relates to the flow's run** in history and results is the `results` and
  `protocol` areas' to say, since the run it starts is not a step run.
- **Specs changed in the same pull request:** `ARCHITECTURE.md` §5.5, `spec/policy/flows.md` (Offers),
  `spec/policy/dispatch.md` (the flow recovery rows) and `spec/format/flows.md` (When an input
  isn't available).
