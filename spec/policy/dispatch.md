# The prepared invocation and the dispatch boundary

A run is authorized against one object, not against a command and a wish. Preparation builds that object, a confirmation or a scope authorizes it, and one transaction commits the decision before anything is spawned (`ARCHITECTURE.md` §4.4). [invocation.schema.json](invocation.schema.json) defines the prepared invocation, the confirmation and the dispatch record.

## Preparation

Preparation captures the command's source once and fixes everything the run depends on that a person could otherwise see change under them:

- the command's identity, source root and path, full-file revision, executable digest and parameter schema digest;
- the bound inputs, with declared defaults materialized, a `json` parameter's value as its string form ([value-schemas.md](../format/value-schemas.md#string-form));
- the resolved absolute working directory and the resolved absolute path of the top-level executable;
- the environment as a list of variable names and where each value will come from, built by the `environment` area's rules;
- the profiles with the revisions in force, and the timeout;
- the admission generation, the run policy, and the basis: the sequence number of every policy record the preparation relied on, except the requester's own record. A case run of a proposal verification relies on no admission ([decisions.md](decisions.md#decisionverify_proposal)), so its generation and its basis's `admission` are null. A run without approval relies on no admission either ([approval.md](approval.md#commands-that-need-no-approval)): its generation and its basis's `admission` and `policy` are null, its basis names the record of each profile the file lists, at its current revision, its `env` names each secret slot the file references, its run policy is the one [policies.json](policies.json)'s `run_settings` gives the file's run setting, so an `automatic` run proceeds as its `any_valid` scope covers it and a `touch_id` run waits for a confirmation, and its executable is the program it starts: for the bundled Bash, the copy when the run starts disclaimed and the bundled Bash itself when it starts under Overcoil's responsibility. The caller gate reads the requester's enrollment, or a schedule's enablement, inside the dispatch transaction ([gates.md](gates.md#what-each-gate-settles)), so the requester stays out of the basis like the rest of the requester's identity.

**A flow's run** has no process to prepare. Its preparation captures the flow's identity, digests, bound inputs, admission generation, policy, basis and deadline, with `runner` `flow` and the flow's child pins in place of a working directory, environment, executable and profiles; its basis names the admission of each child whose pin [matches](flows.md#when-a-pin-holds). A step run is prepared as a run of its child, from the source the flow's boundary captured, with the flow's admission in its basis ([flows.md](flows.md#gates)).

**Secret values stay unresolved.** The prepared invocation names a slot and the variable it fills, never a value. Nothing in it is read from the keychain.

**Preparation is not durable.** A runtime restart drops every pending preparation and never replays queued or interrupted work ([recovery](#recovery-from-an-interrupted-dispatch)).

### Eligibility evidence

Include `basis.eligibility` for each new invocation governed by [command eligibility](eligibility.md). Order by command ID, using one entry per distinct evaluated command, including captured children. Where the same command binds distinct dependencies, keep one entry per dependency revision in byte order, absent dependencies first. Use the current command content revision. `review` names the signed classification and thereby its grant and registration. It and `dependency_revision` are null together only for no external script. `responsibility` says how the process starts: `overcoil` for admitted work and for a run without approval whose [file calls for it](eligibility.md#what-a-run-without-approval-gets), `disclaimed` for every other, and null for a flow's own run, which has no process. Work without approval has no admission or policy sequence. Preserve old canonical bytes without adding absent evidence. Reprepare before consuming a confirmation and at the dispatch boundary. A stale basis or missing required evidence forbids dispatch.

## Invocation fingerprint

The invocation fingerprint is the SHA-256 of the prepared invocation's canonical form, written as 64 lowercase hexadecimal digits. The canonical form's members are [invocation.schema.json](invocation.schema.json)'s `prepared_invocation`, and its bytes follow the serialization the `format` area defines ([digests.md](../format/digests.md#serialization)), so the same object always has one byte sequence.

- **The run ID, the requester and every timestamp are outside the canonical form**, the requester's enrollment record included. Two requests for the same command with the same inputs therefore carry the same fingerprint whatever surface or principal asked for them, which is what makes "the same command and input set resolves identically everywhere" checkable.
- **The argument list is outside it too.** Argv is derived from the Run block source, which the executable digest pins, and from the bound inputs, which the canonical form holds. Equal fingerprints therefore mean equal argv, without the canonical form ever holding an expanded sensitive value.
- **The full-file revision is inside it.** Any edit to the file, including one that leaves the executable digest alone, gives a different fingerprint, so it invalidates a pending confirmation while leaving a scope to decide runs of its own.

## Sensitive values

A sensitive input is never written into the prepared invocation, a confirmation, a scope, a dispatch record, a log line or a fixture. Where one has to be recognized again, the runtime stores a keyed commitment (`ARCHITECTURE.md` §4.4), never a plain hash, which a guess could reproduce.

A commitment is HMAC-SHA256 under the chain key ([chain.md](chain.md#key-and-head)), over the ASCII label, the command ID, the parameter name and the value's UTF-8 bytes, each separated by a zero byte:

```text
"overcoil-sensitive-commitment-1" 0x00 command_id 0x00 param 0x00 value
```

It is written as base64url without padding (RFC 4648 §5). The label keeps it apart from every other use of the key, and the command ID and parameter name keep a commitment from carrying across commands or parameters. Comparison is constant time.

## Confirmations

A confirmation is the runtime's record that a person accepted one prepared invocation for one run.

- **The runtime owns it.** A client receives request and run IDs and never a confirmation identifier or any reusable token (`ARCHITECTURE.md` §4.4). Only the approval channel can confirm: the app reads the pending run with `run.pending` and sends the person's answer with `decision.confirm_run`, which carries the fingerprint the person saw ([decisions.md](decisions.md#decisionconfirm_run)).
- **It binds a run ID and a fingerprint.** At the boundary the runtime recomputes the fingerprint from current state; a confirmation whose fingerprint or run ID differs authorizes nothing.
- **It lasts the settings file's `confirmations.lifetime_seconds`** from `created_at`, 300 seconds by default: `expires_at` is that value in force for the run when the confirmation is raised, the strictest of the global value, the command's, the folder's and the requesting client's, a command's approved longer value applying to that command alone ([settings-file.md](../storage/settings-file.md#precedence)). The confirmation is live through that instant and expired after it. A shorter value that takes effect later ends a waiting confirmation once that much time has passed since `created_at`; a longer one applies only to confirmations raised after it. The runtime expires an unanswered one on its own clock and rejects its run, which frees the command ([decisions.md](decisions.md#when-a-confirmation-ends-without-an-answer)).
- **It is used once.** The dispatch transaction moves it from `pending` to `used`; a confirmation already in any other state authorizes nothing.
- **It is invalidated sooner** by any change that would alter the fingerprint or the basis: an edit to the file, a new admission, run policy, profile definition, root registration or revocation the invocation relies on, a disable, a cancellation, the Mac waking from sleep, or a runtime restart. The runtime does not wait for the boundary to notice: it invalidates the confirmation and rejects the run as soon as it sees the change ([decisions.md](decisions.md#when-a-confirmation-ends-without-an-answer)), and a restart settles the run by the [recovery table](#recovery-from-an-interrupted-dispatch).
- **Outcomes.** `declined` refuses the run with `confirmation_declined`. `expired` and `invalidated` both refuse with `confirmation_expired`. A refusal after the response to `run.request` appears as the run's rejection ([operations.md](../protocol/operations.md#runrequest)).
- **A `touch_id` run's confirmation carries presence.** The app sends `decision.confirm_run` with an assertion from a challenge issued for the run and bound to its invocation fingerprint when the run setting in force is `touch_id` ([approval.md](approval.md#the-run-setting)); without one the runtime refuses it with `presence_required` and the confirmation stays pending. A run whose setting is `automatic` raises no confirmation.
- **The person sees the values, other surfaces do not.** Sensitive inputs are shown only in the app; everywhere else they are masked.

## The dispatch transaction

Immediately before dispatch, the runtime opens one write transaction and, inside it:

1. re-reads every gate fact from the store and re-evaluates every gate in the registry's order ([gates.json](gates.json));
2. re-checks the boundary checks the registry marks `in_transaction`;
3. verifies the policy records named in the basis against the chain, and the chain head against the keychain head;
4. moves the confirmation to `used`, or records the scope use;
5. writes the dispatch record and marks the run `starting`.

Then it commits. **That commit is the dispatch boundary.**

- **Nothing spawns before the commit returns.** If the commit fails, nothing spawns and nothing is consumed.
- **Every gate read happens inside this transaction**, so no fact can change between the check and the decision.
- **Only the captured source and inputs execute.** An edit saved after the boundary affects later runs and never the running bytes.
- **Secrets resolve after the commit and before the spawn**, once per run, through a non-interactive keychain lookup, and only into the granted variables, which for a run without approval are the ones its file fills from a slot. A slot that does not resolve ends the run without spawning and records `secret_unavailable`, naming the slot and never its value. A slot resolves when the store lists it in `secret_slots` and the keychain holds its item ([transactions.md](../storage/transactions.md#secret-slots)); otherwise the `reason` is `slot_missing`. A lookup that would need a person, or that the keychain refuses, is `keychain_locked`, and a keychain that can't be reached is `keychain_missing`. Slots resolve in the order of the variables they fill, and the first that fails names the refusal. Every value a run receives is a known value its output is redacted of ([envelopes.md](../protocol/envelopes.md)).
- **Cancellation and revocation committed before the boundary prevent the run.** After it, cancellation is a best-effort stop.
- **A queued run passes every gate again at its own boundary**, however long it waited.

## Recovery from an interrupted dispatch

The runtime replays nothing. On startup it settles every run that is not terminal, from what the store holds:

| State found | Becomes | Why |
|---|---|---|
| `requested` or `awaiting_confirmation` | `rejected` with `confirmation_expired` | The preparation and its confirmation did not survive the restart |
| `queued` | `cancelled`, `before_dispatch` true | Queued work is never replayed |
| `starting` | `interrupted_unknown` | The decision committed; whether anything spawned is not known |
| `running` | `interrupted_unknown` | The process outcome was never recorded |

A flow's runs settle by the same table, and the flow follows from its runs, in the same recovery transaction ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)):

| Found | Becomes |
|---|---|
| A flow's run still `queued` | `cancelled` before dispatch, as any queued run; a sub-flow's step ready to be claimed again, as for any queued step run |
| A step run in `requested` or `awaiting_confirmation` | `rejected` with `confirmation_expired`, as any such run; its step parked on the person again within its original lifetime when the person's opening of a waiting step requested it, otherwise ready to be claimed again |
| A step run, or a poll's attempt, `queued` | `cancelled` before dispatch, as any queued run; its step parked or ready as in the row above |
| A step run other than a sub-flow's, or a poll's attempt, in `starting` or `running` | `interrupted_unknown`, and its step with it. A service's run is such a run, so its scope's flow ends by the row below |
| A sub-flow's run `running` | Settled as a flow, by the last two rows, from its own step runs: left running, with its step in its parent, when none of them was past its boundary; otherwise ended as those rows say, with its step in its parent `interrupted_unknown`, so the parent ends too |
| A detached run past its boundary | Settled as a run of its own, by the first table; the flow that handed it off neither changes with it nor waits for it |
| A poll's run `running` between attempts | Left running; its step stays parked until its next attempt is due |
| A waiting step parked on the person | Left parked; its lifetime counts on |
| An open offer | Left open; its lifetime counts on ([flows.md](flows.md#offers)) |
| A running flow with a step `interrupted_unknown` | Ended `interrupted_unknown`, or `timed_out` when its deadline had committed; every unsettled step skipped, except one between a poll's or a retry's attempts, which fails, its poll's run ending `cancelled`; and no clean-up step run |
| Any other running flow | Left running; the coordinator's next evaluation resumes it |

A sub-flow's run is a step run of its parent and a flow's run of its own ([flows.md](flows.md#terms)), so the rows for flows decide it first and its parent follows. A detached run is a step run of its flow only until it passes its boundary ([flows.md](flows.md#terms)); a hand-off still `queued` or awaiting its confirmation settles by the step rows as a run, while its step stays handed off, since the hand-off settled it when it requested the run ([operations.md](../protocol/operations.md#detached-runs)), and its key stays held.

- **A committed dispatch is never re-dispatched.** Its confirmation stays `used` and its dispatch record stays as it was written. Dispatching the same invocation again takes a new run, a new preparation and a new confirmation or scope check.
- **A flow claims a settled step again, never replays it.** A flow's step run settles by this table like any run. When the flow resumes (`ARCHITECTURE.md` §5.5), it claims a step whose run had not crossed the boundary again under a new run, with a new preparation and, when the step grant needs one, a new confirmation; the settled run stays as it was written ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)). Each claim passes every gate again at its own boundary, where the caller gate reads the flow's state inside the dispatch transaction ([flows.md](flows.md#the-flow-run-caller)).
- **A dispatch record is not evidence that anything ran**, and `interrupted_unknown` is not a failure. Neither is reported as success or as a completed task (`ARCHITECTURE.md` §4.8, §5.5).
- **An interrupted scheduled run pauses its schedule**, which the `scheduling` area settles.
