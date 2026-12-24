# 0070 — Keep a flow's approval when a low-risk command it runs changes

**Status:** Proposed
**Date:** 2026-12-23
**Supersedes:** 0013 in part: that every changed child sends its flows back to review; 0033 in part: that an edit to a child approved with a flow sends the flow back to review; 0069 in part: that an edit to anything the tap approved sends the outer flow back to review
**Superseded by:** —

## Context

A flow that needs approval pins each child's executable digest and admission generation ([decision 0013](0013-run-composed-commands-as-runtime-internal-flows.md)). An edit to any child broke its pin, so the flow stopped running, on demand and on its schedule, until the person approved it again. That was the cost of one rule when every command needed approval.

Since [decision 0062](0062-check-eligibility-at-dispatch.md) a low-risk command runs without approval after every edit, whatever it uses. On its own, and inside a low-risk flow, an edited low-risk command runs at once. Inside a high-risk flow the same edit stopped the whole flow and asked for Touch ID. The person was asked about a change the rules say needs nobody.

[Decision 0069](0069-approve-a-low-risk-sub-flow-with-its-flow.md) rejected a child with no pin because it needs a second rule in the boundary, the review state, re-acknowledgment and the unattended verdict. That cost is real and is taken on here, since it buys what an admission of the child can't: an edit nobody has to answer.

## Decision

The owner chose on 2026-12-23 that editing a low-risk command a high-risk flow uses doesn't send the flow back for approval. An edit to the flow's own file still does, and so does a change to a command in it that needs approval.

**A pin holds in two ways** ([flows.md](../policy/flows.md#when-a-pin-holds)). It matches the child as the person approved it, or, in a flow that needs approval itself, the changed child needs none as its file is now. The second way uses the predicate that already decides a child of a flow without approval. A child that turned high-risk, was declined or disabled, is missing or invalid, or that a stricter setting covers breaks the pin.

**Such a child runs without approval.** Its steps use the captured source, its own file's run setting and the access that file names. They have no step grant and never run under an admission of the child. A high-risk command below a changed sub-flow needs its own approval in force.

**The records keep their format.** The admission pins every child as before. The flow's dispatch record lists the pins that matched, and its eligibility evidence names the children that ran without approval. That evidence is what later steps, offers and stops read, so a running flow never changes what a child rests on. A new approval, a revocation or a disable of such a child stops the flow, as it does for a pinned one.

**The requester still counts.** An agent host without the person's grant to run commands without approval can't start such a flow, or it could edit a command and run it inside one the person approved.

**A low-risk flow is unchanged.** It leaves its approval behind and runs without one.

## Alternatives

- **Approve the edited child automatically.** The runtime would append an admission nobody made. An admission says a person approved that version.
- **Drop the pin of a low-risk child from the admission.** The flow's record would no longer say what the person saw, the format would change, and a child that later turned high-risk would have nothing to break.
- **Carry the flow over by the re-acknowledgment conditions.** They ask whether trust-relevant facts changed, which an edit that adds a secret does, and they need a person's decision to act on.

## Consequences

- Whoever can write to the command folder can change what a low-risk step of an approved high-risk flow does, and it runs with the flow, on its schedule too, with nobody asked. They could already do that to any low-risk command on its own. New is that the change runs in the flow's place and time, with the inputs the flow passes, and that its outputs reach the flow's later steps, a high-risk one's inputs included where the approved flow binds them.
- An edit can take Touch ID away from a low-risk step that asked for it, or add a high-risk command the person approved on its own to a low-risk sub-flow.
- An edited step starts disclaimed unless its file calls for Full Disk Access. A step that reached a protected folder only through an input the flow passes is refused after the edit, until the file names the folder. The flow doesn't go to review for it: the step fails.
- An edited child that asks for Touch ID leaves a scheduled flow approved and its occurrences refused with `not_unattended`, as any verdict that fails after approval does.
- The person can have every such edit ask: `approval.needed_when.access` for low-risk work that uses secrets, profiles or protected folders, and `approval.needed_when.always` for everything.
- Every reader of a pin needs what decides a run without approval beside the chain. One that can't read it treats the pin as broken.
