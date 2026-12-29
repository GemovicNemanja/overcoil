# Schedules

A schedule asks the runtime to request a run of one command at the instants a timing rule produces (`ARCHITECTURE.md` §6). It is written in the command's file, as an entry of its `schedule` member, and current eligibility turns it on ([below](#schedules-in-the-command-file)). [schedule.schema.json](schedule.schema.json) defines the shape an entry takes, which is the proposal's, the schedule object the runtime holds and `schedule.show` carries, and the occurrence record. [states.json](states.json) is the registry of states, and [errors.json](errors.json) holds the code a refused decision returns. This document states the rules the schema and the registries can't hold.


Two rules hold over everything below.

- **A schedule never creates approval.** It requires current [command eligibility](../policy/eligibility.md#schedules-buttons-and-flows). Every occurrence passes every gate ([occurrences.md](occurrences.md#from-occurrence-to-run)).
- **The file says what is scheduled, and only the app pauses it.** Adding, changing and removing a schedule is editing the file, which the person or their agent does like any other change to the command, and which makes a new version. Approving that version, pausing and resuming are human decisions that reach the runtime only through the approval channel ([transport.md](../protocol/transport.md#approval-channel)). The CLI, MCP and shims have no path to them.

## Schedules in the command file

Schedules live in the file since [decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md).

- **The file holds the schedules.** Each entry of the file's `schedule` ([parsing.md](../format/parsing.md#the-schedule)) is one schedule of the command, with its timing, saved inputs, missed-run policy and overlap choice as [below](#what-a-schedule-states) states. No schedule of a command exists apart from its file, and no operation proposes one: an agent adds a schedule by writing the file, through `proposal.create` or `proposal.update` or in a root it may write, as it makes any other change, so the CLI and MCP keep every path they had to it.
- **Enablement follows the current version.** `schedule` is inside the executable digest. Reconcile on every file and authority change. A schedule of a version that qualifies without approval starts at once, even on a new file. Otherwise the version’s approval enables covered entries. Both paths require [unattended eligibility](#turning-on-and-resuming).
- **A lost basis stops dispatch.** Recheck pending work before launch. Ineligible entries with a prior identity remain visible under review unless paused or removed. No fallback to the old file or privileges.
- **What can't run with nobody there is refused at the tap.** Approving a version whose file has a schedule is refused with `schedule_refused`, with the [reason](#turning-on-and-resuming) the first failing requirement gives for its entries in written order, and nothing is appended, when its run setting in force is `touch_id` (`policy_not_allow_scoped`, which the decision window says as "It asks for Touch ID on every run, so it can't run on a schedule"), or when it is a flow that waits for a person or can't run unattended (`flow_waits_for_person`, `flow_not_unattended`). An entry whose time zone isn't in the runtime's tz database, or whose `once` timing falls in a gap, refuses the approval with `invalid_params` at the decision, whose message names the entry by its place in the file. A `high` command, or one whose file writes `confirm`, is `touch_id` unless its file says `run: automatic`, and only then can it be scheduled ([decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md)). The agent changes the file, and the new version is approved instead. `decision.challenge` checks the same, so a refusal comes before the Touch ID.
- **Identity follows the entry's position.** The runtime gives each entry a schedule ID the first time an eligible version holds an entry at that position, and keeps it while an entry stays there; the store keeps the position with the schedule ([schema.md](../storage/schema.md#facts-that-live-in-one-place)). An eligible version whose entry at a position differs from the previous eligible entry makes it the next revision of that schedule, and one with fewer entries removes the schedules past its last. A schedule ID is never reused, so occurrence identity stays the schedule ID, revision and due instant ([occurrences.md](occurrences.md#identity)). Approving a version commits these changes with its admission, in the one append transaction ([transactions.md](../storage/transactions.md#append)). For independent changes use the [schedule change transaction](../storage/transactions.md#schedule-change).
- **Before first eligibility** an entry has no schedule ID or state. Show its timing and any reason it cannot run on the command. No past occurrence is owed.
- **Pausing and resuming stay the app's,** from its Schedules window, and need no presence ([below](#pausing-resuming-and-removing)).

### Moving existing schedules into the files

The first time a runtime that reads `schedule` starts over a store whose schedules were proposed and enabled apart from the files, it writes each command's schedules into its file, once ([transactions.md](../storage/transactions.md#schedule-move)):

- **What is written.** For each command, every schedule enabled against the command's admission generation in force: one whose current enablement names that generation and that isn't under review, enabled or paused by the runtime, and one the person paused after an enablement that named it. They are written in ascending schedule ID order, as one entry each with its timing, saved inputs, missed-run policy and overlap choice, the last three only when they aren't the default. Each keeps its schedule ID, revision and state, and takes its entry's position, so occurrence identity and every pause carry over.
- **How it is written.** As a managed edit (`ARCHITECTURE.md` §8.2) that adds the `schedule` member at the end of the frontmatter and changes no other byte, only while the command has one present file, that file's executable digest is still the one that generation admitted, it holds no `schedule` already, and the edited file is valid with the same parameter schema digest and the executable digest it had before once `schedule` is taken out again. The written revision is recorded as a managed one that no principal wrote.
- **The approval carries over, on the signed chain.** Before it renames the edited file into place, the runtime appends a `file_move` record with `moved` `schedule` ([record.schema.json](../policy/record.schema.json)): the command, the generation and executable digest of the admission in force, the full-file revision it writes, the schedule IDs in written order and the executable digest of the file as written. It needs no presence, since it carries over only what the person approved, and a chain that already holds the same record gets no second one. The gates, the review state, a flow's boundary and a re-approval after a re-trust read an admission of that command, generation and executable digest as naming the written digest, and so does a flow's pin of the same child, generation and digest. That reading rests on the record alone: no table beside the chain widens an admission, and a chain whose record was forged or removed fails verification and locks down. It holds until the file changes, as a carried-over run policy does ([approval.md](../policy/approval.md#admissions-recorded-under-the-run-policies)), and no admission of another generation is read so.
- **What isn't written stops.** A schedule that was only proposed and one under review are not moved, since no approval in force covered them, and neither is any schedule of a command whose file couldn't be written. The move removes each of them, which cancels a run of it still queued with its occurrence blocked with reason `removed`, and keeps its row as history ([pausing, resuming and removing](#pausing-resuming-and-removing)).
- **One attention item lists them**, `schedule-move`, each with its command and timing, so the person can ask their agent to add it to the file, where the version's tap approves it. It names the schedules of each command whose file is there or can't be reached and holds no `schedule`, opens at each start while one is left, and clears once none is: the file holds a `schedule`, or the file is gone.

## What a schedule states

- **The command**, by ID. A schedule names one command and never changes it; a different command is a different schedule.
- **Saved inputs.** `inputs` holds the value of every parameter the schedule supplies, in the string, integer or boolean form the parameter declares, and a `json` parameter's as its JSON value, as the wire carries an input ([operations.schema.json](../protocol/operations.schema.json), `value`). At each occurrence these are the run's inputs, and a parameter the schedule leaves out is bound from the command's declared default the way a manual run binds it. A default is a behavior field inside the executable digest ([digests.md](../format/digests.md#executable-digest)), so changing one changes the digest, which puts the schedule under review rather than changing what it runs. A command that declares a sensitive parameter can't be scheduled: its file fails `check` ([parsing.md](../format/parsing.md#the-schedule)), and a saved value is never a commitment.
- **Timing**, in one of four forms:

  | Kind | Due |
  |---|---|
  | `once` | The one local date and time, in the schedule's zone |
  | `interval` | The anchor, then every `every_seconds` of elapsed time after it. Local clocks play no part |
  | `daily` | Each listed time of day, every day, in the schedule's zone |
  | `weekly` | Each listed time of day on each listed weekday, in the schedule's zone |

  How a local time becomes an instant, including the gap and fold rules, is [occurrences.md](occurrences.md#time-rules).
- **The time zone.** Calendar timings name an IANA zone explicitly. The schedule keeps it when the Mac's zone changes, so travelling changes nothing about when a schedule is due. A zone the runtime's tz database does not know is refused.
- **The missed-run policy**, `skip` unless the entry says otherwise ([missed-runs.md](missed-runs.md)).
- **The overlap choice**, `block` unless the entry says otherwise: whether an occurrence that comes due while a run of the command is still ahead of it is refused at its boundary and raises an attention item, or is skipped quietly ([occurrences.md](occurrences.md#overlap)).

An entry that breaks the schema or a rule the format states makes the file invalid ([parsing.md](../format/parsing.md#the-schedule)). Two rules the schema can't hold, which the version's approval checks: the time zone must exist in the runtime's tz database, and a `once` timing whose local time falls in a gap of its zone is refused, because it could never have an occurrence.

## Identity and revisions

- **The schedule ID** is assigned by the runtime to an entry's position, as [above](#schedules-in-the-command-file), and it is never reused. Clients read it from `schedule.list` and compare it byte for byte ([envelopes.md](../protocol/envelopes.md#identifiers)).
- **The revision** starts at 1 and increases by 1 with each eligible version whose entry at that position changed.
  Only changes to a literal entry’s `timing`, `inputs`, `missed` or `overlap` advance the revision. The schedule ID, revision and due instant together identify an occurrence ([occurrences.md](occurrences.md#identity)).

## States

[states.json](states.json) is the registry: for each state, the fact that puts a schedule in it, the causes its `cause` member may carry, whether the scheduler evaluates it, and what takes it out. The `state` and `cause` members of the schedule object are derived from the chain, the runtime's own records and the command's present file, never set directly. The registry's `admit` is the approval of a version ([above](#schedules-in-the-command-file)). A schedule only proposed apart from its file before schedules moved into the files has no state: the move removes it ([above](#moving-existing-schedules-into-the-files)), and no operation lists it.

- **A `paused` schedule is not evaluated.** What came due while it was paused is recorded as one group when it is resumed ([occurrences.md](occurrences.md#records)).
- **`needs_review` stays visible.** Hold affected schedules while an approval, classification, flow review or other requirement is missing. The cause is diagnostic. Recheck in place and resume only if the current file qualifies and no pause holds. Do not ask for Touch ID to resolve an automatic review.
- **Pauses persist through edits and authority changes.** An eligible revision does not clear a pause. Resuming requires fresh eligibility.
- **The runtime pauses a schedule on two events**: the third run of its command in a row that ends `interrupted_unknown`, a number the settings file's `scheduling.pause_after_interrupted` sets, its value in force on the chain for the command (`ARCHITECTURE.md` §6, [settings-file.md](../storage/settings-file.md)), and the chain going into lockdown (`ARCHITECTURE.md` §4.6). A run of the command that ends any other way starts the count again; a run refused or cancelled before its dispatch never started, so it neither counts nor starts the count again. The schedule paused is the one whose occurrence the run that reaches the number was; while the chain can't be verified the first such run pauses it. Neither appends a record; the pause is the runtime's own state, and the cause says which event it was.

## Who decides what

| Decision | Who | Record appended |
|---|---|---|
| Add, change or remove | Whoever writes the command file: the person, or an agent through its own connection | None: the file is a new version |
| Change timing together with approval | A person, in the app, with Touch ID (`decision.set_schedule_timing`) | The `admission` of the written version |
| Turn on, with the version | The runtime on independent eligibility, otherwise the person approving the version (`decision.admit`) | None on independent eligibility, otherwise the `admission` |
| Pause | A person, in the app, from the Schedules window | `schedule_enablement` with `enabled` false, with no presence |
| Resume | A person, in the app, from the Schedules window | `schedule_enablement` with `enabled` true naming the admission generation in force or null without one, with no presence, when a person paused it; none when the runtime paused it, because the enablement still holds |

Pausing and resuming are [`decision.schedule`](../policy/decisions.md#decisionschedule). Neither needs presence. Neither can edit a file or create approval. A removed entry cannot resume. Use the active generation for approved work and null for work without approval. Check the actual file, eligibility, revision and pause again before committing.

**Every schedule requires automatic execution.** With an admission require `allow_scoped` covering saved inputs. With no admission require a version that qualifies without approval and an automatic run setting. Never invent a generation, scope or grant.

### Turning on and resuming

These requirements are checked when a version whose file holds a schedule is approved, for every entry, and when a schedule is resumed. A decision is accepted only when all of them hold. Otherwise the runtime refuses it with `schedule_refused` and the `reason` named, and appends nothing. Its details also name the entry by its place in the file, and for the two flow reasons the first step the verdict names for that reason with what it names it for ([errors.json](errors.json)), so the decision window can say which entry and which step stop it. The last two apply to a flow alone, and are checked only once the other five hold, `flow_waits_for_person` first. Check the same requirements on independent reconciliation. Substitute current eligibility for a generation and check the actual saved invocation instead of a scope. No qualifying basis means hold the entry. No failed decision or approval is fabricated.

| Requirement | `reason` when it fails |
|---|---|
| The generation the record names is the command's approval in force: its current admission generation, which no revocation covers | `generation_not_current` |
| The command is no service: it doesn't declare `lifetime: service` ([below](#services)) | `service_only` |
| The run policy in force for that generation is `allow_scoped` | `policy_not_allow_scoped` |
| The scope covers the saved inputs, bound as a prepared invocation would bind them ([admission.md](../policy/admission.md#scopes)) | `scope_does_not_cover` |
| The schedule is in a state the decision leaves ([states.json](states.json)) | `state_mismatch` |
| The flow has no step with `person: wait` ([below](#flows)) | `flow_waits_for_person` |
| The flow's unattended verdict, computed now, holds ([below](#flows)) | `flow_not_unattended` |

At a version's approval, "the generation the record names" is the one the approval appends, judged as if it were already appended, and its run policy is the file's run setting as [approval.md](../policy/approval.md#what-an-approval-covers) records it. For a flow, the admission of each child approved with it ([flows.md](../policy/flows.md#children-approved-with-the-flow)) is read as appended before the flow's, as the decision appends them, so the unattended verdict is the one over the pins and grants the flow's admission records.

- **Nothing before eligibility runs.** Start strictly after the boundary recorded for the first eligible version, changed revision or reactivation. Admitted entries use the admission time, independent entries the time eligibility is established and resumed entries the resumption time. Preserve the cursor on continuous eligibility. A schedule without approval continues only while the store still names the version it ran on, `eligible_digest` ([schema.md](../storage/schema.md#facts-that-live-in-one-place)), and that version is present and still qualifies, so a restart alone changes nothing. Uncertain continuity after restart cannot create catch-up.
- **Resuming requires a current file.** A changed file outside eligibility is `file_changed` after checking state.
- **Resuming a runtime pause** clears it without a record when the current enablement still applies. Otherwise append the record for the current basis. A person’s pause always takes a resumption record.
- **Unattended eligibility** grants nothing else. Check dispatch again for every occurrence.

### Allowing the saved inputs while enabling

No separate decision widens saved inputs. They are part of the file. A run that needs a wider admission must wait for the version’s approval.

### Editing

For an entry bound to folder settings, change the clock time or enabled preference in settings or through the folder editor. The literal timing editor must never detach this binding. Preserve an independent pause and retire queued work for the old revision as below.

Editing the entry itself changes the file and makes a new version ([above](#schedules-in-the-command-file)).

- **The Schedules window edits literal timing.** A qualifying change uses an ordinary [managed edit](../policy/eligibility.md#schedules-buttons-and-flows). For a change requiring approval the person chooses the repeat kind and its days, times, interval or date, and `decision.set_schedule_timing` rewrites that entry's `timing` in the file, changing no other byte, and approves the written version with one Touch ID ([decisions.md](../policy/decisions.md#decisionset_schedule_timing), [decision 0036](../decisions/0036-edit-a-schedules-timing-in-the-app.md)). Its admission repeats the approval in force, so it is offered only while that approval covers the file and records what its run setting records; otherwise it is refused, `file_changed` or `approval_differs`, and the version's own review decides. Every requirement a version's approval checks for its entries holds for it too. The schedule keeps its ID and takes its next revision.
- **Everything else is the agent's.** Saved inputs, the missed-run policy, the overlap choice, adding, reordering and removing entries are written in the file by whoever writes it, and evaluated with the version.

A changed eligible entry starts a new revision. Preserve pauses. Cancel queued occurrences of the old revision with reason `revised`. Do not replay time spent on hold.

### Pausing, resuming and removing

- **Pausing and resuming are the Schedules window's.** The menu's Schedules opens it; it lists every schedule with its command, its timing, its state and its next due time, each with Pause or Resume, and Pause all or Resume all for every one ([core-screens.md](../design/core-screens.md#the-schedules-window)), none of which takes Touch ID: pausing narrows reach, and resuming brings back only currently eligible work.
- **Pausing stops future dispatch.** From the decision on, the schedule is not evaluated, and a run of it still queued is cancelled with its occurrence blocked with reason `paused`. A run already past the dispatch boundary continues; cancelling it is a separate action on that run (`ARCHITECTURE.md` §6).
- **What came due while paused never runs.** When the schedule is resumed, the due instants between the pause and the resume are recorded as one skipped group with reason `paused` and the pause's cause, whatever the missed-run policy says. Resuming starts a fresh window: the first occurrence is the first due instant after the resume.
- **Removing** follows confirmed absence from the valid current file. A failed read or missing root is never a removal. It takes the schedule out of `schedule.list`, and `schedule.show` answers `not_found` for it. Its occurrence records and runs stay in history under the storage area's retention, and its ID is never reused. A run still queued is cancelled with its occurrence blocked with reason `removed`; a running one continues.
- **While the file is gone** from a folder the runtime read, because it was deleted, moved out or archived, its command's schedules stay out of `schedule.list`, and `schedule.show` answers `not_found` for them. Nothing they hold is changed. What comes due meanwhile is skipped with reason `command_unavailable`, as one group and with no attention item, and never runs. When the file is back, each schedule is listed again as it stood, a paused one still paused. A folder that can't be read hides nothing.

## Flows

A schedule of a flow requests the flow's run, and the flow's coordinator requests its steps' runs as the flow-run caller ([flows.md](../policy/flows.md#the-flow-run-caller)), each through every gate at its own boundary. Nothing a schedule does reaches a step except through its flow.

- **Effective risk.** A flow's effective risk, the highest of the flow's own `risk` and the risk of every step that runs without a person ([flows.md](../policy/flows.md#effective-risk-and-unattended-runs)), is recorded and shown, and is subject to [command eligibility](../policy/eligibility.md). After local approval a flow is scheduled when its own run setting is `automatic` and its unattended verdict holds, whatever its effective risk ([decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md)). A step whose child asks for Touch ID stops it through the verdict, unless the step is behind `person: offer` or `person: skip`, which never run without a person.
- **Runs unattended.** Enabling or resuming a scheduled flow also needs the engine's unattended verdict to hold when the decision is made, computed from current grants and pins or, for a flow without approval, from [each step’s child](../policy/flows.md#a-flow-without-approval) as at an unattended run's boundary. A flow with a waiting step is started by hand only: its schedule is refused with `flow_waits_for_person`, which is reported before any other reason the verdict gives, since only a new revision of the flow can change it. Any other reason the verdict gives refuses it with `flow_not_unattended`. A verdict that later fails for another reason, such as a step grant that no longer lies within its child's policy or an edited `low` child that now asks for Touch ID, doesn't change the schedule's state: each occurrence is claimed and blocked at the flow's boundary with `not_approved`, as [occurrences.md](occurrences.md#from-occurrence-to-run) states, so the person sees what the change costs.
- **A changed child puts the schedule under review.** While a pin the flow's approval records doesn't hold, the flow is back to review ([flows.md](../policy/flows.md#child-revisions)): after a child's new admission generation, a revocation of the one the flow pins, or a change to a child's file that its approval doesn't admit, while the child as it is now needs approval. An edit to a child that needs none leaves the schedule on, and the next occurrence runs the edited file ([flows.md](../policy/flows.md#when-a-pin-holds)). Every enabled schedule of the flow then needs review with cause `child_changed` ([states.json](states.json)), so neither `schedule.list`, `schedule.show` nor the app says it will run. The schedule stays evaluated, as any schedule under review: each occurrence is claimed and blocked at its dispatch boundary with reason `needs_review` and cause `child_changed`, before any gate, so no run of the flow is refused and nothing of it starts ([occurrences.md](occurrences.md#from-occurrence-to-run)), and the person is told, as for any schedule an occurrence found blocked for review ([core-screens.md](../design/core-screens.md#notifications)). The missed-run policy settles its occurrences as any evaluated schedule's, and nothing is caught up once the hold ends ([missed-runs.md](missed-runs.md#events)). A resume is refused with `flow_not_unattended` while the pin doesn't hold; re-acknowledging the flow in its child's tap, or approving the flow again, carries its schedules over ([decisions.md](../policy/decisions.md#re-acknowledging-flows)), since its schedules are part of its own version, and the next occurrence after that runs the flow.
- **A forecast for each step.** A flow's schedule shows what each of its steps does when the schedule requests the flow, one `$defs/step_forecast` of [schedule.schema.json](schedule.schema.json) per call step and service in written order, derived from the unattended verdict and the step's `person`:

  | `forecast` | The step |
  |---|---|
  | `unattended` | Runs without a person, under an `allow_scoped` step grant within its child's policy, or without approval |
  | `offered` | Has `person: offer`, so each occurrence offers it to the person |
  | `skipped` | Has `person: skip`, so it never runs in an unattended run |
  | `waits` | Has `person: wait`, so the flow is started by hand only |
  | `blocked` | Runs without a person and the verdict names it, with the verdict's reason |

  The forecast is the engine's reading of author statements and the person's grants, and says so: a step that runs unattended does because its author marked its child `low` and the person granted it (`ARCHITECTURE.md` §4.8).
- **What an occurrence requests is the flow's run.** Overlap, missed runs, pausing on `interrupted_unknown` and every other rule here apply to the flow's run: a flow's run that ends `interrupted_unknown`, because a step's did, pauses its schedule. A flow's own steps retry as its file declares ([flows.md](../format/flows.md#polls-and-retries)); the scheduler retries nothing.

## Services

A command that declares `lifetime: service` runs only as a service of a flow's scope ([runners.md](../format/runners.md#what-the-members-mean)), so no schedule runs one. Its file can't hold a schedule ([parsing.md](../format/parsing.md#the-schedule)), and a command scheduled while it was no service can become one only in a new revision, since `lifetime` is in the executable digest ([digests.md](../format/digests.md#executable-digest)), whose file then holds no schedule.

- **Its schedules end with that revision.** A valid service file holds no schedule, so approving the revision removes them, and resuming one against the new generation is refused with `service_only`.
- **Its occurrences request nothing.** While the command's present file declares `lifetime: service`, each occurrence of the schedule is claimed and blocked with reason `service_only`, with no run ([occurrences.md](occurrences.md#from-occurrence-to-run)), so the person sees what it costs, as for a schedule under review.
