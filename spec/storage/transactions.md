# Transactions

A run's authorization, a schedule's occurrence and a policy decision are each made durable by one commit, and nothing that depends on the decision happens before that commit returns. This document states the connection the runtime writes through, every named transaction, what each makes durable before what, how the store is ordered against the keychain and the file system, and what a restart settles. [crash-points.json](crash-points.json) names every point at which the process may die and what a restart then finds.

## The connection

- **One writer.** The runtime opens one connection that writes. It may open further connections that only read; a reader never writes and never blocks the writer, which is what WAL mode is for.
- **Settings.** The writer sets, and reads back to confirm, `journal_mode=WAL`, `synchronous=FULL`, `fullfsync=ON`, `checkpoint_fullfsync=ON` and `foreign_keys=ON`. A returned commit is then on stable storage, including the drive's own cache. `spec/decisions/0001` measured the cost on the reference Mac: about 5 ms per commit at the median on a quiet disk, and single commits up to 1.9 s while the disk was busy; four commits per dispatched occurrence fit inside the scheduler's grace period. Any write path with a higher rate than scheduling measures its own cost before sharing the connection.
- **Every write begins with `BEGIN IMMEDIATE`**, so it takes the write lock at once and never discovers a conflict at commit.
- **Bundled SQLite.** The runtime links the SQLite it ships with, never the library macOS provides, so STRICT tables, generated columns and the checked settings behave the same on every Mac, in CI and in the version the schema was tested against.
- **Foreign keys are enforced**, so a row that names a run, a principal or a record can only be written after the row it names.

## What is durable before what

These orderings are the contract. Each transaction below exists to keep one of them.

