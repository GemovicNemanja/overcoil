# What a flow reports

A flow runs no process of its own, so it writes no result file. The engine composes what a flow's run reports from how each of its steps settled, and [flow-result.schema.json](flow-result.schema.json) is the shape of that report, the flow result. This document states how each step settles and what it records, how the flow's state and task outcome are composed, how a service reports that it is ready, how leases are handed out, what happens to the steps' artifacts, and how a run taken from an offer relates to the flow that made the offer. The flow block's grammar and meaning are the `format` area's ([flows.md](../format/flows.md)); the gates, grants and person steps are the `policy` area's ([flows.md](../policy/flows.md)).

Two kinds of statement stay apart here, as everywhere in this area ([README.md](README.md#claims)). How each step settled, its run's state, the inputs it bound and the flow's state are engine-observed. The summary, links, task status and outputs a flow result takes from its steps are what those steps' routines reported, and a surface labels them so. "Flow succeeded" means only that every step that ran met the rules the flow declares for it; it never means the flow, a step or an agent's output is correct or safe (`ARCHITECTURE.md` §4.8).

## How a step settles

Every step of a flow settles exactly once ([flows.md](../format/flows.md#steps)), and its settlement is one entry of the flow result's `steps`, by the step's name. A service and a scope settle too, each under its own name.

| `settled` | When |
|---|---|
| `ran` | A call step or service whose run the flow requested, whatever that run then did, a run refused at its own boundary included; a step with `for_each` whose list was read; a scope whose services were started, or whose inner steps were reached when it has no services |
| `skipped` | A step that never requested a run: its condition didn't hold, an input wasn't available, a stop kept it from starting, a waiting step's wait ended, a `skip` step in an unattended flow run, or a detached hand-off whose key was already held |
| `offered` | A step with `person: offer`, or a detached hand-off over its caps, that made an offer instead of a run ([flows.md](../policy/flows.md#offers)) |
| `handed_off` | A detached step whose run was handed off, and is independent of the flow from then on |
| `refused` | A step that failed before requesting a run: a value it bound is invalid for its child's declaration ([composition.md](../format/composition.md#type-checks)), or its `for_each` list is longer than `max_items` |

The reason a step was skipped, offered or refused, and what stopped a step run, are named by the `protocol` area ([operations.md](../protocol/operations.md#step-reasons)), whose step rows carry them while the flow runs and after it ends.

What each settlement records:

- **`failed`** is whether the step failed, as [flows.md](../format/flows.md#steps) defines it: its run ended in a state other than `succeeded`, or its task outcome is `failed`, which outputs its command declares and the engine did not accept also make it ([result-file.md](result-file.md#what-a-client-sees)). A refused step failed. A fan-out step or a scope failed when an item or an inner step failed. A scope also failed when one of its services never became ready, or when a service's run ended in a state other than `succeeded`. A skipped, offered or handed-off step never failed.
- **`run_state` and `task_status`** are the state the step's run ended in and its task outcome's status, for a call step or service that ran, or one item of a step that fans out: the last attempt's for a step with `retry`, the poll's run for a step with `poll`, and the sub-flow's state and task status for a `flow` step. Every other settlement, a fan-out step's or a scope's own among them, records null for both.
- **`inputs`** are the inputs the step bound for its child, every parameter the child declares, a default included, for a call step or service, or one item of a step that fans out, that ran, made an offer or was handed off. A sensitive value is the `protocol` area's masked value, never the value. Every other settlement records null.
- **`items`** list one settlement per item, in item order, for a step that fans out relative to the flow block ([flows.md](../format/flows.md#references)) and ran: its own fan-out's items, or, for an inner step of a fan-out scope, the scope's items, each holding its own items when the inner step fans out too. Every other settlement records null.

## The flow's state

When a flow's run ends, it ends in one run state, and the first row that applies gives it:

| Row | The flow's run ended because | State |
|---|---|---|
| 1 | The flow reached its deadline, and its deadline stop committed ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)) | `timed_out` |
| 2 | A step run settled `interrupted_unknown` at a restart ([dispatch.md](../policy/dispatch.md#recovery-from-an-interrupted-dispatch)) | `interrupted_unknown` |
| 3 | Any other stop: a cancellation, a withdrawn requester, a new admission generation, a revocation or a disable of the flow or a child it pins, or lockdown ([flows.md](../policy/flows.md#the-flow-run-caller)) | `cancelled` |
| 4 | Every step settled, and a step of the flow's top-level list failed under `on_failure: stop` | `failed` |
| 5 | Every step settled otherwise | `succeeded` |

**A failure the flow went on past** is recorded beside the state: `continued_past_failure` is true when a step of the top-level list failed under `on_failure: continue`. A failure inside a scope or a fan-out fails its top-level step, so it is counted there. A flow that succeeded with this flag set reads as finished with a failed step, never as a plain success. A sub-flow reports its own flag in its own flow result; its parent sees only the sub-flow step's state.

## The flow's task outcome, summary, links and outputs

- **The result step.** `result` names the step whose report the flow takes, or a list of steps of which the first, in the list's order, that ran is the result step ([flows.md](../format/flows.md#outputs)). Its name is the flow result's `result_step`, and null when `result` is absent or none of its steps ran.
- **Task status and links** are the result step's: its run's task outcome status ([result-file.md](result-file.md#what-a-client-sees)), which is null only when that outcome has none, and the `links` of its run's normalized result, or for a `flow` step those of the sub-flow's flow result. A result step whose run left no valid result gives no links. A flow with no result step has a null status, an empty summary and no links.
- **The summary** joins the summaries of every step `result` names that ran, in the list's order: each its run's normalized result's `summary`, or for a `flow` step its sub-flow's flow result's. A run that left no valid result, or an empty summary, adds nothing. The rest are joined by a space, a middle dot (U+00B7) and a space, so a flow that removed caches and pruned worktrees reports both. A joined summary longer than the result file's limit on a summary ([result.schema.json](result.schema.json)) is cut to it, in Unicode scalar values, with an ellipsis (U+2026) as the last one.
- **Outputs.** When the flow declares `outputs`, its flow result's `outputs` is the object of every one it declares once each is available ([flows.md](../format/flows.md#when-an-input-isnt-available)), and null when any isn't. A flow that declares none has null outputs.
- **Outputs not available fail the task.** A flow that declares `outputs` has the task status `failed` whenever its outputs are null, whatever its result step reported, as a command's does when its outputs aren't accepted ([result-file.md](result-file.md#what-a-client-sees)). So a sub-flow whose outputs a parent step reads fails that step rather than leaving it to read nothing.

The state and the task status are shown side by side, as a command's process and task outcomes are: a flow that succeeded whose result step reports an incomplete task is a normal, visible state.

## Polls and retries

- **A poll's attempts share its run's directory.** The runtime reads the result file after each attempt, so the poll's `until` can read that attempt's accepted outputs, and before the next attempt starts it removes the result file and everything in the artifact directory. The run keeps only its last attempt's result and artifacts, which are admitted when the poll's run ends ([run-directories.md](run-directories.md#admitting-artifacts)), and only its last attempt's output (`ARCHITECTURE.md` §5.5).
- **A retry is a run of its own**, with its own directory. The step's settlement and every later step read the last attempt.

## Services

A service is a command declaring `lifetime: service`, started by a scope before its inner steps ([runners.md](../format/runners.md#what-the-members-mean)).

### Readiness

A service says it is ready by writing a JSON value to `OC_READY`, the path `<support>/runs/<run id>/ready.json`, where the runtime puts no file.

- **When the runtime looks.** From the moment the service's process starts until it is ready, its process exits, or `ready_timeout_seconds` has passed since the start, the runtime checks the path at least once a second. Each check opens the path without following a symbolic link, and finds nothing unless a regular file is there.
- **What makes it ready.** The bytes follow the result file's Size, Encoding and Document rules ([result-file.md](result-file.md#stages-and-diagnostics)), they are redacted of the run's known secret and sensitive values, redaction changed nothing in them, and the value is valid against the service's `ready` ([value-schemas.md](../format/value-schemas.md#validating-a-value)). The first check that finds all of this makes the service ready, with that value as its readiness value. Later writes to the path change nothing.
- **What doesn't.** A file that breaks one of those rules may be one the service is still writing, so the next check reads it again. A service that writes its value whole, to another name and then renamed to `ready.json`, is never read half written.
- **Never ready.** A service whose readiness timeout passes is stopped as a timeout stops a run ([baseline.md](../environment/baseline.md#stopping-a-run)), and one whose process exits first stays as it ended. Either way it never became ready, and its scope fails. When the last check found a file that broke a rule, the service's run carries one diagnostic for it: `ready_redacted` at the first string redaction changed when redaction changed one, otherwise `ready_invalid`, at the first value that breaks `ready` or null when the bytes broke a Size, Encoding or Document rule.
- **What reads it.** A `{service, ready}` binding reads the readiness value ([flows.md](../format/flows.md#bindings)), and nothing else does. Like an accepted output, a readiness value that carried a known value is refused rather than bound masked.

### The stop at the scope's end

Once every inner step of the scope has settled, the runtime stops each of its services that is still running, all at once, as a run is stopped. [baseline.md](../environment/baseline.md#stopping-a-run) gives the state each service's run ends in, which depends on whether it had reported it is ready. When a service never becomes ready, the scope's inner steps settle as skipped without starting, so its scope ends at once. A cancellation or the flow's deadline stops a service as it stops any step run. A service that exits by itself before its scope ends doesn't end the scope: its inner steps go on without it.

### Leases

A scope with `leases` gives each of its live items one integer from each lease's `range` ([flows.md](../format/flows.md#scopes-and-services)).

- **Taking them.** Before an item's services start, the runtime takes every lease the item needs in one step: for each lease name, the lowest integer of the range that no live item of any flow holds under the same name. When any name has none free, the item waits, holding none, until a release frees one, and items waiting for the same name take them in the order they began to wait. A waiting item holds no running slot, and the flow's deadline still bounds it.
- **Releasing them.** An item holds its integers until it settles: its inner steps have settled and its services have stopped. The end of the flow releases whatever it held, a flow that a restart ends included.
- **What a lease is.** A lease is Overcoil's own bookkeeping. It keeps two of Overcoil's live items from holding the same integer under one name, and reserves nothing outside Overcoil: another program can still take the port.

## Artifacts and `keep`

Each step run admits artifacts as any run does ([run-directories.md](run-directories.md#admitting-artifacts)). When the flow's run ends, however it ends, the steps' artifacts are decided once more:

- **A step `keep` names keeps its deliverables**: the artifacts its run's valid result names as deliverables that resolved inside its artifact directory ([result-file.md](result-file.md#deliverable-paths)), for every item of a fan-out step and for the last attempt of a retried step. A `flow` step that `keep` names keeps what its sub-flow kept when it ended.
- **Everything else expires at once.** Every other artifact of every step run of the flow, a kept step's other artifacts and earlier attempts included, is removed when the flow's end commits, as an expired artifact is, with the removal reason `flow_ended` ([operations.md](../protocol/operations.md#artifactlist)), so `keep` decides what outlives the flow.
- **What `keep` doesn't touch.** A kept artifact keeps its ordinary expiry and can be protected like any other. A detached run's artifacts and a run taken from an offer follow their own commands, never the flow's `keep`. Deliverables in a registered output folder are the person's files, which Overcoil never removes.
- **Outside Overcoil's folders.** Anything a step creates elsewhere, such as a worktree, a profile or a record in another service, is the flow's own clean-up step's to remove, and the app says Overcoil doesn't track those locations (`ARCHITECTURE.md` §7.2).

## Runs taken from an offer

An offer authorizes nothing and settles its step when it is made ([decision 0018](../decisions/0018-settle-an-offering-step-when-its-offer-is-made.md)). A run the person starts by taking it is an ordinary run of the offer's child, whether the flow that made the offer is still running or has ended:

- it is no step run, so it is not in the flow result, counts in neither the flow's state nor its task outcome, and reports nothing back to the flow;
- it receives neither `OC_FLOW_DIR` nor `OC_PARENT_RUN_ID`, and its artifacts follow its own command, never the flow's `keep`;
- it records the offer it was taken from, which names the flow run and the step, so its run record shows where it came from: the record's `offer` ([operations.md](../protocol/operations.md#where-a-run-came-from)).
