# 0020 — Carry a re-acknowledgment up to the flows that pin a flow

**Status:** Proposed
**Date:** 2026-10-15
**Supersedes:** —
**Superseded by:** —

## Context

Decision 0013 has a flow's admission pin each child's executable digest and admission generation,
so a child's new generation sends every flow that pins it back to review. To keep a fix to a child
from costing one review per flow, the decision that approves the child can re-acknowledge the
flows that pin it, under one human-presence assertion, when nothing that matters for trust changed
in the child (`spec/policy/flows.md`, re-acknowledging the flows).

A re-acknowledgment is itself a new admission generation of the flow it re-acknowledges. When that
flow is a sub-flow, every flow that pins it goes back to review in turn. The rules as merged let a
decision re-acknowledge only flows that pin the command it approves, so the re-acknowledge sheet
told the person "Then N more flows need your review", and each of those needed a full review of
its own, though nothing in it had changed but the generation of a sub-flow whose own change had
just been judged unimportant for trust.

Flows nest: composition admits a flow of depth up to 3 and no cycle
(`spec/format/composition.md`, sub-flows). A fix to a command used through two levels of
sub-flows cost the person the fix's review, one re-acknowledgment, and then a full review of each
flow above, each with its own Touch ID.

Three answers were weighed:

- **Keep re-acknowledgment to one level.** Simple to state and to show, but it turns every fix
  below a nested flow into full reviews that change nothing, which teaches the person to approve
  without reading. Rejected.
- **Re-acknowledge the flows above automatically.** The runtime would move every pin above a
  re-acknowledged flow without the person naming it. Rejected: a flow would get a new admission
  the person never saw, and every admission is a decision a person made in the app
  (`ARCHITECTURE.md` §4.5).
- **Let the same decision name them.** Chosen.

What one approval covers is a security boundary (`ARCHITECTURE.md` §4.5 to §4.7), so widening it needs a
record.

## Decision

**A decision that re-acknowledges a flow may also re-acknowledge the flows that pin it, and those
that pin them, in the same decision and under the same assertion.**

- **Named, never implied.** `reacknowledge` names each flow, and may name a flow that pins a flow
  named before it as well as the flows that pin the approved command. The app shows each one with
  its verdict before and after, ticked, and the person can untick any.
- **The same four conditions.** Each flow is judged as any re-acknowledgment is: otherwise in
  force, no trust-relevant fact changed, what it passes granted as before, and its verdict
  unchanged, judged between each command whose pin it moves as it pinned it and as the decision
  approves or re-acknowledges it. A re-acknowledged flow keeps its file, its approval and its
  verdict, so for the flows above it the change is its generation alone.
- **One re-acknowledgment per flow.** A flow that pins several commands the decision gives a new
  generation is re-acknowledged once, moving every one of those pins, and is named after every
  flow it pins that the decision re-acknowledges. A flow named before one of them is refused,
  since its pin would name a superseded generation.
- **Never the flow being approved.** In a flow's approval, a widening's re-acknowledgments carry to
  any flow but the one being approved, which the person approves in full in the same decision;
  that flow's pin of a flow they re-acknowledge names the generation the decision appends.
- **All or nothing.** A flow that fails a condition refuses the whole decision, as before, so no
  decision leaves part of a chain carried and part stale.
- **Presence as before.** Every decision that re-acknowledges a flow needs presence, and one
  assertion covers everything it appends.

## Consequences

- **A fix costs one review however deep its flows nest.** The person reads the command's change
  once and carries every flow above it with one Touch ID, each shown with its verdict.
- **One approval covers more.** One assertion can now append admissions for flows the approved
  command doesn't appear in directly. The decision fingerprint covers every payload, the sheet
  lists every flow, and nothing about a flow is approved that its own review didn't show, but the
  person reads a longer list before one Touch ID.
- **Order is the client's to get right.** `reacknowledge` must list a flow after the flows it pins;
  the app builds the list from the forecast, and a wrong order is refused rather than reordered.
- **The forecast must reach up the chain.** The app can offer a flow above a sub-flow only when the
  runtime forecasts whether it can be carried, so the approval forecast has to cover the flows
  above every flow it forecasts as carried.
- **Specs changed in the same pull request:** `spec/policy/flows.md` (re-acknowledging the flows),
  `spec/policy/decisions.md` (approving a flow, rule 5, and re-acknowledging flows),
  `spec/policy/decisions.schema.json` (`reacknowledge`), `spec/policy/errors.json`
  (`reacknowledgment_refused`), `spec/policy/fixtures/reacknowledgments.json` with its README row,
  and `spec/design/flow-screens.md` (the re-acknowledge sheet). `ARCHITECTURE.md` §4.9 already lets the
  child's approval re-acknowledge the flows that use it and needs no change.
