# 0011 — Offer unchanged commands for re-approval after recovery

**Status:** Proposed
**Date:** 2026-10-01
**Supersedes:** —
**Superseded by:** —

## Context

Recovery from integrity lockdown withdraws every approval, whichever resolution the person picks
(`ARCHITECTURE.md` §4.6, `spec/policy/chain.md`). A re-trust carries the roots, clients, profiles, disables
and revocations into a new chain. It never carries an `admission`, `run_policy` or
`schedule_enablement`. Afterwards the person reviews every command one by one, with one Touch ID
for each that needs presence, and reconnects every schedule. For a library of a dozen approved
commands, that is a dozen reviews to get back to where they were.

The owner agreed on 2026-10-01 that, after recovery, unchanged commands can be re-approved
together with one Touch ID. The settings audit names the trap (open question 8). The only account
of what the person approved before is the replaced chain, and that chain was replaced because it
couldn't be trusted:

- A `record_altered` lockdown means some record's code failed.
- `chain_broken` means a record was inserted, removed or reordered.
- `head_behind` means the chain was rolled back or truncated.
- `key_missing` and `key_unreadable` mean nothing could be checked at all.

An "unchanged" judged naively against that chain would let whoever tampered with it choose what
the person bulk-approves.

Alternatives weighed:

- **Trust the replaced chain's latest admission per command.** Rejected: a forged or reordered
  record would seed the offer.
- **Offer only after `head_behind`, where every stored record verified.** Rejected as no safer.
  A rollback can hide a revocation exactly as a deleted record can, and it would make the feature
  unavailable for the causes most people meet.
- **Carry approvals over in the re-trust itself.** Rejected: that is what `chain.md` forbids, for
  the reasons above, and it would decide for the person before they saw anything.
- **Offer from records that verify, and make the person's new admission the only thing that
  authorizes.** Chosen.

## Decision

**A command's prior approval is an offer, computed from records that verify on their own**
(`spec/policy/chain.md`, unchanged commands after a re-trust). Records count only when they are
in the chain the current one replaced, pass the schema, and have codes that verify under the
chain key in force. Their order and links are not verified again.

A command has a prior approval only when all of these hold:

- **The recovery was a re-trust.** After a reset, or a re-trust that had to make a new key, no
  record verifies and nothing is offered.
- **Every stored record naming the command or its schedules verifies.** One that doesn't leaves
  the command with none. The runtime never falls back to an earlier record.
- **The approval was in force at the end of that chain.** Its latest admission isn't revoked
  there, and a later `run_policy` there decides the policy offered.
- **The current chain holds no admission for the command.**
- **The command's file is unchanged.** The catalogue lists exactly one present, valid,
  unarchived file with the approved digests, source and root, and the root is registered in the
  current chain.
- **Every profile is at the approved revision.**
- **Its examples didn't last fail.**

The app principal alone reads the offer as `prior_approval` on the command's object. It carries:

- the generation and when it was recorded;
- the policy, target and scope;
- the profiles and secret grants;
- the schedules it would reconnect: those under review with cause `chain_replaced`, whose latest
  enablement there was on, and whose saved inputs the scope covers.

**The person accepts it with `decision.admit` and its new `readmit` member**
(`spec/policy/decisions.md`, re-approving unchanged commands together). Each command in the
step:

- passes every ordinary admission rule;
- carries a prior approval (`readmission_refused`, `no_prior_approval`);
- repeats it exactly, with only schedules it lists (`readmission_refused`,
  `differs_from_prior_approval`). Anything different, narrower included, goes through a review of
  its own.

**Presence and records.** Presence is always required, and one assertion binds the whole step:
the fingerprint is taken over every payload in order. The transaction appends each command's own
`admission` and its enablements in the new chain, so each re-approval is a separate record that
can be revoked on its own.

**What the app must say.** The sheet lists every command with its policy, scope, profiles,
grants, schedules and the recorded date. Nothing on it is editable. Its standing note says three
things:

- Overcoil checked that each approval was written by Overcoil and that each file hasn't changed;
- it can't rule out that a later change was lost in what caused the lockdown;
- approving doesn't test, sandbox or verify the code.

`ARCHITECTURE.md` §4.6 and §4.7, the policy, protocol and storage specs, and the design deliverable say so
in the same pull request. The new manifests `spec/policy/fixtures/prior-approvals.json` and
`spec/policy/fixtures/readmissions.json` pin the rules.

## Consequences

- **A person recovering from lockdown gets back to work with one Touch ID** for the commands whose
  files didn't change. Everything else stays one review at a time.
- **No record of the replaced chain ever authorizes anything.** A forged record can't seed the
  offer: it doesn't verify. A command one of whose records fails gets no offer at all, so the
  tampered command is exactly the one the person reviews by hand.
- **The residual risk is a missing later record, and it is stated rather than hidden.** A
  revocation, narrower policy or pause made after the approval shown can be missing under
  `chain_broken` or `head_behind`. A record altered to name another command hides what it used to
  say about the first. In those cases the offer shows an older approval that verifies. The person
  sees each command with its policy and scope, and the sheet says the gap exists, so the
  re-approval is an informed new decision. The price is that "unchanged" means unchanged since a
  verified record, not since the person's last decision.
- **The offer repeats; it doesn't edit.** Exact repetition keeps the batch from becoming a general
  way to approve many commands at once with one Touch ID. It also means a person who wants a
  stricter policy has to review that command alone.
- **The shape bends to stay additive.** The batch is a member of `decision.admit` beside
  `decision` rather than an operation of its own. The first command keeps the result's existing
  members and the others are listed in `readmitted`. That keeps every merged reader working, at
  the cost of an asymmetry a dedicated operation wouldn't have.
- **`chain.md`'s "never verified again" now reads "never verified again as a chain".** The
  runtime reads replaced records for this one purpose, checking each on its own. A replaced chain
  still grants nothing.