1. **A run's row exists before the run has any effect.** The request transaction commits the run ID before a gate is applied, a confirmation is raised or a queue slot is taken (`ARCHITECTURE.md` §5.5).
2. **An occurrence is claimed before it is dispatched**, so an occurrence that waits for a slot already has its identity and run ID, and no timer, restart or clock change can claim it again (`spec/decisions/0001`).
3. **The dispatch decision is committed before anything spawns.** That commit consumes the confirmation or records the scope use, and it is the dispatch boundary ([dispatch.md](../policy/dispatch.md#the-dispatch-transaction)). A commit that fails spawns nothing.
4. **A policy record and the keychain head change together or not at all**, with the keychain written before the store commits, so a crash between the two leaves the keychain ahead and the store behind, which is lockdown rather than a silent grant ([chain.md](../policy/chain.md#lockdown)).
5. **A prior revision is durable before a managed write replaces the file**, so "keeps the prior revision" holds through a crash at the rename.
6. **A payload's removal is recorded before its bytes are deleted**, so the store is always the authority and the file system is brought to match it, never the reverse ([layout.md](layout.md#the-run-directory-over-a-runs-life)).
7. **The cursor moves in the transaction that settles what it covers**, and in no other.
8. **A step instance's claim is durable before its run is dispatched**, and an instance holds one run in flight at a time, so a restart finds every step run it can settle and never dispatches a claim twice ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)).
9. **An offer is made in the commit that settles its step, and taken in the commit that records its run**, so a step offers once and an offer is taken once ([decision 0018](../decisions/0018-settle-an-offering-step-when-its-offer-is-made.md)).

## The transactions

Every transaction is one `BEGIN IMMEDIATE ... COMMIT` on the writer. Where a transaction also touches the keychain or the file system, the order is given.

### request

A principal's `run.request`, `verify.request` or another deduplicated operation ([envelopes.md](../protocol/envelopes.md#request-ids-and-deduplication)).

1. Insert the `request_dedup` row for the principal and request ID. A row already there ends the transaction: the earlier record is replayed, or `request_id_conflict` is returned.
2. Insert the `runs` row in state `requested` with its captured revision, its command's title at that revision, digests and masked inputs, and `flow` 1 for a flow's own run; for a verification, the `verifications` row first, with `proposal` set for a proposal verification ([decisions.md](../policy/decisions.md#decisionverify_proposal)), and then one run per case and repetition, each decided in turn, where the conflict check counts no run of the same verification. When every one of them is refused, the verification is `rejected` with the first run's error.
3. Apply every gate. A refusal leaves the run `rejected` with its error; otherwise the run becomes `awaiting_confirmation` with a `confirmations` row in state `pending`, or `queued` when a scope covers it.
4. Commit.

Refusals before step 1, such as `missing_input` or `command_not_found`, record nothing and leave the request ID unused. Only a request ID that reached step 1 is consumed. A step run is requested by [step.claim](#stepclaim) instead, which has no request ID.

### confirm and decline

The person's answer on the approval channel, `decision.confirm_run` ([decisions.md](../policy/decisions.md#decisionconfirm_run)), for a run in `awaiting_confirmation`. A run in any other state is not changed.

- **confirm:** the run becomes `queued`, and the confirmation's `answered_at` is set to the runtime's clock. The confirmation stays `pending`; the dispatch transaction is what moves it to `used`, and a confirmation moves to `used` nowhere else.
- **decline:** the confirmation becomes `declined` with `answered_at` the run's `ended_at`, and the run `rejected` with `confirmation_declined`. A step run's instance settles `ran`, failed, in the same commit.

When the answer carries a presence assertion, its `presence_challenges` row, which must be unconsumed, gets `consumed_at` in the same commit ([schema.md](schema.md#presence-challenges)); a row already consumed, or one this store never issued, refuses the answer and changes nothing. No other transaction writes `answered_at`, so a confirmation that ends without an answer keeps it null ([operations.md](../protocol/operations.md#runstatus)).

### expire

The runtime ends the confirmations that can no longer be used ([decisions.md](../policy/decisions.md#when-a-confirmation-ends-without-an-answer)), for every run in `awaiting_confirmation`, or in `queued` with a `pending` confirmation.

1. Re-read each such run, its confirmation and every gate fact.
2. For each one whose lifetime passed: the confirmation becomes `expired` and the run `rejected` with `confirmation_expired`. For each one whose invocation a gate now refuses, or whose fingerprint changed: the confirmation becomes `invalidated` and the run `rejected` with `confirmation_expired`, or `cancelled` with `cancel_before_dispatch` 1 and no principal when the caller gate refuses a withdrawn enrollment. Every other run is left as it is. A step run's instance takes its next state in the same commit: parked on the person again, with the park it had, when the person's opening of a waiting step requested the run ([flows.md](../policy/flows.md#waiting-steps)), and otherwise settled `ran`, failed.
3. Commit, when step 2 changed anything; otherwise nothing is written.

### enrollment

A client's request to be enrolled, and the person's answer ([principals.md](../protocol/principals.md#enrollment), [decisions.md](../policy/decisions.md#enrollment)). Each step is one commit.

- **begin:** `client.enroll.begin`. Settle every `enrollments` row in `awaiting_person` past `expires_at` as `expired`, with `decided_at` its `expires_at`. Then refuse, writing nothing, when 8 rows remain in `awaiting_person` or when the name belongs to a pending principal or to one the chain holds a current enrollment for, under the name the chain gives it. Otherwise insert the `principals` row with the key and the claims, and the `enrollments` row in `awaiting_person` with the pairing code, the proposed principal and an `expires_at` `connections.enrollment_minutes` in force after `begun_at`.
- **approve:** `decision.enroll_client` is an [append](#append): its `client_enrollment` record, under the name the person approved, and the `enrollments` row's move to `approved` commit together, and the row must still be in `awaiting_person` and not past `expires_at` inside that transaction, or nothing is written.
- **reject:** `decision.reject_client` moves the row from `awaiting_person` to `rejected` with `decided_at` and the person's note, when it is not past `expires_at`; otherwise nothing is written.
- **expire:** before the runtime answers `client.pending`, `client.enroll.status`, `session.authenticate` or an enrollment decision, it settles every row in `awaiting_person` past `expires_at` as `expired`, as begin does.

A revocation writes no enrollment row: `decision.revoke_client` is an [append](#append) of its `revocation` record, which declines the principal's pending requests ([client requests](#client-requests)), and the principal's row stays as history.

### client requests

A client's request for a decision only the person makes, and how it ends ([operations.md](../protocol/operations.md#requestcreate), [decisions.md](../policy/decisions.md#requests)). Each step is one commit.

- **create:** `request.create`, or `secret.import`, which makes the same request. Settle every `client_requests` row in `pending` past `expires_at` as `expired`, with `ended_at` its `expires_at`. Then a `pending` row of the same principal with the same `kind` and `decision_json` answers, and nothing is written; otherwise refuse, writing nothing, when 8 rows of the principal remain `pending`; otherwise insert the row in `pending` with an `expires_at` 7 days after `created_at`. The deduplication row follows in a commit of its own, as for a saved example.
- **decide:** the decision that names a request, with the store held from its check to its commit, so the request is still `pending` and not past `expires_at` when it moves. It moves to `decided`, with `ended_at`, in the transaction that commits the decision: the [append](#append) of a profile decision, a grant, a root registration or a retention decision, the [person's removal](#persons-removals) of an artifact, for a state reset the commit that records the emptied directory's measurement, and for a secret import or a typed value the commit of its [slots' rows](#secret-slots). A refused decision writes nothing but its [problem](#problems), and the request stays `pending`.
- **decline:** `decision.decline_request` moves a `pending` row not past `expires_at` to `declined`, with `ended_at` and the person's note; otherwise nothing is written.
- **revoke:** the [append](#append) of a `revocation` of a principal's `client_enrollment` moves each of its `pending` rows to `declined`, with `ended_at` and no note.
- **restart:** when the runtime starts, before it serves, every `pending` row of kind `secret_add` moves to `expired`, with `ended_at` the start time, in one commit: its value lived only in the memory of the runtime that took it ([operations.md](../protocol/operations.md#secretadd)).
- **expire:** before the runtime answers `request.pending`, `request.status`, `request.create` or a decision that names a request, it settles every row in `pending` past `expires_at` as `expired`, as create does.

### setting lines

A read of the settings file judges its safety lines, and the person answers the page they make ([decisions.md](../policy/decisions.md#safety-values-the-settings-file-asks-for)). Each step is one commit, with the store held from its read of the chain to its commit, and none runs in lockdown.

- **judge:** for each safety key and scope whose valid value differs from its `setting_lines` row's `line_json`, or that has no row, write the new `line_json` and, as the line asks: a stricter value is an [append](#append) of its `setting_change`, with the row written in the same transaction and a `pending` proposal moved to `superseded`; a value that waits moves a `pending` proposal to `superseded` and writes the new one `pending` on this read's page; a value equal to the value in force moves a `pending` proposal to `superseded`. One read's rows and records commit together.
- **approve:** `decision.settings` with `approve` is an [append](#append) of the page's records, which moves each of its `pending` rows to `approved`, with `decided_at`, and consumes the presence challenge, in one transaction. A row no longer `pending`, or a value in force no longer the one the row was judged against, writes nothing.
- **decline:** `decision.settings` with `decline` moves each `pending` row of the page to `declined`, with `decided_at` and the person's note; a page with no `pending` row writes nothing.
- **reset:** a recovery that resets the chain deletes every `setting_lines` row in its transaction, so the next read judges every line as new ([settings-file.md](settings-file.md#safety-values-the-file-asks-the-chain-decides)). A re-trust keeps them.

### claim

The scheduler settles one due occurrence of an enabled schedule ([`decisions/0001`](../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md)).

1. Re-read the schedule. When its row is not `enabled`, its revision changed, or the due instant is at or before the cursor, nothing is written.
2. Check, in the order [occurrences.md](../scheduling/occurrences.md#from-occurrence-to-run) checks them, that a present file holds the command, that it declares no `lifetime: service`, and that the saved inputs bound. When one fails, insert the occurrence `blocked`, and no run, with the reason of the first that failed: `command_unavailable`, `service_only` or the input code. When they pass but the occurrence overlaps under `skip_quietly`, a run of the command ahead of it while the command doesn't allow parallel runs, the due instant is skipped with reason `overlap`, with no occurrence or run, grouped with the skips before it ([occurrences.md](../scheduling/occurrences.md#overlap)): when the schedule's latest record is an `overlap` group of the same revision whose `last_due_at` is the cursor, that group's `last_due_at` becomes the due instant and its `count` grows by one; otherwise insert a `skipped_occurrences` group of the one due instant. Otherwise insert the `occurrences` row, then the `runs` row with `requested_by` `schedule`, and link the occurrence to the run. When the queue has room, both are `queued`; otherwise the occurrence is `blocked` with reason `queue_full` and the run `rejected` with that code, the same record a client's request gets ([occurrences.md](../scheduling/occurrences.md#from-occurrence-to-run)).
3. Advance `cursor_due_at` to the due instant.
4. Commit.

A scheduled run needs no confirmation: its caller gate reads the chain's pause or resumption of the schedule, and its invocation gate reads the scope the command's approval in force carries, which is the schedule's enablement.

### skip

The scheduler records due instants it will not run, as one group ([`decisions/0001`](../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md)): insert the `skipped_occurrences` row and advance the cursor to its `last_due_at`, in one commit, after the same re-read as a claim.

### Output folders

Serialize the [registration or removal](output-folders.md#registration-and-identity) against client requests, settings decisions, other registrations, result admission and catalogue publication. Hold the checked identities through the effect. With the store held, recheck the still-pending request or page and presence before any creation. Apply [append](#append) once for the whole group. Settle the request or page in that transaction. On failure no partial group survives. Report a created directory separately and never remove it as compensation. A retry starts with a fresh review. After commit rebuild exclusions before permitting work, then attempt ordinary settings write-back. A write-back failure cannot undo a decision.

### append

A human decision on the approval channel becomes one or more policy records ([chain.md](../policy/chain.md#appending-and-verifying)), and so does an agent's `profile.save` or `profile.delete` of a profile no approval in force names ([decisions.md](../policy/decisions.md#profiles-the-agent-changes)), and the runtime's own `file_move` when it moves a command's schedules into its file ([schedule move](#schedule-move)). A decision that appends several records appends them atomically, in one transaction and in the order the decision states, so either every one of them is in the chain or none is. The first grant of a shipped preset is one: its `profile_definition` record, storing the preset at revision 1, comes first and the admission that grants it after it ([profiles.md](../environment/profiles.md#presets)). The first run without approval that names a preset appends that `profile_definition` record alone, before its preparation. An admission commits the change to the schedules its command's file holds in the same transaction, with no record of its own ([schedule change](#schedule-change)). A re-approval of several commands appends each command's admission in turn, in one transaction ([decisions.md](../policy/decisions.md#re-approving-unchanged-commands-together)).

1. When the decision needs presence, check the assertion and select its `presence_challenges` row, which must be unconsumed and unexpired ([presence.md](../policy/presence.md)); mark it consumed by the decision's last record.
2. Insert one `policy_records` row per record, in order: each `seq` one above the chain's last, `previous_hash` that record's hash, the canonical record bytes and their hash.
3. Write every local row the decision changes, in the same transaction: the `enrollments` row an approved enrollment settles, the `client_requests` rows the decision answers or a revocation declines ([client requests](#client-requests)), the `profile_revisions` and `profiles` rows a profile change writes, the `schedules` rows an approval creates, revises or removes for the entries of the version's file and the state a pause or resumption sets, the `tombstones` row an archive creates.
4. Write the new head to the keychain. A write that fails ends the transaction with a rollback, and the decision is not made.
5. Commit.

For recovery from lockdown ([chain.md](../policy/chain.md#recovery)), the presence challenge is consumed by the `integrity_recovery` record; step 2 first sets `replaced_at` and `replaced_cause` on the current chain, inserts the new `policy_chains` row, writes the `integrity_recovery` record as `seq` 1 of the new chain, then the records its resolution carries; step 3 marks every stored profile deleted for a reset; step 4 writes the key, when the resolution uses a new one, then the new head. A failed keychain write rolls the store back and leaves the lockdown in place; [crash-points.json](crash-points.json) names the `recovery` points.

### dispatch

The dispatch boundary ([dispatch.md](../policy/dispatch.md#the-dispatch-transaction)), for a run in `queued`.

1. Re-read the run; when it is no longer `queued`, nothing is written. While the runtime drains, nothing is written either and the run stays `queued`: the drain is read inside this transaction, so no run passes its boundary once the drain is answered, whenever the attempt began ([decisions.md](../policy/decisions.md#draining)).
2. Re-read every gate fact from the store and re-evaluate every gate and every boundary check the registry marks `in_transaction` ([gates.json](../policy/gates.json)), verifying the basis records against the chain and the chain head against the keychain, all inside this transaction. For a scheduled run this includes its occurrence and its schedule's row. The conflict check counts the command's other runs ahead of this one: those past the boundary, and those waiting that were recorded before it. Queued runs are attempted in the order they were recorded, and a poll's attempt record in `queued` takes its turn among them by its `claimed_at`, after the runs requested at the same instant.
3. **Refused:** the run becomes `rejected` with the refusal, or `cancelled` with `cancel_before_dispatch` 1 for the caller gate; a pending confirmation becomes `invalidated`; a scheduled run's occurrence becomes `blocked` with the refusal's code as its reason, or, when the scheduler's own facts or the caller gate stop it, with the reason and cause [occurrences.md](../scheduling/occurrences.md#from-occurrence-to-run) names. Commit.
4. **Waiting:** when the running limit, or the [requesting client's own](../policy/decisions.md#the-running-cap), leaves no room for a run that takes a place in it, or another run ahead of it holds an `exclusive` name its command declares ([flows.md](../policy/flows.md#conflicts-and-exclusive)), nothing is written and the run stays `queued`. The runs that take its places are those in `starting` or `running`, leaving out a flow's run, which has a `flow_runs` row, a poll's run with no attempt record in `starting` or `running`, and a service's run: a step run that isn't detached whose revision's bytes declare `lifetime: service`, which [retention](retention.md#limits) keeps while its flow runs ([flows.md](../policy/flows.md#conflicts-and-exclusive)).
5. **Dispatched:** move the confirmation to `used`, or record the scope use in the dispatch record; insert the `dispatch_records` row with the fingerprint, basis, chain head, `decided_at` and the prepared invocation; set the run to `starting`; set a scheduled run's occurrence to `dispatched`. Commit.

Only after step 5's commit returns does the runtime create the run directory, resolve secrets and spawn ([layout.md](layout.md#the-run-directory-over-a-runs-life)). A secret that does not resolve ends the run through the finish transaction with `secret_unavailable` and no process.

A flow's run is dispatched by [flow.dispatch](#flowdispatch), and a step run or a poll's attempt by [step.dispatch](#stepdispatch), each of which is this transaction with what a flow adds.

### started

The process exists: set the run to `running` with `started_at`, `process_id`, `process_started_at`, `state_started_empty`, whether the run found its routine state directory absent before the runtime created it ([run-directories.md](../results/run-directories.md#routine-state)), and `accepted_exit_codes_json`, the exit codes the command accepts, which the process outcome is judged against ([operations.md](../protocol/operations.md#runstatus)), and commit. A run no longer in `starting` is not changed. For a poll it is the attempt record that must be in `starting`: the commit moves it to `running` with its `started_at` and its start on the flow's clock, `started_boot` and `started_continuous_ms`, read together with it, and, for an attempt after the first, sets only the run's `process_id` and `process_started_at`, to that attempt's process, since the run is already `running`. `process_started_at` is the instant the kernel records as the process's start, read while the process is still the runtime's child and the leader of its group; when the kernel gives none, the runtime's clock is recorded instead, which recognizes nothing later. The pair is what lets a later runtime recognize the process, and what the nested-run check compares against ([principals.md](../protocol/principals.md#nested-runs)).

### output

Captured chunks, after redaction, in batches: insert the `output_chunks` rows and set `runs.last_output_seq` to the last one, in one commit. A chunk is never sent to a client before the commit that holds it returns, so a client that reconnects by run ID sees the same sequence it saw live.

### cancel

- **Before the boundary**, for a run in `requested`, `awaiting_confirmation` or `queued`: the run becomes `cancelled` with `cancel_before_dispatch` 1, `ended_at` and the requester recorded, a pending confirmation becomes `invalidated`, and a scheduled run's occurrence becomes `blocked` with reason `cancelled`. Commit. Nothing starts.
- **After the boundary**, for a run in `starting` or `running`: record `cancel_requested_at`, `cancel_principal_id` and `cancel_before_dispatch` 0, and commit. The process group is then stopped ([baseline.md](../environment/baseline.md#stopping-a-run)), and the run's state is settled by the finish transaction.
- A run with a cancellation already recorded, or one in a terminal state, is not changed.

A flow's run after its boundary, and a step's runs in flight, are cancelled by [flow.cancel](#flowcancel).

### finish

The process has exited and its process group has been reaped, or it never spawned; the result file has been read and the artifact directory walked ([result-file.md](../results/result-file.md), [run-directories.md](../results/run-directories.md#admitting-artifacts)). A run no longer in `starting` or `running` is not changed.

1. Set the terminal state, `ended_at`, and every process outcome column: `succeeded`, `failed`, `cancelled`, `timed_out` (which of these, [baseline.md](../environment/baseline.md#stopping-a-run) decides), or `rejected` with `secret_unavailable` when no process ran.
2. Set `result_file` and `result_status`, and for a command that declares `outputs` set `outputs_accepted` ([result-file.md](../results/result-file.md#what-a-client-sees)), and insert the `run_results` row with the normalized, redacted result and the diagnostics. A missing or invalid file has no result: its `result_json` is the JSON text `null`, because SQL NULL there means retention removed the result. A run that started no process gets no row.
3. Insert one `artifacts` row per admitted artifact, with its size, its type and an `expires_at` of `admitted_at` plus the artifact expiry in force for the command. With metadata-only retention for the command, as it stood when the run started, every row is written already removed with reason `metadata_only`, `run_results.result_json` is NULL with `result_expired_at` set, no output chunk is stored, and `payloads_expired_at` is set. Such a run's output transaction stores no chunk, so no chunk of it is ever sent.
4. Commit.

Before step 1, in the same hold on the store and in its own commit, the runtime reclaims expired artifacts as the [retention](#retention) transaction does for them, so the budget admission reads is the one left after the reclaim ([run-directories.md](../results/run-directories.md#admitting-artifacts)).

A step run, and a poll's attempt, finish by [step.finish](#stepfinish), which is this transaction with the instance's next state; a flow's run ends by [flow.settle](#flowsettle).

Then, in the same hold on the store and before any client can see the run end, the runtime trims the run directory ([layout.md](layout.md#the-run-directory-over-a-runs-life)), posts the notices the run's end calls for ([core-screens.md](../design/core-screens.md#notifications)) and runs the [retention job](retention.md#the-job), so a client that sees the run end finds all three done. For a verification, it writes the `verifications` record in its own transaction once the last repetition has finished. A repetition that ended on its own and whose case names a verifier first gets the verifier's run, requested in its own request transaction with no request ID, while the verification is still `in_progress`; the record waits for that run too.

### recover

Runs once at startup, after the store is opened and before the chain is verified, in one transaction. It replays nothing.

| Found | Becomes |
|---|---|
| A run in `requested` or `awaiting_confirmation` | `rejected` with `confirmation_expired`; its confirmation `invalidated` |
| A run in `queued` | `cancelled` with `cancel_before_dispatch` 1 and no principal; its confirmation `invalidated`; its occurrence `blocked` with reason `runtime_restarted` |
| A run in `starting` or `running`, other than a flow's run or a poll's run between attempts | `interrupted_unknown` with `ended_at` now; an enabled schedule that owns it `paused` with `pause_reason` `interrupted_run`, the `paused` state's cause in [states.json](../scheduling/states.json) |
| A `presence_challenges` row that is unconsumed | Deleted |
| An `enrollments` row in `awaiting_person` past `expires_at` | `expired` |
| A verification in `in_progress` whose runs are all terminal | Its record written and its state set from the record, after this commit and before either endpoint serves an operation |
| A step run that isn't detached, settled by the first three rows, or a poll's attempt record in `queued`, `starting` or `running` | Settled as those rows settle a run, a queued attempt record `cancelled` and one past its dispatch `interrupted_unknown` with its poll's run, and `stopped_by` `restart` on the step run. Its instance: `pending` again with no run in flight, or `parked` on the person again, with the park it had, when it is a waiting step the person opened; settled `ran`, failed, when its run became `interrupted_unknown`. A poll's run past its first dispatch stays `running` between attempts, and when its attempt record was only `queued` |
| A detached run | Settled by the first three rows as a run of its own, with `stopped_by` `restart`; its instance stays `handed_off`, and its key stays held |
| A flow's run in `running` with a step run, or a sub-flow, that this recovery ended `interrupted_unknown` | Ended as [flow.settle](#flowsettle) ends it: `timed_out` when its `deadline_stopped_at` is set, otherwise `interrupted_unknown`, with every unsettled instance settled as [step.settle](#stepsettle) settles those of a stopped flow, with `flow_interrupted` in place of `flow_stopped` and no clean-up step run, so a poll's run between attempts ends `cancelled` and its instance `ran`, failed, and a row that holds others settles after them `ran`, as [step.settle](#stepsettle) settles it: the row as a whole of a step or scope with `for_each`, and a scope's item, each failed when a row it holds failed, and a scope's item also when one of its services never reported ready; each sub-flow still `running` under it ended first in the same way, from its own rows, and its instance in the flow settled `ran`, failed; when it ends `interrupted_unknown`, an enabled schedule that requested it paused as in the third row; and a sub-flow's instance in its parent settled `ran`, failed, so the parent ends too |
| Any other flow's run in `running` | Left running: its parked instances stay parked and its open offers open, and the coordinator's next evaluation resumes it |
| A deadline, a park's end or an open offer's end read in an earlier boot session | Re-anchored once: the continuous reading becomes now on the continuous clock plus the wall-clock reading less now on the wall clock, or now when that is negative, and the boot session becomes the current one ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md), point 5) |

The first three rows are the `policy` area's recovery table ([dispatch.md](../policy/dispatch.md#recovery-from-an-interrupted-dispatch)) with the scheduling consequences `spec/decisions/0001` adds, and the flow rows are what that table's flow rows write into the [flow tables](#flows). A stored process ID and start time let the runtime recognize a process of an interrupted run that is still alive; the run is `interrupted_unknown` whatever it finds, because its output and exit were never captured.

After the commit, and before it serves either endpoint, the runtime:

1. **Stops what an earlier runtime left running.** For every `interrupted_unknown` run with a stored process ID and start time, a process is recognized when the kernel reports a live process with that ID, that start time and this user, still leading the process group of that ID. The runtime stops each recognized group as [baseline.md](../environment/baseline.md#stopping-a-run) states, all at once, and records nothing: the run stays `interrupted_unknown`. A group whose leader has exited is not recognized, since nothing then tells it from a group that reused the ID, and its processes escape supervision, as a process that leaves its group does. Every run with a stored identity is checked, not only those this recovery settled, so a runtime killed between the commit and the stop leaves the next one the same work.
2. **Reconciles the run directories** to the store ([layout.md](layout.md#the-run-directory-over-a-runs-life)), once nothing an earlier runtime started can still write into them, and removes the scratch folder of every flow run that isn't running ([run-directories.md](../results/run-directories.md#a-flows-scratch-folder)).
3. **Runs the retention job** ([retention.md](retention.md)).


### write

A managed write (`ARCHITECTURE.md` §8.2), serialized with every other managed write.


1. Validate the content and check root containment by file identity. A failure records nothing.
2. **Transaction:** when the file's current revision has no `command_revisions` row with its bytes, insert one with origin `external`. Commit.
3. Write the new content to a temporary file in the same directory and rename it over the target, after confirming the target still has the expected revision. A changed target is `revision_conflict`, and the temporary file is removed.
4. **Transaction:** insert the `command_revisions` row for the new revision with the writing principal and origin `adoption` for `proposal.adopt`, `managed` for any other write; update the `catalogue_entries` row; insert the `request_dedup` row with the write's result. Commit.

A crash between 3 and 4 leaves a file the store has not recorded. The startup scan records it as an `external` revision, which is the honest description of what the runtime can then know.

The temporary file of step 3 is named `.<name>.<random>.overcoil-write`: a dot, the target's file name, a dot, 16 lowercase hexadecimal digits drawn at random, and `.overcoil-write`. The name never ends in `.md`, so no scan reads it. A crash between writing it and the rename leaves it beside the target. At startup, before the scan, the runtime removes every regular file whose name matches that pattern exactly, with `<name>` a command file's name, in the directories of each registered root that the scan reads, which are the only ones a write can target. It removes nothing else: not a similar name, not a directory or symbolic link with a matching name, and nothing where a write never reaches.

### export

The export following the files ([manifest.md](../export/manifest.md#following-the-files)): at start, after each catalogue change, and for `export.raycast` ([operations.md](../protocol/operations.md#exportraycast)), serialized with every managed write.

1. For `export.raycast`, read the request's `request_dedup` row: the same submission answers the recorded result and writes nothing, and any other use of the request ID is `request_id_conflict`. Build the shim of every present, valid command whose file lists `raycast` and that can be exported, from the served catalogue.
2. Read the `raycast_exports` rows in the export folder, and plan the export against them and the folder ([manifest.md](../export/manifest.md#exporting)).
3. Write and remove the files the plan names, each only while its path still holds what the plan saw.
4. **Transaction:** replace the folder's `raycast_exports` rows with the plan's rows, each written or unchanged one with `generated_at` now and every kept one as it was; for `export.raycast`, insert the `request_dedup` row with the result. Commit. When the runtime follows the files on its own and nothing was written or removed and no row changed, it commits nothing.

A crash between 3 and 4 leaves files the store has not recorded, or rows whose files were removed. The next export reads each as the plan's rules say: a file that holds exactly its shim with no row is left unchanged and recorded, one that doesn't is a `not_owned` conflict, and a row whose file is gone is dropped or written again. `export.status` reports a removed file's row as `missing` until then. A temporary file left beside a shim is removed by the next export that writes that shim.

### move

The one-time move of the Raycast exports into the command files ([approval.md](../policy/approval.md#buttons)). Migrating to version 21 ([migrate](#migrate)) inserts a pending `raycast_moves` row for each command the export manifest names, with the current chain and its last sequence number. The start after it, holding the writer before the export first follows the files, settles each pending row:

1. Find the command's one present file in the served catalogue, and check it as a managed write checks its target: root containment by file identity and its current revision. No present file is `missing`, a root that can't be read `unavailable`, several files claiming the ID `identity_conflict`. A file that already lists `raycast` is settled `listed`. A file that doesn't parse, or whose edited bytes wouldn't parse with the same executable and parameter-schema digests, is `invalid`.
2. When the command's admission in force admits the file's executable digest, [append](#append) a `file_move` record with `moved` `raycast`, that admission's generation and executable digest, and the full-file revision of the edited bytes, unless the chain already holds that record. A store in lockdown, or an append that fails, leaves the row pending and the file unwritten. Then, in a transaction, record the edited bytes' full-file revision in the row's `revision`. Commit.
3. Steps 2 and 3 of a [write](#write): the file's revision kept, then the edited bytes renamed over it while it still holds the revision step 1 read. A refusal is `refused`, or `unavailable` for a root that can't be read.
4. **Transaction:** settle the row `written`, or `not_written` with its reason; with `written`, insert the revision written with origin `managed` and no principal. Commit.
5. When a file was written, scan the roots again ([observe](#observe)) before the export follows the files.

A crash between 2 and 4 leaves the row pending. The next start settles it `written` when the file holds the revision step 2 recorded, and otherwise begins again from step 1, appending no second record. No row is inserted after the migration, so the move happens once. The rows decide nothing; the chain's record carries the approval over. While a row is pending, the export doesn't follow the files on its own ([export](#export)), so no shim is removed before its file could say `raycast`.

### archive

The person's `decision.archive_command` ([decisions.md](../policy/decisions.md#decisionarchive_command)), and a principal's `proposal.archive` ([operations.md](../protocol/operations.md#proposalarchive)), serialized with every managed write. The two differ only in step 2: a `proposal.archive` names its principal as `archived_by`, inserts the `request_dedup` row with its result in the same commit, and appends nothing, so it is refused, and nothing committed, when the command has an approval in force by the time of that commit. Its crash points are the same.

1. Check the file as a managed write checks its target: root containment by file identity, and the revision the decision names. A failure records nothing.
2. **Transaction:** insert the file's revision with its bytes, origin `external`, when the store holds no row for it; insert the `tombstones` row with `archived_at`, the root, the path, that revision and the app principal as `archived_by`; when the command has an approval in force, this is an [append](#append) of its `revocation`, with the tombstone as the decision's local row. Commit.
3. Re-read the file. When it still holds that revision, remove it and flush its directory; otherwise leave it.
4. The catalogue is scanned again: an `observe` transaction per root, which records the entry `missing`.

A crash after step 2 leaves the file in place with the tombstone and the revocation committed: the startup scan finds it present, so the command is not archived and its approval stays revoked, and archiving it again removes it. The tombstone never names bytes the store doesn't hold, because the revision is committed with it.

### restore

The person's `decision.restore_command` ([decisions.md](../policy/decisions.md#decisionrestore_command)), serialized with every managed write.

1. Read the command's latest tombstone that is not restored, and the bytes of its revision. Check the target as a managed write that expects absence. A failure records nothing.
2. Write the bytes to a temporary file beside the target and link it into place, as step 3 of a [write](#write) does for a creation.
3. **Transaction:** set the tombstone's `restored_at`; update the `catalogue_entries` row of the path. Commit.

A crash between 2 and 3 leaves the file in place and the tombstone unrestored: the startup scan finds the file present, so the command is not archived, and a second restore answers `already_exists`. No `command_revisions` row is written, since the tombstone's revision already has one.

### buttons

The person's `decision.set_buttons` ([decisions.md](../policy/decisions.md#decisionset_buttons)), serialized with every managed write.

Validate the edit, check containment, file identity and expected revision, and compute the proposed bytes. Use steps 2 and 3 of [write](#write), then commit the managed revision and catalogue entry with the app principal as writer. A switch that approves a version appends its admission, any re-acknowledgments and schedule changes in one transaction.
No client submission is created. After a crash a previously unrecorded replacement is recorded as external.

### schedule timing

The person's [timing decision](../policy/decisions.md#decisionset_schedule_timing) is serialized with every managed write and with schedule evaluation. Evaluate schedules before the checks. Validate the edit and derive the proposed file, schedule changes and re-acknowledgments. Replace the file once, then append the admissions and schedule changes together.
Evaluate schedules again after the commit.

### key record

`key.record` ([operations.md](../protocol/operations.md#keyrecord)): one commit that inserts the `key_records` row for the command ID with the calling principal and the time, and writes nothing when a row already holds the ID. In lockdown it is refused before it writes.

### secret slots

The four slot decisions ([decisions.md](../policy/decisions.md#secret-slots)). The row is the authority: a slot resolves only when the store lists it and the keychain holds its item, so an item no row names is never read.

Each decision's presence assertion is checked before anything is written ([presence.md](../policy/presence.md)).

- **set:** write the keychain item; a refused write ends the decision with nothing committed. Then, in one transaction, insert the `secret_slots` row with `created_at` and `rotated_at`, or set an existing row's `rotated_at`, and mark the decision's `presence_challenges` row consumed with `consumed_at`. Commit.
- **remove:** in one transaction, delete the `secret_slots` row and mark the decision's `presence_challenges` row consumed with `consumed_at`. Commit, then delete the keychain item.
- **import:** read every keychain item the slots of the import's entries that gave a value hold now, then write each slot's item in entry order. A refused read writes nothing; a refused write puts back each item written before it, the value read before or no item where there was none, and ends the decision with nothing committed. Then, in one transaction, insert or update each slot's `secret_slots` row as set does, move the `client_requests` row the import answers to `decided` with its `failures_json`, the entries that gave no value ([client requests](#client-requests)), and mark the decision's `presence_challenges` row consumed with `consumed_at`. Commit; a refused commit puts the items back the same way.
- **add:** as import does, for the one slot a typed value's request names and the value the runtime holds for it, with no `failures_json`.

### repair

A repair package ([corrections.md](../results/corrections.md)) and who may read it.

- **build:** `repair.build` reads the run, its dispatch record, its output and its revision's bytes, then in one transaction reads the request's `request_dedup` row: the same submission answers the recorded package and writes nothing, and any other use of the request ID is `request_id_conflict`. Otherwise it inserts the `repair_packages` row, with `shared_json` an empty array, and the `request_dedup` row naming it. Commit. A package never exists without the submission that consumed its request ID.
- **share:** `decision.share_repair_package` ([decisions.md](../policy/decisions.md#repair-packages)) checks the client against the chain, then in one transaction reads the package's row, refuses one that is gone or whose `package_json` retention cleared, and adds the client to `shared_json` when it isn't there. Commit. No record is appended.
- **write the file:** `decision.write_repair_file` ([decisions.md](../policy/decisions.md#decisionwrite_repair_file)) reads the package's row, refuses one that is gone, whose `package_json` retention cleared or that names no run, and writes the file outside any transaction: the document to `<run id>.json.partial` in `<support>/fixes`, of mode `0600`, then renamed over `<run id>.json`. Nothing in the store changes. A crash leaves the earlier file or the new one whole, and at most the partial file, which the next write for the run replaces and retention removes with the file.

### observe

A scan or a file-system event updates `catalogue_entries` for the files it saw and inserts a `command_revisions` row, origin `external`, for each revision it had not seen. Entries for files that are gone become `missing`; entries under an offline root become `unavailable`. The row of a path a command moved away from, or of a copy whose ID lives on at another path, is deleted; no other row is. A row is written only when what it records changed, so `observed_at` is when it last changed. One commit per root with a row to write, a row to delete or a revision to insert; a root with none commits nothing.

**When it runs** (`ARCHITECTURE.md` §8.1). A scan of every root runs at startup, after lost or coalesced file-system events, on wake, when a root's availability changes and after a decision that changes what the roots hold; a file-system event reads again below the directory it names. macOS can also lose an event under heavy file-system load and report no loss, in its live stream and its history alike, so the events don't bound how long a change goes unobserved. A **safety re-check** does: every 30 seconds, the settings catalogue's `runtime.check_seconds` ([settings.json](settings.json)), the runtime walks each root it may read, as the scan walks it, and compares each command file's device, inode, size and modification and status-change times with the ones the catalogue recorded when it last read the file, opening no file. Where they differ, where a file has no entry or the catalogue holds no such record of it, and where an entry's file is gone, the directory it is or was in is read again as an event naming that directory would have it read; more than 64 such directories of one root read the root again. A change is observed by the first re-check after it, at most 30 seconds after it happens plus the time the re-check and the read take; a root in which nothing changed reads no file and commits nothing. The catalogue records times only for a read at least 2 seconds after the file's last change, so a write a coarse file-system clock could hide in the same tick is never vouched for. Observing changes no grant: the valid-definition gate reads the file again at every dispatch whatever the catalogue holds ([gates.md](../policy/gates.md)), so a change not yet observed never runs under an approval of other bytes. What is read from the catalogue alone, such as a second file claiming a command's identity, what a listing shows or the schedules a file declares, can lag a lost event by that bound.

### schedule change

Pausing, resuming, revising or removing a schedule ([`decisions/0001`](../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md)), each made only when its row still has the state and revision the decision read. A `schedules` row's `state` is `proposed`, `enabled`, `paused` or `removed`, with the pause's cause in `pause_reason` while `paused`; the schedule's state as the scheduling area defines it is derived from the row, the chain and the command's present file ([schema.md](schema.md#facts-that-live-in-one-place)). A run of the schedule still queued when it is paused, edited or removed is cancelled before dispatch, and its occurrence `blocked` with reason `paused` and the pause's cause, `revised` or `removed`. Reconcile [independent eligibility](../policy/eligibility.md#schedules-buttons-and-flows) under the same serialization. Check current file identity, registration, script set, active authority and revision. Commit the cursor, revised definition, blocked occurrences and queue invalidations together. A lost basis invalidates dependent requests before any subsequent dispatch. Never use a stored schedule as authority.

- **pause:** `state` and `pause_reason`. The runtime's pause after an `interrupted_unknown` run is the recover transaction's; its pause of every enabled schedule when it observes a lockdown is this one, with cause `lockdown`.
- **resume:** the paused range since the cursor is recorded as one `skipped_occurrences` group with reason `paused`, the cursor moves to now, then `state` becomes enabled.
- **revise:** the paused range, if any, is settled the same way; `revision` increments, `definition_json` is replaced, `active_from_at` becomes now and the cursor moves to at least now, so the new revision's occurrences start after the eligibility boundary.
- **remove:** the paused range is settled, then `state` becomes removed. The row stays, and its `position` is free for a later entry.
- **restart:** the entry is unchanged in a version that qualifies without approval and that the schedule wasn't running on: `eligible_digest` becomes that version's executable digest, `active_from_at` becomes now and the cursor moves to at least now. A run still queued is cancelled, its occurrence `blocked` with reason `revised`. A paused schedule only takes the digest, so its pause and what came due during it stay as they were.
- **hold:** the version a schedule ran on without approval no longer lets it: `eligible_digest` becomes null, and a run still queued is cancelled, its occurrence `blocked` with reason `needs_review` and cause `eligibility_changed`. State, pause and cursor stay.
- **create:** a row at revision 1 in `state` enabled, with the entry's `position` and its definition, `active_from_at` and the cursor at the eligibility boundary. It is refused when a schedule of the command that isn't removed holds the position.

A create or a revision of an independently eligible version sets `eligible_digest` to its executable digest, and an approval's sets it to null. For such a version these are this transaction alone, one per schedule, after what is already due is settled ([occurrences.md](../scheduling/occurrences.md#evaluation)); for any other they are the approval of a version and happen in its append transaction, one row change for each entry of the version's file that differs from the schedule at its position ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). A person's pause and a resumption that appends a record are appends too, with the change above as their local row. A resumption of a pause the runtime made, while its enablement holds, appends nothing and is this transaction alone.

### schedule move

The one-time move of the schedules stored apart from the files into them ([schedules.md](../scheduling/schedules.md#moving-existing-schedules-into-the-files)). Migrating to version 20 ([migrate](#migrate)) inserts a pending `schedule_moves` row for each command with a schedule that has no `position` and isn't removed. The start after it, holding the writer before the scheduler starts, settles each pending row:

1. Read the command's schedules with no `position` that aren't removed, in ascending schedule ID order, and the chain: the ones to write are those its admission in force enabled, as schedules.md says. None is `none_in_force`. Find the command's one present file in the served catalogue, and check it as a managed write checks its target: root containment by file identity and its current revision. No present file is `missing`, a root that can't be read `unavailable`, several files claiming the ID `identity_conflict`, an executable digest other than the admitted one `changed`, a file that already holds `schedule` `scheduled`, and edited bytes that wouldn't parse with the same parameter schema digest, the admitted executable digest once `schedule` is taken out again, and exactly the entries written, `invalid`.
2. **Append** the `file_move` record ([append](#append)), unless the chain already holds the same one.
3. Steps 2 and 3 of a [write](#write): the file's revision kept, then the edited bytes renamed over it while it still holds the revision step 1 read. A refusal is `refused`, or `unavailable` for a root that can't be read.
4. **Transaction:** settle the row `written`, or `not_written` with its reason. With `written`, give each written schedule its entry's `position` and insert the revision written with origin `managed` and no principal. Remove every other schedule of the command step 1 read, as a [schedule change](#schedule-change) removes one, and insert its `schedule_moves_left` row. Commit.
5. When a file was written, scan the roots again ([observe](#observe)) before the scheduler starts.

A crash between 2 and 4 leaves the row pending. The next start settles it `written` when the chain holds a `file_move` for the command and its admission in force and the file holds the revision that record names, and otherwise begins again from step 1, whose record is the same one when the file is unchanged. A `file_move` whose file was never renamed covers nothing, since no file has its digest. No row is inserted after the migration, so the move happens once.

### retention

One transaction per batch: set the payload columns to NULL, delete the payload rows, and set `removed_at` and `removal_reason` on artifact rows, recording the instant in the matching `_expired_at` column. Commit. Only then delete the files ([retention.md](retention.md)).

### person's removals

The person's `decision.artifact` and `decision.state_reset` ([decisions.md](../policy/decisions.md#artifacts-and-routine-state)) append nothing.

- **Delete an artifact:** mark the row removed with reason `person` and commit; then delete the file and, when the run keeps no artifact, its run directory, as the [retention](#retention) transaction does, with the same crash behavior: a file left behind is deleted at reconciliation.
- **Protect an artifact:** set the row's `expires_at` NULL, in one commit.
- **Reset routine state:** with the store held, so no run of the command crosses the dispatch boundary, check that none is in `starting` or `running`; copy the directory to its backup and empty it; then record its measurement in `routine_state`, in one commit. A crash between the copy and the emptying leaves both; the next reset replaces the backup.

### problems

The problem log ([operations.md](../protocol/operations.md#problems), [decision 0037](../decisions/0037-keep-a-problem-log-that-points-at-what-went-wrong.md)). A run's or an occurrence's problem is inserted in the commit that settles what it points at, so no reader finds a refused or failed run, or a blocked occurrence, without its problem; it carries the command of the run, or of the occurrence's schedule.

- **A run's problem.** The commit that ends a run `rejected`, with any code but `confirmation_declined`, inserts a `run_rejected` row naming it, and the commit that ends a run `failed`, `timed_out` or `interrupted_unknown` a `run_failed` row: [request](#request), [expire](#expire), [dispatch](#dispatch), [finish](#finish), [recover](#recover), and the flow transactions that end a step run or a flow's run. It does so for a run a principal or the flow-run caller requested and for one taken from an offer. A run a schedule requested that is refused inserts none, since its occurrence's problem stands for it, and one that fails past its boundary inserts its `run_failed` row like any other. A run whose origin a verification requested inserts none.
- **An occurrence's problem.** The commit that settles an occurrence `blocked`, [claim](#claim), [dispatch](#dispatch) or [recover](#recover), inserts an `occurrence_blocked` row naming it, unless its reason is quiet: `overlap`, `revised`, `removed`, `cancelled`, or `paused` with cause `person`. A skipped group inserts none.
- **A refused decision's problem** is inserted in a commit of its own, after the approval endpoint decided the refusal and before it answers it, holding the error object it answers, the decision's own operation, whether its challenge or the decision itself was refused, and the command the decision names. Nothing else is written, and the commit appends nothing to the chain. A commit that fails leaves no problem, and the refusal is answered all the same. [operations.md](../protocol/operations.md#what-records-a-problem) says which refusals record one.
- **Resolution** happens in the commit that resolves. It sets `resolved_at` and `resolved_by` on each open problem of the command that the commit resolves: the commit that ends a run `succeeded` (the [finish](#finish), or a flow transaction ending a step run or a flow's run) resolves the problems of that run's command recorded before the run was requested, other than refused decisions, as `later_success`; the [append](#append) of an admission resolves its command's problems as `approved`; the [archive](#archive) as `archived`; and a decision's own commit resolves the refused decisions of the same operation about a command it names by `command_id`, or of that operation when they name none, as `decided`: the [append](#append) for a decision that appends records, and the archive for `decision.archive_command`. A decision that commits otherwise, appending no record, resolves them in a commit of its own once its decision has committed and before it is answered, so a crash between the two leaves them open, never resolved by a decision that didn't commit.
- **Deletion** is the [retention](#retention) job's, past the problem lifetime ([retention.md](retention.md#limits)).

### migrate

Covered in [migrations.md](migrations.md#opening-a-store): a backup, then every pending step in one transaction.

## Flows

A flow's coordinator decides from rows, never from memory ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)). Each evaluation reads the flow's run, its `flow_runs` row and captured sources, its instances in `flow_steps`, their step runs, poll attempt records and offers, the chain facts and one reading of each clock, and makes its next move through one of the transactions below. Each is one `BEGIN IMMEDIATE ... COMMIT` on the writer, so a crash leaves only what a commit made durable, and the next evaluation reads it again. [crash-points.json](crash-points.json) names each one's points.

- **Clock readings.** A flow's deadline, a park's end and an offer's end are each written as three readings taken at the commit that sets them: the boot session (`_boot`), the continuous clock in milliseconds (`_continuous_ms`) and the wall-clock instant (`_at`). Within a boot session the continuous reading alone decides when each is due, so setting the wall clock moves none of them. The wall-clock reading is the one the protocol reports, and the one a new boot session re-anchors from ([recover](#recover)).
- **Instances.** An instance's row is inserted once every step it follows has settled ([step.begin](#stepbegin)), so a step still waiting on them has none. An instance of a call step or a service holds the protocol's lane in `lane` ([operations.md](../protocol/operations.md#step-rows)), and `began_at` is the protocol's: set by the commit that first moves it out of `pending`, and kept. A scope's row, and the row of a step with `for_each` as a whole, has no run of its own: its `lane` stays `pending` until it settles, what it waits on is read from its items' and inner steps' rows, and it takes `began_at` in the commit that first moves one of them out of `pending`. An instance holds at most one run in flight, in `active_run_id`. The store refuses a step run's `flow_step_runs` row for an instance that holds one, and a change of `active_run_id` from one run to another, so a second claim of it can't commit while the first is in flight.
- **Step runs.** Every step run is a `runs` row with `requested_by` `flow` and a `flow_step_runs` row naming its instance, attempt and claim, which together are unique, so no claim is made twice. A poll is one such run, with a `poll_attempts` row per attempt, each with its own claim and its own `dispatch_records` row.
- **Inputs.** The store holds no sensitive value a flow's run or a step binds, as for any run ([layout.md](layout.md#never-persisted)): a step run's inputs are masked in `runs.inputs_json`, and an offer's are commitments in `offers.inputs_json`, so a sensitive flow input doesn't outlive a restart ([step.claim](#stepclaim)).

### flow.dispatch

The [dispatch](#dispatch) transaction for a flow's run, a sub-flow's included, at its boundary ([flows.md](../policy/flows.md#at-the-flows-boundary)). Steps 1 to 4 are that transaction's, with each child's pin among the gate facts it reads, and a sub-flow refused there settles its instance in its parent as [step.dispatch](#stepdispatch) settles a refused step run's. A flow's run takes no place in the running limit ([dispatch](#dispatch), step 4), so it never waits for one. Dispatched:

1. Insert one `flow_captures` row per child, naming the revision of the child's present file that the transaction checked; the catalogue holds its bytes ([observe](#observe)).
2. Insert the `dispatch_records` row, whose prepared invocation names the pins that match; move a confirmation to `used`, or record the scope use; set a scheduled run's occurrence to `dispatched`.
3. Insert the `flow_runs` row with the deadline: the readings of the commit's instant plus the flow's `timeout_seconds`.
4. Set the run to `running` with `started_at`. A flow's run spawns no process, so no [started](#started) transaction follows. Commit.

Then the runtime creates the flow's scratch folder when it owns one ([run-directories.md](../results/run-directories.md#a-flows-scratch-folder)), before it begins a step.

### step.begin

The coordinator takes a step up once every step it follows has settled. In one commit it inserts the row of each of its instances, with `began_at` the commit's instant when the row leaves `pending` in it, as one of these:

- **settled**, when no run will be requested: `skipped` for a condition that doesn't hold, an unavailable input, a stop, a failure that stopped its list, `person: skip` in an unattended flow run, or a service of its scope that never became ready; `refused` for an invalid binding or a list longer than `max_items`; or `offered` for `person: offer` on a step without `detach`, after which the commit inserts the instance's open offer, with its end its step's offer lifetime on as clock readings ([flows.md](../policy/flows.md#offers)); a detached step's offer is its hand-off's ([step.hand_off](#stephand_off)). A flow case's run makes no offer and parks nothing on the person ([verification.md](../results/verification.md#a-flow-case)): its offering step settles `offered` alone, a detached one once its `dedupe_key` binds, settling as an input that doesn't bind when it doesn't, and its waiting step settles `skipped` with `wait_expired` when its stub doesn't open it, as its wait would end unopened, and is `pending` when it does;
- **parked** on the person, for a waiting step outside a flow case's run, with `parked_at` and its `wait_seconds` as clock readings;
- **pending**, to be claimed, handed off or given its leases;
- for a step with `for_each` whose list was read: its row as a whole, `pending`, and one `pending` row per item, which nothing rewrites, so a restart reads the same items again.

### lease.take

For a pending item of a scope with `leases`, before its services start ([flows.md](../results/flows.md#leases)), in one commit: when every lease name has a free integer, insert one `flow_leases` row per name, holding the lowest integer of the range that no row holds under that name, and clear the item's `lease_wait_at`; otherwise set `lease_wait_at`, when it is null, and insert nothing. Items waiting for the same name take them in `lease_wait_at` order: the item takes only from the integers left once each item whose `lease_wait_at` is earlier, in that order, has set aside those it would take now when every one of its names has one free. An item's rows are deleted in the commit that settles it ([step.settle](#stepsettle)), and a flow's in the commit that ends it.

### step.claim

The request of a step run by the flow-run caller, for a pending instance whose inputs bind, before any slot is taken. It has no request ID, so it writes no `request_dedup` row.

1. Insert the `runs` row in state `requested`, with `requested_by` `flow`, the captured revision of the child, its digests and the masked inputs, and `flow` 1 for a sub-flow's run, which is a flow's own run; then its `flow_step_runs` row: attempt 1 and claim 1 for the instance's first run; the same attempt and the next claim when its last run ended before its boundary without settling it, because a restart ended it or because its confirmation ended without a dispatch and parked a waiting step on the person again; or the next attempt and claim 1 for a retry.
2. Set the instance `active` with its run in `active_run_id`.
3. Apply every gate, as the [request](#request) transaction does. A refusal leaves the run `rejected` and settles the instance `ran`, failed. A confirmation the step run's policy needs leaves the run `awaiting_confirmation` with its `confirmations` row, except in an unattended flow run, where the run is refused with `confirmation_expired` ([flows.md](../policy/flows.md#at-each-steps-boundary)). Otherwise the run is `queued`.
4. Commit.

While the runtime drains, a claim writes nothing, a poll's later attempt included, and so does a person's open ([wait.answer](#waitanswer)), whether or not the step's inputs bind: the drain is read inside the transaction, so no step run or attempt record is recorded once the drain is answered ([decisions.md](../policy/decisions.md#draining)).

A poll's run is claimed with its first `poll_attempts` row, attempt 1 and the run's claim, in `queued`. Each later attempt of a poll whose run has passed its first dispatch is claimed by inserting its own `poll_attempts` row in `queued`, with the next attempt and claim 1, or the next claim after a restart cancelled the last record, and setting the instance `active` again with the poll's run, which stays `running`.

A flow case's run requests no step run ([verification.md](../results/verification.md#a-flow-case)). Each instance the coordinator would claim, in the order and within the limits it claims in, is played instead, and in one commit of its own, as [step.settle](#stepsettle) writes a settlement, it settles `ran`, failed or not as the case plays it. A detached instance whose inputs and `dedupe_key` bound is played the same way and settles `handed_off`, with no `flow_step_runs` row, so it holds no key and counts against no cap; `handed_off` is written by [step.hand_off](#stephand_off) in every other flow's run.

An instance that has had a run, and whose next run or attempt can't bind its inputs because one of them reads a sensitive flow input a restart lost ([flows.md](../format/flows.md#when-an-input-isnt-available)), is claimed no more: in one commit it settles `ran`, failed, and a poll's run ends `cancelled` with `ended_at` and `stopped_by` `restart`.

### step.dispatch

The [dispatch](#dispatch) transaction for a step run, or for a poll's attempt record, in `queued`. The caller gate reads the flow's run, its `flow_runs` row and the chain inside it, and the deadline on the continuous clock, so nothing that stops the flow can commit between the check and the dispatch ([flows.md](../policy/flows.md#the-flow-run-caller)). A step run waits in `queued`, with nothing written, behind the runs of its command outside its flow run ([flows.md](../policy/flows.md#conflicts-and-exclusive)), as it waits for the running limit and an `exclusive` name.

- **Refused:** as the dispatch transaction refuses a run, with `stopped_by` `flow_stopped`, or `flow_deadline` past the deadline, when the caller gate refused it for a stop of its flow. A poll's attempt record is `rejected` or `cancelled` with its run. The instance settles `ran`, failed, in the same commit. A poll's later attempt is never refused for a deadline [flow.deadline](#flowdeadline) has yet to commit, the flow's own or that of a flow above it: its run dispatched at its first attempt, so it waits in `queued`, with nothing written, and the coordinator's next evaluation of the flow commits the deadline, which ends the run `timed_out` with `stopped_by` `flow_deadline` as it ends any run past its boundary. A deadline that falls due during the attempt's turn at its boundary therefore ends the run as one due before it does.
- **Dispatched:** as the dispatch transaction's step 5, its `dispatch_records` row numbered `dispatch` 1, or for a poll's attempt the run's next number, which the attempt record names. The run, or the attempt record and the run for a poll's first attempt, becomes `starting`; for a poll's later attempt only the attempt record does, and the run stays `running`. A poll's later attempt also deletes the run's `output_chunks` rows in the same commit, so the run keeps only its last attempt's output, and `last_output_seq` counts on. Commit.

Then the run directory, the secrets and the spawn follow as for any run, and the [started](#started) and [output](#output) transactions record the process and its output, for a poll's attempt as [started](#started) states.

### step.ready

A service's run reported ready ([flows.md](../results/flows.md#readiness)): set `ready_at` and `ready_json`, the readiness value, on its `flow_step_runs` row, in one commit. No inner step of its scope item begins before every service of the item has its commit.

### step.finish

The [finish](#finish) transaction for a step run, or for a poll's attempt, with the instance's next state in the same commit:

- **A step run ended:** that transaction's steps 1 to 3, with `stopped_by` set when its own timeout, a readiness timeout, a cancellation, the flow's deadline or its scope's end stopped it. A step run that isn't detached and whose result was read also gets `outputs_json`, its accepted outputs or NULL when it has none, and `deliverables_json`, the deliverables its result reported, whatever its command's retention. Its instance settles `ran`, with whether it failed; or, for a retry its step allows, `parked` on `next_attempt` with `parked_at` and its `delay_seconds` as clock readings, or `pending` when the delay is 0. Until its next attempt is claimed, the instance is between a retry's attempts, parked or, once [park.end](#parkend) ended the park, pending again: the pending instances with a `dispatch_records` row for a step run of theirs that isn't detached, which tells them from an instance whose first run hasn't crossed its boundary, one a restart reopened before it included.
- **A poll's attempt ended:** the attempt record's state, `ended_at` and `until_held`. When the attempt failed, its `until` held, or its next attempt would be due once `max_seconds` has passed since the first attempt started, the poll's run ends with this attempt's outcome and result and the instance settles `ran`, failed when the attempt failed or its `until` didn't hold; otherwise the instance is `parked` on `next_attempt` until the next attempt is due, `every_seconds` after the commit, and the run stays `running`. The next attempt would be due once `max_seconds` has passed when the flow's clock at the commit, `every_seconds` later, is at least `max_seconds` after the start of the earliest attempt record that started: its continuous reading decides within its boot session, and its `started_at` on the wall clock in a later boot session or when it has none, as a re-anchored reading would ([recover](#recover)).

A sub-flow's run ends by its own [flow.settle](#flowsettle), which settles its instance in its parent in the same way.

### step.settle

The settlements that need no run, in one commit per evaluation:

- the row of a step with `for_each` as a whole once its items settled, and a scope item's row once its inner steps settled and its services' runs ended, each `ran`, failed when an item, an inner step or a service failed ([flows.md](../results/flows.md#how-a-step-settles)); a scope item's `flow_leases` rows are deleted in the same commit;
- `stopped_by` `scope_end` on each service's run of a scope item whose inner steps all settled, before the runtime stops those still running;
- each pending instance a failure keeps from starting under `on_failure: stop`, skipped with `stopped_by_failure`; an instance between a poll's or a retry's attempts has started, so a failure never keeps it from its next attempt, and only a stop of its flow settles it, as below;
- once its flow is stopped ([flows.md](../policy/flows.md#the-flow-run-caller)): each pending instance, and each parked on the person, skipped with `flow_stopped`, except the clean-up steps that still run and an instance between a poll's or a retry's attempts; and each instance parked on `next_attempt`, or pending between a poll's or a retry's attempts, settled `ran`, failed, a poll's run, which has no process, ending `cancelled` with `stopped_by` `flow_stopped`. A cancellation ends its flow's polls between attempts itself ([flow.cancel](#flowcancel)).

### park.end

A parked instance whose end is due on the continuous clock, in one commit: one parked on `next_attempt` becomes `pending`, and one parked on the person settles skipped with `wait_expired`.

### step.hand_off

A detached instance whose inputs and `dedupe_key` bound, in one commit that decides in the order [operations.md](../protocol/operations.md#detached-runs) gives, or that writes nothing while the runtime drains, as [step.claim](#stepclaim) says:

- **The key is held:** the instance settles skipped with `deduplicated`, naming the run or the offer that holds the key in `duplicate_of_run_id` or `duplicate_of_offer_id`.
- **For the person:** a step with `person: offer` settles `offered` with `person_offer`, whatever its caps, and the commit inserts its open offer with the key.
- **Over a cap:** the instance settles `offered` with `live_cap` or `daily_cap`, and the commit inserts its open offer with the key.
- **Handed off:** as [step.claim](#stepclaim), with `detached` 1 and the key on the `flow_step_runs` row, and the instance settled `handed_off`, with no run in flight.

Who holds a key and how many runs count against each cap, as [operations.md](../protocol/operations.md#detached-runs) defines them, are read inside this commit from rows, never kept apart ([schema.md](schema.md#facts-that-live-in-one-place)): the step's `flow_step_runs` rows with `detached` 1 and its `offers` rows with a key, each under a flow run of the same command, with the detached runs' `state` and `requested_at` and the offers' `state` and `closed_at`.

### wait.answer

`decision.answer_wait` ([decisions.md](../policy/decisions.md#decisionanswer_wait)), for an instance parked on the person, in one commit:

- **open:** as [step.claim](#stepclaim), which ends the park: the instance becomes `active` and keeps its `parked_at` and its end, so it parks again within its original lifetime when the run's confirmation ends without a dispatch ([expire](#expire)), and settles `ran`, failed, when the person declines it ([confirm and decline](#confirm-and-decline)). Opened again, it is claimed under the next claim.
- **skip:** the instance settles skipped with `person_skipped`.

### offer.close, offer.take and offer.dismiss

- **offer.close:** the runtime closes each open offer whose end is due on the continuous clock as `expired`, and each whose child's current generation isn't the one it holds, or is revoked, or, for an offer that rests on none, whose child's present file has another content revision than the flow captured, or whose child has an unrestored tombstone no older than the offer, as `child_changed`, with `closed_at`, in one commit. It runs before it answers `offer.list` or `run.steps` and before a take or a dismissal, and when an offer's end is due.
- **offer.take:** `decision.take_offer` ([decisions.md](../policy/decisions.md#decisiontake_offer)) is the [request](#request) transaction for the app principal's run of the offer's child, and the same commit sets the offer `taken`, with `closed_at` and the run in `taken_run_id`. When the conflict check it reads would refuse the run with `already_running`, it writes nothing: no run, no deduplication row, and the offer stays `open`. While the runtime drains it writes nothing: the drain is read inside the transaction, so no run is recorded once the drain is answered ([decisions.md](../policy/decisions.md#draining)).
- **offer.dismiss:** `decision.dismiss_offer` sets the offer `dismissed`, with `closed_at`, in one commit.

### flow.cancel

`run.cancel` of a flow's run after its boundary, or with `step`, of a step's runs in flight ([operations.md](../protocol/operations.md#runcancel)), in one commit: for a flow's run, the [cancel](#cancel) transaction's write on it; and for each step run it cancels, the cancel transaction's write with `stopped_by` `cancellation`, its instance settled `ran`, failed, when the run is cancelled before its boundary. A poll's run with no attempt record in `starting` or `running` has no process to stop, so it ends in the same commit: its `queued` attempt record, if any, `cancelled`, the run `cancelled` with `ended_at` and `stopped_by` `cancellation`, and its instance settled `ran`, failed. The runtime stops each run past its boundary once the commit returns. Pending and parked instances of a cancelled flow are then settled by [step.settle](#stepsettle).

### flow.deadline

The flow's deadline is due on the continuous clock. In one commit ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md), point 6):

1. Set `deadline_stopped_at`.
2. Cancel before dispatch each step run of the flow not past its boundary, and each attempt record in `queued`, with `stopped_by` `flow_deadline`, their instances settled `ran`, failed. A poll's run whose later attempt record is `queued` dispatched at its first attempt and has no process, so it isn't cancelled before dispatch: it ends `timed_out` with `stopped_by` `flow_deadline`, the only way a deadline ends it ([step.dispatch](#stepdispatch)).
3. Settle each pending instance, and each parked on the person, skipped with `flow_deadline`, clean-up steps included, except an instance between a poll's or a retry's attempts and a row that holds others; and each parked on `next_attempt`, or pending between a poll's or a retry's attempts, `ran`, failed, a poll's run, which has no process, ending `timed_out` with `stopped_by` `flow_deadline`. Then a row that holds others settles after them as [recover](#recover) settles it, once every row it holds has settled; one that holds a row still unsettled stays `pending`, and [step.settle](#stepsettle) settles it once that row has.
4. Set `stopped_by` `flow_deadline` on each step run past its boundary, and do the same for each sub-flow running under it, in its own rows. Commit.

The runtime then stops each of those runs, which finish `timed_out` by the timeout row of [baseline.md](../environment/baseline.md#stopping-a-run). Open offers stay open.

### flow.lockdown

The coordinator finds a flow's run `running` while the store is in lockdown, with `lockdown_stopped_at` null, or `decision.recover` does, for each such run, before it replaces the chain ([chain.md](../policy/chain.md#recovery)). In one commit it sets `lockdown_stopped_at` to the instant the runtime observed the lockdown, the `since` that `runtime.status` reports, so the stop is still reported once the lockdown and the runtime that observed it are gone ([operations.md](../protocol/operations.md#a-flows-first-stop)). It writes nothing else: lockdown stops the flow through the caller gate ([flows.md](../policy/flows.md#the-flow-run-caller)), and [step.settle](#stepsettle) settles what that stop keeps from starting.

### cleanup.skip

`decision.skip_cleanup` ([decisions.md](../policy/decisions.md#decisionskip_cleanup)), for a flow's run in `running`, in one commit:

1. Unless the flow's run has a cancellation recorded, [flow.cancel](#flowcancel)'s write for the flow's run, with the app principal: the cancellation on the flow's run, and on each step run of it that hasn't ended, at any depth of its sub-flows, a clean-up step's included.
2. Each clean-up step of the flow, at any depth of its scopes and sub-flows, with no run claimed, settles skipped with `person_skipped`, its row inserted when it has none. Commit.

The runtime then stops each step run past its boundary that step 1 reached, as after [flow.cancel](#flowcancel), and its pending and parked instances are settled by [step.settle](#stepsettle).

### flow.settle

Once every step, service and scope of a flow's block has settled, in every instance it began, in one commit:

1. Set the run's state by [flows.md](../results/flows.md#the-flows-state), `deadline_stopped_at` deciding its first row, with `ended_at`, `result_file` `composed`, `result_status` the flow result's task status and, for a flow that declares `outputs`, `outputs_accepted`, whether every one is available; insert its `run_results` row, whose `result_json` is the flow result, with empty diagnostics and `read_at` the commit's instant; set `continued_past_failure`.
2. Mark removed, with reason `flow_ended`, every artifact not yet removed of the flow's step runs that `keep` doesn't keep ([flows.md](../results/flows.md#artifacts-and-keep)). A run with `detached` 1 is left out, and so is everything under it when it is a flow's, since its artifacts follow its own command. A sub-flow's run has no artifact of its own: when `keep` names its step, what the sub-flow's own end left stays; otherwise the step runs under it, at every depth and leaving out detached ones, are marked as the flow's own are.
3. Delete every `flow_leases` row of the flow, and set `outputs_json` and `deliverables_json` NULL on every step run of it.
4. For a sub-flow, settle its instance in its parent as [step.finish](#stepfinish) settles a step run's, and set `outputs_json` on its own `flow_step_runs` row to its flow result's `outputs`, NULL while they are null, as a step run's finish records its accepted outputs. Commit.

Then the runtime deletes the files step 2 marked, and the run directories left with no artifact, as after the [retention](#retention) transaction, and removes the flow's scratch folder once no step run of it has a process left.

## Between the store, the keychain and the file system

| Pair | Order | A crash between them leaves |
|---|---|---|
| Policy record and keychain head | Head written inside the append transaction, before its commit | The keychain ahead of the store: `head_behind`, lockdown, recovery with presence. Never a record the keychain does not vouch for |
| Dispatch record and run directory | Commit, then create the directory | A `starting` run with no directory: `interrupted_unknown`, and no directory to reconcile |
| Artifact files and artifact rows | The command writes files during the run; the finish transaction admits them | Files with no rows: deleted at reconciliation. Nothing a row names is missing, because the row was written after the file |
| Payload rows and payload files | Rows marked, commit, then files deleted | Marked rows with files present: the files are deleted at reconciliation |
| Prior revision and file rename | Revision row committed, then rename | A durable prior revision and an unchanged file |
| File rename and new revision | Rename, then revision row | A file the scan records as an external edit |
| Tombstone and file removal | Tombstone and revision committed, then the file removed | A file the scan finds present beside an unrestored tombstone: the command is not archived, and its approval stays revoked |
| Restored file and tombstone | File linked into place, then the tombstone restored | A file the scan finds present beside an unrestored tombstone: the command is not archived |
| Secret item and slot row, when set | Item written, then the row committed | An item no row names: no run resolves it, and the next set of the slot replaces it. A slot that had a row keeps it and holds the new value |
| Slot row and secret item, when removed | Row removed and committed, then the item deleted | An item no row names, as above |
| Flow dispatch and scratch folder | Commit, then create the folder | A running flow with no instance and no folder: the evaluation that resumes it creates the folder before it begins a step |
| Flow end and scratch folder | Commit, then remove the folder once no step run of the flow has a process left | A folder whose flow run isn't running: removed at startup |
