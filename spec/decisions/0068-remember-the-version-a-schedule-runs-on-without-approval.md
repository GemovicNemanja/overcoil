# 0068 — Remember the version a schedule runs on without approval

**Status:** Proposed
**Date:** 2026-12-23
**Supersedes:** —
**Superseded by:** —

## Context

[Decision 0062](0062-check-eligibility-at-dispatch.md) turns on the schedules of a version that needs no approval as soon as its file is there. Two rules then pull against each other. No edit, grant, wake or update may run an occurrence that came due before it. An unchanged schedule that kept qualifying keeps its missed-run policy, so one that runs its latest missed occurrence still does after the Mac was off.

For an approved schedule the signed chain tells the two apart: the admission names the version and when it was approved. A schedule without approval appends nothing, so after a restart the runtime can't tell a schedule that ran all along from one whose file changed while it was stopped.

## Decision

Keep the executable digest of the version a schedule last ran on without approval in the store, as `schedules.eligible_digest` ([schema.md](../storage/schema.md#facts-that-live-in-one-place)). A schedule continues only while that digest is the present version's and the version still qualifies. Anything else starts it again from now, and what was already due is recorded as blocked.

**State outside files.** The value is disposable. Losing it starts the schedule again from now, which costs at most one late run. It decides no grant: every occurrence is judged from the present file and the signed chain at its dispatch boundary. An alteration isn't detected, as for the cursor beside it. One that named the present version could only let an occurrence of a version that already qualifies run late, as its own missed-run policy allows.

## Alternatives

- **Start every such schedule again at each restart.** No new state. A routine that runs its latest missed occurrence would silently never do so after a night with the Mac off.
- **Append a signed record when a version starts qualifying.** It would fabricate a decision nobody made, and grow the chain with every edit.

## Consequences

A file changed and changed back while the runtime was stopped reads as unchanged, since its bytes are the ones the schedule ran on.
