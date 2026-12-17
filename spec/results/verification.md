# Verification

A verification re-runs a command's saved examples and records what the engine found. [verification.schema.json](verification.schema.json) is the record's shape. This document states what a verification run is, how one repetition is judged, how the outcomes add up, and how long a record stands.

## A verification run is a real run

Every repetition is an ordinary run through every gate, requested through the `protocol` area's `verify.request`, or by the person in the app through the `policy` area's `decision.verify_proposal`.

- A verification the person requests for content no admission covers is a proposal verification: its case runs rest on that decision instead of an admission, and each waits for the person's confirmation ([decisions.md](../policy/decisions.md#decisionverify_proposal)). Nothing else about it differs: its record, its status in `example.list` and its runs are a verification's like any other.

- A verification of a command that needs no approval, requested through `verify.request`, runs each case without approval, under the same conditions and started the same way as its runs ([approval.md](../policy/approval.md#commands-that-need-no-approval)).
- Admission, confirmation and the dispatch boundary apply unchanged. A run whose run setting in force is `touch_id` needs Touch ID for each run, so a verification of one asks as many times as there are repetitions.
- A refusal that applies to every run refuses the whole verification, which is recorded as `rejected` and has no record. A refusal specific to one run leaves that repetition unevaluated.
- Each repetition gets its own artifact directory and an empty per-run state directory, never the command's live state ([run-directories.md](run-directories.md#routine-state)).
- A verification's runs go one after another, in the order they were recorded: a queued run of a verification waits while an earlier run of the same verification hasn't ended, and its own runs never count against each other in the conflict check. Another run of the command that is active refuses them as it refuses any run.
- The command must write a result file: a run of a command that has saved examples reports `result_missing` when it doesn't ([result-file.md](result-file.md#stages-and-diagnostics)). A flow writes none, and its flow result stands in for it ([below](#a-flow-case)).
- A verification run is a run like any other in the history. It has effects, and verifying a command that changes something real changes it again, once per repetition.

## Evaluating a repetition

A repetition is evaluated only when its process ran to its own end, leaving the run in state `succeeded` or `failed`, or for a flow case when the flow's run ended in one of those states. Cancelled, timed out, interrupted and rejected runs are never evaluated: `passed` is null, and the run's state and the repetition's diagnostics say why.

The process outcome doesn't decide the verdict. A case may expect a command to exit non-zero and report `failed`, and such a case passes when its assertions say so.

1. **Every assertion is evaluated**, in the order `example.json` writes them, with no short circuit, so the record shows each one's outcome and reason ([examples.md](examples.md#assertions)). When an assertion that reads the result file fails with `document_unreadable`, the repetition's diagnostics carry the errors reading that file reported, such as `result_missing`, so the record names why it couldn't be read.
2. **A named verifier then runs**, for every evaluated repetition, whatever the assertions found. Its verdict is engine-resolved from two facts: its run reached state `succeeded`, and its own result file is valid with `status` equal to `complete`. Anything else is a failed verifier. A verifier run that never ended on its own leaves the repetition unevaluated, and so does a copy of its inputs that exceeded its bound.
3. **The repetition passes** when every assertion passed and, when the case names a verifier, the verifier passed.

A failed assertion is a verdict on its own: the repetition fails whatever its verifier did, even when the verifier's run never ended on its own. A case that names a verifier whose run never happened, because no single file holds the verifier or a restart came between the two runs, leaves its repetition unevaluated unless an assertion failed.

The checks a verifier writes in its own result file are the verifier's statements and are recorded as such. What the engine resolved is the verifier's run state and the status it reported, never that the verifier was right.

## A flow case

A flow case ([examples.md](examples.md#flow-cases)) runs the flow, and none of its children (`ARCHITECTURE.md` §7.4).

- **The flow's run is real.** Its one repetition is a run of the flow requested like any verification run, through every gate at the flow's own boundary, its pins included ([flows.md](../policy/flows.md#at-the-flows-boundary)). It is a flow started by hand, so a `skip` step runs under its grant and only a stub opens a waiting step.
- **Its steps are played, not run.** After the boundary, the flow requests no step run. Each step settles as the flow's rules make it settle ([flows.md](../format/flows.md)) with its child's run ending as the step's stub says, so conditions, order, failure handling, fan-out, scopes, person steps and bindings are judged exactly as in a run. A binding that the child's declaration rejects refuses the step, as it would refuse a real one. Every attempt of a poll or a retry ends as the stub says, so a poll fails unless its `until` holds over the stub's outputs. An offering step settles offered and makes no offer, a detached step settles handed off and hands nothing off, a service with a readiness value in its stub is ready with it, and a scope's leases are the lowest integers of their ranges, as though nothing else held one. No gate is passed for a step, and no confirmation, slot, scratch folder, process or artifact exists for one.
- **A run with no stub stops it.** When a step that fans out reaches an item its stub's `items` doesn't cover, the flow's run stops as a cancellation stops it, the repetition is not evaluated, and it carries `example_stub_missing` at `/steps/<name>`.
- **It plays the case its verification read.** A change to the flow's file, its examples or the runtime's Full Disk Access after the request doesn't reach the case a run plays, and its deliverables resolve in the case folder it was read from. A restart reads the case again only while the examples folder has the revision the verification ran against; a restart that finds another stops the flow's run as a cancellation stops it, and the repetition is not evaluated.
- **What its assertions read** is the flow result of its run ([flows.md](flows.md)), and its record names that run like any repetition's.

"Passed" for a flow case says that the flow's logic did what the case expects with those stubs. It says nothing about the children, which never ran: their own cases verify them.

## Aggregating outcomes

| Level | Passes when | Fails when | Is unevaluated when |
|---|---|---|---|
| Repetition | Every assertion passed and any verifier passed | An assertion or the verifier failed | The run or the verifier run didn't end on its own |
| Case | Every repetition passed | Any repetition failed | No repetition failed and at least one wasn't evaluated |
| Verification | Every case passed | Any case failed | No case failed and at least one wasn't evaluated |

A repetition count above one is not a majority vote. Every repetition must pass, which is why an agent routine repeats at least three times ([examples.md](examples.md#repetitions)).

## The record

A record is written once, when the verification completes, and is never edited. It names what was run — the command's full-file revision and executable digest, the examples revision, and each verifier's command ID and executable digest — and holds every repetition's outcome with its evidence.

- **Evidence is engine-produced.** An assertion outcome carries its check, its target and one reason from a fixed list. It never carries the value it found, so a result that held a sensitive or secret value can't leak into a record that outlives the run (`ARCHITECTURE.md` §8.5). The run's own record holds the output and result, under the retention the person set.
- **Runs stay separate.** A repetition names its run by ID, and the run carries the process outcome, the task outcome and the output. The record adds only what the engine decided.

## What "verified" means

A record is **current** for a command while all three hold: the command's executable digest is the record's, the examples folder's revision is the record's, and every verifier named in it still has the executable digest the record names. Change the command's behavior, its examples or a verifier, and earlier records become **historical**: they stay, they still describe the revision they ran against, and they stop describing the command as it is now.

The `protocol` area's `example.list` reports `passed`, `failed` or `unverified` for each executable digest and examples revision it knows, where `unverified` means no completed record exists for that pair.

"Verified" says the recorded cases passed on that revision, with those inputs, at that time. It doesn't say the command is correct, safe or sandboxed, that a different input will work, or that anything the command depends on still behaves the way it did (`ARCHITECTURE.md` §4.8). A surface that shows the word shows what it is scoped to.
