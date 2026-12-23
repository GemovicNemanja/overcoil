# 0036 — Edit a schedule's timing in the app, approving the written version with one Touch ID

**Status:** Proposed
**Date:** 2026-12-09
**Supersedes:** 0024 in part: that there is no decision of the person's own to edit a schedule, and that only an agent writes a schedule's entry
**Superseded by:** 0062 in part, ordinary timing edits

## Context

[Decision 0024](0024-run-commands-as-an-engine-with-one-tap-per-change.md) moved schedules into
the command file. A schedule is an entry of the file's `schedule`, inside the executable digest,
so changing one is a new version and the version's one Touch ID turns it on. 0024 left the person
no way to change a schedule in the app: to move a daily run from 09:00 to 10:00, the person asks
their agent to edit the file, then approves the new version in the decision window. The owner
asked for a Schedules window in which the person changes a schedule's timing directly, the repeat
kind and its days, times, interval or date, and saves it with one Touch ID.

Three questions decide how:

- **Is a second tap needed?** (a) The window writes the file and the changed version waits in
  the decision window for its own tap, so every edit takes two steps and the person approves what
  they just chose. (b) The window's Touch ID approves the file as the edit leaves it.
  [Decision 0027](0027-place-what-the-main-window-held.md) made the same choice for the Commands
  window's switches, and its reason applies here: (b) is the version's tap only when nothing else
  in the file is unapproved, since a Touch ID given for a timing beside an agent's unreviewed
  edit would approve the edit unseen.
- **Who writes the file?** (a) The app writes the bytes and asks the runtime to approve them. (b)
  The runtime writes them on the person's decision.
- **What happens to the flows that pin the command?** A new timing is a new executable digest, so
  the command's admission moves to a new generation, which sends every flow that pins it back to
  review (`spec/policy/flows.md`, re-acknowledgment).

## Decision

**A new approval-channel operation, `decision.set_schedule_timing`.** It names the command, the
schedule, the timing its entry should hold, the full-file revision the window read and,
optionally, the flows it re-acknowledges, and it always carries a presence assertion. The
runtime rewrites that entry's `timing` member in the file as a managed write that changes no
other byte, and in the same decision appends the admission of the written file: the approval in
force repeated at the next generation, with the written file's revision, digests, buttons and
examples basis. The append revises the schedule as any version's approval does: the same ID, the
next revision, a paused schedule still paused, and occurrences from the new timing.
`spec/policy/decisions.md` states its checks in order.

**One Touch ID, only over a file the approval in force covers (b).** The decision is refused,
with nothing written, unless the command's approval in force covers its current file, as a
switch's is judged, a flow's every pin included (`file_changed`). Its admission must also be the
one an approval of the written file would record: an approval whose policy, scope or target isn't
what the file's run setting records, as one recorded under the earlier run policies can be, or
one a `run_policy` record narrows, is refused with a new reason, `approval_differs`, and the
version's own review decides it. Saved examples that failed on the written file refuse it with
`examples_failing`, and every rule an approval applies to a file's schedules applies to the
written one, so a `touch_id` command is `policy_not_allow_scoped`, as at the version's tap. The
challenge's payload is the admission, whose full-file revision and executable digest bind the
exact bytes the edit writes.

**The runtime writes the file (b).** `ARCHITECTURE.md` §2.1 and `ENGINEERING.md` §4.2 give one runtime
execution and durable state, and the app has no writable roots (`spec/protocol/principals.md`).
The runtime already serializes every managed write, checks the root's containment and the
expected revision, records the revision with its writer and refreshes the catalogue; a write from
the app would need each of these again in a second process. The app sends the timing, never
bytes.

**Flows are re-acknowledged as `decision.admit` re-acknowledges them.** The decision names the
flows to carry in `reacknowledge`, each checked by the rules of `decision.admit` and refused
whole with `reacknowledgment_refused` when it can't be carried; every other flow that pins the
command goes back to review. A schedule's timing is no trust-relevant fact of a child, so a new
timing alone never keeps a flow that pins the command from being carried, and the window can
offer the flows beside the timing as the decision window does. The one assertion covers the admission and
each flow's, in the order appended.

**Only the timing.** Saved inputs, the missed-run policy, overlap, adding, reordering and
removing entries stay the agent's edits and the version's tap. The timing is what a person
changes most often and what the schedule schema can state completely in a form.

### Against decision 0024 and `ENGINEERING.md` §4 principle 1

- **One tap per change holds.** The edit is a change, and it takes exactly one Touch ID, which
  approves exactly the version it writes. Nothing runs from the new timing before that tap, and
  the approval it appends is a version's approval with the run setting the file records. What
  0024 rules out, a schedule decided apart from its command's approval, is still ruled out: the
  admission is the schedule's enablement here too.
- **It is the person's own decision, in the app.** The operation is served only on the approval
  endpoint, listed in `HUMAN_DECISIONS` and `APPROVAL_ONLY`, so the protocol endpoint refuses it
  with `approval_channel_required`; the CLI and MCP gain no path to it, no flag and no request for
  it. An agent changes a timing as before, by writing the file, and that version waits for its
  tap.
- **It widens nothing the person hasn't approved.** The admission copies the approval in force,
  its profiles and secret grants included, and is refused when that approval doesn't cover the
  file as it was, so no unreviewed edit and no policy the file doesn't record rides on it.

## Consequences

- `spec/policy/decisions.md`, `decisions.schema.json`, `approval.md`, `presence.md`,
  `spec/scheduling/schedules.md`, `spec/scheduling/errors.json`, `spec/storage/transactions.md`
  and `spec/protocol/principals.md` gain the operation, its challenge member, its transaction and
  `approval_differs`. `spec/format/fixtures/timing-edits.json` pins the bytes the edit writes.
- The `format` crate gains `set_schedule_timing`, the protocol its constant and types, the runtime
  the operation, and the app's approval client its call and `Decision::SetScheduleTiming`. The
  Schedules window and its edit panel are the shell's.
- A timing change made in the app shows in the file the agent reads next, written in the file's
  own style: a block mapping stays a block mapping at its indentation, a flow mapping stays one,
  and a comment inside the old timing goes with it.
- An approval carried over from the run policies, or narrowed by a `run_policy` record, can't be
  carried by the window: the person approves the version in the decision window instead, which
  records the file's run setting.
