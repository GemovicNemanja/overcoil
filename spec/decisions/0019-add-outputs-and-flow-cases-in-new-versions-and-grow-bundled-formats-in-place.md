# 0019 — Add outputs and flow cases in new versions, and grow the bundled formats in place

**Status:** Proposed
**Date:** 2026-10-15
**Supersedes:** —
**Superseded by:** —

## Context

Flows ([decision 0013](0013-run-composed-commands-as-runtime-internal-flows.md)) need five things
from formats the `results` and `scheduling` areas already version:

- a command's typed **outputs**, which a flow's bindings read, written into the result file;
- **`json` values** and, for a flow, **stubs** of how each step's run ends, written into a saved
  example case;
- a **report of the flow's run**, which no format holds;
- **diagnostic codes** for outputs, readiness, `effects` and flow cases, carried in verification
  records and repair packages beside the codes they already carry, and a repair package that
  quotes a result written with outputs;
- a schedule's **overlap choice**, on the proposal, the schedule object and the edit decision,
  with an `overlap` occurrence reason, two flow reasons of `schedule_refused` and a
  `child_changed` cause of `needs_review`.

`spec/README.md` keeps a version when every conforming reader of the earlier revision still
handles what the new one allows, and lets a closed set gain a value within a version when every
reader that would reject it ships in the one bundle with the writer. A new member is neither, so
it needs a new version or a decision record that says why it doesn't. Two choices had live
alternatives:

- **Where outputs go.** Version 2 of the result file is version 1 plus `links`
  ([decision 0014](0014-add-links-in-a-second-result-file-version.md)), and version 2 drops a
  member it doesn't define with a warning. Putting `outputs` in version 2 would change what a
  conforming version 2 file means, and routines, which write result files, are written outside
  the bundle against version 2 as it stands.
- **What grows in place.** The verification record, the repair package and the schedule are
  written only by the runtime, and parsed against their schemas only by the CLI, the MCP adapter
  and the app, which ship in one bundle with it and are replaced together. An agent reads a
  shared repair package or a schedule as a tool result, and refuses nothing in it. A new version
  of each would migrate stored records and make every client handle two shapes of each, for no
  reader that would refuse the additions.

## Decision

**A routine's files take new versions, read side by side.**

- **Result file version 3** is version 2 plus `outputs`
  (`spec/results/result-3.schema.json`), referencing the earlier versions for every other member.
  A command may write any of the three; each file is read and normalized under its own version,
  and `outputs` in a version 1 or 2 file is dropped with `result_field_unknown`, as 0014 does for
  `links` in version 1.
- **`example.json` version 2** adds `json` values and a flow case's `steps`
  (`spec/results/example-2.schema.json`). Version 1 stays accepted for every command but a flow.
  Both are strict, because a case is validated when it is written.
- **The flow result is a new format at version 1** (`spec/results/flow-result.schema.json`),
  which the engine composes and no routine writes.

**Formats only the bundle parses gain values and members within version 1.**

- **Diagnostics.** The new codes live in `spec/results/diagnostic-2.schema.json`, which accepts
  every version 1 code too. Verification record version 1 and repair package version 1 accept its
  codes, and a repair package quotes a version 3 result, without a new version of either.
- **Schedules.** Schedule version 1 gains the optional `overlap` member on the proposal and the
  schedule object, absent reading as `block`, and the edit decision of `decision.schedule` gains
  it too, absent keeping the schedule's own choice so an edit never changes it unasked. The
  `overlap` occurrence reason, the `flow_waits_for_person` and `flow_not_unattended` refusal
  reasons, and the `child_changed` cause and event of `needs_review` join their registries the
  same way.

This is the reasoning [decision 0016](0016-grant-reading-scheduled-results-apart-from-enrollment.md)
gives for its additions to protocol 1 and policy record version 1: no reader that would refuse
them is left outside the bundle to meet them, and nothing stored before them changes a
byte.

## Consequences

- **A flow can read typed outputs** from any version 2 command, and the result file stays the
  one channel a routine reports through.
- **Clients handle three result shapes and two case shapes,** told apart by `overcoil_result` and
  `overcoil_example`. Nothing stored is converted and no migration runs for them.
- **A routine that writes `outputs` with version 2 loses them,** with a warning it may not read,
  and its task outcome is `failed` when its command declares outputs. The authoring guidance
  has to teach version 3 when the runtime reads it.
- **A reader outside the bundle meets new values.** An agent reading a repair package or a tool
  result, or a script reading `--json` output, may find a diagnostic code, a result version, an
  occurrence reason or a refusal reason it doesn't know. As the protocol's closed sets already
  require of such a reader, it treats an unknown value as asking nothing of it, reads a
  diagnostic by its `severity` and a result by its `overcoil_result`. An agent that names
  `overlap` in a proposal to a runtime that predates the member is refused with `invalid_params`,
  as any unknown member is.
- **Running an earlier runtime on a store that holds a schedule with `overlap`, a version 3
  result or a version 2 case isn't supported,** as no downgrade is.
- **A peer that ships apart from the bundle would make these additions incompatible,** and a
  later version of each format it reads would be needed.
- **Spec changes in the same pull request:** the `results` README, `result-file.md`,
  `examples.md`, `verification.md`, `flows.md`, the new schemas and the verification record and
  repair package schemas; the `scheduling` README, `schedules.md`, `occurrences.md`,
  `schedule.schema.json`, `states.json`, `reasons.json` and `errors.json`;
  `spec/policy/decisions.md` and `decisions.schema.json`.
