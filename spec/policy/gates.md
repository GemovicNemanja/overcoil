# Gates

Every run passes every gate, whoever asked for it: a person in the app, an agent through the command-line tool or MCP, a shim, a schedule or a verification (`ARCHITECTURE.md` §4.2). [gates.json](gates.json) is the single registry of the gates, their order, the fact each one establishes and the error codes each can produce. This document states the rules the registry can't hold.

## Order and outcome

- **The registry's order is the evaluation order**, and the first gate that fails decides the outcome. It continues the operation's own check order that [errors.md](../protocol/errors.md#choosing-the-code) gives, so references, expected revisions and input binding are already settled before the first gate runs. The one exception is the valid-definition gate's availability: a command whose file isn't present, archived included, or whose root can't be read is refused with `command_unavailable` before its inputs are bound, since it has no declarations to bind them against ([operations.md](../protocol/operations.md#runrequest)).
- **A refusal is a record.** A run refused at a gate is recorded in state `rejected` and keeps the error object as its rejection ([operations.md](../protocol/operations.md#runrequest)). The refusal names the gate's code and never the value of an input.
- **A gate that fails at the boundary refuses the run**, except the caller gate: when the requesting principal's enrollment is no longer current, the run is cancelled rather than rejected, with `before_dispatch` true and no principal named, because the person withdrew it. That is what happens to a revoked principal's runs that have not reached the boundary ([principals.md](../protocol/principals.md#revocation)).
- **Every gate is evaluated twice**: once when the run is requested, and again inside the dispatch transaction ([dispatch.md](dispatch.md#the-dispatch-transaction)). The second evaluation is the one that authorizes the run.

## What each gate settles

**Valid definition.** The runtime reads the command's current source, validates it, and confirms that exactly one file claims the command's identity. At the boundary it reads the source again and compares the executable digest with the one the preparation captured. An edit that leaves the executable digest alone passes this gate; because the full-file revision is inside the invocation fingerprint, that edit still invalidates a pending confirmation, while a run inside a scope proceeds ([dispatch.md](dispatch.md#invocation-fingerprint)).

**Integrity.** Every policy record named in the prepared invocation's basis verifies against the chain, the chain verifies from its first record, and its head matches the head the keychain holds ([chain.md](chain.md)). A record that cannot be verified, a head that cannot be read and a key that cannot be read are all failures of this gate.

**Admission.** Check [eligibility](eligibility.md#one-evaluation) on all paths first within this gate. This includes script review on admitted versions. Independently eligible runs pass this gate with no admission. A pending review refuses the affected invocation with `not_approved` and reason `script_review`. No other gate is waived.

**For admitted work.** The command's current admission generation names this executable digest, this parameter schema digest, this root registration and these profile revisions, and no revocation covers it. An admission generation that has been superseded never authorizes anything again, so restoring an older file from a backup restores no approval: the older file's executable digest is not the current generation's. A separate exception is a case run of a proposal verification the person requested in the app ([decisions.md](decisions.md#decisionverify_proposal)), while the file still has the executable digest that verification recorded: it holds under the proposal basis that decision states, which always asks for a per-run confirmation, and no other request reaches it. A run without approval ([approval.md](approval.md#commands-that-need-no-approval)) also passes this gate with no admission, while every condition that makes it one holds; when one stops holding the gate refuses it with `not_approved`.

**Enabled.** No current `command_disable` record sets `disabled`, and the file's `enabled` member is not `false`. `enabled` is excluded from the executable digest ([digests.md](../format/digests.md#executable-digest)), so this gate reads it from the current source at every dispatch.

**Caller.** The requester may still ask for this run. For a principal, its enrollment record is current, it holds `runs.request`, and its session is not nested; for a principal of kind `raycast` or `stream_deck`, the command's current file also lists its button in `buttons`, and a run whose file no longer does is refused with `command_not_found` ([principals.md](../protocol/principals.md#capabilities)). The app principal has no enrollment record: the approval endpoint identifies it by its code signature ([transport.md](../protocol/transport.md#approval-channel)), so the gate holds for it as if it were enrolled with `runs.request`. Its runs pass every other gate and policy like any other. For a schedule, its latest enablement record, when there is one, neither pauses it nor names another command: the admission gate rechecks the current basis, including [independent eligibility](eligibility.md). A schedule kept from before schedules moved into the files whose enablement names a superseded generation is blocked before every gate ([occurrences.md](../scheduling/occurrences.md#from-occurrence-to-run)). For a verification, the principal that requested it still satisfies the same conditions.

**Invocation.** Either the bound inputs fall inside the current scope ([admission.md](admission.md#scopes)), or a confirmation for this run and this invocation fingerprint was used inside the dispatch transaction ([dispatch.md](dispatch.md#confirmations)). An invocation with neither is refused with `confirmation_expired`, which is also what a confirmation that is missing, spent, out of date or bound to something else gives. The run setting in force is read through [policies.json](policies.json)'s `recorded` table: inside the scope a run is `automatic`, and otherwise `touch_id`, whose confirmation was answered with a presence assertion ([approval.md](approval.md#the-run-setting)).

## Flows

A flow's run and each of its step runs pass every gate above, read as [flows.md](flows.md#gates) states: the flow's boundary captures the flow and every child it pins and checks each pin, and each step run rests on its child's pinned generation and its step grant, with the runtime's flow-run caller as its requester. A boundary check whose `code` is null never refuses: while its fact doesn't hold the run waits in `queued`, and it is checked again at the next evaluation.

## Failing closed

- **A fact the runtime cannot establish blocks dispatch.** There is no cached definition when a file cannot be read, no default grant when a record is missing, no plaintext value when a secret cannot be resolved, and no proceeding on a gate whose status is unknown.
- **Nothing dispatches in lockdown.** The integrity gate refuses every run with `integrity_lockdown` until a person recovers ([chain.md](chain.md#lockdown)).
- **No gate is skipped for any surface.** A verification run is an ordinary run through every gate, and so is a scheduled one.

## Full Disk Access

The Full Disk Access boundary check keeps a run from reaching a protected location the runtime can't read without a dialog (`ARCHITECTURE.md` §2.5, [decision 0008](../decisions/0008-probe-full-disk-access-before-dispatch.md)). The `environment` area defines the locations, what an invocation names and how a path is placed ([baseline.md](../environment/baseline.md#protected-locations)).

- **The check is the probe of decision 0008,** made by the runtime helper from its own process, since the privacy daemon judges the helper and everything it spawns as `Overcoil.app`. It is made at startup, which also lists Overcoil in the Full Disk Access pane, each time the privacy daemon posts `com.apple.tcc.access.changed`, on every evaluation of a run's gates: when the run is requested, when it is previewed, and inside its dispatch transaction, scheduled or not, and when `runtime.status` is read and the latest check is 5 seconds old or more, which the app does every 2 seconds and whenever it becomes active, so a grant the notification never announced still reaches the app. The result is the runtime's latest check, which `runtime.status` and `doctor` report; `doctor` never makes one ([operations.md](../protocol/operations.md#diagnostics-and-events)).
- **Only the helper checks.** A runtime that is not the helper's bundle, such as `overcoil serve` in a terminal, can't learn Overcoil's grant, since the terminal is what the privacy daemon would judge; its check is `unknown`.
- **It fails closed.** A check that is `missing` or `unknown` leaves preparation outside every protected location, and a run whose invocation names one is refused with `full_disk_access_missing`. A search for the executable that would have to look inside one is refused with the same code where the executable check stands, since without the grant it can't be made.
- **A run without approval** needs the grant exactly when it starts under Overcoil's responsibility because its file fixes a protected location ([eligibility.md](eligibility.md#what-a-run-without-approval-gets)), and this check then holds for it as for an approved run. Every other one is started disclaimed and names no protected location, so the check holds for it whatever the grant's state.
- **A run that names no protected location runs without the grant.** A Mac whose management blocks Full Disk Access still runs every such command.
- **The volume check follows,** with the grant: a path the invocation names on a volume under `/Volumes` that isn't mounted, or whose top folder can't be read, refuses the run with `volume_unavailable`, before anything is spawned, so a scheduled run on an ejected drive is blocked with that reason ([baseline.md](../environment/baseline.md#protected-locations)).
- **The operating system stays the second line.** A grant switched off between the boundary and a read, or a path the invocation doesn't name, meets macOS's own refusal or dialog, and the run's timeout ends a wait on the dialog.

## Keychain reads on a dispatch path

A keychain item is gated by its access control list and by its partition list, and a caller that satisfies neither is not refused: the lookup blocks until a person answers a dialog ([`decisions/0002-sign-everything-with-one-identity.md`](../decisions/0002-sign-everything-with-one-identity.md)). A run started by a schedule has nobody to answer, so an unbounded lookup turns a missing grant into a stuck job instead of a refusal.

- **Every keychain read the runtime makes on a dispatch path is non-interactive.** It asks for a lookup that returns an error rather than prompting, and a lookup that would need a person is a failure of the check that asked for it.
- **That covers both reads a dispatch makes:** the chain key and head, which the integrity gate needs, and each granted slot's value, which the boundary's secret check resolves after the commit ([gates.json](gates.json)).
- **A run never raises a keychain prompt.** The person creates and repairs slots in the app, where a prompt has someone in front of it.

## Forecasting gates without running anything

`run.preview` reports a forecast of each gate ([operations.md](../protocol/operations.md#runpreview)). The forecast reads the same state the boundary reads, except that it unlocks no keychain item and resolves no secret. A gate whose fact the preview cannot establish that way is reported with status `unknown`, never `pass`. A forecast authorizes nothing: the dispatch transaction checks every gate again.
