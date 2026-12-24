# 0033 — Approve the children that need no approval with their flow

**Status:** Proposed
**Date:** 2026-12-07
**Supersedes:** 0013 and 0024 in part: that every child of a flow is approved on its own before the flow
**Superseded by:** 0069 in part: that a sub-flow is always approved on its own page first; 0070 in part: that an edit to a child approved with a flow sends the flow back to review

## Context

[Decision 0013](0013-run-composed-commands-as-runtime-internal-flows.md) pins each child's
admission generation in its flow's admission, so a flow can be approved only when every child
holds an approval in force that admits its file. [Decision
0024](0024-run-commands-as-an-engine-with-one-tap-per-change.md) then let a command that uses
nothing Overcoil adds run without approval, and such a command never gets a page in the decision
window. Together they leave a flow that names one such child unable to be approved at all: its
page says a command it runs isn't approved, and nothing anywhere approves that command. The
installed release showed it for a clean-up flow with a step that prunes worktrees, and for a
weekly observability flow with two steps that read and aggregate days.

The live alternatives:

- **Give such a child a page of its own.** The person would be asked about a command that needs
  no approval, which decision 0024 removed, once per child, before the flow.
- **Let a flow pin a child with no admission.** The child would run inside the flow without
  approval while the flow runs under its own, which mixes the two kinds of run inside one flow
  and leaves a pin that names no record for the gates to read.
- **Approve such children with the flow.** The flow's one tap approves each of them, as an
  admission of its own, and the flow pins it.

The owner chose the third on 2026-12-07.

## Decision

**The flow's tap approves the children that need no approval.** A child the flow names directly
that has no approval in force admitting its file, is a command rather than a sub-flow and needs no
approval as `needs_approval` reads it is approved with the flow. Each gets its own `admission` at
its next generation, recording its file's run setting with no profiles and no secret grants, and
the flow pins that generation (`spec/policy/flows.md`, children approved with the flow).

**One tap, all or nothing.** `decision.admit` gains `approve_children`, each child by its command
ID and the digests of its current file. The children's admissions are appended before the flow's
in one transaction, and the presence fingerprint covers them first, then the flow's, then the
flows it re-acknowledges, so the one Touch ID covers exactly the children the page listed at the
files it showed. A listed child whose file changed is `revision_conflict`; one that needs approval
of its own, or a sub-flow, is `not_approved`; failing saved examples are `examples_failing`, since
the flow's decision overrides no child's examples. `admission.forecast` lists the children in
`flow.approve_children` and derives their steps' grants as if their admissions were appended.

**Everything else is approved first, on its own page.** A child that reads a secret, names a
profile, has a schedule or a button, is marked destructive, fixes a protected location or was
declined still has its own page. A sub-flow too: its approval pins its own children and derives
its own grants, which only its own page shows, so approving it inside its parent's decision would
approve facts the person never saw. Its own page approves it with its own children.

**The page says which.** Each step whose child the tap approves reads "approved with this flow",
the footer counts them, and a flow that can't be approved names the first child that blocks it.

## Consequences

- An approved child is an approved command. Its own runs, requested by hand, by a client or by
  another flow, run under its admission with Overcoil's Full Disk Access, no longer disclaimed.
  That is the widening decision 0030 declined to offer for one command at a time; here the person
  takes it for the children a flow's page lists, with the flow's Touch ID.
- Revoking or changing the flow leaves the children's admissions as they are. A changed child's
  admission stops admitting its file, so its runs go back to running without approval, and the
  flows that pin it go back to review; approving such a flow again approves the changed child with
  it.
- A sub-flow that itself needs no approval has no page, so a flow naming one still can't be
  approved. That case is left to a later decision.
