# 0022 — Let a step set its offers' lifetime within format version 2

**Status:** Proposed
**Date:** 2026-11-04
**Supersedes:** 0018, in part: every offer's lifetime of 24 hours
**Superseded by:** —

## Context

An offer stays open for 24 hours after it is made, on the flow's clock, and then expires
([decision 0018](0018-settle-an-offering-step-when-its-offer-is-made.md)). The lifetime is the
same for every offer, whatever made it.

That suits a daily clean-up, whose next run offers the same work again, but not a flow that
consumes what it offers. An hourly triage reads what is new since a mark it keeps, hands each
issue off, offers the ones over its caps, and stores the new mark in the same run. An issue whose
offer nobody takes within a day, a weekend for example, is never seen again. A weekly triage
wants its offers to last until its next run.

The lifetime belongs to the author's shape of the flow, so it belongs in the reviewed file: the
flow's approval then covers it, and the review shows it. Four ways were considered:

- **A new format version.** Version 3 would add the member, with a third frontmatter schema, a
  third canonical form and a third set of fixtures, and every reader would handle three shapes,
  all for one optional member of the flow block.
- **A member within version 2.** `spec/README.md` keeps a version only when every conforming
  reader of the earlier revision handles what the new one allows, and lets a closed set gain a
  value in place only when every reader ships in one bundle with the writer. A command file is
  written outside the bundle, and a runtime that predates the member reports it as
  `field_unknown` and refuses the file, so neither rule keeps the version.
- **A setting in the app.** The person would set a lifetime per flow or for every offer. It would
  sit outside the file and its approval, and it would be one more human decision for the approval
  channel to carry, for a fact the author knows when writing the flow.
- **A longer fixed lifetime.** Every offer would last 7 days. A daily clean-up would then stack a
  week of offers in Needs you, each bound to a scan that is days old.

## Decision

**A call step names how long each offer it makes stays open in `offer_seconds`,** an integer from
1 to 604,800 (7 days), within format version 2. Only a step that can make an offer takes it: one
with `person: offer`, or with `detach`, whose hand-off makes an offer over a cap. Anywhere else it
is `member_conflict`. A step that leaves it out makes offers that last 24 hours, as every offer
did before ([spec/format/flows.md](../format/flows.md#people-and-hand-offs)).

**It grows version 2 in place,** under a rule `spec/README.md` gains with this record: a format
may gain an optional member within a version when data that leaves it out keeps its meaning and
digests, and every reader that predates it refuses data that writes it rather than misread it.
These hold here:

- **Nothing written before it changes meaning.** A file without the member reads as it did. The
  flow block's canonical value is taken as written, with no default added, so no file's executable
  digest changes and no approval in force moves.
- **An older reader refuses, never misreads.** Only Overcoil's runtime reads a command file, and
  one that predates the member reports a file that writes it as `field_unknown` and never runs it.
  Nothing silently runs with a shorter lifetime than the author wrote.
- **Authors learn it from the runtime that reads it.** An agent learns the member from the
  guidance the runtime it writes for serves ([spec/mcp/guidance.md](../mcp/guidance.md)).
- **A version 3 would fail the same way.** A runtime that predates it refuses a version 3 file
  with `format_version_unsupported`, and an agent that rewrites the file for that runtime drops
  the member under either rule. Either way the person reviews the file the agent wrote.

**The runtime records each offer's end when it makes the offer,** as it already does, from the
lifetime of the step that made it, measured on the flow's clock. A step's preview reports the
lifetime an offer it makes would have (`run.preview`, `offer_seconds`), which protocol version 1
gains in place, since only the bundle's clients parse it, as decision 0016 and decision 0019
reason for their additions.

## Consequences

- **A flow can keep an item it consumes until a person can see it,** for up to a week. A weekly
  triage's offers can last until its next run.
- **The approval covers the lifetime.** Writing `offer_seconds`, even at 86,400, changes the
  flow's executable digest and sends it back to review, as any written default in a flow block
  does.
- **A file that writes the member doesn't run on a runtime that predates it.** The owner's
  installed release refuses such a file with `field_unknown` until a release carries the member.
- **Nothing stored changes.** An offer row already records its end as clock readings, so no
  migration runs and an offer made before this keeps its 24 hours.
- **Seven days is the longest an offer stays open:** long enough for a weekly flow's offers to
  last until its next run, and the same 7 days for which a detached step's key stays held after a
  hand-off. Longer offers would sit in Needs you bound to inputs a week or more old.
- **The design deliverables still give every offer 24 hours.** The note under Offered to you and
  the schedule detail's line about an offered step say 24 hours or a day, which is the default's
  lifetime, and the app's notes follow them word for word.
- **Spec changes in the same pull request:** `ARCHITECTURE.md` §3.10, §4.9 and the limits table;
  the versioning rules in `spec/README.md`;
  `spec/format/flows.md`, `flow.schema.json`, the format README and the flow guidance and
  patterns; `spec/policy/flows.md`, its guidance, README and `person-steps.json`;
  `spec/protocol/operations.md`, `operations.schema.json`, `flows.json` and `detached.json`; and
  `spec/storage/transactions.md`.
